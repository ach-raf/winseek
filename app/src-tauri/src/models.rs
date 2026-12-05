//! First-run download of everything Tier 1 needs: the llama.cpp build for the detected GPU
//! backend plus the default EmbeddingGemma-2 model and mmproj (PLAN "llama.cpp distribution"),
//! and the pinned pdfium DLL for PDF files (also fetched on its own the first time a PDF is queued).
//! The document parser (PaddleOCR-VL-1.8 + PP-DocLayoutV4, about 2.2 GB) is an optional extra,
//! off unless asked for; its layout stage also brings ONNX Runtime + DirectML.
//!
//! `models_plan` shows sizes up front; `models_download` runs in a background thread and emits
//! `models-progress` / `models-done` events; `models_cancel` aborts but keeps `.part` files, so
//! the next `models_download` resumes. Settings fetches one component at a time (`groups`), which
//! is also how a failed automatic download is retried and the parser added after the first run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use winseek_llama::import::{configured_dirs, import_file};
use winseek_llama::install::{
    install_ffmpeg_with, install_llama_with, install_onnxruntime_with, install_pdfium_with,
    resolve_exe, resolve_onnxruntime,
};
use winseek_llama::manifest::ModelFile;
use winseek_llama::{
    detect_backend, fetch_with, Backend, Detected, Error as LlamaError, FetchOptions, Manifest,
    ModelProfile, ModelRole, Progress,
};

use crate::tier1::{self, embedder, parser, pdf, reranker};

/// Progress events are throttled to about 10 per second.
pub const EMIT_EVERY: Duration = Duration::from_millis(100);

/// The component a plan item belongs to: Settings shows one row, and one download button, per group.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Llama,
    Embedder,
    Pdfium,
    Parser,
    Reranker,
}

/// What the first-run download fetches (everything but the optional parser and reranker).
pub const DEFAULT_GROUPS: [Group; 3] = [Group::Llama, Group::Embedder, Group::Pdfium];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PlanItem {
    pub name: String,
    /// `None` when the manifest does not carry a size: learned once the download starts.
    pub bytes: Option<u64>,
    pub present: bool,
    /// Not part of the default setup (the document parser, the reranker): the UI offers it as a checkbox, and it is
    /// left out of `total_bytes_missing`.
    pub optional: bool,
    pub group: Group,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    /// "cuda12" | "vulkan" | "cpu"
    pub backend: Backend,
    pub gpu: Option<String>,
    pub driver: Option<String>,
    pub items: Vec<PlanItem>,
    /// Sum of the known sizes of the missing items (not counting the optional ones).
    pub total_bytes_missing: u64,
    /// True when a missing item has no known size (so the total is a lower bound).
    pub size_unknown: bool,
    pub downloading: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProgressEvent {
    pub item: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub overall_downloaded: u64,
    pub overall_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoneEvent {
    pub ok: bool,
    pub error: Option<String>,
}

/// One downloadable thing and how to fetch it.
enum Source {
    /// A zip of the llama.cpp build; `file` is the zip's file name (what install reports progress under).
    Llama {
        file: String,
    },
    Model(ModelFile),
    /// The pinned pdfium `.tgz` (name = the tgz's file name).
    Pdfium {
        file: String,
    },
    /// The pinned ONNX Runtime + DirectML packages (layout stage of the document parser).
    OnnxRuntime,
}

struct Job {
    item: PlanItem,
    source: Source,
}

fn backend_label(b: Backend) -> &'static str {
    match b {
        Backend::Cuda12 => "CUDA 12",
        Backend::Vulkan => "Vulkan",
        Backend::Cpu => "CPU",
    }
}

fn zip_name(url: &str) -> String {
    url.rsplit('/').next().unwrap_or(url).to_string()
}

/// Everything the default setup needs, in download order, with what is already on disk.
fn jobs(root: &Path, manifest: &Manifest, backend: Backend) -> Vec<Job> {
    let mut out = Vec::new();
    if let Some(asset) = manifest.asset(backend) {
        let present = resolve_exe(root, manifest, backend).is_some();
        let mut push = |name: String, url: &str, bytes: Option<u64>| {
            out.push(Job {
                item: PlanItem {
                    name,
                    bytes,
                    present,
                    optional: false,
                    group: Group::Llama,
                },
                source: Source::Llama {
                    file: zip_name(url),
                },
            });
        };
        push(
            format!(
                "llama.cpp {} ({})",
                manifest.llama.build,
                backend_label(backend)
            ),
            &asset.url,
            asset.size,
        );
        for e in &asset.extra {
            push("CUDA runtime libraries".into(), &e.url, e.size);
        }
    }
    if let Some(entry) = manifest.model(embedder::MODEL_ID, ModelProfile::Default) {
        let dir = embedder::models_dir(root);
        for f in &entry.files {
            let name = match f.role {
                ModelRole::Model => "EmbeddingGemma-2 model",
                ModelRole::Mmproj => "EmbeddingGemma-2 vision projector",
                ModelRole::Layout => continue, // never part of the embedder
            };
            out.push(Job {
                item: PlanItem {
                    name: name.into(),
                    bytes: Some(f.size),
                    present: dir.join(f.file_name()).is_file(),
                    optional: false,
                    group: Group::Embedder,
                },
                source: Source::Model(f.clone()),
            });
        }
    }
    let pd = &manifest.pdfium;
    out.push(Job {
        item: PlanItem {
            name: format!("PDF engine (pdfium {})", pd.build),
            bytes: Some(pd.size),
            present: pdf::locate_dll_in(
                std::env::var_os(pdf::ENV_PDFIUM).as_deref(),
                Some(root),
                manifest,
            )
            .is_some(),
            optional: false,
            group: Group::Pdfium,
        },
        source: Source::Pdfium {
            file: zip_name(&pd.url),
        },
    });
    if let Some(entry) = manifest.model(parser::MODEL_ID, ModelProfile::Default) {
        let dir = embedder::models_dir(root);
        for f in &entry.files {
            let name = match f.role {
                ModelRole::Model => "Document parser model",
                ModelRole::Mmproj => "Document parser vision projector",
                ModelRole::Layout => "Layout model (PP-DocLayoutV4)",
            };
            out.push(Job {
                item: PlanItem {
                    name: name.into(),
                    bytes: Some(f.size),
                    present: dir.join(f.file_name()).is_file(),
                    optional: true,
                    group: Group::Parser,
                },
                source: Source::Model(f.clone()),
            });
        }
    }
    if let Some(ort) = &manifest.onnxruntime {
        let bytes = ort.size + ort.directml.as_ref().map_or(0, |d| d.size);
        out.push(Job {
            item: PlanItem {
                name: "Layout runtime (ONNX Runtime)".into(),
                bytes: Some(bytes),
                present: resolve_onnxruntime(root, manifest).is_some(),
                optional: true,
                group: Group::Parser,
            },
            source: Source::OnnxRuntime,
        });
    }
    if let Some(entry) = manifest.model(reranker::MODEL_ID, ModelProfile::Default) {
        let dir = embedder::models_dir(root);
        for f in entry.files.iter().filter(|f| f.role == ModelRole::Model) {
            out.push(Job {
                item: PlanItem {
                    name: "Reranker model".into(),
                    bytes: Some(f.size),
                    present: dir.join(f.file_name()).is_file(),
                    optional: true,
                    group: Group::Reranker,
                },
                source: Source::Model(f.clone()),
            });
        }
    }
    out
}

pub fn build_plan(root: &Path, manifest: &Manifest, det: &Detected, downloading: bool) -> Plan {
    let items: Vec<PlanItem> = jobs(root, manifest, det.backend)
        .into_iter()
        .map(|j| j.item)
        .collect();
    let missing = items.iter().filter(|i| !i.present && !i.optional);
    Plan {
        backend: det.backend,
        gpu: det.gpu_name.clone(),
        driver: det.driver_version.clone(),
        total_bytes_missing: missing.clone().filter_map(|i| i.bytes).sum(),
        size_unknown: missing.clone().any(|i| i.bytes.is_none()),
        items,
        downloading,
    }
}

/// Per-item byte counts -> overall progress. Only items that are actually being downloaded count.
struct Tracker {
    items: Vec<(String, u64, u64)>, // (name, total, downloaded)
}

impl Tracker {
    fn new(items: &[PlanItem]) -> Tracker {
        Tracker {
            items: items
                .iter()
                .filter(|i| !i.present)
                .map(|i| (i.name.clone(), i.bytes.unwrap_or(0), 0))
                .collect(),
        }
    }

    fn update(&mut self, name: &str, p: Progress) -> ProgressEvent {
        if let Some(it) = self.items.iter_mut().find(|i| i.0 == name) {
            if let Some(t) = p.total {
                it.1 = t;
            }
            it.2 = p.downloaded;
        }
        self.event(name, p.total)
    }

    /// Mark an item fully downloaded.
    fn finish(&mut self, name: &str) -> ProgressEvent {
        let mut total = None;
        if let Some(it) = self.items.iter_mut().find(|i| i.0 == name) {
            it.2 = it.1;
            total = Some(it.1);
        }
        self.event(name, total)
    }

    fn event(&self, name: &str, total: Option<u64>) -> ProgressEvent {
        let downloaded = self.items.iter().find(|i| i.0 == name).map_or(0, |i| i.2);
        ProgressEvent {
            item: name.into(),
            downloaded,
            total,
            overall_downloaded: self.items.iter().map(|i| i.2).sum(),
            overall_total: self.items.iter().map(|i| i.1.max(i.2)).sum(),
        }
    }
}

struct Throttle {
    every: Duration,
    last: Option<Instant>,
}

impl Throttle {
    fn allow(&mut self, now: Instant) -> bool {
        match self.last {
            Some(l) if now.duration_since(l) < self.every => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Install / fetch whatever is missing of `groups` under `root` (the first run: [`DEFAULT_GROUPS`];
/// the optional document parser only when [`Group::Parser`] is listed). Blocking. `opts.cancel` aborts with `Err("cancelled")`; partial
/// files stay for the next call. A pinned file found (same name + sha256) under one of `import`
/// is linked / copied instead of downloaded (dev machines, see `winseek_llama::import`).
#[allow(clippy::too_many_arguments)]
pub fn run_download(
    root: &Path,
    manifest: &Manifest,
    backend: Backend,
    groups: &[Group],
    import: &[PathBuf],
    opts: &FetchOptions,
    emit_every: Duration,
    emit: &mut dyn FnMut(ProgressEvent),
) -> Result<(), String> {
    let jobs: Vec<Job> = jobs(root, manifest, backend)
        .into_iter()
        .filter(|j| groups.contains(&j.item.group))
        .collect();
    let plan_items: Vec<PlanItem> = jobs.iter().map(|j| j.item.clone()).collect();
    let tracker = Mutex::new(Tracker::new(&plan_items));
    let throttle = Mutex::new(Throttle {
        every: emit_every,
        last: None,
    });
    let emit = Mutex::new(emit);
    let err = |e: LlamaError| e.to_string();
    // `force` bypasses the throttle (item boundaries must always be seen).
    let send = |ev: ProgressEvent, force: bool| {
        if force || locked(&throttle).allow(Instant::now()) {
            (locked(&emit))(ev);
        }
    };

    let llama: Vec<&Job> = jobs
        .iter()
        .filter(|j| matches!(j.source, Source::Llama { .. }) && !j.item.present)
        .collect();
    if !llama.is_empty() {
        if let Some(asset) = manifest.asset(backend) {
            let zips = std::iter::once((&asset.url, &asset.sha256, asset.size))
                .chain(asset.extra.iter().map(|e| (&e.url, &e.sha256, e.size)));
            for (url, sha, size) in zips {
                let name = zip_name(url);
                // install_llama finds it in downloads\ and only re-verifies it
                import_file(
                    import,
                    &name,
                    size,
                    sha,
                    &root.join("downloads").join(&name),
                );
            }
        }
        let name_of = |file: &str| {
            llama
                .iter()
                .find(|j| matches!(&j.source, Source::Llama { file: f } if f == file))
                .map(|j| j.item.name.clone())
        };
        install_llama_with(root, manifest, backend, opts, &mut |file, p| {
            if let Some(name) = name_of(file) {
                let ev = locked(&tracker).update(&name, p);
                send(ev, false);
            }
        })
        .map_err(err)?;
        for j in &llama {
            let ev = locked(&tracker).finish(&j.item.name);
            send(ev, true);
        }
    }
    let dir = embedder::models_dir(root);
    for j in &jobs {
        let Source::Model(f) = &j.source else {
            continue;
        };
        if j.item.present {
            continue;
        }
        let name = j.item.name.clone();
        if import_file(
            import,
            f.file_name(),
            Some(f.size),
            &f.sha256,
            &dir.join(f.file_name()),
        ) {
            let ev = locked(&tracker).finish(&name);
            send(ev, true);
            continue;
        }
        fetch_with(
            &f.urls(),
            &dir.join(f.file_name()),
            &f.sha256,
            opts,
            &mut |p| {
                let ev = locked(&tracker).update(&name, p);
                send(ev, false);
            },
        )
        .map_err(err)?;
        let ev = locked(&tracker).finish(&name);
        send(ev, true);
    }
    for j in &jobs {
        let Source::Pdfium { file } = &j.source else {
            continue;
        };
        if j.item.present {
            continue;
        }
        let name = j.item.name.clone();
        let pd = &manifest.pdfium;
        let tgz = root
            .join("downloads")
            .join(format!("pdfium-{}-{file}", pd.build));
        import_file(import, file, Some(pd.size), &pd.sha256, &tgz);
        install_pdfium_with(root, manifest, opts, &mut |f, p| {
            if f == file {
                let ev = locked(&tracker).update(&name, p);
                send(ev, false);
            }
        })
        .map_err(err)?;
        let ev = locked(&tracker).finish(&name);
        send(ev, true);
    }
    for j in &jobs {
        let Source::OnnxRuntime = &j.source else {
            continue;
        };
        if j.item.present {
            continue;
        }
        let name = j.item.name.clone();
        let Some(ort) = manifest.onnxruntime.as_ref() else {
            return Err("manifest has no onnxruntime entry".into());
        };
        let total = j.item.bytes;
        let dm_name = ort.directml.as_ref().map(|d| zip_name(&d.url).to_string());
        let ort_size = ort.size;
        install_onnxruntime_with(root, manifest, opts, &mut |file, p| {
            // Two packages, one plan item: the second file's progress continues after the first.
            let offset = if dm_name.as_deref() == Some(file) {
                ort_size
            } else {
                0
            };
            let ev = locked(&tracker).update(
                &name,
                Progress {
                    downloaded: offset + p.downloaded,
                    total,
                },
            );
            send(ev, false);
        })
        .map_err(err)?;
        let ev = locked(&tracker).finish(&name);
        send(ev, true);
    }
    if groups.contains(&Group::Parser) {
        cleanup_old_parser_files(root);
    }
    Ok(())
}

/// Remove the two files of the replaced Infinity-Parser2 after the new parser group is installed.
/// Only the exact app-installed names are touched; anything else in the models folder stays.
fn cleanup_old_parser_files(root: &Path) {
    let dir = embedder::models_dir(root);
    for name in [
        "Infinity-Parser2-Flash.Q4_K_M.gguf",
        "Infinity-Parser2-Flash.mmproj-q8_0.gguf",
    ] {
        let p = dir.join(name);
        match std::fs::remove_file(&p) {
            Ok(()) => eprintln!(
                "winseek: parser: removed the old parser file {}",
                p.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("winseek: parser: could not remove {}: {e}", p.display()),
        }
    }
}

// ---------------------------------------------------------------- pdfium on demand

static PDFIUM_RUNNING: AtomicBool = AtomicBool::new(false);
static PDFIUM_FAILED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// After a failed automatic download wait this long before trying again (offline machines).
const PDFIUM_RETRY: Duration = Duration::from_secs(600);

/// Download the pinned pdfium in the background (the first time a PDF is queued). At most one
/// download runs at a time and a failure is not retried for [`PDFIUM_RETRY`]. `done(ok)` runs on the
/// download thread.
pub fn request_pdfium(done: impl FnOnce(bool) + Send + 'static) {
    if locked(&PDFIUM_FAILED_AT).is_some_and(|t| t.elapsed() < PDFIUM_RETRY) {
        return;
    }
    if PDFIUM_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("pdfium-download".into())
        .spawn(move || {
            let ok = match tier1::data_root() {
                Some(root) => install_pdfium_with(
                    &root,
                    &Manifest::embedded(),
                    &FetchOptions::default(),
                    &mut |_, _| {},
                )
                .is_ok(),
                None => false,
            };
            *locked(&PDFIUM_FAILED_AT) = (!ok).then(Instant::now);
            PDFIUM_RUNNING.store(false, Ordering::SeqCst);
            done(ok);
        });
    if spawned.is_err() {
        PDFIUM_RUNNING.store(false, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------- ffmpeg on demand

static FFMPEG_RUNNING: AtomicBool = AtomicBool::new(false);
/// When the last automatic download failed, and why.
static FFMPEG_FAILED: Mutex<Option<(Instant, String)>> = Mutex::new(None);
/// (downloaded, total) bytes of the running download.
static FFMPEG_PROGRESS: Mutex<(u64, u64)> = Mutex::new((0, 0));
/// After a failed automatic download wait this long before trying again (offline machines); the
/// Retry button does not wait.
const FFMPEG_RETRY: Duration = Duration::from_secs(300);

/// Where the ffmpeg fetch stands, for Settings / Setup.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FfmpegFetch {
    /// "idle" | "downloading" | "failed"
    pub state: &'static str,
    pub downloaded: u64,
    pub total: u64,
    pub error: Option<String>,
}

pub fn ffmpeg_fetch_state() -> FfmpegFetch {
    let (downloaded, total) = *locked(&FFMPEG_PROGRESS);
    if FFMPEG_RUNNING.load(Ordering::SeqCst) {
        return FfmpegFetch {
            state: "downloading",
            downloaded,
            total,
            error: None,
        };
    }
    match locked(&FFMPEG_FAILED).as_ref() {
        Some((_, e)) => FfmpegFetch {
            state: "failed",
            downloaded: 0,
            total: 0,
            error: Some(e.clone()),
        },
        None => FfmpegFetch {
            state: "idle",
            downloaded: 0,
            total: 0,
            error: None,
        },
    }
}

/// Download the pinned ffmpeg in the background (the first time audio / video is queued and no
/// usable ffmpeg is on the machine). At most one download runs at a time; a failure is retried after
/// [`FFMPEG_RETRY`]. `done(ok)` runs on the download thread.
pub fn request_ffmpeg(done: impl FnOnce(bool) + Send + 'static) {
    if locked(&FFMPEG_FAILED)
        .as_ref()
        .is_some_and(|(t, _)| t.elapsed() < FFMPEG_RETRY)
    {
        return;
    }
    start_ffmpeg(done);
}

/// The Retry button: forget a failure and try now.
pub fn retry_ffmpeg(done: impl FnOnce(bool) + Send + 'static) {
    *locked(&FFMPEG_FAILED) = None;
    start_ffmpeg(done);
}

fn start_ffmpeg(done: impl FnOnce(bool) + Send + 'static) {
    if FFMPEG_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    *locked(&FFMPEG_PROGRESS) = (0, Manifest::embedded().ffmpeg.map_or(0, |f| f.size));
    let spawned = std::thread::Builder::new()
        .name("ffmpeg-download".into())
        .spawn(move || {
            let r = match tier1::data_root() {
                Some(root) => install_ffmpeg_with(
                    &root,
                    &Manifest::embedded(),
                    &FetchOptions::default(),
                    &mut |_, p| {
                        let mut g = locked(&FFMPEG_PROGRESS);
                        g.0 = p.downloaded;
                        if let Some(t) = p.total {
                            g.1 = t;
                        }
                    },
                )
                .map(|_| ())
                .map_err(|e| e.to_string()),
                None => Err("LOCALAPPDATA is not set".to_string()),
            };
            *locked(&FFMPEG_FAILED) = r.as_ref().err().map(|e| (Instant::now(), e.clone()));
            tier1::media::forget_ffmpeg_lookup();
            FFMPEG_RUNNING.store(false, Ordering::SeqCst);
            done(r.is_ok());
        });
    if spawned.is_err() {
        FFMPEG_RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Settings / Setup "Retry" for the audio / video tools.
#[tauri::command]
pub fn ffmpeg_retry(app: AppHandle) {
    let worker = app.state::<tier1::Handle>().get().ok();
    retry_ffmpeg(move |ok| {
        if let Some(t) = worker.filter(|_| ok) {
            t.kick();
        }
    });
}

// ---------------------------------------------------------------- Tauri state + commands

/// Tauri managed state: one download at a time, with a cancel flag.
#[derive(Default)]
pub struct Models {
    running: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    detected: Arc<Mutex<Option<Detected>>>,
}

fn detect_cached(slot: &Mutex<Option<Detected>>) -> Detected {
    locked(slot).get_or_insert_with(detect_backend).clone()
}

impl Models {
    /// The detected GPU backend (cached after the first, slower, call).
    pub fn detected(&self) -> Detected {
        detect_cached(&self.detected)
    }
}

/// Clears the running flag even if the download thread panics.
struct RunGuard(Arc<AtomicBool>);
impl Drop for RunGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn models_plan(m: State<'_, Models>) -> Result<Plan, String> {
    let (slot, running) = (m.detected.clone(), m.running.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let root = tier1::data_root().ok_or("LOCALAPPDATA is not set")?;
        Ok(build_plan(
            &root,
            &Manifest::embedded(),
            &detect_cached(&slot),
            running.load(Ordering::SeqCst),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Start the background download of what is missing in `groups` (one download at a time).
pub fn start_download(app: &AppHandle, groups: Vec<Group>) -> Result<(), String> {
    if groups.is_empty() {
        return Err("Nothing to download".into());
    }
    let m = app.state::<Models>();
    let root = tier1::data_root().ok_or("LOCALAPPDATA is not set")?;
    if m.running.swap(true, Ordering::SeqCst) {
        return Err("A download is already running".into());
    }
    m.cancel.store(false, Ordering::SeqCst);
    let guard = RunGuard(m.running.clone());
    let (cancel, slot) = (m.cancel.clone(), m.detected.clone());
    let worker = app.state::<tier1::Handle>().get().ok();
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("models-download".into())
        .spawn(move || {
            let backend = detect_cached(&slot).backend;
            let opts = FetchOptions {
                cancel: Some(cancel),
                ..FetchOptions::default()
            };
            let import = configured_dirs(&root);
            let r = run_download(
                &root,
                &Manifest::embedded(),
                backend,
                &groups,
                &import,
                &opts,
                EMIT_EVERY,
                &mut |ev| {
                    let _ = app.emit("models-progress", ev);
                },
            );
            if r.is_ok() {
                if groups.contains(&Group::Pdfium) {
                    *locked(&PDFIUM_FAILED_AT) = None;
                }
                if let Some(t) = &worker {
                    t.kick(); // leave models_missing now instead of at the next 30 s poll
                }
            }
            drop(guard);
            let _ = app.emit(
                "models-done",
                DoneEvent {
                    ok: r.is_ok(),
                    error: r.err(),
                },
            );
        });
    spawned.map(|_| ()).map_err(|e| e.to_string())
}

/// `groups`: only these components (a Settings row; `["reranker"]` fetches the optional reranker);
/// otherwise the default set, plus the parser with `include_parser` (the Setup panel). The reranker
/// is never part of the default set.
#[tauri::command]
pub fn models_download(
    app: AppHandle,
    include_parser: Option<bool>,
    groups: Option<Vec<Group>>,
) -> Result<(), String> {
    start_download(&app, pick_groups(include_parser.unwrap_or(false), groups))
}

fn pick_groups(include_parser: bool, groups: Option<Vec<Group>>) -> Vec<Group> {
    groups.unwrap_or_else(|| {
        let mut g = DEFAULT_GROUPS.to_vec();
        if include_parser {
            g.push(Group::Parser);
        }
        g
    })
}

/// Zero-setup first run: when the default Tier 1 set (llama build, EmbeddingGemma-2, pdfium) is
/// incomplete, start downloading it in the background without waiting for a click. The optional
/// document parser is left to the Setup panel. Runs once per app start (off the main thread: GPU
/// detection shells out to nvidia-smi).
pub fn auto_download(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("models-auto".into())
        .spawn(move || {
            let Some(root) = tier1::data_root() else {
                return;
            };
            let det = app.state::<Models>().detected();
            let plan = build_plan(&root, &Manifest::embedded(), &det, false);
            if !needs_download(&plan) {
                return;
            }
            if let Err(e) = start_download(&app, DEFAULT_GROUPS.to_vec()) {
                eprintln!("winseek: automatic model download not started: {e}");
            }
        });
}

/// True when a non-optional item is missing.
fn needs_download(plan: &Plan) -> bool {
    plan.items.iter().any(|i| !i.present && !i.optional)
}

#[tauri::command]
pub fn models_cancel(m: State<'_, Models>) {
    m.cancel.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use winseek_llama::install::{find_server_exe, install_dir};
    use winseek_llama::manifest::{Asset, LlamaManifest, ModelEntry, PdfiumManifest};
    use winseek_llama::sha256_hex;

    fn det(b: Backend) -> Detected {
        Detected {
            backend: b,
            gpu_name: Some("GPU".into()),
            driver_version: None,
        }
    }

    #[test]
    fn plan_lists_zips_and_models_with_sizes() {
        let d = tempfile::tempdir().unwrap();
        let man = Manifest::embedded();
        let p = build_plan(d.path(), &man, &det(Backend::Cuda12), false);
        let names: Vec<_> = p.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names[0], format!("llama.cpp {} (CUDA 12)", man.llama.build));
        assert_eq!(names[1], "CUDA runtime libraries");
        assert_eq!(
            &names[2..],
            [
                "EmbeddingGemma-2 model",
                "EmbeddingGemma-2 vision projector",
                "PDF engine (pdfium 7881)",
                "Document parser model",
                "Document parser vision projector",
                "Layout model (PP-DocLayoutV4)",
                "Layout runtime (ONNX Runtime)",
                "Reranker model"
            ]
        );
        assert!(p.items.iter().all(|i| !i.present));
        let optional: Vec<_> = p
            .items
            .iter()
            .filter(|i| i.optional)
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(
            optional,
            [
                "Document parser model",
                "Document parser vision projector",
                "Layout model (PP-DocLayoutV4)",
                "Layout runtime (ONNX Runtime)",
                "Reranker model"
            ],
            "only the parser (with its layout stage) and the reranker are optional"
        );
        let rr = p.items.iter().find(|i| i.name == "Reranker model").unwrap();
        assert_eq!((rr.bytes, rr.group), (Some(494_879_136), Group::Reranker));
        let parser_bytes: u64 = p
            .items
            .iter()
            .filter(|i| i.optional && i.group == Group::Parser)
            .filter_map(|i| i.bytes)
            .sum();
        let entry = man.model(parser::MODEL_ID, ModelProfile::Default).unwrap();
        let ort = man.onnxruntime.as_ref().unwrap();
        let runtime = ort.size + ort.directml.as_ref().unwrap().size;
        assert_eq!(
            parser_bytes,
            entry.files.iter().map(|f| f.size).sum::<u64>() + runtime,
            "sizes come from the manifest"
        );
        assert!(
            parser_bytes > 2_000_000_000 && parser_bytes < 2_400_000_000,
            "about 2.2 GB: {parser_bytes}"
        );
        assert_eq!(
            p.total_bytes_missing,
            265_217_350 + 391_443_627 + 309_855_456 + 554_821_024 + 3_733_154,
            "the optional parser is not in the default total"
        );
        assert!(!p.size_unknown && !p.downloading);
        assert_eq!(p.backend, Backend::Cuda12);
        let cpu = build_plan(d.path(), &man, &det(Backend::Cpu), true);
        assert_eq!(cpu.items.len(), 9);
        assert!(cpu.downloading);
        assert_eq!(serde_json::to_value(&cpu).unwrap()["backend"], "cpu");
    }

    #[test]
    fn plan_marks_present_files_and_installed_llama() {
        let d = tempfile::tempdir().unwrap();
        let man = Manifest::embedded();
        let models = embedder::models_dir(d.path());
        std::fs::create_dir_all(&models).unwrap();
        let (m, _) = embedder::model_paths(&man, &models).unwrap();
        std::fs::write(m, b"x").unwrap();
        let dir = install_dir(d.path(), &man.llama.build, Backend::Vulkan);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("llama-server.exe"), b"x").unwrap();
        assert!(find_server_exe(&dir).is_some());
        let p = build_plan(d.path(), &man, &det(Backend::Vulkan), false);
        let present: Vec<_> = p.items.iter().map(|i| i.present).collect();
        assert_eq!(
            present,
            [true, true, false, false, false, false, false, false, false]
        );
        assert_eq!(p.total_bytes_missing, 554_821_024 + 3_733_154);
        assert!(!p.size_unknown);
    }

    #[test]
    fn tracker_overall_counts_only_missing_items() {
        let items = vec![
            PlanItem {
                name: "zip".into(),
                bytes: None,
                present: false,
                optional: false,
                group: Group::Llama,
            },
            PlanItem {
                name: "have".into(),
                bytes: Some(500),
                present: true,
                optional: false,
                group: Group::Embedder,
            },
            PlanItem {
                name: "model".into(),
                bytes: Some(1000),
                present: false,
                optional: false,
                group: Group::Embedder,
            },
        ];
        let mut t = Tracker::new(&items);
        let e = t.update(
            "zip",
            Progress {
                downloaded: 50,
                total: Some(200),
            },
        );
        assert_eq!(
            (e.downloaded, e.overall_downloaded, e.overall_total),
            (50, 50, 1200)
        ); // learned zip size
        let e = t.finish("zip");
        assert_eq!((e.downloaded, e.overall_downloaded), (200, 200));
        let e = t.update(
            "model",
            Progress {
                downloaded: 300,
                total: Some(1000),
            },
        );
        assert_eq!(
            (e.overall_downloaded, e.overall_total, e.total),
            (500, 1200, Some(1000))
        );
        // unknown names are harmless
        assert_eq!(
            t.update(
                "nope",
                Progress {
                    downloaded: 1,
                    total: None
                }
            )
            .overall_downloaded,
            500
        );
    }

    #[test]
    fn throttle_limits_rate() {
        let mut th = Throttle {
            every: Duration::from_millis(100),
            last: None,
        };
        let t0 = Instant::now();
        assert!(th.allow(t0));
        assert!(!th.allow(t0 + Duration::from_millis(50)));
        assert!(th.allow(t0 + Duration::from_millis(100)));
        assert!(!th.allow(t0 + Duration::from_millis(150)));
    }

    /// Loopback server (no internet): serves `files` by path for up to `conns` connections.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, conns: usize) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..conns {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                match files.iter().find(|(p, _)| *p == path) {
                    Some((_, b)) => {
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            b.len()
                        );
                        let _ = s.write_all(b);
                    }
                    None => {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        base
    }

    /// A tiny pdfium-binaries style archive: the DLL under `bin/`, plus a neighbour that must be ignored.
    fn pdfium_tgz() -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (n, c) in [
            ("LICENSE", &b"lic"[..]),
            ("bin/pdfium.dll", &b"fake-dll"[..]),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_size(c.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, n, c).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn test_manifest(base: &str, a: &[u8], b: &[u8]) -> Manifest {
        let file = |role, name: &str, body: &[u8]| ModelFile {
            role,
            url: format!("{base}/{name}"),
            sha256: sha256_hex(body),
            size: body.len() as u64,
            name: None,
            mirrors: vec![],
        };
        let tgz = pdfium_tgz();
        Manifest {
            llama: LlamaManifest {
                build: "b1".into(),
                assets: Vec::<Asset>::new(),
            },
            pdfium: PdfiumManifest {
                build: "7881".into(),
                url: format!("{base}/pdfium.tgz"),
                sha256: sha256_hex(&tgz),
                size: tgz.len() as u64,
                member: "bin/pdfium.dll".into(),
            },
            ffmpeg: None,
            onnxruntime: None,
            models: vec![ModelEntry {
                id: embedder::MODEL_ID.into(),
                profile: ModelProfile::Default,
                files: vec![
                    file(ModelRole::Model, "m.gguf", a),
                    file(ModelRole::Mmproj, "p.gguf", b),
                ],
            }],
        }
    }

    fn quick(cancel: Option<Arc<AtomicBool>>) -> FetchOptions {
        FetchOptions {
            backoff_base: Duration::from_millis(1),
            max_attempts: 1,
            cancel,
            ..FetchOptions::default()
        }
    }

    #[test]
    fn downloads_models_from_loopback_with_progress() {
        let (a, b) = (vec![7u8; 600_000], vec![9u8; 300_000]);
        let base = serve(
            vec![
                ("/m.gguf", a.clone()),
                ("/p.gguf", b.clone()),
                ("/pdfium.tgz", pdfium_tgz()),
            ],
            3,
        );
        let man = test_manifest(&base, &a, &b);
        let d = tempfile::tempdir().unwrap();
        let mut evs = Vec::new();
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |e| evs.push(e),
        )
        .unwrap();
        let (m, p) = embedder::model_paths(&man, &embedder::models_dir(d.path())).unwrap();
        assert_eq!(std::fs::read(m).unwrap(), a);
        assert_eq!(std::fs::read(p).unwrap(), b);
        let last = evs.last().unwrap();
        let tgz_len = pdfium_tgz().len() as u64;
        assert_eq!(
            (last.overall_downloaded, last.overall_total),
            (900_000 + tgz_len, 900_000 + tgz_len)
        );
        // the DLL was unpacked to the versioned location, without its archive neighbours
        assert_eq!(
            std::fs::read(winseek_llama::install::pdfium_path(d.path(), &man.pdfium)).unwrap(),
            b"fake-dll"
        );
        assert!(!d
            .path()
            .join("pdfium")
            .join("7881")
            .join("LICENSE")
            .exists());
        assert!(evs.iter().any(|e| e.item == "PDF engine (pdfium 7881)"));
        assert!(evs
            .windows(2)
            .all(|w| w[0].overall_downloaded <= w[1].overall_downloaded));
        assert!(
            evs.iter().any(|e| e.item == "EmbeddingGemma-2 model")
                && evs.iter().any(|e| e.item.ends_with("projector"))
        );
        // already present -> nothing to do (no server left to answer)
        let mut n = 0;
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |_| n += 1,
        )
        .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn cancel_keeps_part_and_resumes() {
        let (a, b) = (vec![7u8; 900_000], vec![9u8; 10]);
        let base = serve(
            vec![
                ("/m.gguf", a.clone()),
                ("/p.gguf", b.clone()),
                ("/pdfium.tgz", pdfium_tgz()),
            ],
            4,
        );
        let man = test_manifest(&base, &a, &b);
        let d = tempfile::tempdir().unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let f2 = flag.clone();
        let r = run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(Some(flag.clone())),
            Duration::ZERO,
            &mut |e| {
                if e.downloaded > 0 {
                    f2.store(true, Ordering::SeqCst);
                }
            },
        );
        assert_eq!(r, Err("cancelled".to_string()));
        let (m, p) = embedder::model_paths(&man, &embedder::models_dir(d.path())).unwrap();
        assert!(!m.exists() && !p.exists());
        let mut part = m.clone().into_os_string();
        part.push(".part");
        assert!(Path::new(&part).is_file());
        // resume: this server ignores Range and restarts, which fetch handles
        flag.store(false, Ordering::SeqCst);
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(Some(flag)),
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(std::fs::read(m).unwrap(), a);
        assert_eq!(std::fs::read(p).unwrap(), b);
    }

    #[test]
    fn import_dir_replaces_the_download() {
        let (a, b) = (vec![7u8; 4000], vec![9u8; 3000]);
        // only pdfium is served: both model files must come from the import folder
        let base = serve(vec![("/pdfium.tgz", pdfium_tgz())], 1);
        let man = test_manifest(&base, &a, &b);
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("repo")).unwrap();
        std::fs::write(src.path().join("repo").join("m.gguf"), &a).unwrap();
        std::fs::write(src.path().join("p.gguf"), &b).unwrap();
        let d = tempfile::tempdir().unwrap();
        let mut evs = Vec::new();
        let import = vec![src.path().to_path_buf()];
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &import,
            &quick(None),
            Duration::ZERO,
            &mut |e| evs.push(e),
        )
        .unwrap();
        let (m, p) = embedder::model_paths(&man, &embedder::models_dir(d.path())).unwrap();
        assert_eq!(
            (std::fs::read(m).unwrap(), std::fs::read(p).unwrap()),
            (a, b)
        );
        assert!(evs
            .iter()
            .any(|e| e.item == "EmbeddingGemma-2 model" && e.downloaded == 4000));
        let last = evs.last().unwrap();
        assert_eq!(last.overall_downloaded, last.overall_total);
    }

    #[test]
    fn needs_download_ignores_optional() {
        let d = tempfile::tempdir().unwrap();
        let mut p = build_plan(d.path(), &Manifest::embedded(), &det(Backend::Cpu), false);
        assert!(needs_download(&p));
        for i in p.items.iter_mut().filter(|i| !i.optional) {
            i.present = true;
        }
        assert!(
            !needs_download(&p),
            "the optional parser and reranker never trigger the automatic download"
        );
    }

    #[test]
    fn http_failure_is_reported() {
        let base = serve(vec![], 1);
        let man = test_manifest(&base, b"a", b"b");
        let d = tempfile::tempdir().unwrap();
        let r = run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(r.unwrap_err().contains("404"));
    }

    #[test]
    fn plan_items_carry_their_group() {
        let d = tempfile::tempdir().unwrap();
        let p = build_plan(
            d.path(),
            &Manifest::embedded(),
            &det(Backend::Cuda12),
            false,
        );
        let groups: Vec<_> = p.items.iter().map(|i| i.group).collect();
        use Group::*;
        assert_eq!(
            groups,
            [Llama, Llama, Embedder, Embedder, Pdfium, Parser, Parser, Parser, Parser, Reranker]
        );
        assert!(p
            .items
            .iter()
            .all(|i| i.optional == matches!(i.group, Parser | Reranker)));
        assert_eq!(
            serde_json::to_value(&p.items[4]).unwrap()["group"],
            "pdfium"
        );
        assert_eq!(
            serde_json::from_str::<Vec<Group>>(r#"["embedder","parser","reranker"]"#).unwrap(),
            [Embedder, Parser, Reranker]
        );
    }

    #[test]
    fn pick_groups_defaults_to_first_run_set() {
        assert_eq!(pick_groups(false, None), DEFAULT_GROUPS);
        assert!(!DEFAULT_GROUPS.contains(&Group::Reranker));
        assert!(!pick_groups(true, None).contains(&Group::Reranker));
        assert_eq!(
            pick_groups(false, Some(vec![Group::Reranker])),
            [Group::Reranker],
            "the reranker is fetched on request only"
        );
        assert_eq!(
            pick_groups(true, None),
            [Group::Llama, Group::Embedder, Group::Pdfium, Group::Parser]
        );
        assert_eq!(
            pick_groups(true, Some(vec![Group::Pdfium])),
            [Group::Pdfium],
            "a Settings row fetches only its own part"
        );
    }

    #[test]
    fn one_group_alone_and_retry_after_failure() {
        let (a, b) = (vec![7u8; 1000], vec![9u8; 500]);
        let d = tempfile::tempdir().unwrap();
        // first attempt: the server has nothing -> error, nothing installed
        let down = serve(vec![], 1);
        let r = run_download(
            d.path(),
            &test_manifest(&down, &a, &b),
            Backend::Cpu,
            &[Group::Pdfium],
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(r.unwrap_err().contains("404"));
        // retry (same root, the server is back): only pdfium is fetched, the models stay missing
        let up = serve(vec![("/pdfium.tgz", pdfium_tgz())], 1);
        let man = test_manifest(&up, &a, &b);
        let mut evs = Vec::new();
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &[Group::Pdfium],
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |e| evs.push(e),
        )
        .unwrap();
        assert!(winseek_llama::install::pdfium_path(d.path(), &man.pdfium).is_file());
        assert!(
            evs.iter().all(|e| e.item == "PDF engine (pdfium 7881)"),
            "progress names only the requested part"
        );
        let (m, p) = embedder::model_paths(&man, &embedder::models_dir(d.path())).unwrap();
        assert!(!m.exists() && !p.exists());
        let plan = build_plan(d.path(), &man, &det(Backend::Cpu), false);
        let present: Vec<_> = plan.items.iter().map(|i| (i.group, i.present)).collect();
        assert_eq!(
            present,
            [
                (Group::Embedder, false),
                (Group::Embedder, false),
                (Group::Pdfium, true)
            ]
        );
    }

    #[test]
    fn parser_files_are_only_downloaded_on_request() {
        let (a, b, pm, pp, pl) = (
            vec![7u8; 1000],
            vec![9u8; 500],
            vec![3u8; 800],
            vec![4u8; 400],
            vec![5u8; 300],
        );
        let base = serve(
            vec![
                ("/m.gguf", a.clone()),
                ("/p.gguf", b.clone()),
                ("/pdfium.tgz", pdfium_tgz()),
                ("/pm.gguf", pm.clone()),
                ("/pp.gguf", pp.clone()),
                ("/pl.onnx", pl.clone()),
            ],
            6,
        );
        let mut man = test_manifest(&base, &a, &b);
        let file = |role, name: &str, body: &[u8]| ModelFile {
            role,
            url: format!("{base}/{name}"),
            sha256: sha256_hex(body),
            size: body.len() as u64,
            name: None,
            mirrors: vec![],
        };
        let layout = ModelFile {
            role: ModelRole::Layout,
            url: format!("{base}/pl.onnx"),
            sha256: sha256_hex(&pl),
            size: pl.len() as u64,
            name: Some("PP-DocLayoutV4.onnx".into()),
            mirrors: vec![],
        };
        man.models.push(ModelEntry {
            id: parser::MODEL_ID.into(),
            profile: ModelProfile::Default,
            files: vec![
                file(ModelRole::Model, "pm.gguf", &pm),
                file(ModelRole::Mmproj, "pp.gguf", &pp),
                layout,
            ],
        });
        let d = tempfile::tempdir().unwrap();
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &DEFAULT_GROUPS,
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        let (m, p) = parser::model_paths(&man, &embedder::models_dir(d.path())).unwrap();
        assert!(!m.exists() && !p.exists(), "the parser is off by default");
        assert!(
            parser::layout_path(&man, &embedder::models_dir(d.path())).is_some_and(|l| !l.exists())
        );
        let mut evs = Vec::new();
        run_download(
            d.path(),
            &man,
            Backend::Cpu,
            &[Group::Parser],
            &[],
            &quick(None),
            Duration::ZERO,
            &mut |e| evs.push(e),
        )
        .unwrap();
        assert_eq!(std::fs::read(&m).unwrap(), pm);
        assert_eq!(std::fs::read(&p).unwrap(), pp);
        let layout = parser::layout_path(&man, &embedder::models_dir(d.path())).unwrap();
        assert_eq!(
            layout.file_name().unwrap(),
            "PP-DocLayoutV4.onnx",
            "the manifest name is the stored name"
        );
        assert_eq!(std::fs::read(&layout).unwrap(), pl);
        let last = evs.last().unwrap();
        assert_eq!(
            (last.overall_downloaded, last.overall_total),
            (1500, 1500),
            "progress covers only what was fetched"
        );
        assert!(evs.iter().any(|e| e.item == "Document parser model"));
        assert!(evs
            .iter()
            .any(|e| e.item == "Layout model (PP-DocLayoutV4)"));
        let plan = build_plan(d.path(), &man, &det(Backend::Cpu), false);
        assert!(plan.items.iter().filter(|i| i.optional).all(|i| i.present));
    }

    #[test]
    fn old_parser_files_are_removed_but_nothing_else_is() {
        let d = tempfile::tempdir().unwrap();
        let dir = embedder::models_dir(d.path());
        std::fs::create_dir_all(&dir).unwrap();
        let old = [
            dir.join("Infinity-Parser2-Flash.Q4_K_M.gguf"),
            dir.join("Infinity-Parser2-Flash.mmproj-q8_0.gguf"),
        ];
        for p in &old {
            std::fs::write(p, b"old").unwrap();
        }
        let keep = dir.join("keep.gguf");
        std::fs::write(&keep, b"keep").unwrap();
        cleanup_old_parser_files(d.path());
        assert!(old.iter().all(|p| !p.exists()));
        assert!(keep.exists(), "only the two old parser files are touched");
    }
}
