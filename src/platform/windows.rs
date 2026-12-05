//! Windows: Windows.Media.Ocr, Windows.Media.Editing frames, portable thumbnails,
//! NTFS file ids, toast notifications, Explorer / URL / login-item integration (HKCU only).
use super::command;
use crate::ocr::OcrLine;
use anyhow::{anyhow, bail, Context, Result};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Foundation::TimeSpan;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode, SoftwareBitmap,
};
use windows::Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataReader, IRandomAccessStream};
use windows::Storage::{FileAccessMode, StorageFile};

pub(crate) fn physical_memory() -> (Option<u64>, Option<u64>) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut stats = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut stats) }.is_ok() {
        (Some(stats.ullTotalPhys), Some(stats.ullAvailPhys))
    } else {
        (None, None)
    }
}

/// WinRT wants a plain absolute path (no `\\?\` prefix).
fn winrt_path(p: &Path) -> Result<HSTRING> {
    let abs = std::path::absolute(p)?;
    let s = abs.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    Ok(HSTRING::from(s))
}

fn open_stream(p: &Path) -> Result<IRandomAccessStream> {
    let file = StorageFile::GetFileFromPathAsync(&winrt_path(p)?)?.join()?;
    Ok(file.OpenAsync(FileAccessMode::Read)?.join()?)
}

fn decode_bitmap(stream: &IRandomAccessStream, max_side: u32) -> Result<SoftwareBitmap> {
    let decoder = BitmapDecoder::CreateAsync(stream)?.join()?;
    // WinRT scales in the source image's coordinate space before applying EXIF orientation.
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let t = BitmapTransform::new()?;
    if w.max(h) > max_side {
        let s = max_side as f64 / w.max(h) as f64;
        t.SetScaledWidth(((w as f64 * s) as u32).max(1))?;
        t.SetScaledHeight(((h as f64 * s) as u32).max(1))?;
        t.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    }
    Ok(decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?)
}

// ------------------------------------------------------------------ OCR

fn engines() -> Vec<OcrEngine> {
    let mut v = Vec::new();
    // Japanese first (it also reads Latin text); then the user's profile languages.
    if let Ok(lang) = Language::CreateLanguage(&HSTRING::from("ja")) {
        if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
            if let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang) {
                v.push(e);
            }
        }
    }
    if v.is_empty() {
        if let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages() {
            v.push(e);
        }
    }
    v
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

/// Windows OCR separates every Japanese character with a space; join them back.
pub fn join_cjk(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' && i > 0 && i + 1 < chars.len() && is_cjk(chars[i - 1]) && is_cjk(chars[i + 1]) {
            continue;
        }
        out.push(c);
    }
    out
}

pub fn ocr(path: &Path) -> Result<Vec<OcrLine>> {
    let engines = engines();
    let engine = engines.first().ok_or_else(|| anyhow!("Windows OCR is not available (add a language with OCR support)"))?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600);
    let bitmap = decode_bitmap(&open_stream(path)?, max)?;
    let (w, h) = (bitmap.PixelWidth()? as f32, bitmap.PixelHeight()? as f32);
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut out = Vec::new();
    for line in result.Lines()? {
        let text = join_cjk(&line.Text()?.to_string_lossy());
        if text.trim().is_empty() {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1, mut hmax) = (f32::MAX, f32::MAX, 0f32, 0f32, 0f32);
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            x0 = x0.min(r.X);
            y0 = y0.min(r.Y);
            x1 = x1.max(r.X + r.Width);
            y1 = y1.max(r.Y + r.Height);
            hmax = hmax.max(r.Height);
        }
        if x0 == f32::MAX {
            continue;
        }
        out.push(OcrLine {
            text,
            conf: 0.9, // Windows OCR reports no confidence
            height: hmax / h,
            top: y0 / h,
            center_x: (x0 + x1) / 2.0 / w,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------ images & video

pub fn thumbnail(src: &Path, max: u32, out: &Path) -> Result<()> {
    match crate::imaging::thumbnail(src, max, out) {
        Ok(()) => Ok(()),
        // HEIC / AVIF etc.: Windows' own codecs (when the extensions are installed).
        Err(e) => {
            let bmp = decode_bitmap(&open_stream(src)?, max).map_err(|e2| anyhow!("{e}; {e2}"))?;
            save_bitmap_jpeg(&bmp, out)
        }
    }
}

fn bitmap_to_image(bmp: &SoftwareBitmap) -> Result<image::DynamicImage> {
    let bmp = SoftwareBitmap::ConvertWithAlpha(bmp, BitmapPixelFormat::Rgba8, BitmapAlphaMode::Straight)?;
    let (w, h) = (bmp.PixelWidth()? as u32, bmp.PixelHeight()? as u32);
    let buf = windows::Storage::Streams::Buffer::Create(w * h * 4)?;
    bmp.CopyToBuffer(&buf)?;
    let reader = DataReader::FromBuffer(&buf)?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    reader.ReadBytes(&mut px)?;
    let img = image::RgbaImage::from_raw(w, h, px).context("bad bitmap")?;
    Ok(image::DynamicImage::ImageRgba8(img))
}

fn save_bitmap_jpeg(bmp: &SoftwareBitmap, out: &Path) -> Result<()> {
    crate::imaging::save_jpeg(&bitmap_to_image(bmp)?, out, 82)
}

fn stream_to_image(stream: &IRandomAccessStream) -> Result<image::DynamicImage> {
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(image::load_from_memory(&buf)?)
}

/// Video frames through Media Foundation (no ffmpeg needed): evenly spread, more near the end
/// (closing cards), with a blank-frame flag.
pub fn sample_video(src: &Path, count: usize, max: u32, dir: &Path) -> Result<Vec<crate::video::Frame>> {
    let anchors = [0.0, 0.30, 0.58, 0.72, 0.80, 0.90, 1.0];
    let count = count.clamp(1, 16);
    let positions: Vec<_> = (0..count).map(|i| {
        let x = (i as f64 + 0.5) / count as f64 * (anchors.len() - 1) as f64;
        let left = x.floor() as usize;
        anchors[left] + x.fract() * (anchors[left + 1] - anchors[left])
    }).collect();
    sample_video_at(src, &positions, max, dir)
}

pub fn sample_video_at(src: &Path, positions: &[f64], max: u32, dir: &Path) -> Result<Vec<crate::video::Frame>> {
    let file = StorageFile::GetFileFromPathAsync(&winrt_path(src)?)?.join()?;
    let clip = MediaClip::CreateFromFileAsync(&file)?.join()?;
    let dur = clip.OriginalDuration()?.Duration; // 100 ns ticks
    if dur <= 0 {
        bail!("no usable video duration");
    }
    let (vw, vh) = clip
        .GetVideoEncodingProperties()
        .and_then(|p| Ok((p.Width()?, p.Height()?)))
        .unwrap_or((1280, 720));
    let s = (max as f64 / vw.max(vh).max(1) as f64).min(1.0);
    let (tw, th) = (((vw as f64 * s) as i32).max(2), ((vh as f64 * s) as i32).max(2));
    let comp = MediaComposition::new()?;
    comp.Clips()?.Append(&clip)?;
    let mut out = Vec::new();
    for (i, &p) in positions.iter().enumerate() {
        let p = p.min(0.98);
        let t = TimeSpan { Duration: (dur as f64 * p) as i64 };
        let Ok(op) = comp.GetThumbnailAsync(t, tw, th, VideoFramePrecision::NearestFrame) else { continue };
        let Ok(stream) = op.join() else { continue };
        let Ok(img) = stream_to_image(&stream.cast()?) else { continue };
        let path = dir.join(format!("sample_{i:02}.jpg"));
        crate::imaging::save_jpeg(&img, &path, 85)?;
        out.push(crate::video::Frame { path, position: p, blank: crate::imaging::is_blank(&img) });
    }
    if out.is_empty() {
        bail!("Windows could not decode frames of this video");
    }
    Ok(out)
}

pub(crate) struct PdfPages(windows::Data::Pdf::PdfDocument);

impl PdfPages {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let file = StorageFile::GetFileFromPathAsync(&winrt_path(path)?)?.join()?;
        let doc = windows::Data::Pdf::PdfDocument::LoadFromFileAsync(&file)?.join()
            .context("PDFを開けませんでした。パスワードで保護されている可能性があります。")?;
        Ok(Self(doc))
    }

    pub(crate) fn len(&self) -> Result<usize> {
        Ok(self.0.PageCount()? as usize)
    }

    pub(crate) fn render_jpeg(&self, index: usize, out: &Path) -> Result<()> {
        let page = self.0.GetPage(u32::try_from(index)?)?;
        let size = page.Size()?;
        let (w, h) = super::pdf_export_dimensions(size.Width.into(), size.Height.into(), 96.0)?;
        crate::imaging::save_jpeg(&render_pdf_bitmap(&page, w, h)?, out, 90)
    }
}

fn render_pdf_bitmap(page: &windows::Data::Pdf::PdfPage, width: u32, height: u32) -> Result<image::DynamicImage> {
    use windows::Data::Pdf::PdfPageRenderOptions;
    use windows::Storage::Streams::InMemoryRandomAccessStream;
    let opts = PdfPageRenderOptions::new()?;
    opts.SetDestinationWidth(width)?;
    opts.SetDestinationHeight(height)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &opts)?.join()?;
    stream_to_image(&stream.cast()?)
}

/// First page of a PDF as a PNG (Windows.Data.Pdf).
pub fn render_pdf_page(src: &Path, max: u32, out: &Path) -> Result<PathBuf> {
    let doc = PdfPages::open(src)?;
    if doc.len()? == 0 {
        bail!("empty PDF");
    }
    let page = doc.0.GetPage(0)?;
    let size = page.Size()?;
    let scale = max as f32 / size.Width.max(size.Height).max(1.0);
    let (width, height) = (((size.Width * scale) as u32).max(1), ((size.Height * scale) as u32).max(1));
    render_pdf_bitmap(&page, width, height)?.save(out)?;
    Ok(out.to_path_buf())
}

pub fn poster_frame(src: &Path, max: u32, dir: &Path) -> Result<Option<PathBuf>> {
    if crate::document::ext_lower(src).as_deref() == Some("pdf") {
        return render_pdf_page(src, max, &dir.join("page1.png")).map(Some);
    }
    Ok(sample_video(src, 1, max, dir)?.into_iter().next().map(|f| f.path))
}

pub fn capture_date_native(path: &Path) -> Option<String> {
    crate::imaging::exif_date(path)
}

// ------------------------------------------------------------------ files

fn wide(p: &Path) -> Vec<u16> {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    abs.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// (volume serial, file index, creation time)
pub fn file_identity(p: &Path) -> std::io::Result<(u64, u64, i64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_READ_ATTRIBUTES,
    };
    let f = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(p)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let idx = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    let ct = ((info.ftCreationTime.dwHighDateTime as u64) << 32) | info.ftCreationTime.dwLowDateTime as u64;
    Ok((info.dwVolumeSerialNumber as u64, idx, creation_time_unix(ct)))
}

fn creation_time_unix(ticks: u64) -> i64 {
    if ticks == 0 {
        return 0; // This filesystem does not provide creation time.
    }
    (ticks / 10_000_000) as i64 - 11_644_473_600
}

#[cfg(test)]
mod file_identity_tests {
    use super::*;

    #[test]
    fn creation_time_distinguishes_missing_and_pre_unix_values() {
        assert_eq!(creation_time_unix(0), 0);
        assert_eq!(creation_time_unix(116_444_735_990_000_000), -1);
        assert_eq!(creation_time_unix(116_444_736_010_000_000), 1);
    }

    #[test]
    fn file_identity_supports_directories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("example.txt");
        std::fs::write(&file, b"test").unwrap();
        let (directory_volume, directory_index, _) = file_identity(dir.path()).unwrap();
        let (file_volume, file_index, _) = file_identity(&file).unwrap();
        assert_eq!(directory_volume, file_volume);
        assert_ne!(directory_index, file_index);
    }
}

/// MoveFileExW without REPLACE_EXISTING: fails instead of overwriting.
pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    let (a, b) = (wide(from), wide(to));
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(0)) }.map_err(|e| {
        if e.code().0 as u32 == 0x800700B7 || e.code().0 as u32 == 0x80070050 {
            std::io::Error::new(std::io::ErrorKind::AlreadyExists, e.to_string())
        } else if e.code().0 as u32 == 0x80070005 {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string())
        } else {
            std::io::Error::other(e.to_string())
        }
    })
}

// ------------------------------------------------------------------ system

pub fn notify(title: &str, body: &str) {
    let (t, b) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new().appname("Namelia").summary(&t).body(&b).show();
    });
}

pub fn system_is_japanese() -> bool {
    windows::System::UserProfile::GlobalizationPreferences::Languages()
        .ok()
        .and_then(|l| l.GetAt(0).ok())
        .map(|s| s.to_string_lossy().starts_with("ja"))
        .unwrap_or(false)
}

pub fn process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        ok
    }
}

pub fn process_name(pid: u32) -> Option<String> {
    let o = command("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout);
    s.split(',').next().map(|x| x.trim_matches('"').to_string()).filter(|x| x.contains('.'))
}

pub fn terminate(pid: u32) {
    let _ = command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
}

pub fn reveal(path: &Path) {
    let _ = command("explorer").arg(format!("/select,{}", path.display())).spawn();
}

pub fn open(path: &Path) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let p = wide(path);
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

pub fn open_text(path: &Path) {
    let _ = command("notepad").arg(path).spawn();
}

pub const VC_RUNTIME_DOWNLOAD: &str = "https://aka.ms/vc14/vc_redist.x64.exe";

/// The official MSVC-built llama.cpp uses the x64 v14 runtime. The source-built engine in the Windows ZIP
/// (MinGW, runtime linked in) does not import it, so it never asks for the download.
pub fn missing_bundled_vc_runtime(server: &Path) -> bool {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let Some(folder) = super::exe_dir().map(|dir| dir.join("llama")) else {
        return false;
    };
    if server != folder.join("llama-server.exe") || !server.is_file() {
        return false;
    }
    let imports_vc_runtime = std::fs::read(server)
        .is_ok_and(|exe| exe.windows(12).any(|name| name.eq_ignore_ascii_case(b"vcruntime140")));
    if !imports_vc_runtime {
        return false;
    }
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return false;
    }
    let system_dir = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
    ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]
        .iter()
        .any(|dll| !folder.join(dll).is_file() && !system_dir.join(dll).is_file())
}

#[cfg(feature = "gui")]
pub fn open_vc_runtime_download() -> Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let url: Vec<u16> = VC_RUNTIME_DOWNLOAD.encode_utf16().chain(std::iter::once(0)).collect();
    let result = unsafe {
        ShellExecuteW(None, windows::core::w!("open"), PCWSTR(url.as_ptr()), PCWSTR::null(),
            PCWSTR::null(), SW_SHOWNORMAL)
    };
    if result.0 as isize <= 32 {
        bail!("Could not open the Microsoft Visual C++ download ({})", result.0 as isize);
    }
    Ok(())
}

// ------------------------------------------------------------------ shell integration (HKCU)

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Explorer right-click items for images and videos, and the namelia:// URL scheme.
pub fn register_shell(gui_exe: &Path) -> Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let exe = gui_exe.display().to_string();
    // Images, videos and audio by perceived type; documents by extension.
    let classes = ["image", "video", "audio", ".pdf", ".docx", ".pptx", ".xlsx"];
    for class in classes {
        for (verb, label, arg, icon) in [
            ("NameliaRename", "Nameliaで名前を付ける…", "--rename", "imageres.dll,-5306"),
            ("NameliaRestore", "Nameliaで元の名前に戻す", "--restore", "imageres.dll,-5315"),
        ] {
            let (k, _) = hk.create_subkey(format!(r"Software\Classes\SystemFileAssociations\{class}\shell\{verb}"))?;
            k.set_value("", &label)?;
            k.set_value("Icon", &icon)?;
            // Allow Explorer's legacy multi-selection limit. The GUI accepts both forwarded
            // invocations and several paths in one action.
            k.set_value("MultiSelectModel", &"Player")?;
            let (c, _) = k.create_subkey("command")?;
            c.set_value("", &format!("\"{exe}\" {arg} \"%1\""))?;
        }
    }
    let (u, _) = hk.create_subkey(r"Software\Classes\namelia")?;
    u.set_value("", &"URL:Namelia")?;
    u.set_value("URL Protocol", &"")?;
    let (c, _) = u.create_subkey(r"shell\open\command")?;
    c.set_value("", &format!("\"{exe}\" --url \"%1\""))?;
    Ok(())
}

pub fn unregister_shell() {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    for class in ["image", "video", "audio", ".pdf", ".docx", ".pptx", ".xlsx"] {
        for verb in ["NameliaRename", "NameliaRestore"] {
            let _ = hk.delete_subkey_all(format!(r"Software\Classes\SystemFileAssociations\{class}\shell\{verb}"));
        }
    }
    let _ = hk.delete_subkey_all(r"Software\Classes\namelia");
    let _ = set_login_item(None);
}

/// Start at sign-in (HKCU Run). `None` removes it.
pub fn set_login_item(gui_exe: Option<&Path>) -> Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;
    let k = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
        .context("cannot open Run key")?;
    match gui_exe {
        Some(exe) => k.set_value("Namelia", &format!("\"{}\" --background", exe.display()))?,
        None => {
            let _ = k.delete_value("Namelia");
        }
    }
    Ok(())
}

pub fn login_item_enabled() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>("Namelia"))
        .is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn cjk_join() {
        assert_eq!(super::join_cjk("会 議 メ モ : 新 製 品"), "会議メモ : 新製品");
        assert_eq!(super::join_cjk("Sam Altman"), "Sam Altman");
    }
}
