use anyhow::{anyhow, bail, ensure, Context, Result};
use image::metadata::Orientation;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

/// Wrap the original JPEG stream in a one-page PDF. Apply EXIF orientation to the
/// image placement so viewers show the same orientation without recompressing the pixels.
pub(super) fn from_jpeg(src: &Path, out: &Path) -> Result<()> {
    let memory_limit = image::Limits::default().max_alloc.unwrap_or(u64::MAX);
    let mut jpeg = Vec::new();
    File::open(src)?.take(memory_limit.saturating_add(1)).read_to_end(&mut jpeg)?;
    ensure!((jpeg.len() as u64) <= memory_limit, "JPEG exceeds the image memory limit");

    let options = DecoderOptions::default().set_strict_mode(true);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(&jpeg), options);
    decoder.decode_headers().map_err(|error| anyhow!("invalid JPEG header: {error}"))?;
    let info = decoder.info().context("JPEG size is unavailable")?;
    let (components, icc_type) = match decoder.input_colorspace() {
        Some(ColorSpace::Luma) => (1, b"GRAY"),
        Some(ColorSpace::RGB | ColorSpace::YCbCr) => (3, b"RGB "),
        Some(ColorSpace::CMYK | ColorSpace::YCCK) => (4, b"CMYK"),
        _ => bail!("unsupported JPEG color space"),
    };
    ensure!(info.width > 0 && info.height > 0, "JPEG has an empty image");
    let orientation = decoder.exif().and_then(|exif| Orientation::from_exif_chunk(exif))
        .unwrap_or(Orientation::NoTransforms);
    let profile = decoder.icc_profile()
        .filter(|icc| icc.get(16..20) == Some(icc_type) && icc.get(36..40) == Some(b"acsp"));

    // Magic bytes and dimensions alone would also pass for JPEGs truncated within a scan.
    let decoded_len = decoder.output_buffer_size().context("JPEG dimensions are too large")?;
    ensure!((jpeg.len() as u64).saturating_add(decoded_len as u64) <= memory_limit,
        "JPEG exceeds the image memory limit");
    let mut decoded = Vec::new();
    decoded.try_reserve_exact(decoded_len).context("allocate JPEG validation buffer")?;
    decoded.resize(decoded_len, 0);
    decoder.decode_into(&mut decoded).map_err(|error| anyhow!("invalid JPEG data: {error}"))?;
    drop(decoded);

    let (width, height, matrix) = image_placement(info.width.into(), info.height.into(), orientation);
    let mut pdf = Pdf::new();
    let [catalog, pages, page, picture, markup, icc] = [1, 2, 3, 4, 5, 6].map(Ref::new);
    let image_name = Name(b"Photo");
    pdf.catalog(catalog).pages(pages);
    pdf.pages(pages).kids([page]).count(1);

    let mut sheet = pdf.page(page);
    sheet.parent(pages).media_box(Rect::new(0.0, 0.0, width, height)).contents(markup);
    sheet.resources().x_objects().pair(image_name, picture);
    sheet.finish();

    let mut image = pdf.image_xobject(picture, &jpeg);
    image.width(info.width.into()).height(info.height.into()).bits_per_component(8);
    image.filter(Filter::DctDecode);
    if components == 4 && has_adobe_marker(&jpeg) {
        image.decode([1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
    }
    let color_space = image.color_space();
    match (profile.is_some(), components) {
        (true, _) => color_space.icc_based(icc),
        (false, 1) => color_space.device_gray(),
        (false, 4) => color_space.device_cmyk(),
        _ => color_space.device_rgb(),
    }
    image.finish();
    if let Some(profile) = profile {
        pdf.icc_profile(icc, &profile).n(components);
    }

    let mut content = Content::new();
    content.save_state().transform(matrix).x_object(image_name).restore_state();
    pdf.stream(markup, &content.finish());
    let mut document = pdf.finish();
    document.push(b'\n');
    fs::write(out, document).context("write PDF")
}

fn image_placement(width: f32, height: f32, orientation: Orientation) -> (f32, f32, [f32; 6]) {
    use Orientation::*;
    // Keep the longest side within one A4 long edge, with no upscaling or blank margins.
    let scale = (842.0 / width.max(height)).min(1.0);
    let (w, h) = (width * scale, height * scale);
    match orientation {
        NoTransforms => (w, h, [w, 0.0, 0.0, h, 0.0, 0.0]),
        FlipHorizontal => (w, h, [-w, 0.0, 0.0, h, w, 0.0]),
        Rotate180 => (w, h, [-w, 0.0, 0.0, -h, w, h]),
        FlipVertical => (w, h, [w, 0.0, 0.0, -h, 0.0, h]),
        Rotate90FlipH => (h, w, [0.0, -w, -h, 0.0, h, w]),
        Rotate90 => (h, w, [0.0, -w, h, 0.0, 0.0, w]),
        Rotate270FlipH => (h, w, [0.0, w, h, 0.0, 0.0, 0.0]),
        Rotate270 => (h, w, [0.0, w, -h, 0.0, h, 0.0]),
    }
}

/// Adobe's APP14 convention stores CMYK samples in inverted polarity.
fn has_adobe_marker(jpeg: &[u8]) -> bool {
    let mut markers = &jpeg[2..];
    while let Some(rest) = markers.strip_prefix(&[0xff]) {
        let Some((&marker, rest)) = rest.split_first() else { break; };
        if marker == 0xff {
            markers = &markers[1..];
            continue;
        }
        if matches!(marker, 0xda | 0xd9) {
            break;
        }
        let Some(size) = rest.get(..2) else { break; };
        let len = u16::from_be_bytes([size[0], size[1]]) as usize;
        let Some(data) = rest.get(2..len) else { break; };
        if marker == 0xee && data.starts_with(b"Adobe") && data.len() >= 12 {
            return true;
        }
        markers = &rest[len..];
    }
    false
}

/// The writer constructs a fixed one-page document. Check the final marker before replacing
/// the source, in addition to the header check in the common conversion verifier.
pub(super) fn verify(path: &Path) -> Result<()> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::End(-6))?;
    let mut trailer = [0; 6];
    file.read_exact(&mut trailer)?;
    ensure!(&trailer == b"%%EOF\n", "PDF output is incomplete");
    Ok(())
}

/// Render all pages beside the source. Only publish the result after every JPEG is valid.
pub(super) fn to_jpeg(src: &Path) -> Result<(PathBuf, Vec<PathBuf>)> {
    let source = crate::fsutil::canon(src).context("PDFの場所を確認できませんでした。")?;
    let dir = source.parent().context("PDFの出力先フォルダが見つかりません。")?;
    let doc = crate::platform::PdfPages::open(&source)?;
    let count = doc.len()?;
    ensure!(count > 0, "PDFにページがありません。");
    let work = tempfile::Builder::new().prefix(".namelia-pdf-").tempdir_in(dir)?;
    let width = count.to_string().len().max(3);
    let names: Vec<_> = (1..=count).map(|page| format!("page_{page:0width$}.jpg")).collect();
    for (index, name) in names.iter().enumerate() {
        let path = work.path().join(name);
        doc.render_jpeg(index, &path).and_then(|()| super::verify(&path, super::Fmt::Jpeg, &source))
            .with_context(|| format!("PDFの{}ページ目を書き出せませんでした。", index + 1))?;
    }

    // Windows' document handle can reliably close before output publication.
    drop(doc);
    let stem = crate::fsutil::stem_of(&source);
    if count == 1 {
        let output = crate::fsutil::unique_path(dir, &stem, Some("jpg"), None);
        crate::platform::rename_no_replace(&work.path().join(&names[0]), &output)
            .context("書き出したJPEGを置けませんでした。")?;
        return Ok((output.clone(), vec![output]));
    }

    let output = crate::fsutil::unique_path(dir, &stem, None, None);
    crate::platform::rename_no_replace(work.path(), &output)
        .context("書き出したフォルダを置けませんでした。")?;
    let _ = work.keep();
    let files = names.into_iter().map(|name| output.join(name)).collect();
    Ok((output, files))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn exports_rotated_pages_in_order_without_replacing_pdf_or_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("report.pdf");
        let existing = dir.path().join("report");
        fs::create_dir(&existing).unwrap();

        let mut pdf = Pdf::new();
        pdf.catalog(Ref::new(1)).pages(Ref::new(2));
        pdf.pages(Ref::new(2)).kids([Ref::new(3), Ref::new(4)]).count(2);
        for (id, degrees, color) in [(3, 0, (0.8, 0.0, 0.0)), (4, 90, (0.0, 0.0, 0.8))] {
            let mut page = pdf.page(Ref::new(id));
            page.parent(Ref::new(2)).media_box(Rect::new(0.0, 0.0, 144.0, 72.0));
            page.rotate(degrees).contents(Ref::new(id + 2));
            page.finish();
            let mut content = Content::new();
            content.set_fill_rgb(color.0, color.1, color.2).rect(0.0, 0.0, 144.0, 72.0).fill_nonzero();
            pdf.stream(Ref::new(id + 2), &content.finish());
        }
        let bytes = pdf.finish();
        fs::write(&source, &bytes).unwrap();

        let (output, pages) = to_jpeg(&source).unwrap();
        assert_eq!(output.file_name().unwrap(), "report_2");
        assert_eq!(pages.len(), 2);
        for (index, expected_size, channel) in [(0, (400, 200), 0), (1, (200, 400), 2)] {
            assert_eq!(pages[index].file_name().unwrap(), format!("page_{:03}.jpg", index + 1).as_str());
            let image = image::open(&pages[index]).unwrap().to_rgb8();
            assert_eq!(image.dimensions(), expected_size);
            let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
            assert!(pixel[channel] >= 160 && pixel[(channel + 1) % 3] <= 25);
        }
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(fs::read_dir(existing).unwrap().count(), 0);
    }
}
