//! Bounded sampling for video naming. macOS decodes a few near-seek frames through AVFoundation
//! and keeps one distinct, legible frame per time window, reserving more windows for closing cards.
//! Windows uses Media Foundation (see platform::windows).
use std::path::{Path, PathBuf};

pub struct Frame {
    pub path: PathBuf,
    pub position: f64,
    /// Black or uniform frame (nothing to recognise).
    pub blank: bool,
}

/// Sample `count` frames for naming (JPEGs in `dir`).
pub fn frames(src: &Path, count: usize, max: u32, dir: &Path) -> anyhow::Result<Vec<Frame>> {
    #[cfg(target_os = "macos")]
    {
        av::frames(src, count, max, dir)
    }
    #[cfg(windows)]
    {
        crate::platform::sample_video(src, count, max, dir)
    }
}

/// Read opening, demonstration and closing cards at separate timestamps, including repeated logos.
pub fn demo_frames(src: &Path, dir: &Path) -> anyhow::Result<Vec<Frame>> {
    let positions = [0.04, 0.30, 0.53, 0.75, 0.93, 0.95];
    #[cfg(target_os = "macos")]
    {
        av::at_positions(src, &positions, 1152, dir)
    }
    #[cfg(windows)]
    {
        crate::platform::sample_video_at(src, &positions, 1152, dir)
    }
}

#[cfg(target_os = "macos")]
mod av {
use super::Frame;
use anyhow::{bail, Context, Result};
use objc2::{rc::{autoreleasepool, Retained}, AnyThread};
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::{CFString, CFURL, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage};
use objc2_core_media::CMTime;
use objc2_foundation::{NSString, NSURL};
use objc2_image_io::CGImageDestination;
use std::path::Path;

const WIDTH: usize = 96;
const HEIGHT: usize = 64;
type Preview = [u8; WIDTH * HEIGHT];

fn is_blank(p: &Preview) -> bool {
    let n = p.len() as f32;
    let mean = p.iter().map(|&x| x as f32).sum::<f32>() / n;
    let var = p.iter().map(|&x| (x as f32 - mean).powi(2)).sum::<f32>() / n;
    var.sqrt() < 4.0 || (mean < 18.0 && var.sqrt() < 8.0)
}

pub(super) fn frames(src: &Path, count: usize, max: u32, dir: &Path) -> Result<Vec<Frame>> {
    // This runs on the engine's worker thread. Both methods are available on supported macOS
    // versions. Keep a bounded synchronous path so files that fail can use the ffmpeg fallback.
    autoreleasepool(|_| unsafe { sample(src, count.clamp(1, 16), max, dir, None) })
}

pub(super) fn at_positions(src: &Path, positions: &[f64], max: u32, dir: &Path) -> Result<Vec<Frame>> {
    autoreleasepool(|_| unsafe { sample(src, positions.len(), max, dir, Some(positions)) })
}

fn position(fraction: f64) -> f64 {
    let anchors = [0.0, 0.30, 0.58, 0.72, 0.80, 0.90, 1.0];
    let index = fraction * (anchors.len() - 1) as f64;
    let left = index.floor() as usize;
    anchors[left] + (index.fract()) * (anchors[left + 1] - anchors[left])
}

#[allow(deprecated)] // Synchronous work runs off the UI thread, against a local file.
unsafe fn sample(src: &Path, count: usize, max: u32, dir: &Path, positions: Option<&[f64]>) -> Result<Vec<Frame>> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&src.to_string_lossy()));
    let asset = AVURLAsset::assetWithURL(&url);
    let seconds = asset.duration().seconds();
    if !seconds.is_finite() || seconds <= 0.0 {
        bail!("no usable video duration");
    }
    let generator = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &asset);
    generator.setAppliesPreferredTrackTransform(true);
    generator.setMaximumSize(CGSize::new(max.into(), max.into()));
    let max_tolerance = if positions.is_some() { 0.1 } else { 0.15 };
    let tolerance = CMTime::with_seconds((seconds * 0.006).min(max_tolerance), 600);
    generator.setRequestedTimeToleranceBefore(tolerance);
    generator.setRequestedTimeToleranceAfter(tolerance);

    let mut result = Vec::new();
    let mut previous = None;
    for i in 0..count {
        let mut best: Option<(f32, f64, Retained<CGImage>, Preview)> = None;
        let usual = [position((i as f64 + 1.0 / 3.0) / count as f64),
                     position((i as f64 + 2.0 / 3.0) / count as f64)];
        let samples = positions.map_or(&usual[..], |p| &p[i..i+1]);
        for &p in samples {
            let t = CMTime::with_seconds(p * seconds, 600);
            let mut actual = t;
            let Ok(image) = generator.copyCGImageAtTime_actualTime_error(t, &mut actual) else {
                continue;
            };
            let Some(preview) = fingerprint(&image) else { continue };
            let change = previous.as_ref().map_or(0.0, |last| difference(last, &preview));
            let score = change.min(0.35) + 4.0 * lettering(&preview);
            let actual = actual.seconds() / seconds;
            if best.as_ref().is_none_or(|(old, ..)| score > *old) {
                best = Some((score, if actual.is_finite() { actual } else { p }, image, preview));
            }
        }
        if let Some((_, position, image, preview)) = best {
            if positions.is_none() && previous.as_ref().is_some_and(|last| difference(last, &preview) < 0.002) {
                continue;
            }
            let path = dir.join(format!("sample_{i:02}.jpg"));
            write_jpeg(&image, &path)?;
            result.push(Frame { path, position, blank: is_blank(&preview) });
            previous = Some(preview);
        }
    }
    if result.is_empty() {
        bail!("AVFoundation could not extract any video frames");
    }
    Ok(result)
}

fn fingerprint(image: &CGImage) -> Option<Preview> {
    let mut gray = [0; WIDTH * HEIGHT];
    let space = CGColorSpace::new_device_gray()?;
    // The backing bytes remain alive until the context is dropped.
    let ctx = unsafe {
        CGBitmapContextCreate(gray.as_mut_ptr().cast(), WIDTH, HEIGHT, 8, WIDTH, Some(&space), 0)?
    };
    let rect = CGRect::new(CGPoint::ZERO, CGSize::new(WIDTH as f64, HEIGHT as f64));
    CGContext::draw_image(Some(&ctx), rect, Some(image));
    drop(ctx);
    Some(gray)
}

fn difference(a: &Preview, b: &Preview) -> f32 {
    let sum: u32 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum();
    sum as f32 / (a.len() as f32 * 255.0)
}

// Short contrasting horizontal strokes in the central band. This is a cheap ranking signal
// for possible lettering, with the actual text read by Vision on the selected frames.
fn lettering(pixels: &Preview) -> f32 {
    let mut strokes = 0;
    for row in pixels.chunks_exact(WIDTH).skip(HEIGHT / 4).take(HEIGHT / 2) {
        for xs in row[WIDTH / 5..4 * WIDTH / 5].windows(3) {
            if xs[0].abs_diff(xs[2]) < 28 && xs[0].abs_diff(xs[1]) > 42 {
                strokes += 1;
            }
        }
    }
    strokes as f32 / (WIDTH * HEIGHT) as f32
}

fn write_jpeg(image: &CGImage, path: &Path) -> Result<()> {
    let url = CFURL::from_file_path(path).context("invalid frame path")?;
    let jpeg = CFString::from_str("public.jpeg");
    // No optional properties are passed to ImageIO.
    unsafe {
        let dest = CGImageDestination::with_url(&url, &jpeg, 1, None)
            .context("cannot create frame JPEG")?;
        dest.add_image(image, None);
        if !dest.finalize() {
            bail!("cannot write frame JPEG");
        }
    }
    Ok(())
}

}

/// Short audio sections near the selected scene and the end, with a 12-second total budget.
fn audio_windows(duration: f64, focus: f64) -> Vec<(f64, f64)> {
    if duration <= 12.0 {
        return vec![(0.0, duration.max(0.1))];
    }
    let closing = duration - 7.0;
    let scene = (duration * focus.clamp(0.0, 1.0) - 2.5).clamp(0.0, closing - 5.0);
    vec![(scene, 5.0), (closing, 7.0)]
}

pub fn audio_parts(src: &Path, dir: &Path, focus: f64) -> Vec<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::process::Stdio;
    let duration = crate::media::video_duration(src).filter(|d| d.is_finite() && *d > 0.0);
    // Without FFmpeg, macOS decodes the audio track with Core Audio (afconvert) and we cut
    // the same windows out of it.
    #[cfg(target_os = "macos")]
    if !crate::media::has_tool("ffmpeg") {
        let full = dir.join("audio_full.wav");
        let ok = crate::platform::command("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(src)
            .arg(&full)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let Some(wav) = ok.then(|| std::fs::read(&full).ok()).flatten() else { return vec![] };
        let Some(pcm) = wav_data(&wav) else { return vec![] };
        let seconds = pcm.len() as f64 / 32_000.0;
        return audio_windows(seconds, focus)
            .into_iter()
            .filter_map(|(start, len)| crate::document::cut_wav(&wav, start, len))
            .filter(|b| audible_wav(b))
            .map(|b| STANDARD.encode(b))
            .collect();
    }
    let windows = audio_windows(duration.unwrap_or(7.0), focus);
    let extract = |i: usize, start: f64, duration: f64| -> Option<String> {
        let file = dir.join(format!("audio_{i}.wav"));
        let status = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", &format!("{start:.3}"), "-i"])
            .arg(src)
            .args(["-map", "0:a:0", "-vn", "-t", &format!("{duration:.3}"),
                "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-y"])
            .arg(&file)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .status().ok()?;
        if !status.success() {
            return None;
        }
        let bytes = std::fs::read(file).ok()?;
        audible_wav(&bytes).then(|| STANDARD.encode(bytes))
    };
    if windows.len() <= 1 {
        return windows.into_iter().enumerate()
            .filter_map(|(i, (start, len))| extract(i, start, len))
            .collect();
    }
    let slots: Vec<std::sync::Mutex<Option<String>>> =
        (0..windows.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for (i, &(start, len)) in windows.iter().enumerate() {
            let slot = &slots[i];
            s.spawn(move || {
                *slot.lock().unwrap() = extract(i, start, len);
            });
        }
    });
    slots.into_iter().filter_map(|m| m.into_inner().unwrap()).collect()
}

// FFmpeg writes a 16-bit mono PCM WAV. Ignore headers and silent tracks.
pub(crate) fn wav_data(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" { return None; }
    let mut chunks = bytes.get(12..)?;
    while let Some(header) = chunks.get(..8) {
        let size = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
        let body = &chunks[8..];
        let data = body.get(..size)?;
        if &header[..4] == b"data" { return Some(data); }
        chunks = body.get(size.checked_add(size % 2)?..)?;
    }
    None
}

pub fn audible_wav(bytes: &[u8]) -> bool {
    wav_data(bytes).is_some_and(|data| data.chunks_exact(2)
        .filter(|sample| i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs() > 164)
        .take(160)
        .count() == 160)
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn wav_header_does_not_count_as_audio() {
        let mut wav = b"RIFF\x00\x00\x00\x00WAVEdata\x40\x01\x00\x00".to_vec();
        wav.extend_from_slice(&[0; 320]);
        assert!(!audible_wav(&wav));
        for sample in wav[20..].chunks_exact_mut(2) {
            sample.copy_from_slice(&400i16.to_le_bytes());
        }
        assert!(audible_wav(&wav));
    }

    #[test]
    fn reads_riff_chunks_instead_of_searching_for_the_word_data() {
        let wav = b"RIFF\x00\x00\x00\x00WAVEJUNK\x05\x00\x00\x00data!\x00data\x02\x00\x00\x00\x34\x12";
        assert_eq!(wav_data(wav), Some(&b"\x34\x12"[..]));
        assert_eq!(wav_data(&wav[..wav.len() - 1]), None);
        assert_eq!(wav_data(b"RIFF\x00\x00\x00\x00WAVEdata"), None);
    }

    #[test]
    fn clips_short_audio_and_preserves_the_tail_of_long_audio() {
        assert_eq!(audio_windows(8.0, 0.5), vec![(0.0, 8.0)]);
        assert_eq!(audio_windows(100.0, 0.6), vec![(57.5, 5.0), (93.0, 7.0)]);
        assert_eq!(audio_windows(100.0, 0.99), vec![(88.0, 5.0), (93.0, 7.0)]);
    }
}
