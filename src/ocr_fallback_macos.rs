use super::OcrLine;
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn executable() -> Option<PathBuf> {
    let path = crate::platform::exe_dir()?.join("ocr").join("namelia-ocr");
    path.is_file().then_some(path)
}

/// Run independent CPU OCR with the same deadline as the Vision request.
pub(super) fn recognize(binary: &Path, path: &Path, deadline: Instant) -> Result<Vec<OcrLine>> {
    if Instant::now() >= deadline {
        bail!("CPU OCR deadline elapsed");
    }
    let temp = tempfile::Builder::new().prefix("namelia-ocr-").tempdir()?;
    let output = temp.path().join("lines.tsv");
    let mut child = Command::new(binary).arg(path).arg(&output)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("CPU OCR tool exited with {status}");
            }
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("CPU OCR deadline elapsed");
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }

    let mut lines: Vec<_> = std::fs::read_to_string(output)?.lines().filter_map(parse_line).collect();
    lines.sort_by(|a, b| a.top.total_cmp(&b.top));
    Ok(lines)
}

fn parse_line(line: &str) -> Option<OcrLine> {
    let mut fields = line.splitn(5, '\t');
    let conf = fields.next()?.parse::<f32>().ok()?;
    let height = fields.next()?.parse::<f32>().ok()?;
    let top = fields.next()?.parse::<f32>().ok()?;
    let center_x = fields.next()?.parse::<f32>().ok()?;
    let text = fields.next()?.trim();
    if !(0.70..=1.0).contains(&conf) || text.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return None;
    }
    Some(OcrLine { text: text.to_owned(), conf, height, top, center_x })
}
