//! OS-specific services behind one small API (macOS / Windows).
use std::path::Path;
use std::process::Command;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

/// Render at 200 dpi, bounded to a 4096 px long edge on unusually large PDF pages.
fn pdf_export_dimensions(width: f64, height: f64, units_per_inch: f64) -> anyhow::Result<(u32, u32)> {
    anyhow::ensure!(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0,
        "PDF page has invalid dimensions");
    let scale = (200.0 / units_per_inch).min(4096.0 / width.max(height));
    Ok(((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32))
}

/// A child process that never flashes a console window (Windows) — use for every helper tool.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Is `name` an executable on PATH?
pub fn has_tool(name: &str) -> bool {
    which(name).is_some()
}

pub fn which(name: &str) -> Option<std::path::PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        vec![".exe".into(), ".cmd".into(), ".bat".into(), String::new()]
    } else {
        vec![String::new()]
    };
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let p = dir.join(format!("{name}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Same file (device + file id), following symlinks.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (file_identity(a), file_identity(b)) {
        (Ok(x), Ok(y)) => x.0 == y.0 && x.1 == y.1,
        _ => false,
    }
}

/// Folder that holds the running executable (bundled helpers live next to it on Windows).
pub fn exe_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Package managers (winget portable, Homebrew) start us through a link: the bundled
    // llama folder sits next to the real file.
    let exe = crate::fsutil::canon(&exe).unwrap_or(exe);
    exe.parent().map(|p| p.to_path_buf())
}
