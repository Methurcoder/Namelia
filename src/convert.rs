//! Real format conversion when only the extension was changed.
//!
//! Safety protocol:
//!   1. the original bytes are cloned to the backup folder first (APFS clonefile: instant, no extra space),
//!   2. conversion writes to a hidden temp file next to the target,
//!   3. the output is verified (magic bytes match the target format, media decodes, duration kept),
//!   4. only then is the temp file atomically moved into place;
//!   on any failure the temp file is removed and the file gets its correct extension back.
use crate::config::backup_dir;
use crate::fsutil::{ext_of, name_of, rename_excl, stem_of, unique_path};
use crate::media::{self, has_tool};
use anyhow::{bail, ensure, Context, Result};
use image::codecs::{gif::{GifDecoder, GifEncoder, Repeat}, webp::WebPDecoder};
use image::{AnimationDecoder, ImageDecoder};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use crate::platform::command;
use std::process::{Command, Stdio};

mod pdf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fmt {
    Jpeg, Png, Heic, Tiff, Gif, Bmp, Webp, Avif,
    Mp4, Mov, M4v, Webm, Mkv, Avi,
    Mp3, M4a, Wav, Aac, Flac,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain { Image, Video, Audio, Document }

impl Fmt {
    pub fn from_ext(ext: &str) -> Option<Fmt> {
        use Fmt::*;
        Some(match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" => Jpeg,
            "png" => Png,
            "heic" | "heif" => Heic,
            "tif" | "tiff" => Tiff,
            "gif" => Gif,
            "bmp" => Bmp,
            "webp" => Webp,
            "avif" => Avif,
            "mp4" => Mp4,
            "mov" | "qt" => Mov,
            "m4v" => M4v,
            "webm" => Webm,
            "mkv" => Mkv,
            "avi" => Avi,
            "mp3" => Mp3,
            "m4a" => M4a,
            "wav" => Wav,
            "aac" => Aac,
            "flac" => Flac,
            "pdf" => Pdf,
            _ => return None,
        })
    }

    pub fn from_mime(mime: &str) -> Option<Fmt> {
        use Fmt::*;
        Some(match mime {
            "image/jpeg" => Jpeg,
            "image/png" => Png,
            "image/heif" | "image/heic" => Heic,
            "image/tiff" => Tiff,
            "image/gif" => Gif,
            "image/bmp" => Bmp,
            "image/webp" => Webp,
            "image/avif" => Avif,
            "video/mp4" => Mp4,
            "video/quicktime" => Mov,
            "video/x-m4v" => M4v,
            "video/webm" => Webm,
            "video/x-matroska" => Mkv,
            "video/x-msvideo" => Avi,
            "audio/mpeg" => Mp3,
            "audio/m4a" | "audio/x-m4a" | "audio/mp4" => M4a,
            "audio/x-wav" | "audio/wav" => Wav,
            "audio/aac" => Aac,
            "audio/x-flac" | "audio/flac" => Flac,
            "application/pdf" => Pdf,
            _ => return None,
        })
    }

    pub fn ext(&self) -> &'static str {
        use Fmt::*;
        match self {
            Jpeg => "jpg", Png => "png", Heic => "heic", Tiff => "tiff", Gif => "gif", Bmp => "bmp",
            Webp => "webp", Avif => "avif", Mp4 => "mp4", Mov => "mov", M4v => "m4v", Webm => "webm",
            Mkv => "mkv", Avi => "avi", Mp3 => "mp3", M4a => "m4a", Wav => "wav", Aac => "aac", Flac => "flac",
            Pdf => "pdf",
        }
    }

    pub fn domain(&self) -> Domain {
        use Fmt::*;
        match self {
            Jpeg | Png | Heic | Tiff | Gif | Bmp | Webp | Avif => Domain::Image,
            Mp4 | Mov | M4v | Webm | Mkv | Avi => Domain::Video,
            Mp3 | M4a | Wav | Aac | Flac => Domain::Audio,
            Pdf => Domain::Document,
        }
    }

    /// Same format for practical purposes (no conversion needed).
    pub fn compatible(&self, other: Fmt) -> bool {
        *self == other || matches!((self, other), (Fmt::Mp4, Fmt::M4v) | (Fmt::M4v, Fmt::Mp4))
    }

    /// Same ISO-BMFF family (magic bytes may report MOV as MP4 and vice versa).
    fn same_family(&self, other: Fmt) -> bool {
        use Fmt::*;
        self.compatible(other) || matches!((self, other), (Mp4 | Mov | M4v, Mp4 | Mov | M4v)) || matches!((self, other), (M4a | Aac, M4a | Aac))
    }

    #[cfg(target_os = "macos")]
    fn sips_name(&self) -> Option<&'static str> {
        use Fmt::*;
        Some(match self {
            Jpeg => "jpeg", Png => "png", Heic => "heic", Tiff => "tiff", Gif => "gif", Bmp => "bmp",
            Avif => "avif",
            _ => return None,
        })
    }
}

pub fn real_format(path: &Path) -> Option<Fmt> {
    media::detect(path).ok()?.mime.as_deref().and_then(Fmt::from_mime)
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum Outcome {
    Converted { from: Fmt, to: Fmt, backup: PathBuf },
    PdfExported { original: PathBuf, output: PathBuf, pages: Vec<PathBuf> },
    /// Conversion failed; the file was protected and renamed back to a correct extension.
    Reverted { to: PathBuf, reason: String },
    Skipped(String),
}

fn run(cmd: &mut Command) -> Result<()> {
    let o = cmd.stdin(Stdio::null()).output().with_context(|| format!("spawn {:?}", cmd.get_program()))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        bail!("{:?}: {}", cmd.get_program(), tail.into_iter().rev().collect::<Vec<_>>().join(" / "));
    }
    Ok(())
}

fn ffmpeg(args: &[&str], src: &Path, extra: &[&str], out: &Path) -> Result<()> {
    if !has_tool("ffmpeg") {
        let install = if cfg!(windows) { "winget install ffmpeg" } else { "brew install ffmpeg" };
        bail!("ffmpeg is required for this conversion ({install})");
    }
    run(command("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .arg("-i")
        .arg(src)
        .args(extra)
        .arg(out))
}

fn ffmpeg_still(src: &Path, out: &Path) -> Result<()> {
    ffmpeg(&[], src, &["-frames:v", "1"], out)
}

fn portable_still(src: &Path, to: Fmt, out: &Path) -> Result<()> {
    if matches!(to, Fmt::Jpeg | Fmt::Png | Fmt::Gif | Fmt::Bmp | Fmt::Tiff | Fmt::Webp) {
        return crate::imaging::convert(src, to.ext(), out).or_else(|error| {
            // Decode with FFmpeg, while retaining the portable encoders (including WebP when
            // FFmpeg was built without its own WebP encoder).
            let fallback = || {
                if to == Fmt::Png {
                    return ffmpeg_still(src, out);
                }
                let dir = tempfile::tempdir()?;
                let png = dir.path().join("image.png");
                ffmpeg_still(src, &png)?;
                crate::imaging::convert(&png, to.ext(), out)
            };
            fallback().with_context(|| format!("portable image conversion failed: {error:#}"))
        });
    }
    ffmpeg_still(src, out)
}

#[cfg(target_os = "macos")]
fn sips(src: &Path, to: Fmt, out: &Path) -> Result<()> {
    let name = to.sips_name().context("sips cannot write this format")?;
    let mut cmd = command("/usr/bin/sips");
    cmd.args(["-s", "format", name]);
    if matches!(to, Fmt::Jpeg | Fmt::Heic) {
        cmd.args(["-s", "formatOptions", "90"]);
    }
    run(cmd.arg(src).arg("--out").arg(out))
}

fn transcode_still(src: &Path, to: Fmt, out: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if to.sips_name().is_some() {
            match sips(src, to, out) {
                Ok(()) => return Ok(()),
                Err(error) => return portable_still(src, to, out)
                    .with_context(|| format!("sips conversion failed: {error:#}")),
            }
        }
        // FFmpeg may lack a decoder that macOS provides, e.g. HEIC on older builds.
        return portable_still(src, to, out).or_else(|error| {
            let dir = tempfile::tempdir()?;
            let png = dir.path().join("image.png");
            sips(src, Fmt::Png, &png).and_then(|()| portable_still(&png, to, out))
                .with_context(|| format!("original image conversion failed: {error:#}"))
        });
    }
    #[cfg(windows)]
    portable_still(src, to, out)
}

const MAX_ANIMATION_CANVAS_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_VIDEO_INTERMEDIATE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_VIDEO_INTERMEDIATE_FRAMES: usize = 5_000;

fn image_reader(src: &Path) -> Result<BufReader<File>> {
    Ok(BufReader::new(File::open(src)?))
}

fn animation_canvas_pixels(decoder: &impl ImageDecoder) -> Result<u64> {
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    ensure!(pixels <= MAX_ANIMATION_CANVAS_PIXELS, "animation canvas is too large to convert safely");
    Ok(pixels)
}

fn animated_image(src: &Path, from: Fmt) -> Result<bool> {
    match from {
        Fmt::Gif => {
            let mut decoder = GifDecoder::new(image_reader(src)?)?;
            animation_canvas_pixels(&decoder)?;
            decoder.set_limits(image::Limits::default())?;
            let mut frames = decoder.into_frames();
            frames.next().transpose()?.context("GIF has no frames")?;
            Ok(frames.next().transpose()?.is_some())
        }
        Fmt::Webp => Ok(WebPDecoder::new(image_reader(src)?)?.has_animation()),
        _ => Ok(false),
    }
}

fn webp_animation_to_gif(src: &Path, out: &Path, video_intermediate: bool) -> Result<()> {
    use image::metadata::LoopCount;

    let decoder = WebPDecoder::new(image_reader(src)?)?;
    let canvas_pixels = animation_canvas_pixels(&decoder)?;
    let mut writer = BufWriter::new(File::create(out)?);
    let mut encoder = GifEncoder::new(&mut writer);
    if !video_intermediate {
        match decoder.loop_count() {
            LoopCount::Infinite => encoder.set_repeat(Repeat::Infinite)?,
            // WebP stores play count, while GIF stores the repetitions after the first play.
            LoopCount::Finite(plays) if plays.get() > 1 => encoder.set_repeat(Repeat::Finite((plays.get() - 1).try_into()?))?,
            LoopCount::Finite(_) => {}
        }
    }
    let mut frames_written = 0;
    let mut elapsed_ms = 0_u64;
    let mut emitted_centiseconds = 0_u64;
    for frame in decoder.into_frames() {
        if video_intermediate {
            ensure!(frames_written < MAX_VIDEO_INTERMEDIATE_FRAMES
                && (frames_written as u64 + 1) * canvas_pixels <= MAX_VIDEO_INTERMEDIATE_PIXELS,
                "WebP animation is too large to convert to video with this decoder");
        }
        let frame = frame?;
        let (ms, denominator) = frame.delay().numer_denom_ms();
        elapsed_ms += u64::from(ms) / u64::from(denominator);
        // GIF only stores centiseconds. Round the timeline so fractional-frame errors do not
        // accumulate over the animation. Leave each input frame visible for at least one tick.
        let centiseconds = ((elapsed_ms + 5) / 10).saturating_sub(emitted_centiseconds).max(1);
        ensure!(centiseconds <= u64::from(u16::MAX), "frame delay is too long for GIF");
        let delay = image::Delay::from_numer_denom_ms(centiseconds as u32 * 10, 1);
        encoder.encode_frame(image::Frame::from_parts(frame.into_buffer(), 0, 0, delay))?;
        emitted_centiseconds += centiseconds;
        frames_written += 1;
    }
    ensure!(frames_written > 0, "animated WebP has no frames");
    drop(encoder);
    writer.flush()?;
    Ok(())
}

fn image_to_image(src: &Path, from: Fmt, to: Fmt, out: &Path) -> Result<()> {
    if !animated_image(src, from)? {
        return transcode_still(src, to, out);
    }
    match (from, to) {
        (Fmt::Gif, Fmt::Gif) | (Fmt::Webp, Fmt::Webp) => {
            std::fs::copy(src, out)?;
            Ok(())
        }
        (Fmt::Webp, Fmt::Gif) => webp_animation_to_gif(src, out, false),
        (Fmt::Gif, Fmt::Webp) => {
            ffmpeg(&["-xerror"], src, &["-c:v", "libwebp_anim", "-lossless", "1", "-fps_mode", "passthrough"], out)
                .context("converting a GIF animation to WebP requires FFmpeg with libwebp_anim support")?;
            let decoder = WebPDecoder::new(image_reader(out)?)?;
            animation_canvas_pixels(&decoder)?;
            let mut frames = decoder.into_frames();
            frames.next().transpose()?.context("WebP output has no frames")?;
            ensure!(frames.next().transpose()?.is_some(), "conversion lost the GIF animation");
            Ok(())
        }
        _ => bail!("cannot preserve animation when converting {} to {}", from.ext(), to.ext()),
    }
}

fn image_to_video(src: &Path, from: Fmt, to: Fmt, out: &Path) -> Result<()> {
    let animated = animated_image(src, from)?;
    let filter = if animated {
        // A GIF tick is 10ms. Represent each tick so the final frame keeps its display time.
        "pad=ceil(iw/2)*2:ceil(ih/2)*2,fps=100"
    } else {
        "pad=ceil(iw/2)*2:ceil(ih/2)*2"
    };
    let mut extra = vec!["-pix_fmt", "yuv420p", "-vf", filter];
    if matches!(to, Fmt::Mp4 | Fmt::Mov | Fmt::M4v) {
        extra.extend(["-movflags", "+faststart"]);
    }
    let gif_args = ["-xerror", "-min_delay", "1"];
    if from == Fmt::Webp && animated {
        // FFmpeg builds that cannot decode animated WebP can still consume the decoded frames.
        let dir = tempfile::tempdir()?;
        let gif = dir.path().join("animation.gif");
        webp_animation_to_gif(src, &gif, true)?;
        ffmpeg(&gif_args, &gif, &extra, out)?;
        return verify(out, to, &gif);
    }
    ffmpeg(if from == Fmt::Gif { &gif_args } else { &["-xerror"] }, src, &extra, out)
}

const PDF_INPUT_UNSUPPORTED: &str = "PDFへの変換に対応しているのはJPEG画像だけです。";
const PDF_OUTPUT_UNSUPPORTED: &str = "PDFから書き出せる画像形式はJPEGです。";

fn unsupported_pdf_conversion(from: Option<Fmt>, to: Option<Fmt>) -> Option<&'static str> {
    if to == Some(Fmt::Pdf) && !matches!(from, Some(Fmt::Jpeg | Fmt::Pdf)) {
        Some(PDF_INPUT_UNSUPPORTED)
    } else if from == Some(Fmt::Pdf) && !matches!(to, Some(Fmt::Pdf | Fmt::Jpeg)) {
        Some(PDF_OUTPUT_UNSUPPORTED)
    } else {
        None
    }
}

/// Convert `src` (real format `from`) into `out` as `to`.
pub fn transcode(src: &Path, from: Fmt, to: Fmt, out: &Path) -> Result<()> {
    use Domain::*;
    if let Some(reason) = unsupported_pdf_conversion(Some(from), Some(to)) {
        bail!("{reason}");
    }
    match (from.domain(), to.domain()) {
        (Image, Document) if from == Fmt::Jpeg && to == Fmt::Pdf => pdf::from_jpeg(src, out),
        (Image, Image) => image_to_image(src, from, to, out),
        (Image, Video) if matches!(from, Fmt::Gif | Fmt::Webp) => image_to_video(src, from, to, out),
        (Video, Image) if to == Fmt::Gif => ffmpeg(
            &[],
            src,
            &["-vf", "fps=12,scale='min(640,iw)':-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse"],
            out,
        ),
        (Video, Video) => {
            let mp4ish = matches!(to, Fmt::Mp4 | Fmt::Mov | Fmt::M4v);
            // 1) lossless remux when codecs allow it.
            if matches!(to, Fmt::Mp4 | Fmt::Mov | Fmt::M4v | Fmt::Mkv) {
                let mut extra = vec!["-map", "0", "-c", "copy"];
                if mp4ish {
                    extra.extend(["-movflags", "+faststart"]);
                }
                if ffmpeg(&[], src, &extra, out).is_ok() && verify(out, to, src).is_ok() {
                    return Ok(());
                }
            }
            // 2) re-encode (hardware H.264 on Apple Silicon, software fallbacks).
            let attempts: Vec<Vec<&str>> = match to {
                Fmt::Webm => vec![vec!["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-row-mt", "1", "-c:a", "libopus"]],
                Fmt::Avi => vec![vec!["-c:v", "mpeg4", "-q:v", "3", "-c:a", "libmp3lame"]],
                _ => vec![
                    vec!["-c:v", "h264_videotoolbox", "-q:v", "65", "-c:a", "aac"],
                    vec!["-c:v", "h264_videotoolbox", "-b:v", "8M", "-c:a", "aac"],
                    vec!["-c:v", "libx264", "-crf", "20", "-preset", "veryfast", "-c:a", "aac"],
                ],
            };
            let mut last = None;
            for mut a in attempts {
                if mp4ish {
                    a.extend(["-movflags", "+faststart"]);
                }
                match ffmpeg(&[], src, &a, out) {
                    Ok(()) => return Ok(()),
                    Err(e) => last = Some(e),
                }
            }
            Err(last.unwrap())
        }
        (Video, Audio) | (Audio, Audio) => ffmpeg(&[], src, &["-vn"], out),
        _ => bail!(
            "cannot convert {} to {} (different media types)",
            from.ext(),
            to.ext()
        ),
    }
}

/// Check the output really is `to`, decodes, and (for A/V) kept its duration.
pub fn verify(out: &Path, to: Fmt, src: &Path) -> Result<()> {
    let meta = std::fs::metadata(out).context("no output file")?;
    if meta.len() == 0 {
        bail!("empty output");
    }
    let got = real_format(out).context("output format not recognised")?;
    if !got.same_family(to) {
        bail!("output is {} instead of {}", got.ext(), to.ext());
    }
    match to.domain() {
        Domain::Document => pdf::verify(out)?,
        Domain::Image => {
            let native_ok = if cfg!(target_os = "macos") {
                command("/usr/bin/sips")
                    .args(["-g", "pixelWidth"])
                    .arg(out)
                    .output()
                    .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("pixelWidth"))
                    .unwrap_or(false)
            } else {
                false
            };
            if !native_ok && !crate::imaging::decodes(out) && !(has_tool("ffprobe") && probe_ok(out)) {
                bail!("output image does not decode");
            }
        }
        Domain::Video | Domain::Audio => {
            if has_tool("ffprobe") {
                let d_out = media::video_duration(out).context("output does not decode")?;
                let d_src = if real_format(src) == Some(Fmt::Gif) {
                    command("ffprobe").args(["-v", "error", "-min_delay", "1", "-show_entries", "format=duration", "-of", "csv=p=0"])
                        .arg(src).output().ok()
                        .and_then(|p| String::from_utf8_lossy(&p.stdout).trim().parse().ok())
                } else {
                    media::video_duration(src)
                };
                if let Some(d_src) = d_src {
                    if d_src > 1.0 && (d_out - d_src).abs() / d_src > 0.05 {
                        bail!("duration changed ({d_src:.1}s -> {d_out:.1}s)");
                    }
                }
            }
        }
    }
    Ok(())
}

fn probe_ok(p: &Path) -> bool {
    command("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=width", "-of", "csv=p=0"])
        .arg(p)
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

fn temp_beside(target: &Path) -> PathBuf {
    let dir = target.parent().unwrap_or(Path::new("."));
    let ext = ext_of(target).unwrap_or_default();
    dir.join(format!(".{}.namelia-{}.{}", stem_of(target), std::process::id(), ext))
}

pub fn backup_copy(path: &Path, label: &str) -> Result<PathBuf> {
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let dst = unique_path(&backup_dir(), &format!("{ts}_{}", stem_of(Path::new(label))), ext_of(Path::new(label)).as_deref(), None);
    std::fs::copy(path, &dst).with_context(|| format!("backup {}", path.display()))?; // clonefile on APFS
    Ok(dst)
}

fn copy_times(from_meta: &std::fs::Metadata, to: &Path) {
    if let (Ok(m), Ok(f)) = (from_meta.modified(), std::fs::File::options().write(true).open(to)) {
        let _ = f.set_modified(m);
    }
}

/// The user renamed `prev` -> `path` changing only the extension. Convert the content in place.
pub fn convert_after_ext_change(path: &Path, prev: &Path) -> Outcome {
    let from = real_format(path);
    let to = ext_of(path).as_deref().and_then(Fmt::from_ext);
    // Reject unsupported PDF conversions before copying the source to backups.
    if let Some(reason) = unsupported_pdf_conversion(from, to) {
        return restore_extension(path, ext_of(prev).as_deref(), reason.into());
    }
    let Some(from) = from else { return Outcome::Skipped("unknown real format".into()) };
    let Some(to) = to else {
        return Outcome::Skipped("unknown target extension".into());
    };
    if from.compatible(to) {
        return Outcome::Skipped("content already matches the extension".into());
    }
    if from == Fmt::Pdf && to == Fmt::Jpeg {
        // Keep the original PDF where it was, so the JPEG outputs are exports, not replacements.
        let dir = path.parent().unwrap_or(Path::new("."));
        let ext = ext_of(prev).filter(|ext| Fmt::from_ext(ext) == Some(Fmt::Pdf));
        let original = unique_path(dir, &stem_of(path), Some(ext.as_deref().unwrap_or("pdf")), None);
        if let Err(error) = rename_excl(path, &original) {
            return Outcome::Reverted { to: path.to_path_buf(), reason: format!("PDFを元の拡張子に戻せませんでした。{error:#}") };
        }
        return match pdf::to_jpeg(&original) {
            Ok((output, pages)) => Outcome::PdfExported { original, output, pages },
            Err(error) => Outcome::Reverted { to: original, reason: format!("{error:#}") },
        };
    }
    let orig_meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Outcome::Skipped(e.to_string()),
    };
    let backup = match backup_copy(path, &name_of(prev)) {
        Ok(b) => b,
        Err(e) => return revert(path, prev, from, format!("backup failed: {e:#}")),
    };
    let tmp = temp_beside(path);
    let res = transcode(path, from, to, &tmp).and_then(|_| verify(&tmp, to, path));
    match res {
        Ok(()) => {
            copy_times(&orig_meta, &tmp);
            match std::fs::rename(&tmp, path) {
                Ok(()) => Outcome::Converted { from, to, backup },
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    revert(path, prev, from, format!("replace failed: {e}"))
                }
            }
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            revert(path, prev, from, format!("{e:#}"))
        }
    }
}

/// Protect the file: give it back an extension that matches its real content.
fn revert(path: &Path, prev: &Path, real: Fmt, reason: String) -> Outcome {
    let prev_ext = ext_of(prev);
    let ext = match prev_ext.as_deref().and_then(Fmt::from_ext) {
        Some(f) if f.compatible(real) || f == real => prev_ext.clone().unwrap(),
        _ => real.ext().to_string(),
    };
    restore_extension(path, Some(&ext), reason)
}

fn restore_extension(path: &Path, ext: Option<&str>, reason: String) -> Outcome {
    let dir = path.parent().unwrap_or(Path::new("."));
    let target = unique_path(dir, &stem_of(path), ext, Some(path));
    match rename_excl(path, &target) {
        Ok(()) => Outcome::Reverted { to: target, reason },
        Err(e) => Outcome::Reverted { to: path.to_path_buf(), reason: format!("{reason}; also could not restore extension: {e}") },
    }
}

/// Manual conversion: keeps the original in backups, or in place for PDF page exports.
pub fn convert_manual(path: &Path, ext: &str) -> Result<(PathBuf, PathBuf)> {
    let from = real_format(path);
    let to = Fmt::from_ext(ext);
    if let Some(reason) = unsupported_pdf_conversion(from, to) {
        bail!("{reason}");
    }
    let from = from.context("unknown real format")?;
    let to = to.context("unknown target extension")?;
    if from == Fmt::Pdf && to == Fmt::Jpeg {
        let (output, _) = pdf::to_jpeg(path)?;
        return Ok((output, path.to_path_buf()));
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let target = unique_path(dir, &stem_of(path), Some(to.ext()), None);
    let tmp = temp_beside(&target);
    let meta = std::fs::metadata(path)?;
    if let Err(e) = transcode(path, from, to, &tmp).and_then(|_| verify(&tmp, to, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context("conversion failed — original left untouched"));
    }
    copy_times(&meta, &tmp);
    rename_excl(&tmp, &target)?;
    let backup = backup_copy(path, &name_of(path))?;
    std::fs::remove_file(path)?;
    Ok((target, backup))
}

pub fn cleanup_backups(keep_days: u32) {
    let limit = std::time::Duration::from_secs(keep_days as u64 * 86400);
    if let Ok(rd) = std::fs::read_dir(backup_dir()) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.modified().ok().and_then(|t| t.elapsed().ok()).map(|a| a > limit).unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn jpeg_pdf_embeds_original_jpeg_and_protects_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let image = image::RgbImage::from_pixel(40, 28, image::Rgb([47, 119, 200]));
        let jpeg_path = dir.path().join("original.jpg");
        let pdf_path = dir.path().join("output.pdf");
        image.save(&jpeg_path).unwrap();
        let bytes = std::fs::read(&jpeg_path).unwrap();
        transcode(&jpeg_path, Fmt::Jpeg, Fmt::Pdf, &pdf_path).unwrap();
        verify(&pdf_path, Fmt::Pdf, &jpeg_path).unwrap();
        let pdf = std::fs::read(&pdf_path).unwrap();
        assert!(pdf.windows(bytes.len()).any(|window| window == bytes));

        let damaged = dir.path().join("damaged.jpg");
        std::fs::write(&damaged, &bytes[..bytes.len() / 2]).unwrap();
        assert!(convert_manual(&damaged, "pdf").is_err());
        assert_eq!(std::fs::read(&damaged).unwrap(), bytes[..bytes.len() / 2]);
        assert!(!dir.path().join("damaged.pdf").exists());
    }

    #[test]
    fn unsupported_pdf_renames_restore_the_original_extension_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let previous = dir.path().join("video.mp4");
        let next = dir.path().join("video.pdf");
        let video = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        std::fs::write(&previous, b"unrelated file").unwrap();
        std::fs::write(&next, video).unwrap();
        assert_eq!(real_format(&next), Some(Fmt::Mp4));
        let Outcome::Reverted { to, reason } = convert_after_ext_change(&next, &previous) else {
            panic!("unsupported conversion should revert the extension");
        };
        assert_eq!(reason, PDF_INPUT_UNSUPPORTED);
        assert_eq!(ext_of(&to).as_deref(), Some("mp4"));
        assert_eq!(std::fs::read(&to).unwrap(), video);
        assert_eq!(std::fs::read(&previous).unwrap(), b"unrelated file");
        assert!(!next.exists());

        let src = dir.path().join("clip.mpeg");
        let renamed = dir.path().join("clip.pdf");
        std::fs::write(&renamed, b"unknown format").unwrap();
        assert!(matches!(convert_after_ext_change(&renamed, &src), Outcome::Reverted { to, .. } if to == src));
        assert_eq!(std::fs::read(&src).unwrap(), b"unknown format");
    }

    #[test]
    fn webp_to_gif_keeps_animation_and_still_targets_are_rejected() {
        // Three solid-color frames with distinct delays and three plays, encoded by libwebp.
        let bytes = base64::engine::general_purpose::STANDARD.decode(concat!(
            "UklGRrQAAABXRUJQVlA4WAoAAAACAAAABwAABQAAQU5JTQYAAAAAAAAAAwBBTk1GKAAAAAAAAAAAAAcAAAUAAGQAAAJWUDhMDwAAAC8H",
            "QAEABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAcAAAUAANwAAABWUDhMDwAAAC8HQAEAB9D/iP4HIqL/AQBBTk1GKAAAAAAAAAAAAAcA",
            "AAUAAIwAAABWUDhMDwAAAC8HQAEABxDR//4HIqL/AQA="
        )).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.webp");
        let out = dir.path().join("out.gif");
        let still = dir.path().join("still.png");
        std::fs::write(&src, bytes).unwrap();
        assert!(animated_image(&src, Fmt::Webp).unwrap());
        assert!(transcode(&src, Fmt::Webp, Fmt::Png, &still).is_err());
        assert!(!still.exists());

        transcode(&src, Fmt::Webp, Fmt::Gif, &out).unwrap();
        let decoder = GifDecoder::new(image_reader(&out).unwrap()).unwrap();
        assert!(matches!(decoder.loop_count(), image::metadata::LoopCount::Finite(n) if n.get() == 2));
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (color, delay)) in frames.iter().zip([([255, 0, 0, 255], 100), ([0, 255, 0, 255], 220), ([0, 0, 255, 255], 140)]) {
            // GIF can quantize a color to a nearby palette entry.
            let pixel = frame.buffer().get_pixel(4, 3).0;
            assert!(pixel.into_iter().zip(color).all(|(actual, expected)| actual.abs_diff(expected) <= 1));
            assert_eq!(frame.delay().numer_denom_ms(), (delay, 1));
        }
        assert!(animated_image(&out, Fmt::Gif).unwrap());
        assert!(transcode(&out, Fmt::Gif, Fmt::Png, &still).is_err());
        assert!(!still.exists());
    }
}
