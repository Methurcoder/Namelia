//! Filename utilities: sanitising, collision-free targets, atomic no-overwrite renames,
//! machine-generated-name detection and macOS notifications.
use anyhow::{bail, Result};
use regex::Regex;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// Make a string safe as a filename stem (keeps Japanese), NFC, max `max` chars.
pub fn sanitize(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for c in nfc(s).chars() {
        let bad = c.is_control() || matches!(c, '/' | ':' | '\\' | '*' | '?' | '"' | '<' | '>' | '|');
        if bad || c.is_whitespace() || c == '\u{3000}' {
            if !last_sep && !out.is_empty() {
                out.push('_');
                last_sep = true;
            }
            continue;
        }
        out.push(c);
        last_sep = c == '_';
    }
    let trimmed: String = out
        .trim_matches(|c: char| c == '_' || c == '.' || c == '-' || c == ' ')
        .chars()
        .take(max)
        .collect();
    trimmed
        .trim_end_matches(|c: char| c == '_' || c == '.' || c == '-')
        .to_string()
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// `dir/stem.ext`, or `dir/stem_2.ext`, `_3`… when taken by another file (case-insensitive FS aware).
pub fn unique_path(dir: &Path, stem: &str, ext: Option<&str>, current: Option<&Path>) -> PathBuf {
    let mk = |n: usize| {
        let s = if n <= 1 { stem.to_string() } else { format!("{stem}_{n}") };
        match ext {
            Some(e) if !e.is_empty() => dir.join(format!("{s}.{e}")),
            _ => dir.join(s),
        }
    };
    for n in 1..10_000 {
        let p = mk(n);
        if !p.exists() {
            return p;
        }
        if let Some(c) = current {
            if same_file(&p, c) {
                return p;
            }
        }
    }
    mk(10_000 + std::process::id() as usize)
}

/// Rename without ever overwriting an existing file (renamex_np RENAME_EXCL).
pub fn rename_excl(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    let r = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    if r == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    // Case-only rename on a case-insensitive volume: target "exists" but is the same file.
    if err.raw_os_error() == Some(libc::EEXIST) && same_file(from, to) {
        std::fs::rename(from, to)?;
        return Ok(());
    }
    bail!("rename {} -> {}: {err}", from.display(), to.display())
}

pub fn ext_of(p: &Path) -> Option<String> {
    p.extension().map(|e| e.to_string_lossy().to_string())
}
pub fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}
pub fn name_of(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

pub fn is_hidden_or_partial(p: &Path) -> bool {
    let name = name_of(p);
    if name.starts_with('.') || name.starts_with("~$") {
        return true;
    }
    let lower = name.to_lowercase();
    [".crdownload", ".download", ".part", ".partial", ".tmp", ".icloud", ".opdownload"]
        .iter()
        .any(|s| lower.ends_with(s))
}

/// Does this stem look machine-generated (safe to auto-rename)?
pub fn is_generic_name(stem: &str) -> bool {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    let res = RES.get_or_init(|| {
        [
            r"(?i)^(screenshot|screen shot|screen recording|スクリーンショット|画面収録|スクリーンレコーディング|画面録画|bildschirmfoto|capture d.écran|cleanshot|snapshot)",
            r"(?i)^(img|dsc|dscn|dscf|dji|pxl|mvimg|vid|mov|gopr|gh\d\d|cimg|sam|wp|photo|picture|image|video|movie|clip|scan|rec|recording)[ _-]?\(?\d+\)?([ _-]\d+)*(~\d+)?$",
            r"(?i)^(img|vid|pxl|signal|line|whatsapp image|whatsapp video|telegram|photo)[ _-]?\d{4}[-_]?\d{2}[-_]?\d{2}.*$",
            r"(?i)^(image|images|photo|picture|video|movie|untitled|unnamed|download|downloads|file|clip|名称未設定|無題|画像|写真|動画|ダウンロード|新規)( ?\(\d+\)|[ _-]?\d+)?( のコピー| copy)?$",
            r"^\d{8}[_-]?\d{4,6}.*$",
            r"^\d{4}-\d{2}-\d{2}[ _]\d{2}[.:-]\d{2}[.:-]\d{2}.*$",
            r"^\d{4,}$",
            r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
            r"(?i)^[0-9a-f]{16,}$",
            r"^[A-Za-z0-9_-]{20,}$",
        ]
        .iter()
        .map(|r| Regex::new(r).unwrap())
        .collect()
    });
    let s = nfc(stem.trim());
    if s.is_empty() {
        return true;
    }
    // "[A-Za-z0-9_-]{20,}" must contain digits AND letters to look random.
    for (i, re) in res.iter().enumerate() {
        if re.is_match(&s) {
            if i == res.len() - 1 {
                let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
                let letters = s.chars().filter(|c| c.is_ascii_alphabetic()).count();
                if digits < 3 || letters < 3 || s.contains("__") {
                    continue;
                }
            }
            return true;
        }
    }
    false
}

fn applescript_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn notify(title: &str, body: &str) {
    let script = format!(
        "display notification {} with title {}",
        applescript_str(body),
        applescript_str(title)
    );
    let _ = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg_attr(not(feature = "tray"), allow(dead_code))]
pub fn osascript(script: &str) -> Option<String> {
    let o = Command::new("/usr/bin/osascript").args(["-e", script]).output().ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

#[cfg_attr(not(feature = "tray"), allow(dead_code))]
pub fn as_str(s: &str) -> String {
    applescript_str(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic() {
        for s in [
            "Screenshot 2026-11-29 at 10.11.12",
            "スクリーンショット 2026-11-29 10.11.12",
            "画面収録 2026-11-29 10.11.12",
            "IMG_1234",
            "IMG_20261129_101112",
            "DSC01234",
            "PXL_20261129_101112345",
            "image (3)",
            "名称未設定",
            "20261129_101112",
            "8f14e45f-ceea-467a-9575-1b2c3d4e5f60",
            "a1b2c3d4e5f6a7b8c9d0",
            "1234567",
        ] {
            assert!(is_generic_name(s), "{s}");
        }
        for s in ["旅行の写真", "invoice_amazon", "my holiday", "2026年度予算", "README"] {
            assert!(!is_generic_name(s), "{s}");
        }
    }
    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("  請求書: Amazon / 11月  ", 60), "請求書_Amazon_11月");
        assert_eq!(sanitize("a\u{3000}b", 60), "a_b");
        assert_eq!(sanitize("...hidden", 60), "hidden");
        assert_eq!(sanitize("あいうえおかきくけこ", 5), "あいうえお");
    }
}
