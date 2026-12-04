//! Documents (PDF, Word, PowerPoint, Excel) and audio: what the naming model gets to look at.
//!
//! * PDF: the first page rendered as an image (OCR + vision), plus the /Title metadata.
//! * Office (docx/pptx/xlsx): title and text read from the package XML; on macOS also a
//!   Quick Look preview image.
//! * Audio: music tags (title/artist) when present, otherwise short 16 kHz clips for the
//!   audio-capable naming model.
//!
//! Only these formats and images/videos are ever renamed. Data and code files (JSON, JSONL,
//! YAML, CSV, …) are excluded even when they are dropped on Namelia by hand.
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const DOCUMENT_EXTS: &[&str] = &["pdf", "docx", "pptx", "xlsx"];
pub const AUDIO_EXTS: &[&str] = &["mp3", "m4a", "wav", "aac", "flac", "ogg", "opus", "aiff", "aif", "caf", "wma"];

/// Files Namelia must never rename: data, code and configuration that other programs refer to
/// by name, or that are rewritten as text.
pub const PROTECTED_EXTS: &[&str] = &[
    "json", "jsonl", "ndjson", "json5", "geojson", "yaml", "yml", "toml", "csv", "tsv", "xml", "plist",
    "ini", "cfg", "conf", "env", "lock", "sql", "sqlite", "db", "log", "md", "txt", "rtf", "html", "htm",
    "css", "js", "mjs", "cjs", "ts", "tsx", "jsx", "py", "rb", "rs", "go", "java", "kt", "swift", "c",
    "h", "cc", "cpp", "hpp", "cs", "php", "sh", "zsh", "bash", "ps1", "bat", "cmd", "ipynb", "gguf",
    "safetensors", "onnx", "bin", "pt", "ckpt", "parquet", "arrow", "xcf", "psd", "ai", "sketch", "fig",
];

pub fn ext_lower(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

pub fn is_protected(path: &Path) -> bool {
    ext_lower(path).is_some_and(|e| PROTECTED_EXTS.contains(&e.as_str()))
}

pub fn is_document(path: &Path) -> bool {
    let Some(ext) = ext_lower(path) else { return false };
    if !DOCUMENT_EXTS.contains(&ext.as_str()) {
        return false;
    }
    // Check the content, not just the name.
    let head = crate::media::read_head(path, 8).unwrap_or_default();
    match ext.as_str() {
        "pdf" => head.starts_with(b"%PDF"),
        _ => head.starts_with(b"PK\x03\x04"),
    }
}

pub fn is_audio_ext(path: &Path) -> bool {
    ext_lower(path).is_some_and(|e| AUDIO_EXTS.contains(&e.as_str()))
}

/// What a document offers for naming.
pub struct DocInfo {
    /// Title from the file's own metadata (when it is meaningful).
    pub title: Option<String>,
    /// Body text (first part), one line per paragraph / slide text / cell.
    pub lines: Vec<String>,
    /// A rendered first page / preview, when one could be made.
    pub image: Option<PathBuf>,
}

pub fn document(path: &Path, dir: &Path) -> Result<DocInfo> {
    match ext_lower(path).as_deref() {
        Some("pdf") => {
            let image = render_pdf_first_page(path, dir).ok();
            Ok(DocInfo { title: pdf_title(path).and_then(clean_title), lines: vec![], image })
        }
        Some(ext @ ("docx" | "pptx" | "xlsx")) => {
            let (title, lines) = office_text(path, ext)?;
            // The text says it all most of the time; a preview only helps picture-heavy files
            // (and QuickLook can be slow), so render one only when there is little text.
            let image = if lines.len() < 3 { crate::platform::poster_frame(path, 1024, dir).ok().flatten() } else { None };
            Ok(DocInfo { title: title.and_then(clean_title), lines, image })
        }
        _ => bail!("not a supported document"),
    }
}

/// Reject metadata titles that are placeholders or tool names.
fn clean_title(t: String) -> Option<String> {
    let t = t.trim().trim_start_matches("Microsoft Word - ").trim_start_matches("Microsoft PowerPoint - ").trim().to_string();
    let lower = t.to_lowercase();
    let junk = ["untitled", "無題", "document", "presentation", "book1", "slide 1", "powerpoint presentation", "pdf"];
    let looks_like_file = Regex::new(r"(?i)\.(docx?|pptx?|xlsx?|pdf|tex|indd)$").unwrap().is_match(&t);
    (t.chars().count() >= 2 && t.chars().count() <= 60 && !looks_like_file && !junk.contains(&lower.as_str())
        && !crate::fsutil::is_generic_name(&t))
        .then_some(t)
}

// ---------------------------------------------------------------- PDF

#[cfg(target_os = "macos")]
fn render_pdf_first_page(path: &Path, dir: &Path) -> Result<PathBuf> {
    // sips renders the first page of a PDF.
    let out = dir.join("page1.png");
    let st = crate::platform::command("/usr/bin/sips")
        .args(["-s", "format", "png", "-Z", "1600"])
        .arg(path)
        .arg("--out")
        .arg(&out)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !st.success() || !out.exists() {
        bail!("could not render the PDF");
    }
    Ok(out)
}

#[cfg(windows)]
fn render_pdf_first_page(path: &Path, dir: &Path) -> Result<PathBuf> {
    crate::platform::render_pdf_page(path, 1600, &dir.join("page1.png"))
}

/// /Title from the PDF Info dictionary (usually stored uncompressed near the start or end).
pub fn pdf_title(path: &Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(o) = crate::platform::command("/usr/bin/mdls").args(["-raw", "-name", "kMDItemTitle"]).arg(path).output() {
            let s = String::from_utf8_lossy(&o.stdout).trim().trim_matches('"').to_string();
            if !s.is_empty() && s != "(null)" {
                return Some(s);
            }
        }
    }
    pdf_title_from_file(path)
}

fn pdf_title_from_file(path: &Path) -> Option<String> {
    const WINDOW: u64 = 256 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut buffer = vec![0; len.min(WINDOW) as usize];
    file.seek(SeekFrom::Start(len.saturating_sub(WINDOW))).ok()?;
    file.read_exact(&mut buffer).ok()?;
    let tail = find_pdf_title(&buffer);
    if tail.is_some() || len <= WINDOW {
        return tail;
    }
    file.rewind().ok()?;
    file.read_exact(&mut buffer).ok()?;
    find_pdf_title(&buffer)
}

fn find_pdf_title(data: &[u8]) -> Option<String> {
    static HEX: OnceLock<regex::bytes::Regex> = OnceLock::new();
    static LIT: OnceLock<regex::bytes::Regex> = OnceLock::new();
    let hex = HEX.get_or_init(|| regex::bytes::Regex::new(r"/Title\s*<([0-9A-Fa-f\s]+)>").unwrap());
    let lit = LIT.get_or_init(|| regex::bytes::Regex::new(r"/Title\s*\(((?:\\.|[^\\)])*)\)").unwrap());
    if let Some(c) = hex.captures(data) {
        let digits: Vec<u8> = c[1].iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
        let bytes: Vec<u8> = digits.chunks(2).filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()).collect();
        return Some(decode_pdf_string(&bytes)).filter(|s| !s.trim().is_empty());
    }
    if let Some(c) = lit.captures(data) {
        let mut out = Vec::new();
        let raw = &c[1];
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'\\' && i + 1 < raw.len() {
                i += 1;
                match raw[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'0'..=b'7' => {
                        let end = (i + 3).min(raw.len());
                        let oct: String = raw[i..end].iter().take_while(|b| (b'0'..=b'7').contains(b)).map(|&b| b as char).collect();
                        i += oct.len() - 1;
                        out.push(u8::from_str_radix(&oct, 8).unwrap_or(b'?'));
                    }
                    b => out.push(b),
                }
            } else {
                out.push(raw[i]);
            }
            i += 1;
        }
        return Some(decode_pdf_string(&out)).filter(|s| !s.trim().is_empty());
    }
    None
}

fn decode_pdf_string(b: &[u8]) -> String {
    if b.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = b[2..].chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(), // PDFDocEncoding ≈ Latin-1
    }
}

// ---------------------------------------------------------------- Office Open XML

fn read_zip_entry(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let mut f = archive.by_name(name).ok()?;
    let mut bytes = Vec::new();
    // Cap: huge spreadsheets do not need to be read in full.
    let cropped = f.size() > 4_000_000;
    f.by_ref().take(4_000_000).read_to_end(&mut bytes).ok()?;
    if let Err(error) = std::str::from_utf8(&bytes) {
        if !cropped || error.error_len().is_some() { return None; }
        bytes.truncate(error.valid_up_to());
    }
    String::from_utf8(bytes).ok()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Text of all `<tag …>text</tag>` elements, one line per `block` element.
fn xml_texts(xml: &str, tag: &str, block: &str) -> Vec<String> {
    let text_re = Regex::new(&format!(r"<{tag}(?:\s[^>]*)?>([^<]*)</{tag}>")).unwrap();
    let mut lines = Vec::new();
    for part in xml.split(&format!("</{block}>")) {
        let line: String = text_re.captures_iter(part).map(|c| xml_unescape(&c[1])).collect::<Vec<_>>().join("");
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

pub fn office_text(path: &Path, ext: &str) -> Result<(Option<String>, Vec<String>)> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).context("not an Office document")?;
    let title = read_zip_entry(&mut zip, "docProps/core.xml")
        .and_then(|x| Regex::new(r"<dc:title>([^<]*)</dc:title>").unwrap().captures(&x).map(|c| xml_unescape(&c[1])));
    let mut lines = Vec::new();
    match ext {
        "docx" => {
            if let Some(x) = read_zip_entry(&mut zip, "word/document.xml") {
                lines = xml_texts(&x, "w:t", "w:p");
            }
        }
        "pptx" => {
            let mut slides: Vec<(usize, String)> = (0..zip.len())
                .filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string()))
                .filter_map(|n| {
                    let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse().ok()?;
                    Some((num, n))
                })
                .collect();
            slides.sort();
            for (_, name) in slides.into_iter().take(12) {
                if let Some(x) = read_zip_entry(&mut zip, &name) {
                    lines.extend(xml_texts(&x, "a:t", "a:p"));
                }
            }
        }
        "xlsx" => {
            if let Some(x) = read_zip_entry(&mut zip, "xl/workbook.xml") {
                let re = Regex::new(r#"<sheet [^>]*name="([^"]*)""#).unwrap();
                let names: Vec<String> = re.captures_iter(&x).map(|c| xml_unescape(&c[1])).collect();
                if !names.is_empty() {
                    lines.push(names.join(" / "));
                }
            }
            if let Some(x) = read_zip_entry(&mut zip, "xl/sharedStrings.xml") {
                lines.extend(xml_texts(&x, "t", "si").into_iter().take(80));
            }
        }
        _ => {}
    }
    let mut total = 0;
    lines.retain(|l| {
        total += l.chars().count();
        total <= 3000
    });
    Ok((title, lines))
}

// ---------------------------------------------------------------- audio

pub struct AudioInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    /// base64 16 kHz mono WAV clips for the audio-capable naming model
    pub clips: Vec<String>,
}

pub fn audio(path: &Path, dir: &Path, want_clips: bool) -> AudioInfo {
    let (title, artist) = audio_tags(path);
    // Spotlight reports the file name as the title of untagged recordings ("新規録音 3.m4a"),
    // and recorders tag their own generic names: neither says what the recording is.
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let title = title.filter(|t| {
        let t = t.trim();
        let stem = Path::new(t).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        t.to_lowercase() != file_name
            && stem.to_lowercase() != crate::fsutil::stem_of(path).to_lowercase()
            && !crate::fsutil::is_generic_name(&stem)
    });
    let title = title.and_then(clean_title);
    let clips = if want_clips && title.is_none() { audio_clips(path, dir) } else { vec![] };
    AudioInfo { title, artist, clips }
}

fn audio_tags(path: &Path) -> (Option<String>, Option<String>) {
    let field = |o: &str, k: &str| -> Option<String> {
        o.lines().find_map(|l| l.strip_prefix(&format!("TAG:{k}=")).or_else(|| l.strip_prefix(&format!("{k}="))))
            .map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    };
    // Embedded tags (ID3, MP4, Vorbis, FLAC, RIFF…), read directly: no FFmpeg needed.
    {
        use lofty::file::TaggedFileExt;
        use lofty::tag::Accessor;
        if let Ok(f) = lofty::read_from_path(path) {
            if let Some(tag) = f.primary_tag().or_else(|| f.first_tag()) {
                let clean = |v: Option<std::borrow::Cow<'_, str>>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
                let (title, artist) = (clean(tag.title()), clean(tag.artist()));
                if title.is_some() || artist.is_some() {
                    return (title, artist);
                }
            }
        }
    }
    if crate::media::has_tool("ffprobe") {
        if let Ok(o) = crate::platform::command("ffprobe")
            .args(["-v", "error", "-show_entries", "format_tags=title,artist", "-of", "default=nw=1"])
            .arg(path)
            .output()
        {
            let s = String::from_utf8_lossy(&o.stdout).to_string();
            return (field(&s, "title"), field(&s, "artist"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let md = |name: &str| -> Option<String> {
            let o = crate::platform::command("/usr/bin/mdls").args(["-raw", "-name", name]).arg(path).output().ok()?;
            let s = String::from_utf8_lossy(&o.stdout).trim().trim_matches(|c| c == '"' || c == '(' || c == ')').trim().to_string();
            (!s.is_empty() && s != "null").then_some(s)
        };
        return (md("kMDItemTitle"), md("kMDItemAuthors").map(|a| a.trim_matches(|c: char| c == '"' || c.is_whitespace()).to_string()));
    }
    #[allow(unreachable_code)]
    (None, None)
}

fn audio_duration(path: &Path) -> Option<f64> {
    crate::media::video_duration(path).or_else(|| {
        #[cfg(target_os = "macos")]
        {
            let o = crate::platform::command("/usr/bin/afinfo").arg(path).output().ok()?;
            let s = String::from_utf8_lossy(&o.stdout);
            return s.lines().find_map(|l| l.trim().strip_prefix("estimated duration:")?.split_whitespace().next()?.parse().ok());
        }
        #[allow(unreachable_code)]
        None
    })
}

/// Two short clips: near the start (after any intro silence) and around 40 %.
fn audio_clips(path: &Path, dir: &Path) -> Vec<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let dur = audio_duration(path).filter(|d| d.is_finite() && *d > 0.0).unwrap_or(10.0);
    let windows: Vec<(f64, f64)> = if dur <= 16.0 {
        vec![(0.0, dur)]
    } else {
        vec![(dur.min(60.0) * 0.05, 8.0), ((dur * 0.4).min(dur - 8.0), 8.0)]
    };
    let full = dir.join("audio_full.wav");
    let have_ffmpeg = crate::media::has_tool("ffmpeg");
    // Without FFmpeg, macOS can still decode everything Core Audio knows (afconvert).
    #[cfg(target_os = "macos")]
    if !have_ffmpeg {
        let ok = crate::platform::command("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(path)
            .arg(&full)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return vec![];
        }
    }
    windows
        .into_iter()
        .enumerate()
        .filter_map(|(i, (start, len))| {
            let out = dir.join(format!("clip_{i}.wav"));
            let src: &Path = if have_ffmpeg { path } else { &full };
            if !have_ffmpeg && !src.exists() {
                return None;
            }
            let st = crate::platform::command("ffmpeg")
                .args(["-v", "error", "-nostdin", "-ss", &format!("{start:.2}"), "-i"])
                .arg(src)
                .args(["-vn", "-t", &format!("{len:.2}"), "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-y"])
                .arg(&out)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let bytes = if st.is_ok_and(|s| s.success()) {
                std::fs::read(&out).ok()?
            } else if !have_ffmpeg {
                cut_wav(&std::fs::read(src).ok()?, start, len)?
            } else {
                return None;
            };
            crate::video::audible_wav(&bytes).then(|| STANDARD.encode(bytes))
        })
        .collect()
}

/// Cut [start, start+len) seconds out of a 16 kHz mono 16-bit WAV (afconvert output).
pub(crate) fn cut_wav(wav: &[u8], start: f64, len: f64) -> Option<Vec<u8>> {
    let data = crate::video::wav_data(wav)?;
    let bps = 16000 * 2;
    let a = ((start * bps as f64) as usize).min(data.len()) & !1;
    let b = a.saturating_add((len * bps as f64) as usize).min(data.len()) & !1;
    let pcm = &data[a..b];
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&(bps as u32).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_and_titles() {
        assert!(is_protected(Path::new("a/data.jsonl")));
        assert!(is_protected(Path::new("config.YAML")));
        assert!(!is_protected(Path::new("scan.pdf")));
        assert_eq!(clean_title("Microsoft Word - 2026年度 事業計画".into()).as_deref(), Some("2026年度 事業計画"));
        assert_eq!(clean_title("Untitled".into()), None);
        assert_eq!(clean_title("report_final.docx".into()), None);
        assert_eq!(find_pdf_title(b"<< /Title (Quarterly Report) /Author (x) >>").as_deref(), Some("Quarterly Report"));
        // UTF-16BE hex: "請求書"
        assert_eq!(find_pdf_title(b"/Title <FEFF8ACB6C4266F8>").as_deref(), Some("請求書"));
    }

    #[test]
    fn pdf_title_from_file_prefers_tail_and_falls_back_to_head() {
        use std::io::Write;

        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"/Title (Head title)").unwrap();
        file.as_file().set_len(1024 * 1024).unwrap();
        assert_eq!(pdf_title_from_file(file.path()).as_deref(), Some("Head title"));

        file.seek(SeekFrom::End(-64)).unwrap();
        file.write_all(b"/Title (Tail title)").unwrap();
        assert_eq!(pdf_title_from_file(file.path()).as_deref(), Some("Tail title"));
    }

    #[test]
    fn docx_text() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Document1.docx");
        let f = std::fs::File::create(&p).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let o = zip::write::SimpleFileOptions::default();
        use std::io::Write;
        z.start_file("docProps/core.xml", o).unwrap();
        z.write_all(b"<cp:coreProperties><dc:title>Untitled</dc:title></cp:coreProperties>").unwrap();
        z.start_file("word/document.xml", o).unwrap();
        z.write_all("<w:body><w:p><w:r><w:t>議事録</w:t></w:r><w:r><w:t xml:space=\"preserve\"> 新製品 &amp; 価格</w:t></w:r></w:p><w:p><w:r><w:t>参加者：田中</w:t></w:r></w:p></w:body>".as_bytes()).unwrap();
        z.finish().unwrap();
        let (title, lines) = office_text(&p, "docx").unwrap();
        assert_eq!(title.as_deref(), Some("Untitled"));
        assert_eq!(lines, vec!["議事録 新製品 & 価格".to_string(), "参加者：田中".to_string()]);
        assert!(is_document(&p));
    }

    #[test]
    fn wav_cut() {
        let mut wav = cut_wav(&{
            let mut w = b"RIFF\0\0\0\0WAVEdata".to_vec();
            w.extend_from_slice(&(64000u32).to_le_bytes());
            w.extend(std::iter::repeat_n(7u8, 64000));
            w
        }, 0.5, 1.0).unwrap();
        assert_eq!(wav.len(), 44 + 32000);
        wav.truncate(4);
        assert_eq!(&wav, b"RIFF");
    }
}
