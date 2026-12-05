//! macOS: Vision OCR, AVFoundation frames, sips thumbnails, Spotlight dates, AppleScript notices.
use super::command;
use anyhow::{bail, ensure, Context, Result};
use objc2_core_foundation::{CFRetained, CFString, CFURL, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGPDFBox, CGPDFDocument, CGPDFPage};
use objc2_image_io::CGImageDestination;
use std::path::Path;
use std::process::Stdio;

pub use crate::ocr::recognize as ocr;

pub(crate) fn physical_memory() -> (Option<u64>, Option<u64>) {
    let mut bytes = 0_u64;
    let mut size = std::mem::size_of::<u64>();
    let sysctl_result = unsafe {
        libc::sysctlbyname(c"hw.memsize".as_ptr(), (&mut bytes as *mut u64).cast(),
                          &mut size, std::ptr::null_mut(), 0)
    };
    let total = (sysctl_result == 0 && size == std::mem::size_of::<u64>() && bytes > 0).then_some(bytes);
    (total, available_physical_memory())
}

#[allow(deprecated)]
fn available_physical_memory() -> Option<u64> {
    extern "C" {
        fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::kern_return_t;
    }

    let mut stats = std::mem::MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let host = unsafe { libc::mach_host_self() };
    let result = unsafe {
        let result = libc::host_statistics64(host, libc::HOST_VM_INFO64, stats.as_mut_ptr().cast(), &mut count);
        mach_port_deallocate(libc::mach_task_self(), host);
        result
    };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let required_count = (std::mem::offset_of!(libc::vm_statistics64, external_page_count)
        + std::mem::size_of::<libc::natural_t>()) / std::mem::size_of::<libc::integer_t>();
    if result != libc::KERN_SUCCESS || (count as usize) < required_count || page_size <= 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    // Count free pages once, plus an estimate of the inactive file cache that can be reclaimed.
    let available_pages = u64::from(stats.free_count)
        + u64::from(stats.inactive_count.min(stats.external_page_count));
    Some(available_pages * page_size as u64)
}

pub(crate) fn write_cg_jpeg(image: &CGImage, path: &Path) -> Result<()> {
    let url = CFURL::from_file_path(path).context("invalid JPEG path")?;
    let jpeg = CFString::from_str("public.jpeg");
    // Both ImageIO calls accept no optional properties here.
    unsafe {
        let dest = CGImageDestination::with_url(&url, &jpeg, 1, None)
            .context("cannot create JPEG")?;
        dest.add_image(image, None);
        ensure!(dest.finalize(), "cannot write JPEG");
    }
    Ok(())
}

pub(crate) struct PdfPages(CFRetained<CGPDFDocument>);

impl PdfPages {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let url = CFURL::from_file_path(path).context("invalid PDF path")?;
        let doc = CGPDFDocument::with_url(Some(&url)).context("PDFを開けませんでした。")?;
        ensure!(CGPDFDocument::is_unlocked(Some(&doc)), "PDFがロックされています。");
        Ok(Self(doc))
    }

    pub(crate) fn len(&self) -> Result<usize> {
        Ok(CGPDFDocument::number_of_pages(Some(&self.0)))
    }

    pub(crate) fn render_jpeg(&self, index: usize, out: &Path) -> Result<()> {
        let page = CGPDFDocument::page(Some(&self.0), index + 1).context("PDF page is missing")?;
        let crop = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox);
        let (mut w, mut h) = (crop.size.width, crop.size.height);
        if CGPDFPage::rotation_angle(Some(&page)).rem_euclid(180) == 90 {
            (w, h) = (h, w);
        }
        let (width, height) = super::pdf_export_dimensions(w, h, 72.0)?;
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(width.into(), height.into()));
        let space = CGColorSpace::new_device_rgb().context("PDF color space unavailable")?;
        // Null storage tells Core Graphics to allocate and own its bounded bitmap.
        let ctx = unsafe {
            CGBitmapContextCreate(std::ptr::null_mut(), width as usize, height as usize,
                8, 0, Some(&space), CGImageAlphaInfo::NoneSkipLast.0)
        }.context("cannot allocate PDF page bitmap")?;
        CGContext::set_rgb_fill_color(Some(&ctx), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(Some(&ctx), rect);
        CGContext::concat_ctm(Some(&ctx),
            CGPDFPage::drawing_transform(Some(&page), CGPDFBox::CropBox, rect, 0, true));
        CGContext::draw_pdf_page(Some(&ctx), Some(&page));
        let image = CGBitmapContextCreateImage(Some(&ctx)).context("cannot render PDF page")?;
        write_cg_jpeg(&image, out)
    }
}

/// Naming frame sampler (AVFoundation).
pub fn sample_video(src: &Path, count: usize, max: u32, dir: &Path) -> Result<Vec<crate::video::Frame>> {
    crate::video::frames(src, count, max, dir)
}

/// JPEG thumbnail with the longest side <= `max` (built-in `sips`, handles HEIC/WebP/AVIF/RAW…).
pub fn thumbnail(src: &Path, max: u32, out: &Path) -> Result<()> {
    let o = command("/usr/bin/sips")
        .args(["-s", "format", "jpeg", "-s", "formatOptions", "80", "-Z"])
        .arg(max.to_string())
        .arg(src)
        .arg("--out")
        .arg(out)
        .stdin(Stdio::null())
        .output()?;
    if !o.status.success() || !out.exists() {
        // e.g. formats sips cannot read: try the portable decoder.
        return crate::imaging::thumbnail(src, max, out)
            .map_err(|e| anyhow::anyhow!("sips: {}; {e}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// One poster frame through QuickLook (fallback when ffmpeg / AVFoundation fail).
pub fn poster_frame(src: &Path, max: u32, dir: &Path) -> Result<Option<std::path::PathBuf>> {
    let mut child = command("/usr/bin/qlmanage")
        .args(["-t", "-s"])
        .arg(max.to_string())
        .arg("-o")
        .arg(dir)
        .arg(src)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // QuickLook can hang (some Office files, no window server): never wait forever.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let st = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("qlmanage timed out");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    if !st.success() {
        bail!("qlmanage failed");
    }
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.extension().map(|x| x == "png").unwrap_or(false) {
            let jpg = dir.join("frame_ql.jpg");
            thumbnail(&p, max, &jpg)?;
            return Ok(Some(jpg));
        }
    }
    Ok(None)
}

/// Capture date from Spotlight (photos/videos keep their shooting date there).
pub fn capture_date_native(path: &Path) -> Option<String> {
    use chrono::{DateTime, Local};
    let o = command("/usr/bin/mdls")
        .args(["-raw", "-name", "kMDItemContentCreationDate"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
    DateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S %z")
        .ok()
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

/// (device, inode, birth time)
pub fn file_identity(p: &Path) -> std::io::Result<(u64, u64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p)?;
    let bt = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok((m.dev(), m.ino(), bt))
}

/// Rename that fails with `AlreadyExists` instead of replacing (renamex_np RENAME_EXCL).
pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn applescript_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn notify(title: &str, body: &str) {
    let script = format!("display notification {} with title {}", applescript_str(body), applescript_str(title));
    let _ = command("/usr/bin/osascript")
        .args(["-e", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn osascript(script: &str) -> Option<String> {
    let o = command("/usr/bin/osascript").args(["-e", script]).output().ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

pub fn as_str(s: &str) -> String {
    applescript_str(s)
}

pub fn system_is_japanese() -> bool {
    if let Ok(o) = command("defaults").args(["read", "-g", "AppleLanguages"]).output() {
        let s = String::from_utf8_lossy(&o.stdout);
        if let Some(first) = s
            .lines()
            .map(|l| l.trim().trim_matches(|c| c == '"' || c == ',' || c == '('))
            .find(|l| !l.is_empty())
        {
            return first.starts_with("ja");
        }
    }
    std::env::var("LANG").map(|l| l.starts_with("ja")).unwrap_or(false)
}

pub fn process_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    if pid == 0 {
        return false;
    }
    (unsafe { libc::kill(pid, 0) == 0 })
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn process_name(pid: u32) -> Option<String> {
    let o = command("/bin/ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().ok()?;
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

/// Ask a process to exit (SIGTERM).
pub fn terminate(pid: u32) {
    let Ok(pid) = i32::try_from(pid) else { return };
    if pid > 0 {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

pub fn reveal(path: &Path) {
    let _ = command("/usr/bin/open").arg("-R").arg(path).spawn();
}

pub fn open(path: &Path) {
    let _ = command("/usr/bin/open").arg(path).spawn();
}

pub fn open_text(path: &Path) {
    let _ = command("/usr/bin/open").arg("-t").arg(path).spawn();
}
