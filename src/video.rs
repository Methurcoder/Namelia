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
    autoreleasepool(|_| unsafe { sample(src, count.clamp(1, 16), max, dir) })
}

fn position(fraction: f64) -> f64 {
    let anchors = [0.0, 0.30, 0.58, 0.72, 0.80, 0.90, 1.0];
    let index = fraction * (anchors.len() - 1) as f64;
    let left = index.floor() as usize;
    anchors[left] + (index.fract()) * (anchors[left + 1] - anchors[left])
}

#[allow(deprecated)] // Synchronous work runs off the UI thread, against a local file.
unsafe fn sample(src: &Path, count: usize, max: u32, dir: &Path) -> Result<Vec<Frame>> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&src.to_string_lossy()));
    let asset = AVURLAsset::assetWithURL(&url);
    let seconds = asset.duration().seconds();
    if !seconds.is_finite() || seconds <= 0.0 {
        bail!("no usable video duration");
    }
    let generator = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &asset);
    generator.setAppliesPreferredTrackTransform(true);
    generator.setMaximumSize(CGSize::new(max.into(), max.into()));
    let tolerance = CMTime::with_seconds((seconds * 0.006).min(0.15), 600);
    generator.setRequestedTimeToleranceBefore(tolerance);
    generator.setRequestedTimeToleranceAfter(tolerance);

    let mut result = Vec::new();
    let mut previous = None;
    for i in 0..count {
        let mut best: Option<(f32, f64, Retained<CGImage>, Preview)> = None;
        for offset in [1.0 / 3.0, 2.0 / 3.0] {
            let p = position((i as f64 + offset) / count as f64);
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
            if previous.as_ref().is_some_and(|last| difference(last, &preview) < 0.002) {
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
