//! Media probing, thumbnails, video frame extraction (ffmpeg, OS fallback),
//! capture dates and content hashing.
use anyhow::{bail, Context, Result};
use base64::Engine;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Document,
    Other,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
            Kind::Document => "document",
            Kind::Other => "other",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Detected {
    pub kind: Kind,
    pub mime: Option<String>,
    /// Canonical extension of the real content (e.g. "png").
    pub ext: Option<String>,
}

pub fn read_head(path: &Path, n: usize) -> Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; n];
    let mut read = 0;
    while read < n {
        let k = f.read(&mut buf[read..])?;
        if k == 0 {
            break;
        }
        read += k;
    }
    buf.truncate(read);
    Ok(buf)
}

/// Detect the real file type from magic bytes (not the extension).
pub fn detect(path: &Path) -> Result<Detected> {
    let head = read_head(path, 8192)?;
    Ok(detect_bytes(&head))
}

pub fn detect_bytes(head: &[u8]) -> Detected {
    match infer::get(head) {
        Some(t) => {
            let mime = t.mime_type().to_string();
            let kind = match t.matcher_type() {
                infer::MatcherType::Image => Kind::Image,
                infer::MatcherType::Video => Kind::Video,
                infer::MatcherType::Audio => Kind::Audio,
                _ => Kind::Other,
            };
            // QuickTime `ftyp qt  ` is reported as video/quicktime; m4a as audio/m4a — fine.
            Detected {
                kind,
                ext: Some(t.extension().to_string()),
                mime: Some(mime),
            }
        }
        None => Detected {
            kind: Kind::Other,
            mime: None,
            ext: None,
        },
    }
}

pub fn has_tool(name: &str) -> bool {
    crate::platform::has_tool(name)
}

fn run_quiet(cmd: &mut Command) -> Result<()> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("spawn {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!(
            "{:?} failed: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// JPEG thumbnail with the longest side <= `max`.
pub fn thumbnail(src: &Path, max: u32, out: &Path) -> Result<()> {
    crate::platform::thumbnail(src, max, out)
}

pub fn video_duration(src: &Path) -> Option<f64> {
    let o = crate::platform::command("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(src)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

/// Extract `n` evenly spaced frames as JPEGs into `dir`.
pub fn video_frames(src: &Path, n: usize, max: u32, dir: &Path) -> Result<Vec<PathBuf>> {
    let n = n.max(1);
    let mut frames = Vec::new();
    if has_tool("ffmpeg") {
        let dur = video_duration(src).unwrap_or(0.0);
        for i in 0..n {
            let t = if dur > 0.0 {
                dur * (i as f64 + 0.5) / n as f64
            } else {
                i as f64
            };
            let out = dir.join(format!("frame_{i:02}.jpg"));
            let scale = format!("scale='min({max},iw)':-2");
            let r = run_quiet(
                crate::platform::command("ffmpeg")
                    .args(["-v", "error", "-nostdin", "-ss"])
                    .arg(format!("{t:.3}"))
                    .arg("-i")
                    .arg(src)
                    .args(["-frames:v", "1", "-vf", &scale, "-q:v", "4", "-y"])
                    .arg(&out),
            );
            if r.is_ok() && out.exists() {
                frames.push(out);
            }
            if dur <= 0.0 && frames.is_empty() {
                break;
            }
        }
    }
    if frames.is_empty() {
        // Fallback: the OS decoder (QuickLook poster frame / Media Foundation).
        if let Some(p) = crate::platform::poster_frame(src, max, dir)? {
            frames.push(p);
        }
    }
    if frames.is_empty() {
        bail!("could not extract video frames (install ffmpeg for multi-frame analysis)");
    }
    Ok(frames)
}

pub fn data_url_jpeg(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// Capture date (YYYY-MM-DD, local time): OS metadata / EXIF, else file birth time.
pub fn capture_date(path: &Path) -> Option<String> {
    use chrono::{DateTime, Local};
    if let Some(d) = crate::platform::capture_date_native(path).or_else(|| crate::imaging::exif_date(path)) {
        return Some(d);
    }
    let meta = std::fs::metadata(path).ok()?;
    let t = meta.created().or_else(|_| meta.modified()).ok()?;
    let dt: DateTime<Local> = t.into();
    Some(dt.format("%Y-%m-%d").to_string())
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(File::open(path)?)?;
    Ok(h.finalize().to_hex()[..32].to_string())
}
