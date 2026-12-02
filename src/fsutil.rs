//! Filename utilities: sanitising, collision-free targets, atomic no-overwrite renames,
//! machine-generated-name detection and notifications.
use anyhow::{bail, Result};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// Make a string safe as a filename stem (keeps Japanese), NFC, max `max` chars.
pub fn sanitize(s: &str, max: usize) -> String {
    sanitize_sep(s, max, "_")
}

/// Like [`sanitize`], joining words with `sep` ("_", "-" or " ").
pub fn sanitize_sep(s: &str, max: usize, sep: &str) -> String {
    let sep = match sep {
        "-" => '-',
        " " => ' ',
        _ => '_',
    };
    let is_sep = |c: char| c == '_' || c == '-' || c == ' ';
    let mut out = String::new();
    let mut last_sep = false;
    for c in nfc(s).chars() {
        let bad = c.is_control() || matches!(c, '/' | ':' | '\\' | '*' | '?' | '"' | '<' | '>' | '|');
        if bad || c.is_whitespace() || c == '\u{3000}' || (c == '_' && sep != '_') {
            if !last_sep && !out.is_empty() {
                out.push(sep);
                last_sep = true;
            }
            continue;
        }
        if c == sep && last_sep {
            continue;
        }
        out.push(c);
        last_sep = c == sep;
    }
    let trimmed: String = out
        .trim_matches(|c: char| is_sep(c) || c == '.')
        .chars()
        .take(max)
        .collect();
    trimmed.trim_end_matches(|c: char| is_sep(c) || c == '.').to_string()
}

/// Whether a naming template uses the date.
pub fn template_has_date(template: &str) -> bool {
    template.contains("{date}") || template.contains("{ymd}")
}

/// Build a file stem from the naming template: `{date}` (2026-11-29), `{ymd}` (20261129)
/// and `{name}`. Without a date, the date token and the separator next to it are dropped.
pub fn compose_stem(template: &str, sep: &str, date: Option<&str>, title: &str, max: usize) -> String {
    let template = if template.contains("{name}") { template } else { "{date}_{name}" };
    let mut t = template.to_string();
    match date {
        Some(d) => {
            t = t.replace("{date}", d).replace("{ymd}", &d.replace('-', ""));
        }
        None => {
            let after = Regex::new(r"\{(?:date|ymd)\}[ _.\-]?").unwrap();
            let before = Regex::new(r"[ _.\-]?\{(?:date|ymd)\}").unwrap();
            t = before.replace_all(&after.replace_all(&t, ""), "").into_owned();
        }
    }
    let fixed = t.replace("{name}", "").chars().count();
    let body = sanitize_sep(title, max.saturating_sub(fixed).max(8), sep);
    let stem = t.replace("{name}", &body);
    // Keep the result a valid file name even with odd templates.
    let stem: String = stem
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | ':' | '\\' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    stem.trim_matches(|c: char| c == ' ' || c == '.' || c == '_' || c == '-').to_string()
}

/// Canonical absolute path without Windows' `\\?\` verbatim prefix (so it matches watcher paths).
pub fn canon(p: &Path) -> std::io::Result<PathBuf> {
    let c = std::fs::canonicalize(p)?;
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return Ok(PathBuf::from(rest));
            }
            return Ok(PathBuf::from(format!(r"\\{}", &rest[4..])));
        }
    }
    Ok(c)
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    crate::platform::same_file(a, b)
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

/// Rename without ever overwriting an existing file.
pub fn rename_excl(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    match crate::platform::rename_no_replace(from, to) {
        Ok(()) => Ok(()),
        // Case-only rename on a case-insensitive volume: target "exists" but is the same file.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && same_file(from, to) => {
            std::fs::rename(from, to)?;
            Ok(())
        }
        Err(e) => bail!("rename {} -> {}: {e}", from.display(), to.display()),
    }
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
            // Capture names may include a counter or timestamp, but never an arbitrary title.
            concat!(
                r"(?i)^(screenshot|screen shot|screen recording|スクリーンショット|画面収録|スクリーンレコーディング|画面録画|bildschirmfoto|capture d['’]écran|cleanshot|snapshot)",
                r"(?:[ _-]?\d+",
                // Android; Samsung appends the app it was taken in (_Chrome, _Samsung Internet).
                r"|[ _-]\d{8}[_-]\d{6}(?:[._-]\d{1,3})?(?:_[\p{L}\p{N}][\p{L}\p{N}. ]*)?",
                // A date with an optional time. 12-hour macOS puts U+202F before AM/PM, and
                // MIUI adds milliseconds and the package (_com.android.chrome).
                r"|[ _-](?:from )?\d{4}-\d{2}-\d{2}(?:[ _-](?:at |um |à |午前 ?|午後 ?)?\d{1,2}[.:-]\d{2}[.:-]\d{2}",
                r"(?:[._-]\d{1,3})?(?:[ \x{202F}\x{A0}]?[ap]m)?(?:_[\p{L}\p{N}][\p{L}\p{N}. ]*)?|[ _]\d{6})?)?",
                r"(?:@[1-9]x)?(?: ?\(\d+\))?(?: のコピー| copy)?$",
            ),
            r"(?i)^(img|dsc|dscn|dscf|dji|pxl|mvimg|vid|mov|gopr|gh\d\d|cimg|sam|wp|photo|picture|image|video|movie|clip|scan|rec|recording)[ _-]?\(?\d+\)?([ _-]\d+)*(~\d+)?$",
            // Camera and messenger exports, e.g. "WhatsApp Image 2026-11-29 at 10.11.12_3f2a1b4c".
            concat!(
                r"(?i)^(img|vid|pxl|signal|line|whatsapp image|whatsapp video|telegram|photo)[ _-]?\d{4}[-_]?\d{2}[-_]?\d{2}",
                r"(?:[ _-]?(?:wa\d{4}|\d{6,9})|[ _-](?:at )?\d{1,2}[.:-]\d{2}[.:-]\d{2}(?:[ \x{202F}\x{A0}]?[ap]m)?)?",
                r"(?:[._-](?:\d{1,3}|[0-9a-f]{8}))?(?:[._-](?:mp|night|portrait|hdr|bokeh|burst\d*|cover))*",
                r"(?:~\d+)?(?: ?\(\d+\))?(?: のコピー| copy)?$",
            ),
            r"(?i)^(image|images|photo|picture|video|movie|untitled|unnamed|download|downloads|file|clip|名称未設定|無題|画像|写真|動画|ダウンロード|新規)( ?\(\d+\)|[ _-]?\d+)?( のコピー| copy)?$",
            r"^\d{8}[_-]?\d{4,6}(?: ?\(\d+\))?$",
            r"^\d{4}-\d{2}-\d{2}[ _]\d{2}[.:-]\d{2}[.:-]\d{2}(?: ?\(\d+\))?$",
            r"^\d{4,}$",
            r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}( ?\(\d+\))?$",
            r"(?i)^[0-9a-f]{16,}( ?\(\d+\))?$",
            // recordings
            r"(?i)^(新規録音|録音|ボイスメモ|音声メモ|new recording|voice memo|voice|audio|recording|memo|rec|track|ptt)( ?\(\d+\)|[ _-]?\d+)*( のコピー| copy)?$",
            // documents
            r"(?i)^(document|doc|文書|ドキュメント|presentation|プレゼンテーション|book|spreadsheet|ブック|scan|スキャン|scanned|untitled document|untitled presentation|untitled spreadsheet|無題のドキュメント|無題のプレゼンテーション|無題のスプレッドシート|新しい microsoft word 文書|microsoft word 文書|attachment|添付ファイル)( ?\(\d+\)|[ _-]?\d+)*( のコピー| copy)?$",
        ]
        .iter()
        .map(|r| Regex::new(r).unwrap())
        .collect()
    });
    let s = nfc(stem.trim());
    if s.is_empty() {
        return true;
    }
    res.iter().any(|re| re.is_match(&s))
}

pub fn notify(title: &str, body: &str) {
    crate::platform::notify(title, body);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic() {
        for s in [
            "Screenshot 2026-11-29 at 10.11.12",
            "Screenshot 2026-11-29 at 1.10.46 PM",
            "Screenshot (3)",
            "Screenshot 2026-11-29 at 1.10.46\u{202F}PM",
            "Screen Recording 2026-11-29 at 1.10.46\u{202F}PM (2)",
            "スクリーンショット 2026-11-29 午後1.10.46",
            "Screenshot_20261129-101112",
            "Screenshot_20261129-101112_Chrome",
            "Screenshot_20261129_101112_Samsung Internet",
            "Screenshot_2026-11-29-10-11-12-123_com.android.chrome",
            "WhatsApp Image 2026-11-29 at 10.11.12",
            "WhatsApp Image 2026-11-29 at 10.11.12 (1)",
            "WhatsApp Image 2026-11-29 at 10.11.12_3f2a1b4c",
            "WhatsApp Video 2026-11-29 at 1.10.46 PM",
            "IMG_20261129_101112_HDR",
            "Screen Recording 2026-11-29 at 10.11.12",
            "Bildschirmfoto 2026-11-29 um 10.11.12",
            "Capture d’écran 2026-11-29 à 10.11.12",
            "スクリーンショット 2026-11-29 10.11.12",
            "画面収録 2026-11-29 10.11.12",
            "IMG_1234",
            "IMG_20261129_101112",
            "DSC01234",
            "PXL_20261129_101112345",
            "PXL_20261129_101112345.MP",
            "IMG-20261129-WA0001",
            "2026-11-29 10.11.12 (1)",
            "image (3)",
            "名称未設定",
            "20261129_101112",
            "8f14e45f-ceea-467a-9575-1b2c3d4e5f60",
            "7e6e0da6-d17d-476f-a0b9-19b11a392b9f",
            "8f14e45f-ceea-467a-9575-1b2c3d4e5f60 (1)",
            "新規録音 12",
            "New Recording 3",
            "Document1",
            "無題のドキュメント",
            "scan0001",
            "Book1",
            "a1b2c3d4e5f6a7b8c9d0",
            "158dbb6d12f1f02a5a3924ae25ec4812(1)",
            "1234567",
        ] {
            assert!(is_generic_name(s), "{s}");
        }
        for s in [
            "旅行の写真",
            "invoice_amazon",
            "my holiday",
            "2026年度予算",
            "README",
            "Project_Phoenix_2026",
            "QuarterlySalesReport2026",
            "Screenshot of onboarding",
            "Screen Recording product demo",
            "snapshotting-notes",
            "Screenshot 2026-11-29 at 10.11.12 release notes",
            "Screenshot 2026-11-29 at 1.10.46\u{202F}PM checkout bug",
            "Screenshot_2026-11-29_loginbug",
            "WhatsApp Image 2026-11-29 at 10.11.12 beach",
            "IMG_20261129 Holiday",
            "20261129_101112_BoardMinutes",
            "2026-11-29 10.11.12 release notes",
        ] {
            assert!(!is_generic_name(s), "{s}");
        }
    }
    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("  請求書: Amazon / 11月  ", 60), "請求書_Amazon_11月");
        assert_eq!(sanitize("a\u{3000}b", 60), "a_b");
        assert_eq!(sanitize("...hidden", 60), "hidden");
        assert_eq!(sanitize("あいうえおかきくけこ", 5), "あいうえお");
        assert_eq!(sanitize_sep("請求書 株式会社サンプル商事", 60, "-"), "請求書-株式会社サンプル商事");
        assert_eq!(sanitize_sep("Quarterly_Sales Report", 60, " "), "Quarterly Sales Report");
        assert_eq!(compose_stem("{date}_{name}", "_", Some("2026-11-29"), "ご請求書", 60), "2026-11-29_ご請求書");
        assert_eq!(compose_stem("{date}_{name}", "_", None, "ご請求書", 60), "ご請求書");
        assert_eq!(compose_stem("{name}_{date}", "_", None, "ご請求書", 60), "ご請求書");
        assert_eq!(compose_stem("{name} ({ymd})", "-", Some("2026-11-29"), "Sales report", 60), "Sales-report (20261129)");
        assert_eq!(compose_stem("{name}", "_", Some("2026-11-29"), "a b", 60), "a_b");
    }
}
