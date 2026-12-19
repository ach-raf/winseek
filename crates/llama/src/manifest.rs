//! Pinned manifest: llama.cpp build + model files.

use serde::{Deserialize, Serialize};

use crate::backend::Backend;
use crate::{Error, Result};

pub const DEFAULT_MANIFEST_JSON: &str = include_str!("../manifest.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub llama: LlamaManifest,
    /// Pinned pdfium runtime (PDF text extraction + page rendering).
    pub pdfium: PdfiumManifest,
    /// Pinned ffmpeg sidecar (audio / video decoding for Tier 1). Absent = media search is off.
    #[serde(default)]
    pub ffmpeg: Option<FfmpegManifest>,
    /// Pinned ONNX Runtime + DirectML DLLs for the layout model. Absent = the document parser
    /// cannot run (its layout stage needs them).
    #[serde(default)]
    pub onnxruntime: Option<OnnxRuntimeManifest>,
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlamaManifest {
    /// e.g. "b11279"
    pub build: String,
    pub assets: Vec<Asset>,
}

/// A pinned pdfium-binaries `.tgz` and the one member (the DLL) taken out of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfiumManifest {
    /// pdfium-binaries chromium build, e.g. "7881".
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Path of the DLL inside the archive, e.g. "bin/pdfium.dll".
    pub member: String,
}

impl PdfiumManifest {
    /// File name of the extracted DLL.
    pub fn dll_name(&self) -> &str {
        self.member.rsplit('/').next().unwrap_or(&self.member)
    }
}

/// A pinned ffmpeg Windows build (`.zip`) and the one member (`ffmpeg.exe`) taken out of it.
/// Only `ffmpeg.exe` is needed: durations come from the decoded PCM length, not from ffprobe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfmpegManifest {
    /// Release label, e.g. "7.1.1"; names the install directory.
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Path of `ffmpeg.exe` inside the archive, e.g. "ffmpeg-7.1.1-essentials_build/bin/ffmpeg.exe".
    pub member: String,
}

impl FfmpegManifest {
    /// File name of the extracted executable.
    pub fn exe_name(&self) -> &str {
        self.member.rsplit('/').next().unwrap_or(&self.member)
    }
}

/// The pinned ONNX Runtime build (and the DirectML runtime it loads) for the layout model.
/// Both are NuGet packages: the ORT package carries `onnxruntime.dll`, while `DirectML.dll`
/// lives in Microsoft.AI.DirectML's package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnnxRuntimeManifest {
    /// ONNX Runtime version, e.g. "1.22.0"; names the install directory and must match `ort`'s ABI.
    pub build: String,
    /// The Microsoft.ML.OnnxRuntime.DirectML `.nupkg`.
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Members taken out of the package, e.g. "runtimes/win-x64/native/onnxruntime.dll".
    pub members: Vec<String>,
    /// `DirectML.dll`: the ORT package does not carry it.
    #[serde(default)]
    pub directml: Option<DirectMlManifest>,
}

/// The Microsoft.AI.DirectML package and the one DLL taken out of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectMlManifest {
    /// Package version, e.g. "1.15.4".
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Path inside the package, e.g. "bin/x64-win/DirectML.dll".
    pub member: String,
}

impl DirectMlManifest {
    pub fn dll_name(&self) -> &str {
        self.member.rsplit('/').next().unwrap_or(&self.member)
    }
}

impl OnnxRuntimeManifest {
    /// `(member path, file name it is stored as)`.
    pub fn member_files(&self) -> Vec<(&str, &str)> {
        self.members
            .iter()
            .map(|m| (m.as_str(), m.rsplit('/').next().unwrap_or(m)))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub backend: Backend,
    pub url: String,
    pub sha256: String,
    /// Zip size in bytes (for the setup plan and progress totals); `None` when not pinned.
    #[serde(default)]
    pub size: Option<u64>,
    /// Additional zips extracted into the same dir (cudart for CUDA).
    #[serde(default)]
    pub extra: Vec<UrlHash>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UrlHash {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Model,
    Mmproj,
    /// The layout detector (PP-DocLayoutV4 ONNX): boxes, categories, reading order.
    Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProfile {
    Default,
    Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFile {
    pub role: ModelRole,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// File name to store it under, when the URL's last segment is not the name we want
    /// (the ONNX export downloads as `inference.onnx` and is stored as `PP-DocLayoutV4.onnx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Alternative download URLs (the pinned sha256 makes any mirror safe).
    #[serde(default)]
    pub mirrors: Vec<String>,
}

impl ModelFile {
    /// The pinned name, else the file name taken from the URL's last path segment.
    pub fn file_name(&self) -> &str {
        self.name
            .as_deref()
            .unwrap_or_else(|| self.url.rsplit('/').next().unwrap_or(&self.url))
    }

    /// `[url, mirrors...]`, each rewritten through `WINSEEK_HF_ENDPOINT` if set.
    pub fn urls(&self) -> Vec<String> {
        let ep = std::env::var("WINSEEK_HF_ENDPOINT").ok();
        self.urls_with(ep.as_deref())
    }

    /// Same as [`urls`](Self::urls) with an explicit endpoint (pure).
    pub fn urls_with(&self, endpoint: Option<&str>) -> Vec<String> {
        std::iter::once(&self.url)
            .chain(self.mirrors.iter())
            .map(|u| crate::fetch::rewrite_hf(u, endpoint))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub files: Vec<ModelFile>,
    pub profile: ModelProfile,
}

impl Manifest {
    pub fn parse(json: &str) -> Result<Manifest> {
        serde_json::from_str(json).map_err(|e| Error::Manifest(e.to_string()))
    }

    /// The manifest embedded in the crate.
    pub fn embedded() -> Manifest {
        Self::parse(DEFAULT_MANIFEST_JSON).expect("embedded manifest.json is valid")
    }

    pub fn asset(&self, backend: Backend) -> Option<&Asset> {
        self.llama.assets.iter().find(|a| a.backend == backend)
    }

    pub fn model(&self, id: &str, profile: ModelProfile) -> Option<&ModelEntry> {
        self.models
            .iter()
            .find(|m| m.id == id && m.profile == profile)
    }
}

/// True for the `TODO-pin-in-CI` placeholder or anything that is not 64 hex chars.
pub fn is_unpinned(sha256: &str) -> bool {
    !(sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_parses() {
        let m = Manifest::embedded();
        assert!(m.llama.build.starts_with('b'));
        for b in [Backend::Cuda12, Backend::Vulkan, Backend::Cpu] {
            let a = m.asset(b).unwrap();
            assert!(
                a.url.contains(&m.llama.build) && a.url.ends_with(".zip"),
                "{}",
                a.url
            );
        }
        assert_eq!(m.asset(Backend::Cuda12).unwrap().extra.len(), 1);
        for a in &m.llama.assets {
            assert!(a.size.is_some_and(|s| s > 0), "{} has no size", a.url);
            for e in &a.extra {
                assert!(e.size.is_some_and(|s| s > 0), "{} has no size", e.url);
            }
        }
        let p = m.model("paddleocr-vl-1.8", ModelProfile::Default).unwrap();
        assert_eq!(p.files.len(), 3);
        assert_eq!(p.files[0].role, ModelRole::Model);
        assert_eq!(p.files[0].file_name(), "PaddleOCR-VL-1.8-GGUF.gguf");
        assert_eq!(p.files[1].role, ModelRole::Mmproj);
        assert_eq!(p.files[1].file_name(), "PaddleOCR-VL-1.8-GGUF-mmproj.gguf");
        assert_eq!(p.files[2].role, ModelRole::Layout);
        assert_eq!(p.files[2].file_name(), "PP-DocLayoutV4.onnx");
        assert_eq!(
            p.files[2].sha256,
            "47e158c877ba082674a00463e01a52aa84917f3ba5a2c77731688c85eb4b6e75"
        );
        assert_eq!(p.files[2].size, 136_832_715);
        assert!(p.files.iter().all(|f| !is_unpinned(&f.sha256)));
        assert!(
            m.model("infinity-parser2-flash", ModelProfile::Default)
                .is_none(),
            "the old parser is replaced, not kept alongside"
        );
        assert!(m.model("paddleocr-vl-1.8", ModelProfile::Quality).is_none());
        assert!(m.model("embeddinggemma-2", ModelProfile::Default).is_some());
        assert!(m.model("nope", ModelProfile::Default).is_none());
    }

    #[test]
    fn onnxruntime_entry_is_pinned() {
        let m = Manifest::embedded();
        let o = m.onnxruntime.as_ref().expect("layout runtime in manifest");
        assert_eq!(o.build, "1.22.0");
        assert!(o.url.ends_with(".nupkg") && o.url.contains("onnxruntime.directml"));
        assert!(!is_unpinned(&o.sha256));
        assert_eq!(o.size, 17_898_472);
        assert_eq!(o.member_files()[0].1, "onnxruntime.dll");
        let d = o.directml.as_ref().expect("DirectML package in manifest");
        assert_eq!(d.build, "1.15.4");
        assert_eq!(d.dll_name(), "DirectML.dll");
        assert!(!is_unpinned(&d.sha256));
        // a manifest without the section stays valid (older stores / minimal test manifests)
        let j = r#"{"llama":{"build":"b1","assets":[]},"pdfium":{"build":"1","url":"u","sha256":"s","size":1,"member":"bin/pdfium.dll"},"models":[]}"#;
        assert!(Manifest::parse(j).unwrap().onnxruntime.is_none());
    }

    #[test]
    fn reranker_entry_is_pinned() {
        let m = Manifest::embedded();
        let e = m
            .model("qwen3-reranker-0.6b", ModelProfile::Default)
            .expect("reranker listed");
        assert_eq!(e.files.len(), 1);
        let f = &e.files[0];
        assert_eq!(f.role, ModelRole::Model);
        assert_eq!(f.file_name(), "Qwen3-Reranker-0.6B-Q6_K.gguf");
        assert_eq!(
            f.sha256,
            "5916ab2926388177a0a7b6eedfd909d214a29592ce35153a7d9ff86c08e4b99e"
        );
        assert!(!is_unpinned(&f.sha256));
        assert_eq!(f.size, 494_879_136);
        assert!(m
            .model("qwen3-reranker-0.6b", ModelProfile::Quality)
            .is_none());
    }

    #[test]
    fn pdfium_entry_is_pinned() {
        let p = Manifest::embedded().pdfium;
        assert_eq!(p.build, "7881");
        assert_eq!(
            p.url,
            "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/7881/pdfium-win-x64.tgz"
        );
        assert_eq!(
            p.sha256,
            "73cc0de638ac2095e7445bf56a38200a5b7c7ca0e9f4ba144598f2457377ac08"
        );
        assert!(!is_unpinned(&p.sha256));
        assert_eq!(
            (p.size, p.member.as_str(), p.dll_name()),
            (3_733_154, "bin/pdfium.dll", "pdfium.dll")
        );
    }

    #[test]
    fn ffmpeg_entry_is_optional_and_names_its_exe() {
        let m = Manifest::embedded();
        let f = m.ffmpeg.as_ref().expect("embedded manifest lists ffmpeg");
        assert_eq!(f.exe_name(), "ffmpeg.exe");
        assert!(
            f.url.ends_with(".zip") && f.member.ends_with("/ffmpeg.exe"),
            "{f:?}"
        );
        // the minimal manifest below has none
        let j = r#"{"llama":{"build":"b1","assets":[]},"pdfium":{"build":"1","url":"u","sha256":"s","size":1,"member":"m"},"models":[]}"#;
        assert!(Manifest::parse(j).unwrap().ffmpeg.is_none());
    }

    #[test]
    fn parse_minimal_and_reject_bad() {
        let j = r#"{"llama":{"build":"b1","assets":[{"backend":"cpu","url":"u","sha256":"s"}]},"pdfium":{"build":"1","url":"u","sha256":"s","size":1,"member":"bin/pdfium.dll"},"models":[]}"#;
        let m = Manifest::parse(j).unwrap();
        assert!(m.asset(Backend::Cpu).unwrap().extra.is_empty());
        assert!(Manifest::parse(r#"{"llama":{"build":"b1","assets":[{"backend":"tpu","url":"u","sha256":"s"}]},"pdfium":{"build":"1","url":"u","sha256":"s","size":1,"member":"m"},"models":[]}"#).is_err());
        assert!(Manifest::parse("{").is_err());
    }

    #[test]
    fn mirrors_optional_and_urls() {
        let m = Manifest::embedded();
        let f = &m
            .model("embeddinggemma-2", ModelProfile::Default)
            .unwrap()
            .files[0];
        assert!(f.mirrors.is_empty());
        assert_eq!(f.urls_with(None), vec![f.url.clone()]);
        let f2 = ModelFile {
            role: ModelRole::Model,
            url: "https://huggingface.co/a/b/resolve/main/x.gguf".into(),
            sha256: "s".into(),
            size: 1,
            name: None,
            mirrors: vec![
                "https://mirror.example/x.gguf".into(),
                "https://huggingface.co/c/x.gguf".into(),
            ],
        };
        assert_eq!(
            f2.urls_with(Some("https://hf-mirror.com/")),
            [
                "https://hf-mirror.com/a/b/resolve/main/x.gguf",
                "https://mirror.example/x.gguf",
                "https://hf-mirror.com/c/x.gguf"
            ]
        );
        let j: ModelFile = serde_json::from_str(
            r#"{"role":"model","url":"u","sha256":"s","size":1,"mirrors":["m"]}"#,
        )
        .unwrap();
        assert_eq!(j.mirrors, ["m"]);
        assert_eq!(j.name, None, "absent name = URL segment");
        let j: ModelFile = serde_json::from_str(
            r#"{"role":"layout","url":"https://x/inference.onnx","sha256":"s","size":1,"name":"PP-DocLayoutV4.onnx"}"#,
        )
        .unwrap();
        assert_eq!(j.role, ModelRole::Layout);
        assert_eq!(j.file_name(), "PP-DocLayoutV4.onnx");
    }

    #[test]
    fn unpinned_detection() {
        assert!(is_unpinned("TODO-pin-in-CI"));
        assert!(!is_unpinned(&"a".repeat(64)));
    }

    #[test]
    fn model_urls_are_commit_pinned() {
        // A moving `/resolve/main/` URL lets the upstream bytes change while the pinned sha256
        // stays put, which breaks downloads for new users after an upstream update.
        for entry in &Manifest::embedded().models {
            for f in &entry.files {
                for url in std::iter::once(&f.url).chain(&f.mirrors) {
                    if let Some((_, tail)) = url.split_once("/resolve/") {
                        let rev = tail.split('/').next().unwrap_or("");
                        assert!(
                            rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
                            "{} must be pinned to a commit, got {url}",
                            entry.id
                        );
                    }
                }
            }
        }
    }
}
