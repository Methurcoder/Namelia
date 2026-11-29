//! Real format conversion when only the extension was changed (opt-in).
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
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use crate::platform::command;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fmt {
    Jpeg, Png, Heic, Tiff, Gif, Bmp, Webp, Avif,
    Mp4, Mov, M4v, Webm, Mkv, Avi,
    Mp3, M4a, Wav, Aac, Flac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain { Image, Video, Audio }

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
            _ => return None,
        })
    }

    pub fn ext(&self) -> &'static str {
        use Fmt::*;
        match self {
            Jpeg => "jpg", Png => "png", Heic => "heic", Tiff => "tiff", Gif => "gif", Bmp => "bmp",
            Webp => "webp", Avif => "avif", Mp4 => "mp4", Mov => "mov", M4v => "m4v", Webm => "webm",
            Mkv => "mkv", Avi => "avi", Mp3 => "mp3", M4a => "m4a", Wav => "wav", Aac => "aac", Flac => "flac",
        }
    }

    pub fn domain(&self) -> Domain {
        use Fmt::*;
        match self {
            Jpeg | Png | Heic | Tiff | Gif | Bmp | Webp | Avif => Domain::Image,
            Mp4 | Mov | M4v | Webm | Mkv | Avi => Domain::Video,
            Mp3 | M4a | Wav | Aac | Flac => Domain::Audio,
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
        bail!("ffmpeg is required for this conversion (brew install ffmpeg)");
    }
    run(command("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .arg("-i")
        .arg(src)
        .args(extra)
        .arg(out))
}

/// Portable encoder (image crate): JPEG, PNG, GIF, BMP, TIFF, lossless WebP.
fn portable(src: &Path, to: Fmt, out: &Path) -> Result<()> {
    crate::imaging::convert(src, to.ext(), out)
}

#[cfg(windows)]
fn sips(src: &Path, to: Fmt, out: &Path) -> Result<()> {
    portable(src, to, out)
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

/// Convert `src` (real format `from`) into `out` as `to`.
pub fn transcode(src: &Path, from: Fmt, to: Fmt, out: &Path) -> Result<()> {
    use Domain::*;
    match (from.domain(), to.domain()) {
        (Image, Image) => {
            let native = if cfg!(windows) {
                matches!(to, Fmt::Jpeg | Fmt::Png | Fmt::Gif | Fmt::Bmp | Fmt::Tiff | Fmt::Webp)
            } else {
                to.sips_name().is_some()
            };
            if native && !(from == Fmt::Gif && to == Fmt::Gif) {
                sips(src, to, out)
            } else if to == Fmt::Webp && portable(src, to, out).is_ok() {
                Ok(())
            } else {
                // WebP / AVIF output: ffmpeg; go through PNG if ffmpeg cannot decode the source (e.g. HEIC).
                let extra: &[&str] = match to {
                    Fmt::Webp => &["-frames:v", "1", "-c:v", "libwebp", "-quality", "90"],
                    _ => &["-frames:v", "1"],
                };
                ffmpeg(&[], src, extra, out).or_else(|_| {
                    let dir = tempfile::tempdir()?;
                    let png = dir.path().join("i.png");
                    sips(src, Fmt::Png, &png)?;
                    ffmpeg(&[], &png, extra, out)
                })
            }
        }
        (Image, Video) if matches!(from, Fmt::Gif | Fmt::Webp) => ffmpeg(
            &[],
            src,
            &["-movflags", "+faststart", "-pix_fmt", "yuv420p", "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"],
            out,
        ),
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
                    vec!["-c:v", "h264_videotoolbox", "-q:v", "65", "-c:a", "aac", "-movflags", "+faststart"],
                    vec!["-c:v", "h264_videotoolbox", "-b:v", "8M", "-c:a", "aac", "-movflags", "+faststart"],
                    vec!["-c:v", "libx264", "-crf", "20", "-preset", "veryfast", "-c:a", "aac", "-movflags", "+faststart"],
                ],
            };
            let mut last = None;
            for a in attempts {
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
                if let Some(d_src) = media::video_duration(src) {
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
    let Some(from) = real_format(path) else { return Outcome::Skipped("unknown real format".into()) };
    let Some(to) = ext_of(path).as_deref().and_then(Fmt::from_ext) else {
        return Outcome::Skipped("unknown target extension".into());
    };
    if from.compatible(to) {
        return Outcome::Skipped("content already matches the extension".into());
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
    let dir = path.parent().unwrap_or(Path::new("."));
    let prev_ext = ext_of(prev);
    let ext = match prev_ext.as_deref().and_then(Fmt::from_ext) {
        Some(f) if f.compatible(real) || f == real => prev_ext.clone().unwrap(),
        _ => real.ext().to_string(),
    };
    let target = unique_path(dir, &stem_of(path), Some(&ext), Some(path));
    match rename_excl(path, &target) {
        Ok(()) => Outcome::Reverted { to: target, reason },
        Err(e) => Outcome::Reverted { to: path.to_path_buf(), reason: format!("{reason}; also could not restore extension: {e}") },
    }
}

/// Manual conversion (`namelia convert FILE EXT`): writes a new file, moves the original to backups.
pub fn convert_manual(path: &Path, ext: &str) -> Result<(PathBuf, PathBuf)> {
    let from = real_format(path).context("unknown real format")?;
    let to = Fmt::from_ext(ext).context("unknown target extension")?;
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
