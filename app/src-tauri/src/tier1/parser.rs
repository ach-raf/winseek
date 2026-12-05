//! The document parser behind Tier 1: a trait, plus the real implementation that runs one
//! `llama-server` (`Role::Parser`) on demand.
//!
//! Two engines live here while the PaddleOCR-VL-1.8 replacement is gated: the old
//! Infinity-Parser2 one-shot `doc2json` request, and the two-stage pipeline (PP-DocLayoutV4
//! layout on ONNX Runtime, then one recogniser call per region). The manifest decides: an entry
//! with a `layout` file runs the two-stage path, otherwise the old request runs.
//!
//! The server is spawned on the first page, shares the GPU with the embedding index server through
//! [`GpuPhase`] (outside the Fast profile the two are never loaded together), is unloaded after 2
//! minutes idle (not in Fast) and immediately when indexing pauses.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use winseek_layout::Session as LayoutSession;
use winseek_llama::install::{resolve_exe, resolve_onnxruntime};
use winseek_llama::manifest::{ModelEntry, ModelRole};
use winseek_llama::parse::{
    assemble, max_tokens_for, prompt_for, RegionOutput, REGION_PROMPT_VERSION,
};
use winseek_llama::prep::{crop_rgb, decode_rgb, encode_jpeg, JPEG_QUALITY};
use winseek_llama::{
    detect_backend, fallback_chain, fallback_order, Backend, IdleReaper, LlamaServer, Manifest,
    ModelProfile, ParseClient, Parsed, Profile, Role, SpawnConfig,
};

use super::embedder::{models_dir, Embedder, PresentCache, RuntimeInfo};
use super::gpu_phase::{Gpu, GpuPhase};

pub const MODEL_ID: &str = "infinity-parser2-flash";
pub const IDLE_UNLOAD: Duration = Duration::from_secs(120);
/// A cold start loads about 1.3 GB of weights: give the server this long to become healthy.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(180);
/// Layout score threshold (the crate's default, and PaddleOCR's).
const LAYOUT_CONF: f32 = 0.5;
/// Regions smaller than this in either direction are not recognised (layout noise).
const MIN_REGION_PX: i64 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// llama.cpp build or the parser's model files are not on disk.
    ModelsMissing,
    /// The embedding index server holds the GPU: the caller releases it and retries.
    GpuBusy,
    /// The server answered but the output could not be used ("output is not JSON" and the
    /// like): a property of this page's answer, not of the server — worth a same-server retry.
    Output(String),
    /// Anything else (spawn failed, HTTP error): the server itself is in a bad state.
    Other(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::ModelsMissing => write!(f, "document parser not installed"),
            ParseError::GpuBusy => write!(f, "GPU is busy with the index model"),
            ParseError::Output(m) | ParseError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Model-output problems (`Error::Parse`) get their own variant so the parse pass can retry
/// them in place; transport/spawn failures stay `Other`.
fn classify(e: winseek_llama::Error) -> ParseError {
    match e {
        winseek_llama::Error::Parse(m) => ParseError::Output(m),
        other => ParseError::Other(other.to_string()),
    }
}

pub trait Parser {
    /// The model files and a llama build are on disk (cheap check, no spawning).
    fn present(&self) -> bool;
    /// Parse one page image (JPEG, long side 1024).
    fn parse(&mut self, jpeg: &[u8]) -> Result<Parsed, ParseError>;
    /// Parse several pages at once. Default: one after another. The real server decodes
    /// concurrent requests across its slots (`-np`), so pages go out in parallel.
    fn parse_batch(&mut self, jpegs: &[&[u8]]) -> Vec<Result<Parsed, ParseError>> {
        jpegs.iter().map(|j| self.parse(j)).collect()
    }
    /// Called periodically; the real impl unloads the server when idle.
    fn tick_idle(&mut self) {}
    /// Drop the server (pause, profile change, GPU wanted by the index model).
    fn unload(&mut self) {}
    /// Server state for the status page. Default: nothing running.
    fn runtime_info(&mut self) -> RuntimeInfo {
        RuntimeInfo::default()
    }
    /// The performance profile changed: unload and use the new one.
    fn set_profile(&mut self, _p: Profile) {}
}

/// Parse with GPU phasing: a `GpuBusy` answer makes the index server let go (`release_gpu`) and the
/// page is tried once more. The two locks are never held together.
pub fn parse_phased(
    parser: &Mutex<Box<dyn Parser + Send>>,
    embedder: &Mutex<Box<dyn Embedder + Send>>,
    jpeg: &[u8],
) -> Result<Parsed, ParseError> {
    let lock = |m: &Mutex<Box<dyn Parser + Send>>| -> Result<Parsed, ParseError> {
        m.lock().unwrap_or_else(|e| e.into_inner()).parse(jpeg)
    };
    match lock(parser) {
        Err(ParseError::GpuBusy) => {
            embedder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .release_gpu();
            lock(parser)
        }
        r => r,
    }
}

/// Model files of the default parser entry: `(model, mmproj)` paths under `models_dir`.
pub fn model_paths(manifest: &Manifest, models_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let entry: &ModelEntry = manifest.model(MODEL_ID, ModelProfile::Default)?;
    let file = |role: ModelRole| {
        entry
            .files
            .iter()
            .find(|f| f.role == role)
            .map(|f| models_dir.join(f.file_name()))
    };
    Some((file(ModelRole::Model)?, file(ModelRole::Mmproj)?))
}

/// The layout model of the default parser entry, when the manifest has one (two-stage engine).
pub fn layout_path(manifest: &Manifest, models_dir: &Path) -> Option<PathBuf> {
    let entry = manifest.model(MODEL_ID, ModelProfile::Default)?;
    entry
        .files
        .iter()
        .find(|f| f.role == ModelRole::Layout)
        .map(|f| models_dir.join(f.file_name()))
}

struct Running {
    // Field order: the client is dropped before the server process is killed.
    client: ParseClient,
    server: LlamaServer,
    /// The two-stage engine's layout session; `None` on the old one-shot engine.
    layout: Option<LayoutSession>,
}

pub struct LlamaParser {
    root: PathBuf,
    manifest: Manifest,
    profile: Profile,
    /// Shared with the embedder (same `Arc`), so the two phase each other.
    gpu: Arc<Mutex<GpuPhase>>,
    running: Option<Running>,
    reaper: IdleReaper,
    backend: Option<Backend>,
    present: PresentCache,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl LlamaParser {
    /// `root` is `%LOCALAPPDATA%\winseek`; `gpu` is the embedder's [`GpuPhase`].
    pub fn new(
        root: PathBuf,
        manifest: Manifest,
        profile: Profile,
        gpu: Arc<Mutex<GpuPhase>>,
    ) -> Self {
        LlamaParser {
            root,
            manifest,
            profile,
            gpu,
            running: None,
            reaper: IdleReaper::new(IDLE_UNLOAD),
            backend: None,
            present: PresentCache::default(),
        }
    }

    fn files_present(&self) -> bool {
        let dir = models_dir(&self.root);
        match model_paths(&self.manifest, &dir) {
            Some((m, p)) => {
                if !(m.is_file() && p.is_file()) {
                    return false;
                }
                // A manifest entry with a layout file is the two-stage engine: it also needs the
                // ONNX layout model and the ONNX Runtime DLLs.
                match layout_path(&self.manifest, &dir) {
                    Some(layout) => {
                        layout.is_file()
                            && resolve_onnxruntime(&self.root, &self.manifest).is_some()
                    }
                    None => true,
                }
            }
            None => false,
        }
    }

    fn any_exe(&self) -> bool {
        [Backend::Cuda12, Backend::Vulkan, Backend::Cpu]
            .into_iter()
            .any(|b| resolve_exe(&self.root, &self.manifest, b).is_some())
    }

    fn spawn(&mut self) -> Result<Running, ParseError> {
        if !self.files_present() || !self.any_exe() {
            self.present.forget(); // removed since the last look: ask the disk again next time
            return Err(ParseError::ModelsMissing);
        }
        let (model, mmproj) = model_paths(&self.manifest, &models_dir(&self.root))
            .ok_or(ParseError::ModelsMissing)?;
        let start = *self.backend.get_or_insert_with(|| detect_backend().backend);
        let (root, manifest) = (&self.root, &self.manifest);
        let cfg = SpawnConfig {
            role: Role::Parser,
            profile: self.profile,
            health_timeout: HEALTH_TIMEOUT,
            ..Default::default()
        };
        let (_, server) = fallback_chain(&fallback_order(start), |b| {
            let exe = resolve_exe(root, manifest, b).ok_or_else(|| {
                winseek_llama::Error::NotFound(format!("llama-server for {}", b.dir_name()))
            })?;
            LlamaServer::spawn_with(&exe, &model, Some(&mmproj), &[], &cfg)
        })
        .map_err(|e| ParseError::Other(e.to_string()))?;
        eprintln!(
            "winseek: parser server on port {} ({} slot(s), {})",
            server.port(),
            winseek_llama::server::parser_slots(self.profile),
            self.profile.as_str()
        );
        let layout = match layout_path(&self.manifest, &models_dir(&self.root)) {
            Some(onnx) => {
                let ort = resolve_onnxruntime(&self.root, &self.manifest)
                    .ok_or_else(|| ParseError::Other("ONNX Runtime is not installed".into()))?;
                // Low keeps every model off the GPU; the layout stage follows the profile.
                let session = LayoutSession::new(&onnx, &ort, self.profile != Profile::Low)
                    .map_err(|e| ParseError::Other(format!("layout model: {e}")))?;
                eprintln!(
                    "winseek: parser: layout stage on {} ({})",
                    session.device().as_str(),
                    onnx.file_name().unwrap_or_default().to_string_lossy()
                );
                Some(session)
            }
            None => None,
        };
        Ok(Running {
            client: ParseClient::new(&server.base_url(), server.api_key()),
            server,
            layout,
        })
    }

    /// Make sure a live server exists (loading it, behind the GPU phase gate, if needed).
    fn ensure(&mut self) -> Result<(), ParseError> {
        if let Some(r) = self.running.as_mut() {
            if r.server.is_running() {
                return Ok(());
            }
            self.unload(); // crashed: respawn
        }
        if lock(&self.gpu).begin(Gpu::Parser).is_some() {
            return Err(ParseError::GpuBusy);
        }
        match self.spawn() {
            Ok(r) => {
                self.running = Some(r);
                Ok(())
            }
            Err(e) => {
                lock(&self.gpu).end(Gpu::Parser);
                Err(e)
            }
        }
    }
}

impl Parser for LlamaParser {
    fn present(&self) -> bool {
        self.present
            .check(|| self.files_present() && self.any_exe())
    }

    fn parse(&mut self, jpeg: &[u8]) -> Result<Parsed, ParseError> {
        if !self.present() {
            return Err(ParseError::ModelsMissing);
        }
        self.ensure()?;
        self.reaper.touch();
        let r = {
            let run = self.running.as_mut().expect("started");
            match run.layout.as_mut() {
                Some(layout) => parse_region_page(
                    layout,
                    &run.client,
                    jpeg,
                    winseek_llama::server::parser_slots(self.profile) as usize,
                ),
                None => run.client.parse_image_jpeg(jpeg).map_err(classify),
            }
        };
        self.reaper.touch(); // a 2.5 s page must not count as idle time
        r
    }

    fn parse_batch(&mut self, jpegs: &[&[u8]]) -> Vec<Result<Parsed, ParseError>> {
        if jpegs.is_empty() {
            return vec![];
        }
        if let Err(e) = self.ensure() {
            let msg = e.to_string();
            return (0..jpegs.len())
                .map(|_| Err(ParseError::Other(msg.clone())))
                .collect();
        }
        self.reaper.touch();
        let two_stage = self.running.as_ref().is_some_and(|r| r.layout.is_some());
        if two_stage {
            // One page at a time: the region calls already fill the server's slots, and pages
            // would only queue behind each other.
            return jpegs.iter().map(|j| self.parse(j)).collect();
        }
        let out = self
            .running
            .as_ref()
            .expect("started")
            .client
            .parse_image_jpegs(jpegs);
        self.reaper.touch();
        out.into_iter().map(|r| r.map_err(classify)).collect()
    }

    fn tick_idle(&mut self) {
        // Fast keeps the server resident while the app is open (pause still unloads it).
        if self.profile != Profile::Fast && self.running.is_some() && self.reaper.should_reap() {
            self.unload();
        }
    }

    fn unload(&mut self) {
        if self.running.take().is_some() {
            lock(&self.gpu).end(Gpu::Parser);
        }
    }

    fn runtime_info(&mut self) -> RuntimeInfo {
        let idle = self.reaper.idle_for();
        let fast = self.profile == Profile::Fast;
        match self.running.as_mut() {
            Some(r) => {
                if r.server.is_running() {
                    RuntimeInfo {
                        running: true,
                        port: Some(r.server.port()),
                        unload_in_s: (!fast).then(|| IDLE_UNLOAD.saturating_sub(idle).as_secs()),
                    }
                } else {
                    RuntimeInfo::default()
                }
            }
            None => RuntimeInfo::default(),
        }
    }

    fn set_profile(&mut self, p: Profile) {
        self.unload();
        self.profile = p;
        *lock(&self.gpu) = GpuPhase::new(p);
    }
}

/// One page through the two-stage engine: decode once, layout, crop every region that has a
/// recognition prompt, recognise the crops across the server's slots, assemble a [`Parsed`].
/// A region that fails twice fails the page (`ParseError::Output`), so the parse pass retries it
/// with the existing in-place retry; figures get no call at all.
fn parse_region_page(
    layout: &mut LayoutSession,
    client: &ParseClient,
    jpeg: &[u8],
    slots: usize,
) -> Result<Parsed, ParseError> {
    let page = decode_rgb(jpeg).map_err(ParseError::Other)?;
    let (w, h) = page.dimensions();
    let dets = layout
        .detect(&page, LAYOUT_CONF)
        .map_err(|e| ParseError::Other(format!("layout: {e}")))?;
    let mut regions: Vec<RegionOutput> = Vec::with_capacity(dets.len());
    // For each region that gets a call: its index in `regions`, its prompt, and its JPEG.
    let mut call_index: Vec<usize> = Vec::new();
    let mut prompts: Vec<&'static str> = Vec::new();
    let mut crops: Vec<Vec<u8>> = Vec::new();
    for d in &dets {
        let label = d.class_name;
        let Some(prompt) = prompt_for(label) else {
            regions.push(RegionOutput {
                bbox_px: d.bbox,
                label,
                text: String::new(),
            });
            continue;
        };
        let [x1, y1, x2, y2] = d.bbox;
        if (x2 - x1) < MIN_REGION_PX || (y2 - y1) < MIN_REGION_PX {
            eprintln!("winseek: parser: skipping tiny {label} region {:?}", d.bbox);
            regions.push(RegionOutput {
                bbox_px: d.bbox,
                label,
                text: String::new(),
            });
            continue;
        }
        let crop = crop_rgb(&page, d.bbox);
        let encoded = encode_jpeg(&crop, JPEG_QUALITY).map_err(ParseError::Other)?;
        call_index.push(regions.len());
        prompts.push(prompt);
        crops.push(encoded);
        regions.push(RegionOutput {
            bbox_px: d.bbox,
            label,
            text: String::new(),
        });
    }
    let jobs: Vec<(&[u8], &str)> = crops
        .iter()
        .zip(prompts.iter())
        .map(|(c, p)| (c.as_slice(), *p))
        .collect();
    let results = client.recognize_regions(&jobs, slots);
    let mut failed: Vec<usize> = Vec::new();
    for (k, r) in results.into_iter().enumerate() {
        match r {
            Ok(text) => regions[call_index[k]].text = text,
            Err(e) => {
                eprintln!(
                    "winseek: parser: region {} of {} ({} {:?}) failed: {e}",
                    k + 1,
                    jobs.len(),
                    prompts[k],
                    regions[call_index[k]].bbox_px
                );
                failed.push(k);
            }
        }
    }
    // One retry per failed region; a second failure fails the page.
    for k in failed {
        match client.recognize_region(&crops[k], prompts[k], max_tokens_for(prompts[k])) {
            Ok(text) => regions[call_index[k]].text = text,
            Err(e) => {
                return Err(ParseError::Output(format!(
                    "region recognition failed twice ({}): {e}",
                    prompts[k]
                )))
            }
        }
    }
    let empty = regions
        .iter()
        .filter(|r| prompt_for(r.label).is_some() && r.text.trim().is_empty())
        .count();
    if empty > 0 {
        eprintln!(
            "winseek: parser: {} empty region(s) on a {w}x{h} page ({} region(s), {} calls)",
            empty,
            regions.len(),
            jobs.len()
        );
    }
    Ok(assemble(&regions, w, h, REGION_PROMPT_VERSION))
}

/// Parser stand-in for tests that do not touch parsing: never present.
#[cfg(test)]
pub struct NoParser;
#[cfg(test)]
impl Parser for NoParser {
    fn present(&self) -> bool {
        false
    }
    fn parse(&mut self, _: &[u8]) -> Result<Parsed, ParseError> {
        Err(ParseError::ModelsMissing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winseek_llama::Element;

    fn llama(root: &str) -> LlamaParser {
        let gpu = Arc::new(Mutex::new(GpuPhase::new(Profile::Balanced)));
        LlamaParser::new(
            PathBuf::from(root),
            Manifest::embedded(),
            Profile::Balanced,
            gpu,
        )
    }

    #[test]
    fn model_paths_use_manifest_file_names() {
        let (m, p) = model_paths(&Manifest::embedded(), Path::new(r"C:\m")).unwrap();
        assert_eq!(m, Path::new(r"C:\m\Infinity-Parser2-Flash.Q4_K_M.gguf"));
        assert_eq!(
            p,
            Path::new(r"C:\m\Infinity-Parser2-Flash.mmproj-q8_0.gguf")
        );
    }

    #[test]
    fn missing_files_report_models_missing_without_spawning() {
        let mut p = llama(r"C:\nonexistent-winseek-root");
        assert!(!p.present());
        assert_eq!(p.parse(&[1, 2, 3]).unwrap_err(), ParseError::ModelsMissing);
        assert_eq!(p.runtime_info(), RuntimeInfo::default());
    }

    #[test]
    fn present_files_without_llama_exe_still_missing() {
        let d = tempfile::tempdir().unwrap();
        let man = Manifest::embedded();
        let models = models_dir(d.path());
        std::fs::create_dir_all(&models).unwrap();
        let (m, p) = model_paths(&man, &models).unwrap();
        std::fs::write(m, b"x").unwrap();
        std::fs::write(p, b"x").unwrap();
        let parser = LlamaParser::new(
            d.path().to_path_buf(),
            man,
            Profile::Balanced,
            Arc::new(Mutex::new(GpuPhase::new(Profile::Balanced))),
        );
        assert!(!parser.present());
    }

    #[test]
    fn unload_tick_and_profile_change_without_a_server_are_harmless() {
        let mut p = llama(r"C:\nonexistent-winseek-root");
        p.unload();
        p.tick_idle();
        p.set_profile(Profile::Fast);
        assert_eq!(p.profile, Profile::Fast);
        // the shared phase was rebuilt for the new profile: Fast lets both models live together
        let mut g = lock(&p.gpu);
        assert_eq!(g.begin(Gpu::Index), None);
        assert_eq!(g.begin(Gpu::Parser), None);
    }

    #[test]
    fn busy_gpu_is_reported_before_anything_spawns() {
        let mut p = llama(r"C:\nonexistent-winseek-root");
        // pretend the index server is up; `ensure` must not spawn (and must not mark the parser loaded)
        assert_eq!(lock(&p.gpu).begin(Gpu::Index), None);
        assert_eq!(p.ensure().unwrap_err(), ParseError::GpuBusy);
        assert!(!lock(&p.gpu).is_loaded(Gpu::Parser));
    }

    /// Parser that answers `GpuBusy` until the index server released the GPU.
    struct Gated {
        released: Arc<std::sync::atomic::AtomicBool>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Parser for Gated {
        fn present(&self) -> bool {
            true
        }
        fn parse(&mut self, _: &[u8]) -> Result<Parsed, ParseError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.released.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(Parsed {
                    elements: vec![Element {
                        bbox: None,
                        category: "text".into(),
                        text: "ok".into(),
                    }],
                    prompt_version: "v".into(),
                })
            } else {
                Err(ParseError::GpuBusy)
            }
        }
    }

    struct Index(Arc<std::sync::atomic::AtomicBool>);
    impl Embedder for Index {
        fn embed_images(&mut self, _: &[Vec<u8>]) -> super::super::embedder::Result<Vec<Vec<f32>>> {
            Ok(vec![])
        }
        fn embed_query(&mut self, _: &str) -> super::super::embedder::Result<Vec<f32>> {
            Ok(vec![])
        }
        fn meta(&self) -> winseek_store::IndexMeta {
            super::super::embedder::index_meta("test")
        }
        fn release_gpu(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn parse_phased_releases_the_index_server_and_retries_once() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let released = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let parser: Mutex<Box<dyn Parser + Send>> = Mutex::new(Box::new(Gated {
            released: released.clone(),
            calls: calls.clone(),
        }));
        let embedder: Mutex<Box<dyn Embedder + Send>> =
            Mutex::new(Box::new(Index(released.clone())));
        let r = parse_phased(&parser, &embedder, b"jpg").unwrap();
        assert_eq!(r.elements[0].text, "ok");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "one busy answer, one retry"
        );
        assert!(released.load(Ordering::SeqCst));
        // no retry when it worked the first time
        calls.store(0, Ordering::SeqCst);
        parse_phased(&parser, &embedder, b"jpg").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // a second busy answer is returned, not retried again
        let stuck: Mutex<Box<dyn Parser + Send>> = Mutex::new(Box::new(Gated {
            released: Arc::new(AtomicBool::new(false)),
            calls: calls.clone(),
        }));
        calls.store(0, Ordering::SeqCst);
        assert_eq!(
            parse_phased(&stuck, &embedder, b"jpg").unwrap_err(),
            ParseError::GpuBusy
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// Live two-stage parse of one page. Needs the PaddleOCR-VL GGUF + projector, the
    /// PP-DocLayoutV4 ONNX and the ONNX Runtime DLL, plus a page image:
    /// `WINSEEK_LLAMA_EXE`, `WINSEEK_P18_MODEL`, `WINSEEK_P18_MMPROJ`,
    /// `WINSEEK_LAYOUT_MODEL`, `WINSEEK_ORT_DLL`, `WINSEEK_PAGE`.
    #[test]
    #[ignore = "needs the PaddleOCR-VL / PP-DocLayoutV4 / ONNX Runtime files and WINSEEK_PAGE"]
    fn parse_region_page_live() {
        let env =
            |k: &str| PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("{k} not set")));
        let raw = std::fs::read(env("WINSEEK_PAGE")).unwrap();
        let jpeg = winseek_llama::prep::prepare_jpeg_long(&raw, 1024).unwrap();
        let cfg = SpawnConfig {
            role: Role::Parser,
            health_timeout: Duration::from_secs(180),
            ..Default::default()
        };
        let srv = LlamaServer::spawn_with(
            &env("WINSEEK_LLAMA_EXE"),
            &env("WINSEEK_P18_MODEL"),
            Some(&env("WINSEEK_P18_MMPROJ")),
            &[],
            &cfg,
        )
        .unwrap();
        let client = ParseClient::new(&srv.base_url(), srv.api_key());
        let mut layout =
            LayoutSession::new(&env("WINSEEK_LAYOUT_MODEL"), &env("WINSEEK_ORT_DLL"), true)
                .unwrap();
        let t = std::time::Instant::now();
        let parsed = parse_region_page(&mut layout, &client, &jpeg, 2).unwrap();
        eprintln!(
            "parsed {} element(s) in {:.2} s",
            parsed.elements.len(),
            t.elapsed().as_secs_f64()
        );
        eprintln!("{}", parsed.markdown());
        assert!(!parsed.elements.is_empty());
    }

    /// A/B gate: the old one-shot engine vs the two-stage pipeline over every page image in
    /// `WINSEEK_AB_DIR`, writing both markdowns to `WINSEEK_AB_OUT` and a CSV to stdout.
    /// Env: `WINSEEK_LLAMA_EXE`, `WINSEEK_OLD_MODEL`, `WINSEEK_OLD_MMPROJ`, `WINSEEK_P18_MODEL`,
    /// `WINSEEK_P18_MMPROJ`, `WINSEEK_LAYOUT_MODEL`, `WINSEEK_ORT_DLL`, `WINSEEK_AB_DIR`,
    /// `WINSEEK_AB_OUT`.
    #[test]
    #[ignore = "A/B gate; needs both parser model sets, the layout model, ORT and WINSEEK_AB_DIR"]
    fn ab_live() {
        let env =
            |k: &str| PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("{k} not set")));
        let exe = env("WINSEEK_LLAMA_EXE");
        let dir = env("WINSEEK_AB_DIR");
        let out = env("WINSEEK_AB_OUT");
        std::fs::create_dir_all(&out).unwrap();
        let cfg = SpawnConfig {
            role: Role::Parser,
            health_timeout: Duration::from_secs(180),
            ..Default::default()
        };
        let old_srv = LlamaServer::spawn_with(
            &exe,
            &env("WINSEEK_OLD_MODEL"),
            Some(&env("WINSEEK_OLD_MMPROJ")),
            &[],
            &cfg,
        )
        .unwrap();
        let new_srv = LlamaServer::spawn_with(
            &exe,
            &env("WINSEEK_P18_MODEL"),
            Some(&env("WINSEEK_P18_MMPROJ")),
            &[],
            &cfg,
        )
        .unwrap();
        let old_client = ParseClient::new(&old_srv.base_url(), old_srv.api_key());
        let new_client = ParseClient::new(&new_srv.base_url(), new_srv.api_key());
        let mut layout =
            LayoutSession::new(&env("WINSEEK_LAYOUT_MODEL"), &env("WINSEEK_ORT_DLL"), true)
                .unwrap();
        let mut pages: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase),
                    Some(e) if e == "png" || e == "jpg" || e == "jpeg"
                )
            })
            .filter(|p| !p.to_string_lossy().contains("-1024"))
            .collect();
        pages.sort();
        println!("page,old_s,new_s,old_el,new_el,old_chars,new_chars,old_tables,new_tables");
        for p in &pages {
            let stem = p.file_stem().unwrap().to_string_lossy();
            let raw = std::fs::read(p).unwrap();
            let jpeg = winseek_llama::prep::prepare_jpeg_long(&raw, 1024).unwrap();
            let t = std::time::Instant::now();
            let old = old_client.parse_image_jpeg(&jpeg);
            let old_s = t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let new = parse_region_page(&mut layout, &new_client, &jpeg, 2);
            let new_s = t.elapsed().as_secs_f64();
            let stat = |p: Option<&Parsed>| match p {
                Some(p) => (
                    p.elements.len(),
                    p.plain_text().chars().count(),
                    p.tables().len(),
                    p.markdown(),
                ),
                None => (0, 0, 0, String::new()),
            };
            let (oe, oc, ot, om) = stat(old.as_ref().ok());
            let (ne, nc, nt, nm) = stat(new.as_ref().ok());
            if let Err(e) = &old {
                eprintln!("A/B old {stem}: {e}");
            }
            if let Err(e) = &new {
                eprintln!("A/B new {stem}: {e}");
            }
            std::fs::write(out.join(format!("old-{stem}.md")), om).unwrap();
            std::fs::write(out.join(format!("new-{stem}.md")), nm).unwrap();
            println!("{stem},{old_s:.2},{new_s:.2},{oe},{ne},{oc},{nc},{ot},{nt}");
        }
        assert_eq!(pages.len(), 20, "expected the 20-page A/B set");
    }
}
