//! PP-DocLayoutV4 document layout: 25 classes, a quadrilateral per region and the page's reading
//! order, from the official ONNX model, with the same pre- and post-processing as PaddleOCR.
//!
//! Vendored from the `pp-doclayoutv4` 0.1.0 crate (Apache-2.0, <https://github.com/omnidocai/PP-DocLayoutV4>);
//! the full licence is in `LICENSE-PP-DOCLAYOUTV4`. Changes from upstream: the CLI and file
//! loaders are dropped (the app hands in an already decoded RGB page), ONNX Runtime is loaded at
//! run time from the DLL the installer ships, and a DirectML session falls back to CPU with the
//! failure logged instead of aborting.
//!
//! The decode is kept line for line: score threshold, reading order from the relation and
//! successor logits (PaddleX's V4 decoding), rectangle NMS, the official drop of a page-sized
//! image box, sort by reading order, +0.5 px shift in the 800 x 800 frame, integer coordinates.

// The vendored decode is kept line for line; these lints flag its original style, not a defect.
#![allow(clippy::unnecessary_map_or, clippy::chunks_exact_to_as_chunks)]

pub mod post;
pub mod resize;

use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use image::RgbImage;
use ort::session::builder::{GraphOptimizationLevel, SessionBuilder};
use ort::session::Session as OrtSession;
use ort::value::Tensor;

pub use resize::S;

/// The model's classes, in the model's own order (index -> label).
pub const LABELS: [&str; 25] = [
    "abstract",
    "algorithm",
    "aside_text",
    "chart",
    "content",
    "display_formula",
    "doc_title",
    "figure_title",
    "footer",
    "footer_image",
    "footnote",
    "formula_number",
    "header",
    "header_image",
    "image",
    "inline_formula",
    "number",
    "paragraph_title",
    "reference",
    "reference_content",
    "seal",
    "table",
    "text",
    "vertical_text",
    "vision_footnote",
];

/// One region, in reading order.
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    /// 1, 2, ... in reading order
    pub read_index: usize,
    pub class: i64,
    pub class_name: &'static str,
    pub conf: f32,
    /// axis-aligned rectangle in page pixels: x1, y1, x2, y2
    pub bbox: [i64; 4],
    /// the model's four-point box, one decimal
    pub quad: [[f64; 2]; 4],
}

/// A decoded page: RGB, row-major, 3 bytes a pixel.
pub struct Page {
    pub rgb: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// Which execution provider the session actually uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    DirectMl,
    Cpu,
}

impl Device {
    pub fn as_str(self) -> &'static str {
        match self {
            Device::DirectMl => "directml",
            Device::Cpu => "cpu",
        }
    }
}

/// ONNX Runtime is initialised once per process: every session after the first reuses the loaded
/// DLL. The result is kept so a failed init is reported the same way on every call (never silently
/// retried into a different DLL).
static ORT_INIT: OnceLock<std::result::Result<(), String>> = OnceLock::new();

fn init_ort(dll: &Path) -> Result<()> {
    let r = ORT_INIT.get_or_init(|| {
        ort::init_from(dll.display().to_string())
            .with_name("winseek-layout")
            .commit()
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
    match r {
        Ok(()) => Ok(()),
        Err(e) => Err(anyhow::anyhow!(
            "ONNX Runtime could not be loaded from {}: {e}",
            dll.display()
        )),
    }
}

/// The ONNX model in an ONNX Runtime session.
pub struct Session {
    session: OrtSession,
    device: Device,
}

fn builder(threads: usize) -> Result<SessionBuilder> {
    let mut b = OrtSession::builder()
        .map_err(|e| anyhow::anyhow!("ONNX Runtime init: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| anyhow::anyhow!("ONNX Runtime optimisation level: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow::anyhow!("ONNX Runtime threads: {e}"))?;
    if threads > 0 {
        b = b
            .with_intra_threads(threads)
            .map_err(|e| anyhow::anyhow!("ONNX Runtime threads: {e}"))?;
    }
    Ok(b)
}

fn build(path: &Path, threads: usize, device: Device) -> Result<OrtSession> {
    let b = builder(threads)?;
    let b = match device {
        Device::Cpu => b,
        Device::DirectMl => b
            .with_execution_providers([
                ort::execution_providers::DirectMLExecutionProvider::default()
                    .build()
                    .error_on_failure(),
            ])
            .map_err(|e| anyhow::anyhow!("DirectML execution provider: {e}"))?,
    };
    b.commit_from_file(path)
        .with_context(|| format!("cannot load the layout model {}", path.display()))
}

impl Session {
    /// Load the model. `use_gpu`: try DirectML first; when the provider cannot be created the
    /// reason is logged and the session runs on CPU (the caller gets [`Device::Cpu`]).
    pub fn new(onnx: &Path, ort_dll: &Path, use_gpu: bool) -> Result<Self> {
        init_ort(ort_dll)?;
        if use_gpu {
            match build(onnx, 0, Device::DirectMl) {
                Ok(session) => {
                    eprintln!(
                        "winseek: layout: DirectML session on {} (ONNX Runtime {})",
                        onnx.display(),
                        ort_dll.display()
                    );
                    return Ok(Session {
                        session,
                        device: Device::DirectMl,
                    });
                }
                Err(e) => eprintln!(
                    "winseek: layout: DirectML unavailable ({e}); falling back to the CPU"
                ),
            }
        }
        let session = build(onnx, 0, Device::Cpu)?;
        eprintln!(
            "winseek: layout: CPU session on {} (ONNX Runtime {})",
            onnx.display(),
            ort_dll.display()
        );
        Ok(Session {
            session,
            device: Device::Cpu,
        })
    }

    pub fn device(&self) -> Device {
        self.device
    }

    /// Regions of one page above `conf`, in reading order.
    pub fn detect(&mut self, page: &RgbImage, conf: f32) -> Result<Vec<Detection>> {
        let (w, h) = page.dimensions();
        let x = resize::to_tensor(&resize::resize_rgb(page.as_raw(), h as usize, w as usize));
        let s = S as f32;
        let image = Tensor::from_array(([1usize, 3, S, S], x))?;
        let im_shape = Tensor::from_array(([1usize, 2], vec![s, s]))?;
        let scale = vec![(S as f64 / h as f64) as f32, (S as f64 / w as f64) as f32];
        let scale_factor = Tensor::from_array(([1usize, 2], scale))?;
        let out = self.session.run(
            ort::inputs!["image" => image, "im_shape" => im_shape, "scale_factor" => scale_factor],
        )?;
        if out.len() < 5 {
            anyhow::bail!(
                "the layout model has {} outputs, expected at least 5",
                out.len()
            );
        }
        let raw = post::RawOutputs {
            det: out[0].try_extract_tensor::<f32>()?.1.to_vec(),
            num: out[1].try_extract_tensor::<i32>()?.1.to_vec(),
            qi: out[2].try_extract_tensor::<i64>()?.1.to_vec(),
            rel: out[3].try_extract_tensor::<f32>()?.1.to_vec(),
            roor: out[4].try_extract_tensor::<f32>()?.1.to_vec(),
        };
        Ok(post::postprocess(&raw, h as usize, w as usize, conf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Raw outputs for `rows` regions with no reading-order edges (input order kept).
    fn raw(rows: &[(i64, f32, [f32; 8])]) -> post::RawOutputs {
        let q = 300;
        let n = rows.len();
        let mut det = Vec::new();
        let mut qi = vec![-1i64; q];
        for (i, (class, score, quad)) in rows.iter().enumerate() {
            det.push(*class as f32);
            det.push(*score);
            det.extend_from_slice(quad);
            qi[i] = i as i64;
        }
        let mut rel = vec![0f32; q * q];
        for i in 0..n {
            for j in 0..n {
                if i < j {
                    // every earlier region precedes every later one
                    rel[i * q + j] = 5.0;
                }
            }
        }
        post::RawOutputs {
            det,
            num: vec![n as i32],
            qi,
            rel,
            roor: vec![0f32; q * q],
        }
    }

    #[test]
    fn labels_are_25_and_unique() {
        assert_eq!(LABELS.len(), 25);
        let mut v: Vec<&str> = LABELS.to_vec();
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), 25);
    }

    #[test]
    fn quads_become_axis_aligned_boxes_clamped_to_the_page() {
        // Quads arrive in source pixels; the +0.5 model-frame shift is scaled into them.
        let rows = [(
            22,
            0.9,
            [50.0, 50.0, 100.0, 50.0, 100.0, 100.0, 50.0, 100.0],
        )];
        let r = raw(&rows);
        let d = post::postprocess(&r, 200, 400, 0.5);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].class_name, "text");
        assert_eq!(d[0].bbox, [50, 50, 100, 100]);
        // a quad partly outside the page is clamped
        let rows = [(
            22,
            0.9,
            [-20.0, -20.0, 80.0, -20.0, 80.0, 80.0, -20.0, 80.0],
        )];
        let d = post::postprocess(&raw(&rows), 200, 400, 0.5);
        assert_eq!(d[0].bbox, [0, 0, 80, 80]);
    }

    #[test]
    fn reading_order_puts_a_successor_first() {
        // region 1 is below region 0 on the page, but the successor edge says 1 -> 0
        let rows = [
            (22, 0.9, [0.0, 0.0, 0.0, 0.0, 100.0, 0.0, 100.0, 100.0]),
            (
                22,
                0.9,
                [0.0, 200.0, 0.0, 200.0, 100.0, 200.0, 100.0, 300.0],
            ),
        ];
        let mut r = raw(&rows);
        let q = 300;
        r.roor[1] = 3.0; // query 0 -> query 1
        r.roor[q] = 4.0; // query 1 -> query 0 wins
        let d = post::postprocess(&r, 2000, 2000, 0.5);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].read_index, 1);
        assert!(
            d[0].bbox[1] > d[1].bbox[1],
            "the lower region is read first: {d:?}"
        );
        assert_eq!(d[1].read_index, 2);
    }

    #[test]
    fn a_page_sized_image_box_is_dropped() {
        let rows = [
            (
                14,
                0.95,
                [
                    -1000.0, -1000.0, 1000.0, -1000.0, 1000.0, 1000.0, -1000.0, 1000.0,
                ],
            ),
            (22, 0.9, [0.0, 0.0, 0.0, 0.0, 50.0, 0.0, 50.0, 50.0]),
        ];
        let r = raw(&rows);
        let d = post::postprocess(&r, 1000, 1000, 0.5);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].class_name, "text");
    }

    #[test]
    fn empty_outputs_give_no_regions() {
        let r = raw(&[]);
        assert!(post::postprocess(&r, 100, 100, 0.5).is_empty());
    }

    #[test]
    fn low_scores_and_negative_classes_are_skipped() {
        let rows = [
            (2, 0.4, [0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 10.0, 10.0]),
            (-1, 0.9, [0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 10.0, 10.0]),
        ];
        assert!(post::postprocess(&raw(&rows), 100, 100, 0.5).is_empty());
    }
}
