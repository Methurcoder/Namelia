//! On-device OCR: Apple Vision on macOS, Windows.Media.Ocr on Windows (Japanese + English).
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;
#[cfg(target_os = "macos")]
use anyhow::anyhow;
#[cfg(target_os = "macos")]
use objc2::{rc::autoreleasepool, AnyThread};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
#[cfg(target_os = "macos")]
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub conf: f32,
    /// Normalised bounding-box height (0..1) — a proxy for font size.
    pub height: f32,
    /// Normalised top coordinate (0 = top of image).
    pub top: f32,
    /// Normalised horizontal centre (0 = left edge of image).
    pub center_x: f32,
}

#[cfg(windows)]
pub fn recognize(path: &Path) -> Result<Vec<OcrLine>> {
    crate::platform::ocr(path)
}

#[cfg(windows)]
pub fn recognize_video(path: &Path, _correction: bool) -> Result<Vec<OcrLine>> {
    recognize(path)
}

#[cfg(windows)]
pub fn recognize_for_image_naming(path: &Path, thumbnail: &Path) -> Result<Vec<OcrLine>> {
    recognize(path).or_else(|_| recognize(thumbnail))
}

#[cfg(target_os = "macos")]
#[path = "ocr_fallback_macos.rs"]
mod fallback;

/// Prefer full Vision OCR, with an independent CPU route when Vision needs to compile its models.
#[cfg(target_os = "macos")]
pub fn recognize_for_image_naming(path: &Path, thumbnail: &Path) -> Result<Vec<OcrLine>> {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    let Some(backup) = fallback::executable() else {
        return recognize(path).or_else(|_| recognize(thumbnail));
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    let original = path.to_owned();
    let thumbnail = thumbnail.to_owned();
    let vision = start_naming_vision(move || {
        recognize(&original).or_else(|_| recognize(&thumbnail))
    });
    if let Some(vision) = vision.as_ref() {
        if let Ok(Ok(lines)) = vision.recv_timeout(Duration::from_millis(240)) {
            return Ok(lines);
        }
    }
    let backup = fallback::recognize(&backup, path, deadline);
    if let Some(vision) = vision {
        if let Ok(Ok(lines)) = vision.try_recv() {
            return Ok(lines);
        }
        if backup.is_err() {
            return match vision.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(lines) => lines,
                Err(RecvTimeoutError::Disconnected) => backup,
                Err(RecvTimeoutError::Timeout) => Err(anyhow!("Vision OCR did not finish within the naming budget")),
            };
        }
    }
    if backup.is_ok() {
        eprintln!("Used CPU OCR while waiting for Vision: {}", path.display());
    }
    backup
}

#[cfg(target_os = "macos")]
fn start_naming_vision(work: impl FnOnce() -> Result<Vec<OcrLine>> + Send + 'static)
    -> Option<std::sync::mpsc::Receiver<Result<Vec<OcrLine>>>>
{
    use std::sync::{mpsc, Mutex};

    // A timed-out Vision call can still run. Limit outstanding workers even during bulk naming.
    static WORKERS: Mutex<usize> = Mutex::new(0);
    const MAX_WORKERS: usize = 4;
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            *WORKERS.lock().unwrap() -= 1;
        }
    }
    let slot = {
        let mut active = WORKERS.lock().unwrap();
        if *active >= MAX_WORKERS {
            return None;
        }
        *active += 1;
        Slot
    };
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new().name("image-ocr".into()).spawn(move || {
        let _slot = slot;
        let _ = tx.send(work());
    }).ok()?;
    Some(rx)
}

#[cfg(target_os = "macos")]
pub fn recognize(path: &Path) -> Result<Vec<OcrLine>> {
    recognize_with_options(path, true, false)
}

#[cfg(target_os = "macos")]
pub fn recognize_video(path: &Path, correction: bool) -> Result<Vec<OcrLine>> {
    // Vision’s accelerated text recognizer can fail when several video frames arrive together.
    recognize_with_options(path, correction, true)
}

#[cfg(target_os = "macos")]
fn recognize_with_options(path: &Path, correction: bool, cpu_only: bool) -> Result<Vec<OcrLine>> {
    // Vision occasionally fails while (re)loading its models or under concurrent load; retry on CPU.
    match autoreleasepool(|_| unsafe { recognize_inner(path, correction, cpu_only) }) {
        Ok(v) => Ok(v),
        Err(e) => {
            eprintln!("OCR retry ({}): {e:#}", path.display());
            std::thread::sleep(std::time::Duration::from_millis(300));
            autoreleasepool(|_| unsafe { recognize_inner(path, correction, true) })
        }
    }
}

#[cfg(target_os = "macos")]
unsafe fn recognize_inner(path: &Path, correction: bool, cpu_only: bool) -> Result<Vec<OcrLine>> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let opts = NSDictionary::new();
    let handler =
        VNImageRequestHandler::initWithURL_options(VNImageRequestHandler::alloc(), &url, &opts);
    let req = VNRecognizeTextRequest::new();
    req.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    req.setUsesLanguageCorrection(correction);
    #[allow(deprecated)] // Supported by the minimum macOS version.
    {
        let base: &VNRequest = &req;
        base.setUsesCPUOnly(cpu_only);
    }
    let langs = NSArray::from_retained_slice(&[
        NSString::from_str("ja-JP"),
        NSString::from_str("en-US"),
    ]);
    req.setRecognitionLanguages(&langs);
    let base: &VNRequest = &req;
    let reqs = NSArray::from_slice(&[base]);
    handler
        .performRequests_error(&reqs)
        .map_err(|e| anyhow!("Vision OCR failed: {}", e.localizedDescription()))?;

    let mut out = Vec::new();
    if let Some(results) = req.results() {
        for obs in results.iter() {
            let cands = obs.topCandidates(1);
            if let Some(c) = cands.firstObject() {
                let text = c.string().to_string();
                if text.trim().is_empty() {
                    continue;
                }
                let bb = obs.boundingBox();
                out.push(OcrLine {
                    text,
                    conf: c.confidence(),
                    height: bb.size.height as f32,
                    top: (1.0 - bb.origin.y - bb.size.height) as f32,
                    center_x: (bb.origin.x + bb.size.width / 2.0) as f32,
                });
            }
        }
    }
    Ok(out)
}
