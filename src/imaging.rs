//! Portable image work (the `image` crate): thumbnails, format conversion, blank-frame checks.
//! Used everywhere on Windows, and as a fallback / for the desktop UI on macOS.
use anyhow::{bail, Context, Result};
use image::{DynamicImage, ImageFormat};
use std::path::Path;

pub fn open(src: &Path) -> Result<DynamicImage> {
    let img = image::ImageReader::open(src)
        .with_context(|| src.display().to_string())?
        .with_guessed_format()?
        .decode()
        .with_context(|| format!("cannot decode {}", src.display()))?;
    Ok(apply_exif_orientation(img, src))
}

fn apply_exif_orientation(img: DynamicImage, src: &Path) -> DynamicImage {
    let Ok(file) = std::fs::File::open(src) else { return img };
    let mut r = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut r) else { return img };
    let o = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1);
    match o {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

pub fn save_jpeg(img: &DynamicImage, out: &Path, quality: u8) -> Result<()> {
    let rgb = img.to_rgb8();
    let f = std::fs::File::create(out)?;
    let mut w = std::io::BufWriter::new(f);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality).encode_image(&rgb)?;
    Ok(())
}

/// JPEG thumbnail, longest side <= `max`.
pub fn thumbnail(src: &Path, max: u32, out: &Path) -> Result<()> {
    let img = open(src)?;
    let img = if img.width().max(img.height()) > max { img.thumbnail(max, max) } else { img };
    save_jpeg(&img, out, 82)
}

/// Encode to `fmt` ("jpg", "png", "gif", "bmp", "tiff", "webp"). WebP is written losslessly.
pub fn convert(src: &Path, ext: &str, out: &Path) -> Result<()> {
    let img = open(src)?;
    match ext {
        "jpg" | "jpeg" => save_jpeg(&img, out, 92),
        "webp" => {
            let rgba = img.to_rgba8();
            let f = std::fs::File::create(out)?;
            image::codecs::webp::WebPEncoder::new_lossless(std::io::BufWriter::new(f)).encode(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )?;
            Ok(())
        }
        _ => {
            let fmt = ImageFormat::from_extension(ext).context("unsupported image format")?;
            if !matches!(fmt, ImageFormat::Png | ImageFormat::Gif | ImageFormat::Bmp | ImageFormat::Tiff) {
                bail!("cannot write {ext}");
            }
            let img = if fmt == ImageFormat::Bmp { DynamicImage::ImageRgb8(img.to_rgb8()) } else { img };
            img.save_with_format(out, fmt)?;
            Ok(())
        }
    }
}

pub fn decodes(path: &Path) -> bool {
    open(path).is_ok()
}

/// Black or uniform picture (nothing to recognise).
pub fn is_blank(img: &DynamicImage) -> bool {
    let g = img.thumbnail(96, 64).to_luma8();
    let px = g.as_raw();
    if px.is_empty() {
        return true;
    }
    let n = px.len() as f32;
    let mean = px.iter().map(|&x| x as f32).sum::<f32>() / n;
    let sd = (px.iter().map(|&x| (x as f32 - mean).powi(2)).sum::<f32>() / n).sqrt();
    sd < 4.0 || (mean < 18.0 && sd < 8.0)
}

/// RGBA pixels of a thumbnail for the desktop UI.
pub fn rgba_thumbnail(src: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let img = open(src).ok()?;
    let t = img.thumbnail(max, max).to_rgba8();
    Some((t.width(), t.height(), t.into_raw()))
}

/// Shooting date from EXIF (DateTimeOriginal), as YYYY-MM-DD.
pub fn exif_date(path: &Path) -> Option<String> {
    let mut r = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let exif = exif::Reader::new().read_from_container(&mut r).ok()?;
    let f = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| exif.get_field(exif::Tag::DateTime, exif::In::PRIMARY))?;
    let s = f.display_value().to_string(); // "2026-11-29 10:11:12"
    let d = s.get(..10)?.replace(':', "-");
    (d.len() == 10 && d.as_bytes()[4] == b'-').then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn convert_and_blank() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.png");
        let mut img = image::RgbImage::new(64, 48);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = image::Rgb([(x * 4) as u8, 80, 160]);
        }
        img.save(&src).unwrap();
        for ext in ["jpg", "webp", "bmp", "gif", "tiff"] {
            let out = dir.path().join(format!("o.{ext}"));
            convert(&src, ext, &out).unwrap();
            assert!(decodes(&out), "{ext}");
        }
        assert!(!is_blank(&open(&src).unwrap()));
        let black = DynamicImage::ImageRgb8(image::RgbImage::new(32, 32));
        assert!(is_blank(&black));
        let th = dir.path().join("t.jpg");
        thumbnail(&src, 16, &th).unwrap();
        assert_eq!(open(&th).unwrap().width(), 16);
    }
}
