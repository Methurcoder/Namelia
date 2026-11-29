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

#[cfg(target_os = "macos")]
pub fn recognize(path: &Path) -> Result<Vec<OcrLine>> {
    // Vision occasionally fails while (re)loading its models; retry once.
    match autoreleasepool(|_| unsafe { recognize_inner(path) }) {
        Ok(v) => Ok(v),
        Err(e) => {
            eprintln!("OCR retry ({}): {e:#}", path.display());
            std::thread::sleep(std::time::Duration::from_millis(300));
            autoreleasepool(|_| unsafe { recognize_inner(path) })
        }
    }
}

#[cfg(target_os = "macos")]
unsafe fn recognize_inner(path: &Path) -> Result<Vec<OcrLine>> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let opts = NSDictionary::new();
    let handler =
        VNImageRequestHandler::initWithURL_options(VNImageRequestHandler::alloc(), &url, &opts);
    let req = VNRecognizeTextRequest::new();
    req.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    req.setUsesLanguageCorrection(true);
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
