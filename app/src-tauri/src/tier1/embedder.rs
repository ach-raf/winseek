//! The embedding backend behind Tier 1: a trait, plus the real implementation that runs two
//! `llama-server`s (PLAN "VRAM budget"):
//!
//! - the *query* server: text-only, CPU, spawned on the first query and resident while the app
//!   runs. Searching never touches the GPU;
//! - the *index* server: GPU, with the mmproj, spawned for indexing (images and document text),
//!   unloaded after 2 minutes idle and immediately when the pause policy pauses.
//!
//! The split relies on both servers producing the same vectors; [`text_parity`] and
//! [`image_parity`] check that once per session, and a failed check falls back to the CPU (the
//! index server is respawned with the CPU-only flags) instead of trusting drifting GPU vectors.
//! The "Run the model on the processor" setting forces the same CPU-only spawns up front.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use winseek_llama::install::resolve_exe;
use winseek_llama::manifest::{ModelEntry, ModelRole};
use winseek_llama::{
    detect_backend, fallback_chain, fallback_order, Backend, EmbedClient, IdleReaper, LlamaServer,
    Manifest, ModelProfile, Profile, Role, SpawnConfig,
};

use super::gpu_phase::{Gpu, GpuPhase};
use winseek_store::IndexMeta;

pub const MODEL_ID: &str = "embeddinggemma-2";
pub const QUANT: &str = "Q8_0";
pub const IMAGE_BUDGET: u32 = 280;
pub const DIMS: usize = 768;
pub const IDLE_UNLOAD: Duration = Duration::from_secs(120);

/// "Are the model files and a llama build on disk?", looked at once and then driven by events.
/// A yes is kept until a spawn finds the files gone ([`forget`](Self::forget)); a no is not kept,
/// so the moment a download lands the next ask sees it (the downloader kicks the worker). No timer:
/// the disk is only walked at startup, while models are missing, and after a failed spawn.
#[derive(Default)]
pub struct PresentCache(std::cell::Cell<bool>);

impl PresentCache {
    pub fn check(&self, probe: impl FnOnce() -> bool) -> bool {
        if !self.0.get() {
            self.0.set(probe());
        }
        self.0.get()
    }

    /// The files went away under a kept yes: ask the disk again next time.
    pub fn forget(&self) {
        self.0.set(false);
    }
}
/// Start of the error `start_index` returns while the parser holds the GPU.
const GPU_BUSY: &str = "GPU is busy";
/// The error `embed_audio` returns when the loaded mmproj has no audio encoder.
pub const NO_AUDIO: &str = "audio embedding not supported by the loaded model";

/// Is `msg` the "mmproj has no audio encoder" error (permanent for this model, not a file's fault)?
pub fn is_no_audio(msg: &str) -> bool {
    msg == NO_AUDIO
}

/// Is `msg` the "parser holds the GPU" error (not a strike against the file being embedded)?
pub fn is_gpu_busy(msg: &str) -> bool {
    msg.starts_with(GPU_BUSY)
}

#[derive(Debug)]
pub enum EmbedError {
    /// llama.cpp build or model files are not on disk (nothing to retry until they are).
    ModelsMissing,
    Other(String),
}

impl fmt::Display for EmbedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmbedError::ModelsMissing => write!(f, "models missing"),
            EmbedError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for EmbedError {}

/// What the status page shows about the embedding server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeInfo {
    pub running: bool,
    pub port: Option<u16>,
    /// Seconds until the idle unload frees the VRAM (only while running).
    pub unload_in_s: Option<u64>,
}

pub type Result<T> = std::result::Result<T, EmbedError>;

pub trait Embedder {
    /// One 768-d L2-normalised vector per JPEG, in order.
    fn embed_images(&mut self, jpegs: &[Vec<u8>]) -> Result<Vec<Vec<f32>>>;
    /// One 768-d L2-normalised vector per 16 kHz mono 16-bit WAV clip (about 30 s each), embedded
    /// straight from the waveform by the multimodal model. Backends without audio keep the default
    /// error ([`NO_AUDIO`]).
    fn embed_audio(&mut self, _wavs: &[Vec<u8>]) -> Result<Vec<Vec<f32>>> {
        Err(EmbedError::Other(NO_AUDIO.into()))
    }
    /// One 768-d L2-normalised query vector.
    fn embed_query(&mut self, q: &str) -> Result<Vec<f32>>;
    /// One 768-d L2-normalised query vector for `code:` searches, embedded in the code
    /// retrieval task form (a different vector space than the generic query form — code
    /// corpus and code queries must answer in the same one). Defaults to the generic form;
    /// the real backend overrides it.
    fn embed_code_query(&mut self, q: &str) -> Result<Vec<f32>> {
        self.embed_query(q)
    }
    /// One 768-d vector per `(title, text)` document, in order; an empty title embeds the
    /// untitled form (`title: none | text: …`). Backends without text embedding keep the
    /// default error; callers treat that as "no text vector".
    fn embed_documents(&mut self, _docs: &[(&str, &str)]) -> Result<Vec<Vec<f32>>> {
        Err(EmbedError::Other("document embedding not supported".into()))
    }
    fn meta(&self) -> IndexMeta;
    /// Cheap check that embedding can be attempted (files on disk). Default: always.
    fn models_present(&self) -> bool {
        true
    }
    /// Called periodically; the real impl unloads the server when idle.
    fn tick_idle(&mut self) {}
    /// Drop any loaded resources (e.g. after a failure) so the next call starts clean.
    fn reset(&mut self) {}
    /// Indexing was paused (battery / fullscreen / user): unload the GPU model, not just the work.
    fn on_pause(&mut self) {}
    /// Server state for the status page. Default: nothing running.
    fn runtime_info(&mut self) -> RuntimeInfo {
        RuntimeInfo::default()
    }
    /// The document parser needs the GPU: let go of the index server (the next image batch reloads it).
    fn release_gpu(&mut self) {}
    /// The performance profile changed: drop the servers and use the new profile from now on.
    fn set_profile(&mut self, _p: Profile) {}
    /// "Run the models on the processor": drop the servers and spawn them with CPU flags (or
    /// stop doing so). Default: backends without a spawn ignore it.
    fn set_processor_only(&mut self, _on: bool) {}
}

/// Matches the stored meta for a given llama build.
pub fn index_meta(llama_build: &str) -> IndexMeta {
    IndexMeta {
        model_id: MODEL_ID.into(),
        llama_build: llama_build.into(),
        quant: QUANT.into(),
        image_budget: IMAGE_BUDGET,
        dims: DIMS as u32,
    }
}

/// Model files of the default EmbeddingGemma-2 entry: `(model, mmproj)` paths under `models_dir`.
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

/// Where model files live: `<root>\models` (root = `%LOCALAPPDATA%\winseek`).
pub fn models_dir(root: &Path) -> PathBuf {
    root.join("models")
}

struct Running {
    // Field order: the client is dropped before the server process is killed.
    client: EmbedClient,
    server: LlamaServer,
    /// Does the loaded mmproj take audio? Asked once, on the first audio batch.
    audio: Option<bool>,
    /// Spawned with the CPU-only profile (`-ngl 0`, projector off the GPU).
    cpu: bool,
}

impl Running {
    fn alive(&mut self) -> bool {
        self.server.is_running()
    }
}

/// Source of text vectors for [`text_parity`] (raw, untruncated). Implemented by the real client
/// and by fakes in tests.
pub trait TextVectors {
    fn text_vectors(&self, texts: &[&str]) -> winseek_llama::Result<Vec<Vec<f32>>>;
}

impl TextVectors for EmbedClient {
    fn text_vectors(&self, texts: &[&str]) -> winseek_llama::Result<Vec<Vec<f32>>> {
        self.embed_documents(texts)
    }
}

/// Source of image vectors for [`image_parity`] (raw, untruncated). Implemented by the real client
/// and by fakes in tests.
pub trait ImageVectors {
    fn image_vector(&self, jpeg: &[u8]) -> winseek_llama::Result<Vec<f32>>;
}

impl ImageVectors for EmbedClient {
    fn image_vector(&self, jpeg: &[u8]) -> winseek_llama::Result<Vec<f32>> {
        let mut v = self.embed_images_jpeg(&[jpeg])?;
        if v.len() != 1 {
            return Err(winseek_llama::Error::Embed(format!(
                "expected 1 image embedding, got {}",
                v.len()
            )));
        }
        Ok(v.remove(0))
    }
}

/// Fixed strings for the parity check: plain English, numbers/dates, non-ASCII.
pub const PARITY_STRINGS: [&str; 3] = [
    "a photo of a cat sleeping on a sofa",
    "Invoice 2026-03-31: total due 1,284.50 EUR",
    "Zażółć gęślą jaźń, café naïve",
];
/// Below this the CPU query server and the GPU index server no longer share one vector space.
pub const PARITY_MIN: f32 = 0.999;

/// Worst (lowest) cosine between the two servers' vectors over [`PARITY_STRINGS`].
pub fn text_parity(
    query_srv: &dyn TextVectors,
    index_srv: &dyn TextVectors,
) -> winseek_llama::Result<f32> {
    let norm = |raw: Vec<Vec<f32>>| -> winseek_llama::Result<Vec<Vec<f32>>> {
        raw.iter()
            .map(|v| winseek_llama::embed::truncate_normalize(v, DIMS))
            .collect()
    };
    let (q, i) = (
        norm(query_srv.text_vectors(&PARITY_STRINGS)?)?,
        norm(index_srv.text_vectors(&PARITY_STRINGS)?)?,
    );
    if q.len() != PARITY_STRINGS.len() || i.len() != PARITY_STRINGS.len() {
        return Err(winseek_llama::Error::Embed(
            "parity: wrong vector count".into(),
        ));
    }
    Ok(q.iter()
        .zip(&i)
        .map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>())
        .fold(f32::INFINITY, f32::min))
}

/// A deterministic probe picture (colour gradient + checker) for the image parity check.
fn probe_jpeg() -> &'static [u8] {
    static JPEG: OnceLock<Vec<u8>> = OnceLock::new();
    JPEG.get_or_init(|| {
        use image::{ImageEncoder, Rgb, RgbImage};
        let mut img = RgbImage::new(256, 256);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let (x, y) = (x as u8, y as u8);
            *px = match (x / 64 + y / 64) % 2 {
                0 => Rgb([x, y, 200]),
                _ => Rgb([255 - x, 80, y]),
            };
        }
        let mut out = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
        if let Err(e) = enc.write_image(&img, 256, 256, image::ExtendedColorType::Rgb8) {
            eprintln!("winseek: could not encode the parity probe image: {e}");
        }
        out
    })
}

/// Cosine between the CPU and GPU servers' embeddings of one probe image.
pub fn image_parity(
    gpu: &dyn ImageVectors,
    cpu: &dyn ImageVectors,
    jpeg: &[u8],
) -> winseek_llama::Result<f32> {
    let g = winseek_llama::embed::truncate_normalize(&gpu.image_vector(jpeg)?, DIMS)?;
    let c = winseek_llama::embed::truncate_normalize(&cpu.image_vector(jpeg)?, DIMS)?;
    Ok(g.iter().zip(&c).map(|(x, y)| x * y).sum())
}

/// What the GPU-vs-CPU parity check concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParityOutcome {
    /// Every probe matched (>= PARITY_MIN): the GPU may be used for this session.
    Trusted,
    /// A probe differed (or could not be compared): run on the processor for this session.
    Fallback(String),
}

/// Judge one parity probe: at or above PARITY_MIN the GPU vector space matches the CPU's; below
/// it — or when the check could not run — the GPU is not trusted and everything runs on the CPU.
pub fn judge_parity(what: &str, r: winseek_llama::Result<f32>) -> ParityOutcome {
    match r {
        Ok(c) if c >= PARITY_MIN => ParityOutcome::Trusted,
        Ok(c) => ParityOutcome::Fallback(format!(
            "{what} parity between the CPU and GPU servers is {c:.5} (< {PARITY_MIN}); running the embedding models on the processor"
        )),
        Err(e) => ParityOutcome::Fallback(format!(
            "{what} parity check failed to run ({e}); running the embedding models on the processor"
        )),
    }
}

/// Session state of the parity check: runs once per session, after both servers have been up.
#[derive(Debug, Default)]
pub struct ParityGuard {
    done: bool,
    cpu_only: bool,
}

impl ParityGuard {
    /// True when the check failed: the embedding servers run on the processor for the rest of
    /// the session (the GPU index server is replaced by a CPU one).
    pub fn cpu_only(&self) -> bool {
        self.cpu_only
    }

    /// The check is due when it has not concluded yet and both servers are up.
    pub fn due(&self, both_up: bool) -> bool {
        !self.done && both_up
    }

    /// Record the check's outcome. A fallback switches the session to the processor and returns
    /// the warning to log; the first recorded outcome concludes the check.
    pub fn record(&mut self, outcome: ParityOutcome) -> Option<String> {
        if self.done {
            return None;
        }
        self.done = true;
        match outcome {
            ParityOutcome::Trusted => None,
            ParityOutcome::Fallback(w) => {
                self.cpu_only = true;
                Some(w)
            }
        }
    }
}

pub struct LlamaEmbedder {
    root: PathBuf,
    manifest: Manifest,
    profile: Profile,
    /// Text-only CPU server; never reaped.
    query: Option<Running>,
    /// GPU server with the mmproj; reaped when idle (not in the Fast profile) and on pause.
    index: Option<Running>,
    reaper: IdleReaper,
    backend: Option<Backend>,
    parity: ParityGuard,
    /// "Run the models on the processor" setting: every embedding server uses the CPU flags.
    processor_only: bool,
    /// Which GPU model is loaded; shared with whatever spawns the parser so the two are phased.
    gpu: Arc<Mutex<GpuPhase>>,
    present: PresentCache,
}

impl LlamaEmbedder {
    /// `root` is `%LOCALAPPDATA%\winseek`: llama builds in `root\llama`, models in `root\models`.
    pub fn new(root: PathBuf, manifest: Manifest) -> Self {
        Self::with_profile(root, manifest, Profile::Balanced)
    }

    pub fn with_profile(root: PathBuf, manifest: Manifest, profile: Profile) -> Self {
        LlamaEmbedder {
            root,
            manifest,
            profile,
            query: None,
            index: None,
            reaper: IdleReaper::new(IDLE_UNLOAD),
            backend: None,
            parity: ParityGuard::default(),
            processor_only: false,
            gpu: Arc::new(Mutex::new(GpuPhase::new(profile))),
            present: PresentCache::default(),
        }
    }

    /// True when every embedding server must run on the processor: the setting is on, the
    /// profile is Light, or the GPU parity check failed this session.
    fn cpu_only(&self) -> bool {
        self.processor_only || self.profile.low_vram() || self.parity.cpu_only()
    }

    /// The profile passed to every embedder spawn: Low makes the index server (and its
    /// projector) run on the CPU.
    fn spawn_profile(&self) -> Profile {
        if self.cpu_only() {
            Profile::Low
        } else {
            self.profile
        }
    }

    /// The GPU residency tracker, shared with the parser (it must `begin(Gpu::Parser)` first and gets
    /// told to release the index server via [`Embedder::release_gpu`] when that is busy).
    pub fn gpu_phase(&self) -> Arc<Mutex<GpuPhase>> {
        self.gpu.clone()
    }

    fn models_dir(&self) -> PathBuf {
        models_dir(&self.root)
    }

    fn files_present(&self) -> bool {
        match model_paths(&self.manifest, &self.models_dir()) {
            Some((m, p)) => m.is_file() && p.is_file(),
            None => false,
        }
    }

    fn any_exe(&self) -> bool {
        [Backend::Cuda12, Backend::Vulkan, Backend::Cpu]
            .into_iter()
            .any(|b| resolve_exe(&self.root, &self.manifest, b).is_some())
    }

    fn spawn_role(&mut self, role: Role, profile: Profile) -> Result<Running> {
        if !self.files_present() || !self.any_exe() {
            self.present.forget();
            return Err(EmbedError::ModelsMissing);
        }
        let (model, mmproj) =
            model_paths(&self.manifest, &self.models_dir()).ok_or(EmbedError::ModelsMissing)?;
        let mmproj = (role == Role::EmbedIndex).then_some(mmproj);
        let start = *self.backend.get_or_insert_with(|| detect_backend().backend);
        let (root, manifest) = (&self.root, &self.manifest);
        let cfg = SpawnConfig {
            role,
            profile,
            ..Default::default()
        };
        let (_, server) = fallback_chain(&fallback_order(start), |b| {
            let exe = resolve_exe(root, manifest, b).ok_or_else(|| {
                winseek_llama::Error::NotFound(format!("llama-server for {}", b.dir_name()))
            })?;
            LlamaServer::spawn_with(&exe, &model, mmproj.as_deref(), &[], &cfg)
        })
        .map_err(|e| EmbedError::Other(e.to_string()))?;
        let client = EmbedClient::new(&server.base_url(), server.api_key());
        if role == Role::EmbedIndex {
            // Without the mmproj the server would embed "images" as nothing useful: refuse.
            match client.vision_enabled() {
                Ok(true) => {}
                Ok(false) => {
                    return Err(EmbedError::Other(
                        "llama-server started without vision (mmproj not loaded)".into(),
                    ))
                }
                Err(e) => return Err(EmbedError::Other(format!("/props: {e}"))),
            }
        }
        Ok(Running {
            client,
            server,
            audio: None,
            cpu: profile.low_vram() || role == Role::EmbedQuery,
        })
    }

    fn start_query(&mut self) -> Result<()> {
        if let Some(r) = self.query.as_mut() {
            if r.alive() {
                return Ok(());
            }
            self.query = None; // crashed: respawn
        }
        let profile = self.spawn_profile();
        self.query = Some(self.spawn_role(Role::EmbedQuery, profile)?);
        Ok(())
    }

    fn start_index(&mut self) -> Result<()> {
        if let Some(r) = self.index.as_mut() {
            if r.alive() {
                return Ok(());
            }
            self.index = None; // crashed: respawn
            lock(&self.gpu).end(Gpu::Index);
        }
        if let Some(other) = lock(&self.gpu).begin(Gpu::Index) {
            return Err(EmbedError::Other(format!(
                "{GPU_BUSY} with the {other:?} model; image work waits for it to unload"
            )));
        }
        let profile = self.spawn_profile();
        match self.spawn_role(Role::EmbedIndex, profile) {
            Ok(r) => {
                self.index = Some(r);
                Ok(())
            }
            Err(e) => {
                lock(&self.gpu).end(Gpu::Index);
                Err(e)
            }
        }
    }

    fn drop_index(&mut self) {
        if self.index.take().is_some() {
            lock(&self.gpu).end(Gpu::Index);
        }
    }

    /// Compare the GPU index server with a temporary CPU index server on one probe image.
    fn image_parity(&mut self) -> winseek_llama::Result<f32> {
        eprintln!("winseek: checking GPU/CPU image parity (loading a temporary CPU server)");
        // The probe server runs on the CPU (Low flags) on whatever build is installed.
        let cpu = self
            .spawn_role(Role::EmbedIndex, Profile::Low)
            .map_err(|e| winseek_llama::Error::Embed(format!("CPU probe server: {e}")))?;
        let Some(gpu) = self.index.as_ref() else {
            return Err(winseek_llama::Error::Embed(
                "GPU index server went away".into(),
            ));
        };
        image_parity(&gpu.client, &cpu.client, probe_jpeg())
    }

    /// Run the parity check once both servers are up (a no-op until then, and after it concluded).
    /// Text first on the running servers; when that matches, an image probe against a temporary
    /// CPU index server checks the vision path too. A low score or a probe that cannot run marks
    /// the session for the CPU.
    fn check_parity(&mut self) {
        let both = self.query.is_some() && self.index.is_some();
        if !self.parity.due(both) || self.cpu_only() {
            return;
        }
        let text = match (&self.query, &self.index) {
            (Some(q), Some(i)) => text_parity(&q.client, &i.client),
            _ => return,
        };
        let outcome = match judge_parity("text", text) {
            ParityOutcome::Trusted => judge_parity("image", self.image_parity()),
            fallback => fallback,
        };
        if let Some(w) = self.parity.record(outcome) {
            eprintln!("winseek: {w}");
        }
    }

    /// The client for image work: the index server (a CPU respawn if the parity check failed).
    fn index_client(&mut self) -> Result<&EmbedClient> {
        self.start_index()?;
        self.reaper.touch();
        self.check_parity();
        // A failed parity check just switched the session to the processor: replace the GPU
        // index server with a CPU one so no further GPU vectors enter the index.
        if self.index.as_ref().is_some_and(|r| !r.cpu) && self.cpu_only() {
            eprintln!("winseek: replacing the GPU index server with a CPU one");
            self.drop_index();
            self.start_index()?;
        }
        self.reaper.touch();
        Ok(&self.index.as_ref().expect("started").client)
    }

    /// Bulk document text (indexing) goes to the GPU index server: the CPU query server is sized for
    /// one search at a time, and a crawl of thousands of documents through it pinned every core
    /// while the GPU sat idle. The query server still takes documents when the session runs on the
    /// CPU (Light profile, processor-only setting or a parity fallback) and while the parser holds
    /// the GPU (a few chunks after a parse). Same vectors either way: that is what the parity check
    /// guards.
    fn documents_on_gpu(&self) -> bool {
        !self.cpu_only() && !lock(&self.gpu).is_loaded(Gpu::Parser)
    }

    /// The client for text: always the CPU query server. If the query server cannot start but the
    /// index server is already up, use that.
    fn text_client(&mut self) -> Result<&EmbedClient> {
        match self.start_query() {
            Ok(()) => {}
            Err(EmbedError::ModelsMissing) => return Err(EmbedError::ModelsMissing),
            Err(e) if self.index.as_mut().is_some_and(Running::alive) => {
                eprintln!("winseek: query server unavailable ({e}); using the index server");
                return self.index_client();
            }
            Err(e) => return Err(e),
        }
        self.check_parity();
        Ok(&self.query.as_ref().expect("started").client)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn other(e: winseek_llama::Error) -> EmbedError {
    EmbedError::Other(e.to_string())
}

fn finish(raw: Vec<Vec<f32>>) -> Result<Vec<Vec<f32>>> {
    raw.iter()
        .map(|v| winseek_llama::embed::truncate_normalize(v, DIMS).map_err(other))
        .collect()
}

impl Embedder for LlamaEmbedder {
    fn embed_images(&mut self, jpegs: &[Vec<u8>]) -> Result<Vec<Vec<f32>>> {
        let refs: Vec<&[u8]> = jpegs.iter().map(Vec::as_slice).collect();
        let raw = self
            .index_client()?
            .embed_images_jpeg(&refs)
            .map_err(other)?;
        finish(raw)
    }

    fn embed_audio(&mut self, wavs: &[Vec<u8>]) -> Result<Vec<Vec<f32>>> {
        self.index_client()?;
        let r = self.index.as_mut().expect("started");
        let ok = match r.audio {
            Some(v) => v,
            None => {
                let v = r.client.audio_enabled().map_err(other)?;
                r.audio = Some(v);
                v
            }
        };
        if !ok {
            return Err(EmbedError::Other(NO_AUDIO.into()));
        }
        let refs: Vec<&[u8]> = wavs.iter().map(Vec::as_slice).collect();
        finish(r.client.embed_audio_wav(&refs).map_err(other)?)
    }

    fn embed_query(&mut self, q: &str) -> Result<Vec<f32>> {
        let raw = self.text_client()?.embed_queries(&[q]).map_err(other)?;
        finish(raw)?
            .into_iter()
            .next()
            .ok_or_else(|| EmbedError::Other("empty embedding response".into()))
    }

    fn embed_code_query(&mut self, q: &str) -> Result<Vec<f32>> {
        let raw = self
            .text_client()?
            .embed_queries_code(&[q])
            .map_err(other)?;
        finish(raw)?
            .into_iter()
            .next()
            .ok_or_else(|| EmbedError::Other("empty embedding response".into()))
    }

    fn embed_documents(&mut self, docs: &[(&str, &str)]) -> Result<Vec<Vec<f32>>> {
        if self.documents_on_gpu() {
            match self.index_client() {
                Ok(c) => return finish(c.embed_documents_titled(docs).map_err(other)?),
                Err(EmbedError::ModelsMissing) => return Err(EmbedError::ModelsMissing),
                Err(e) => eprintln!(
                    "winseek: index server unavailable for documents ({e}); using the query server"
                ),
            }
        }
        let raw = self
            .text_client()?
            .embed_documents_titled(docs)
            .map_err(other)?;
        finish(raw)
    }

    fn meta(&self) -> IndexMeta {
        index_meta(&self.manifest.llama.build)
    }

    fn models_present(&self) -> bool {
        self.present
            .check(|| self.files_present() && self.any_exe())
    }

    fn tick_idle(&mut self) {
        // Fast keeps the index server resident while the app is open (pause still unloads it).
        if self.profile != Profile::Fast && self.index.is_some() && self.reaper.should_reap() {
            self.drop_index(); // drop kills llama-server, freeing VRAM
        }
    }

    fn reset(&mut self) {
        self.drop_index();
        self.query = None;
    }

    fn on_pause(&mut self) {
        self.drop_index();
    }

    fn release_gpu(&mut self) {
        self.drop_index();
    }

    fn set_profile(&mut self, p: Profile) {
        self.drop_index();
        self.query = None;
        self.profile = p;
        *lock(&self.gpu) = GpuPhase::new(p);
    }

    fn set_processor_only(&mut self, on: bool) {
        if self.processor_only == on {
            return;
        }
        self.processor_only = on;
        // Drop both servers: the next spawn picks the CPU (or GPU) flags up.
        self.drop_index();
        self.query = None;
    }

    fn runtime_info(&mut self) -> RuntimeInfo {
        // The status page reports the GPU (index) server; the CPU query server costs no VRAM.
        let idle = self.reaper.idle_for();
        let fast = self.profile == Profile::Fast;
        match self.index.as_mut() {
            Some(r) => {
                if r.alive() {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_matches_spec() {
        let e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        let m = e.meta();
        assert_eq!(m.model_id, "embeddinggemma-2");
        assert_eq!(m.quant, "Q8_0");
        assert_eq!((m.image_budget, m.dims), (280, 768));
        assert_eq!(m.llama_build, Manifest::embedded().llama.build);
    }

    #[test]
    fn missing_files_report_models_missing_without_spawning() {
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        assert!(!e.models_present());
        assert!(matches!(
            e.embed_images(&[vec![1, 2, 3]]),
            Err(EmbedError::ModelsMissing)
        ));
        assert!(matches!(
            e.embed_query("cat"),
            Err(EmbedError::ModelsMissing)
        ));
    }

    #[test]
    fn audio_defaults_to_unsupported_and_models_missing_is_reported() {
        struct NoAudio;
        impl Embedder for NoAudio {
            fn embed_images(&mut self, _: &[Vec<u8>]) -> Result<Vec<Vec<f32>>> {
                Err(EmbedError::ModelsMissing)
            }
            fn embed_query(&mut self, _: &str) -> Result<Vec<f32>> {
                Err(EmbedError::ModelsMissing)
            }
            fn meta(&self) -> IndexMeta {
                index_meta("t")
            }
        }
        let Err(EmbedError::Other(m)) = NoAudio.embed_audio(&[vec![1]]) else {
            panic!("default must refuse")
        };
        assert!(is_no_audio(&m));
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        assert!(matches!(
            e.embed_audio(&[vec![1]]),
            Err(EmbedError::ModelsMissing)
        ));
    }

    #[test]
    fn present_cache_keeps_a_yes_never_a_no() {
        let c = PresentCache::default();
        let calls = std::cell::Cell::new(0);
        let probe = |ans: bool| {
            calls.set(calls.get() + 1);
            ans
        };
        assert!(!c.check(|| probe(false)));
        assert!(
            c.check(|| probe(true)),
            "a no is asked again: a download shows at once"
        );
        assert!(c.check(|| probe(false)), "a yes is kept");
        c.forget(); // a spawn found the files gone
        assert!(
            !c.check(|| probe(false)),
            "after forget the disk is asked again"
        );
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn model_paths_use_manifest_file_names() {
        let (m, p) = model_paths(&Manifest::embedded(), Path::new(r"C:\m")).unwrap();
        assert_eq!(m, Path::new(r"C:\m\embeddinggemma-2-Q8_0.gguf"));
        assert_eq!(p, Path::new(r"C:\m\mmproj-embeddinggemma-2-Q8_0.gguf"));
    }

    #[test]
    fn present_files_without_llama_exe_still_missing() {
        let d = tempfile::tempdir().unwrap();
        let man = Manifest::embedded();
        let models = d.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        let (m, p) = model_paths(&man, &models).unwrap();
        std::fs::write(m, b"x").unwrap();
        std::fs::write(p, b"x").unwrap();
        let e = LlamaEmbedder::new(d.path().to_path_buf(), man);
        assert!(!e.models_present()); // no llama build installed
    }

    struct Fake(Vec<Vec<f32>>);
    impl TextVectors for Fake {
        fn text_vectors(&self, texts: &[&str]) -> winseek_llama::Result<Vec<Vec<f32>>> {
            assert_eq!(texts, PARITY_STRINGS);
            Ok(self.0.clone())
        }
    }
    struct Broken;
    impl TextVectors for Broken {
        fn text_vectors(&self, _: &[&str]) -> winseek_llama::Result<Vec<Vec<f32>>> {
            Err(winseek_llama::Error::HealthTimeout)
        }
    }

    /// Unit-ish vector in DIMS dims: mostly axis `a`, `leak` of axis `b`.
    fn v(a: usize, b: usize, leak: f32) -> Vec<f32> {
        let mut x = vec![0.0; DIMS];
        x[a] = 1.0;
        x[b] += leak;
        x
    }

    fn three(leak: f32) -> Fake {
        Fake(vec![v(0, 9, leak), v(1, 9, leak), v(2, 9, leak)])
    }

    #[test]
    fn parity_is_the_worst_cosine_over_the_strings() {
        let same = text_parity(&three(0.0), &three(0.0)).unwrap();
        assert!((same - 1.0).abs() < 1e-6);
        // Only the second string drifts: the minimum reports it.
        let drift = Fake(vec![v(0, 9, 0.0), v(1, 9, 0.5), v(2, 9, 0.0)]);
        let c = text_parity(&three(0.0), &drift).unwrap();
        assert!(c < 0.95 && c > 0.8, "{c}");
        assert!(text_parity(&Broken, &three(0.0)).is_err());
        assert!(text_parity(&Fake(vec![v(0, 9, 0.0)]), &three(0.0)).is_err()); // wrong count
        // A degenerate vector (all zeros) is not a vector: the parity check fails.
        assert!(text_parity(&Fake(vec![vec![0.0; DIMS]; 3]), &three(0.0)).is_err());
    }

    struct FakeImage(Vec<f32>);
    impl ImageVectors for FakeImage {
        fn image_vector(&self, jpeg: &[u8]) -> winseek_llama::Result<Vec<f32>> {
            assert!(!jpeg.is_empty());
            Ok(self.0.clone())
        }
    }
    struct BrokenImage;
    impl ImageVectors for BrokenImage {
        fn image_vector(&self, _: &[u8]) -> winseek_llama::Result<Vec<f32>> {
            Err(winseek_llama::Error::HealthTimeout)
        }
    }

    #[test]
    fn image_parity_is_the_cosine_of_the_probe_image() {
        let jpeg = probe_jpeg();
        assert!(jpeg.starts_with(&[0xff, 0xd8]), "the probe is a real JPEG");
        let same =
            image_parity(&FakeImage(v(0, 9, 0.0)), &FakeImage(v(0, 9, 0.0)), jpeg).unwrap();
        assert!((same - 1.0).abs() < 1e-6);
        let drift =
            image_parity(&FakeImage(v(0, 9, 0.5)), &FakeImage(v(0, 9, 0.0)), jpeg).unwrap();
        assert!(drift < 0.95 && drift > 0.8, "{drift}");
        assert!(image_parity(&BrokenImage, &FakeImage(v(0, 9, 0.0)), jpeg).is_err());
        // A zero or NaN vector from either server fails the check instead of passing as a tie.
        assert!(image_parity(
            &FakeImage(vec![0.0; DIMS]),
            &FakeImage(v(0, 9, 0.0)),
            jpeg
        )
        .is_err());
        let mut nan = v(0, 9, 0.0);
        nan[5] = f32::NAN;
        assert!(image_parity(&FakeImage(nan), &FakeImage(v(0, 9, 0.0)), jpeg).is_err());
    }

    #[test]
    fn guard_keeps_gpu_when_vectors_agree() {
        let mut g = ParityGuard::default();
        assert!(!g.due(false) && g.due(true));
        assert_eq!(g.record(judge_parity("text", Ok(0.99993))), None);
        assert!(!g.cpu_only());
        assert!(!g.due(true), "runs once per session");
    }

    #[test]
    fn guard_falls_back_to_the_processor_below_threshold_and_warns_once() {
        let mut g = ParityGuard::default();
        let w = g.record(judge_parity("text", Ok(0.998))).expect("warning");
        assert!(w.contains("0.99800") && w.contains("processor"), "{w}");
        assert!(g.cpu_only(), "low parity runs on the processor, not the GPU");
        assert!(!g.due(true));
        // Exactly on the threshold passes.
        let mut g = ParityGuard::default();
        assert_eq!(g.record(judge_parity("text", Ok(PARITY_MIN))), None);
        assert!(!g.cpu_only());
    }

    #[test]
    fn a_failed_parity_check_also_falls_back_to_the_processor() {
        let mut g = ParityGuard::default();
        let w = g
            .record(judge_parity(
                "image",
                Err(winseek_llama::Error::HealthTimeout),
            ))
            .expect("warning");
        assert!(w.contains("image") && w.contains("processor"), "{w}");
        assert!(g.cpu_only());
        assert!(!g.due(true), "an unvalidated GPU is not retried forever");
    }

    #[test]
    fn end_to_end_guard_with_fakes() {
        let jpeg = probe_jpeg();
        let text = text_parity(&three(0.0), &three(0.2)).unwrap(); // 1/sqrt(1.04) = 0.98
        let image = image_parity(&FakeImage(v(0, 9, 0.0)), &FakeImage(v(0, 9, 0.0)), jpeg).unwrap();
        assert!(text < PARITY_MIN && image >= PARITY_MIN);
        let outcome = match judge_parity("text", Ok(text)) {
            ParityOutcome::Trusted => judge_parity("image", Ok(image)),
            other => other,
        };
        let mut g = ParityGuard::default();
        let w = g.record(outcome).expect("warning");
        assert!(w.contains("text parity"), "{w}");
        assert!(g.cpu_only());
    }

    #[test]
    fn processor_only_and_low_profile_spawn_on_the_cpu() {
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        assert!(!e.cpu_only());
        assert_eq!(e.spawn_profile(), Profile::Balanced);
        assert!(e.documents_on_gpu());
        e.set_processor_only(true);
        assert!(e.cpu_only());
        assert_eq!(e.spawn_profile(), Profile::Low);
        assert!(
            !e.documents_on_gpu(),
            "documents go through the CPU query server"
        );
        // The setting overrides a fast profile too.
        e.set_profile(Profile::Fast);
        assert_eq!(e.spawn_profile(), Profile::Low);
        assert!(e.cpu_only());
        e.set_processor_only(false);
        assert!(!e.cpu_only());
        assert_eq!(e.spawn_profile(), Profile::Fast);
        // Light already runs the index server on the CPU.
        e.set_profile(Profile::Low);
        assert!(e.cpu_only());
        assert!(!e.documents_on_gpu());
        assert_eq!(e.spawn_profile(), Profile::Low);
    }

    #[test]
    fn a_parity_fallback_switches_spawns_to_the_cpu() {
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        assert!(e.parity.record(judge_parity("text", Ok(0.5))).is_some());
        assert!(e.cpu_only());
        assert_eq!(e.spawn_profile(), Profile::Low);
        assert!(!e.documents_on_gpu());
    }

    #[test]
    fn profile_switch_rebuilds_the_shared_gpu_phase() {
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        let gpu = e.gpu_phase();
        assert_eq!(lock(&gpu).begin(Gpu::Index), None);
        assert_eq!(
            lock(&gpu).begin(Gpu::Parser),
            Some(Gpu::Index),
            "balanced: one at a time"
        );
        e.set_profile(Profile::Fast);
        assert_eq!(e.profile, Profile::Fast);
        // same Arc, new inner value: nothing is loaded any more and Fast lets both live together
        assert_eq!(lock(&gpu).begin(Gpu::Parser), None);
        assert_eq!(lock(&gpu).begin(Gpu::Index), None);
        e.set_profile(Profile::Balanced);
        e.release_gpu(); // no server: harmless
        assert_eq!(
            lock(&gpu).begin(Gpu::Index),
            None,
            "set_profile started from a clean phase"
        );
        assert_eq!(lock(&gpu).begin(Gpu::Parser), Some(Gpu::Index));
    }

    #[test]
    fn gpu_busy_errors_are_recognised() {
        assert!(is_gpu_busy(&format!(
            "{GPU_BUSY} with the Parser model; image work waits for it to unload"
        )));
        assert!(!is_gpu_busy("boom"));
    }

    /// Live: document text is embedded by the GPU index server, not the CPU query server.
    /// Needs the installed llama build + models under `%LOCALAPPDATA%\winseek`.
    #[test]
    #[ignore]
    fn documents_go_to_the_index_server_live() {
        let mut e = LlamaEmbedder::new(crate::tier1::data_root().unwrap(), Manifest::embedded());
        let v = e
            .embed_documents(&[("", "Invoice 4471: total due 1,869.00")])
            .unwrap();
        assert_eq!(v[0].len(), DIMS);
        assert!(e.index.is_some(), "index (GPU) server should have answered");
        assert!(
            e.query.is_none(),
            "the CPU query server must not be started for documents"
        );
        e.embed_query("invoice").unwrap();
        assert!(e.query.is_some(), "queries use the CPU server");
    }

    #[test]
    fn pause_and_reset_without_servers_are_harmless() {
        let mut e = LlamaEmbedder::new(
            PathBuf::from(r"C:\nonexistent-winseek-root"),
            Manifest::embedded(),
        );
        e.on_pause();
        e.reset();
        e.tick_idle();
        assert_eq!(e.runtime_info(), RuntimeInfo::default());
    }
}
