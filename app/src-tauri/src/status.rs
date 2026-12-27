//! The status page: one command that gathers Tier 0 (searchd), Tier 1 (meaning index) and the
//! models/llama runtime into a single DTO, plus the page's two actions (rescan, rebuild).
//!
//! The Tier 0 probe talks to searchd over the pipe and may hang, so it runs on its own thread
//! with a short timeout; on failure that section reads "unavailable" and the rest still shows.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use winseek_llama::install::{pdfium_path, resolve_exe};
use winseek_llama::manifest::ModelRole;
use winseek_llama::{Detected, Manifest, ModelProfile, Profile};
use winseek_store::{ParseCounts, Store};

use crate::commands::AppState;
use crate::models::Models;
use crate::service;
use crate::source::{NameSource, Tier0Detail, VolumeDetail};
use crate::tier1::embedder::{self, RuntimeInfo};
use crate::tier1::parser;
use crate::tier1::pdf;
use crate::tier1::progress::{coverage, eta_secs};
use crate::tier1::route;
use crate::tier1::{self, ProgressDto, StatsDto, Tier1};

const TIER0_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Serialize)]
pub struct Tier0Dto {
    /// "searchd" | "demo" | "unavailable"
    pub source: &'static str,
    /// Windows service state: "not_installed" | "stopped" | "starting" | "running" | "stopping" | "unknown".
    pub service: String,
    pub uptime_s: Option<u64>,
    pub volumes: Vec<VolumeDetail>,
    /// Rescan only works against a live searchd.
    pub can_rescan: bool,
    /// Why rescan is off (tooltip), when it is.
    pub rescan_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tier1PageDto {
    /// "models_missing" | "idle" | "indexing" | "paused" | "unavailable"
    pub state: String,
    pub paused_reason: Option<&'static str>,
    pub error: Option<String>,
    pub stats: Option<StatsDto>,
    /// High-water finished / total of the current indexing run, 0..1.
    pub coverage: Option<f64>,
    /// Monotonic progress of the current indexing run (null when the worker is unavailable).
    pub progress: Option<ProgressDto>,
    /// Files waiting to be embedded.
    pub queue: u64,
    /// Files per second over the last minute (null when idle / unknown).
    pub rate: Option<f64>,
    pub eta_s: Option<u64>,
    pub can_rebuild: bool,
    /// Pages held by the on-demand extraction cache (the preview's "Extract text" results).
    pub parse_cache_pages: u64,
    /// Screenshots could not be read for text: no Windows OCR language is installed.
    pub ocr_unavailable: bool,
    /// Queued files that cannot run yet, and what they wait for.
    pub waiting: Vec<WaitingDto>,
    /// Failed files grouped by error (biggest first), a few example paths each.
    pub failed_reasons: Vec<ReasonDto>,
    /// Skipped files grouped by reason code (biggest first), a few example paths each.
    pub skipped_reasons: Vec<ReasonDto>,
    /// The audio / video tool (ffmpeg): where its automatic download stands. Null while nothing is
    /// queued for it or it is already usable.
    pub ffmpeg: Option<crate::models::FfmpegFetch>,
    /// Whether the meaning index matches this build (null when the worker is unavailable).
    pub index: Option<IndexStateDto>,
}

/// Queued files of one kind that wait for something that is not there.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WaitingDto {
    /// "pdf" | "audio" | "video"
    pub kind: String,
    pub count: u64,
    /// "pdf_reader_missing" | "pdf_reader_broken" | "ffmpeg_missing"
    pub why: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReasonDto {
    pub reason: String,
    pub count: u64,
    pub examples: Vec<String>,
    /// Raw technical detail per example (for a tooltip / copy); the sentence never shows it.
    pub details: Vec<String>,
}

/// Whether the meaning index matches this build: after an app update this is how the Settings
/// page can tell the user their index carried over — or that it is being rebuilt, and why.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IndexStateDto {
    /// The stamp the index carries.
    pub stamp: IndexMetaDto,
    /// The stamp this build would give a fresh index.
    pub current: IndexMetaDto,
    /// "current" (stamp matches this build) | "build_drift" (only the engine build differs; the
    /// probes decide) | "mismatch" (model / quant / budget / dims differ).
    pub state: &'static str,
    /// The last probe verdict (null before the first check of a store older than the feature).
    pub verdict: Option<IndexVerdictDto>,
    /// App version that last opened / verified this index.
    pub app_version: Option<String>,
    /// Unix seconds when the current index content was created or re-stamped.
    pub stamped_unix: Option<i64>,
    /// True when this build cannot use the index as-is. A rebuild always starts by itself; this
    /// only says whether one was needed.
    pub needs_rebuild: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IndexMetaDto {
    pub model_id: String,
    pub llama_build: String,
    pub quant: String,
    pub image_budget: u32,
    pub dims: u32,
}

impl From<&winseek_store::IndexMeta> for IndexMetaDto {
    fn from(m: &winseek_store::IndexMeta) -> Self {
        IndexMetaDto {
            model_id: m.model_id.clone(),
            llama_build: m.llama_build.clone(),
            quant: m.quant.clone(),
            image_budget: m.image_budget,
            dims: m.dims,
        }
    }
}

/// The verdict of the stored probe-vector comparison, parsed from the `provenance_verdict` setting.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IndexVerdictDto {
    /// "current" | "baselined" | "kept" | "moved" | "no_baseline" | "unverified"
    pub kind: String,
    /// Worst probe cosine, for kept / moved.
    pub cos: Option<f64>,
}

fn parse_verdict(raw: &str) -> IndexVerdictDto {
    let (kind, cos) = match raw.split_once(':') {
        Some((k, c)) => (k, c.parse::<f64>().ok()),
        None => (raw, None),
    };
    IndexVerdictDto {
        kind: kind.into(),
        cos,
    }
}

/// Everything that decides keep vs. rebuild, read from the store.
fn index_section(t: &Tier1) -> IndexStateDto {
    let (stamp, verdict, app_version, stamped_unix) = {
        let s = t.store.lock().unwrap_or_else(|e| e.into_inner());
        (
            s.stamp().clone(),
            s.get_setting(winseek_store::SETTING_PROVENANCE_VERDICT)
                .ok()
                .flatten(),
            s.get_setting(winseek_store::SETTING_INDEX_APP_VERSION)
                .ok()
                .flatten(),
            s.get_setting(winseek_store::SETTING_INDEX_STAMPED_UNIX)
                .ok()
                .flatten()
                .and_then(|v| v.parse().ok()),
        )
    };
    let current = embedder::index_meta(&Manifest::embedded().llama.build);
    let state = if stamp == current {
        "current"
    } else if stamp.same_but_build(&current) {
        "build_drift"
    } else {
        "mismatch"
    };
    IndexStateDto {
        stamp: (&stamp).into(),
        current: (&current).into(),
        state,
        verdict: verdict.as_deref().map(parse_verdict),
        app_version,
        stamped_unix,
        needs_rebuild: state != "current",
    }
}

fn reasons(g: Vec<winseek_store::ReasonGroup>) -> Vec<ReasonDto> {
    g.into_iter()
        .map(|g| ReasonDto {
            reason: g.reason,
            count: g.count,
            examples: g.examples,
            details: g.details,
        })
        .collect()
}

/// What the queued (pending) files are waiting for, from the kinds the worker holds back.
fn waiting_for(pending: Vec<(String, u64)>) -> Vec<WaitingDto> {
    pending
        .into_iter()
        .filter_map(|(kind, count)| {
            let why = match kind.as_str() {
                "pdf" if pdf::runtime().is_ok() => return None,
                "pdf" if pdf::locate_dll().is_some() => "pdf_reader_broken",
                "pdf" => "pdf_reader_missing",
                "audio" | "video" if tier1::media::locate_ffmpeg().is_none() => "ffmpeg_missing",
                _ => return None,
            };
            Some(WaitingDto { kind, count, why })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelFileDto {
    pub name: String,
    /// "model" | "mmproj"
    pub role: &'static str,
    pub expected_bytes: u64,
    /// On-disk size, null when the file is not there.
    pub bytes: Option<u64>,
}

/// The pinned pdfium runtime (PDF text + page images).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PdfiumDto {
    pub build: String,
    pub present: bool,
    /// "installed" | "override" (WINSEEK_PDFIUM) | "missing"
    pub source: &'static str,
    pub expected_bytes: u64,
    /// Size of the DLL's archive is what the manifest pins; this is the DLL on disk (null when missing).
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ServerDto {
    pub running: bool,
    pub port: Option<u16>,
    /// Seconds until the idle unload frees the GPU memory (only while running).
    pub unload_in_s: Option<u64>,
    /// The idle timeout itself.
    pub idle_unload_s: u64,
}

/// Parse queue counts.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ParserQueueDto {
    pub queued: u64,
    pub done: u64,
    pub failed: u64,
    /// Skipped by the parser (empty output / unsupported script); their previous text stays.
    pub skipped: u64,
}

/// What decides which images go to the parser (measured with `winseek-eval route`, see `tier1::route`).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RoutingDto {
    pub doc_min: f32,
    pub doc_margin: f32,
    pub screenshot_min_chars: usize,
    /// "parser routing thresholds: provisional" (guesses) vs. "tuned" (measured on the eval set)
    pub provisional: bool,
}

/// Progress of the current / most recent parse run: what was counted since the queue filled, not
/// the queue table's whole lifetime.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ParserRunDto {
    /// Unix seconds when the first page of this run was queued.
    pub started_unix: i64,
    pub done: u64,
    pub failed: u64,
    pub skipped: u64,
    /// Pages still waiting.
    pub left: u64,
    /// Everything this run will have handled once `left` reaches zero.
    pub total: u64,
    /// Unix seconds when the queue drained; null while the run is going.
    pub ended_unix: Option<i64>,
    /// Average pages per second over the run so far — a steady fallback when single pages take
    /// minutes and the trailing-minute rate keeps going stale.
    pub avg_rate: Option<f64>,
}

/// The page batch the document parser is reading right now.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ParserLiveDto {
    /// Path of the file whose batch went in flight first (a batch mixes files).
    pub path: String,
    /// Pages of this batch.
    pub pages: u32,
    /// Seconds since the batch was picked up.
    pub age_s: u64,
}

/// The document parser (PaddleOCR-VL-1.8): files, server, queue and the performance profile.
#[derive(Debug, Clone, Serialize)]
pub struct ParserDto {
    pub model_id: &'static str,
    /// Model files and a llama build are on disk: the parser can run.
    pub present: bool,
    pub files: Vec<ModelFileDto>,
    pub server: ServerDto,
    pub queue: ParserQueueDto,
    /// Pages per second over the last minute of parsing (null when the parser was not recently working).
    pub rate: Option<f64>,
    /// Seconds until the parse queue drains at that rate (null when idle or unknown).
    pub eta_s: Option<u64>,
    /// "low" | "balanced" | "fast"
    pub profile: &'static str,
    pub routing: RoutingDto,
    /// This burst of work since the queue filled (null on stores older than the feature).
    pub run: Option<ParserRunDto>,
    /// The page batch in flight right now, if any.
    pub live: Option<ParserLiveDto>,
}

/// What the worker knows about the parser (the status page does not wait for a running parse).
#[derive(Debug, Clone, Default)]
pub struct ParserState {
    pub rt: RuntimeInfo,
    pub counts: ParseCounts,
    pub profile: Profile,
    pub present: bool,
    /// Pages per second over the last minute of parsing.
    pub rate: Option<f64>,
    /// Progress of the current / last run.
    pub run: Option<winseek_store::ParseRun>,
    /// The page batch in flight right now.
    pub live: Option<crate::tier1::parse_pass::ParseLive>,
}

/// The optional reranker (Qwen3-Reranker): file, switch and server state.
#[derive(Debug, Clone, Serialize)]
pub struct RerankerDto {
    pub model_id: &'static str,
    /// Model file and a llama build are on disk.
    pub present: bool,
    /// Present and not switched off.
    pub enabled: bool,
    /// "off" | "warming" | "ready" | "error"
    pub state: &'static str,
    /// Why it cannot run here ("needs a graphics card"); absent when it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub files: Vec<ModelFileDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelsPageDto {
    pub llama_build: String,
    /// "cuda12" | "vulkan" | "cpu"
    pub backend: winseek_llama::Backend,
    pub gpu: Option<String>,
    pub llama_present: bool,
    pub model_id: &'static str,
    pub profile: &'static str,
    pub quant: &'static str,
    pub files: Vec<ModelFileDto>,
    pub pdfium: PdfiumDto,
    pub server: ServerDto,
    pub parser: ParserDto,
    pub reranker: RerankerDto,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusPageDto {
    pub tier0: Tier0Dto,
    pub tier1: Tier1PageDto,
    pub models: ModelsPageDto,
}

// ---------------------------------------------------------------- Tier 0

/// Run `f` on a helper thread and give up after `timeout`. Only one probe runs at a time
/// (`busy`): while an earlier one is still stuck, later polls report unavailable at once instead of piling up.
fn probe(
    busy: &'static AtomicBool,
    timeout: Duration,
    f: impl FnOnce() -> Tier0Detail + Send + 'static,
) -> Tier0Detail {
    let unavailable = || Tier0Detail {
        kind: "unavailable",
        uptime_s: None,
        volumes: vec![],
    };
    if busy.swap(true, Ordering::SeqCst) {
        return unavailable();
    }
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("status-tier0".into())
        .spawn(move || {
            let d = f();
            busy.store(false, Ordering::SeqCst);
            let _ = tx.send(d);
        });
    if spawned.is_err() {
        busy.store(false, Ordering::SeqCst);
        return unavailable();
    }
    rx.recv_timeout(timeout).unwrap_or_else(|_| unavailable())
}

fn tier0_dto(detail: Tier0Detail, service: String) -> Tier0Dto {
    let can_rescan = detail.kind == "searchd";
    let rescan_hint = match detail.kind {
        "searchd" => None,
        "demo" => Some("Needs the name service, which is not running.".to_string()),
        _ => Some("The name service is not answering.".to_string()),
    };
    Tier0Dto {
        source: detail.kind,
        service,
        uptime_s: detail.uptime_s,
        volumes: detail.volumes,
        can_rescan,
        rescan_hint,
    }
}

fn tier0_section(source: Arc<dyn NameSource>) -> Tier0Dto {
    static BUSY: AtomicBool = AtomicBool::new(false);
    tier0_dto(
        probe(&BUSY, TIER0_TIMEOUT, move || source.detail()),
        service::service_state(),
    )
}

// ---------------------------------------------------------------- Tier 1

fn tier1_section(t: Option<&Tier1>, unavailable: Option<String>) -> Tier1PageDto {
    let Some(t) = t else {
        return Tier1PageDto {
            state: "unavailable".into(),
            paused_reason: None,
            error: unavailable,
            stats: None,
            coverage: None,
            progress: None,
            queue: 0,
            rate: None,
            eta_s: None,
            can_rebuild: false,
            parse_cache_pages: 0,
            ocr_unavailable: false,
            waiting: vec![],
            failed_reasons: vec![],
            skipped_reasons: vec![],
            ffmpeg: None,
            index: None,
        };
    };
    let st = t.status();
    // Text-only files (searchable, vectors owed) are still waiting to be embedded. The coverage
    // and progress numbers come from the run's high-water counters, so they never move backward.
    let (cov, queue, progress) = st.stats.as_ref().map_or((None, 0, None), |s| {
        let waiting = s.pending + s.text_only;
        let progress = st.progress.unwrap_or(ProgressDto {
            done: s.done + s.failed,
            total: s.done + s.failed + waiting,
        });
        (coverage(progress.done, progress.total), waiting, Some(progress))
    });
    // Throughput only means something while the worker is actually embedding.
    let rate = if st.state == "indexing" {
        t.rate()
    } else {
        None
    };
    let (waiting, failed_reasons, skipped_reasons) = {
        let s = t.store.lock().unwrap_or_else(|e| e.into_inner());
        (
            waiting_for(s.pending_by_kind().unwrap_or_default()),
            reasons(s.reason_groups(false, 3, 12).unwrap_or_default()),
            reasons(s.reason_groups(true, 3, 12).unwrap_or_default()),
        )
    };
    let ffmpeg = waiting
        .iter()
        .any(|w| w.why == "ffmpeg_missing")
        .then(crate::models::ffmpeg_fetch_state);
    Tier1PageDto {
        waiting,
        ffmpeg,
        failed_reasons,
        skipped_reasons,
        eta_s: eta_secs(queue, rate),
        state: st.state,
        paused_reason: st.paused_reason,
        error: st.error,
        stats: st.stats,
        coverage: cov,
        progress,
        queue,
        rate,
        can_rebuild: true,
        parse_cache_pages: t
            .store
            .lock()
            .map(|s| s.parse_cache_count().unwrap_or(0))
            .unwrap_or(0),
        ocr_unavailable: t.store.lock().map(|s| ocr_unavailable(&s)).unwrap_or(false),
        index: Some(index_section(t)),
    }
}

/// The worker's `ocr_unavailable` store setting.
fn ocr_unavailable(store: &Store) -> bool {
    store
        .get_setting(tier1::process::SETTING_OCR_UNAVAILABLE)
        .ok()
        .flatten()
        .is_some()
}

// ---------------------------------------------------------------- Models

/// The default embedder's model files: expected size from the manifest, actual size from disk.
fn model_files(manifest: &Manifest, dir: &Path) -> Vec<ModelFileDto> {
    files_of(manifest, embedder::MODEL_ID, dir)
}

/// The files of the default entry for `id`: expected size from the manifest, actual size from disk.
fn files_of(manifest: &Manifest, id: &str, dir: &Path) -> Vec<ModelFileDto> {
    let Some(entry) = manifest.model(id, ModelProfile::Default) else {
        return vec![];
    };
    entry
        .files
        .iter()
        .map(|f| ModelFileDto {
            name: f.file_name().to_string(),
            role: match f.role {
                ModelRole::Model => "model",
                ModelRole::Mmproj => "mmproj",
                ModelRole::Layout => "layout",
            },
            expected_bytes: f.size,
            bytes: std::fs::metadata(dir.join(f.file_name()))
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len()),
        })
        .collect()
}

/// Where pdfium is: the pinned install, the dev override, or nowhere.
fn pdfium_section(
    root: Option<&Path>,
    manifest: &Manifest,
    env: Option<&std::ffi::OsStr>,
) -> PdfiumDto {
    let installed = root
        .map(|r| pdfium_path(r, &manifest.pdfium))
        .filter(|p| p.is_file());
    let found = pdf::locate_dll_in(env, root, manifest);
    let source = match (&found, &installed) {
        (None, _) => "missing",
        (Some(f), Some(i)) if f == i => "installed",
        _ => "override",
    };
    PdfiumDto {
        build: manifest.pdfium.build.clone(),
        present: found.is_some(),
        source,
        expected_bytes: manifest.pdfium.size,
        bytes: found
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len()),
    }
}

fn models_section(
    root: Option<&Path>,
    manifest: &Manifest,
    det: &Detected,
    rt: RuntimeInfo,
    parser: ParserState,
    reranker: tier1::RerankStatus,
) -> ModelsPageDto {
    ModelsPageDto {
        llama_build: manifest.llama.build.clone(),
        backend: det.backend,
        gpu: det.gpu_name.clone(),
        llama_present: root.is_some_and(|r| resolve_exe(r, manifest, det.backend).is_some()),
        model_id: embedder::MODEL_ID,
        // The performance profile the embedder server follows (not a model variant): the UI uses it
        // to say whether the server ever frees its GPU memory.
        profile: parser.profile.as_str(),
        quant: embedder::QUANT,
        files: root
            .map(|r| model_files(manifest, &embedder::models_dir(r)))
            .unwrap_or_default(),
        pdfium: pdfium_section(root, manifest, pdf::env_override().as_deref()),
        server: ServerDto {
            running: rt.running,
            port: rt.port,
            unload_in_s: rt.unload_in_s,
            idle_unload_s: embedder::IDLE_UNLOAD.as_secs(),
        },
        parser: parser_section(root, manifest, parser),
        reranker: RerankerDto {
            model_id: tier1::reranker::MODEL_ID,
            present: reranker.present,
            enabled: reranker.enabled,
            state: reranker.state,
            reason: reranker.reason,
            files: root
                .map(|r| {
                    files_of(
                        manifest,
                        tier1::reranker::MODEL_ID,
                        &embedder::models_dir(r),
                    )
                })
                .unwrap_or_default(),
        },
    }
}

fn parser_section(root: Option<&Path>, manifest: &Manifest, p: ParserState) -> ParserDto {
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let run = p.run.map(|r| ParserRunDto {
        started_unix: r.started_unix,
        done: r.done,
        failed: r.failed,
        skipped: r.skipped,
        left: r.left,
        total: r.total,
        ended_unix: r.ended_unix,
        avg_rate: r.avg_rate(now_unix),
    });
    // The trailing-minute rate goes stale whenever a page takes longer than its window; the run
    // average keeps an honest ETA on screen while pages are still completing.
    let rate = p.rate.or(run.as_ref().and_then(|r| r.avg_rate));
    let live = p.live.map(|l| ParserLiveDto {
        path: l.path,
        pages: l.pages as u32,
        age_s: l.at.elapsed().as_secs(),
    });
    ParserDto {
        model_id: parser::MODEL_ID,
        present: p.present,
        files: root
            .map(|r| files_of(manifest, parser::MODEL_ID, &embedder::models_dir(r)))
            .unwrap_or_default(),
        server: ServerDto {
            running: p.rt.running,
            port: p.rt.port,
            unload_in_s: p.rt.unload_in_s,
            idle_unload_s: parser::IDLE_UNLOAD.as_secs(),
        },
        queue: ParserQueueDto {
            queued: p.counts.queued,
            done: p.counts.done,
            failed: p.counts.failed,
            skipped: p.counts.skipped,
        },
        rate: p.rate,
        eta_s: eta_secs(p.counts.queued, rate),
        profile: p.profile.as_str(),
        routing: RoutingDto {
            doc_min: route::DOC_MIN,
            doc_margin: route::DOC_MARGIN,
            screenshot_min_chars: route::SCREENSHOT_MIN_CHARS,
            provisional: false,
        },
        run,
        live,
    }
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub async fn status_page(app: AppHandle) -> Result<StatusPageDto, String> {
    let a = app.clone();
    let t0 =
        tauri::async_runtime::spawn_blocking(move || tier0_section(a.state::<AppState>().source()));
    let rest = tauri::async_runtime::spawn_blocking(move || {
        let handle = app.state::<tier1::Handle>();
        let (worker, why) = match handle.get() {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e)),
        };
        let rt = worker
            .as_ref()
            .map(|t| t.runtime_info())
            .unwrap_or_default();
        let parser = worker
            .as_ref()
            .map(|t| ParserState {
                rt: t.parser_runtime(),
                counts: t.parse_counts(),
                profile: t.profile(),
                present: t.parser_present(),
                rate: t.parse_rate(),
                run: t.parse_run(),
                live: t.parse_live(),
            })
            .unwrap_or_default();
        let reranker = worker
            .as_ref()
            .map(|t| t.rerank_status())
            .unwrap_or(tier1::RerankStatus {
                present: false,
                enabled: false,
                state: "off",
                reason: None,
            });
        let det = app.state::<Models>().detected();
        let root = tier1::data_root();
        (
            tier1_section(worker.as_deref(), why),
            models_section(
                root.as_deref(),
                &Manifest::embedded(),
                &det,
                rt,
                parser,
                reranker,
            ),
        )
    });
    let tier0 = t0.await.map_err(|e| e.to_string())?;
    let (tier1, models) = rest.await.map_err(|e| e.to_string())?;
    Ok(StatusPageDto {
        tier0,
        tier1,
        models,
    })
}

/// Ask searchd to rebuild one volume's name index. Allowed for a normal user: the pipe grants
/// the interactive user read/write and searchd does not check elevation.
#[tauri::command]
pub async fn rescan_volume(app: AppHandle, letter: String) -> Result<(), String> {
    let mut chars = letter.chars();
    let (Some(l), None) = (chars.next(), chars.next()) else {
        return Err("Expected a single drive letter".into());
    };
    if !l.is_ascii_alphabetic() {
        return Err("Expected a drive letter".into());
    }
    let source = app.state::<AppState>().source();
    tauri::async_runtime::spawn_blocking(move || source.rescan(l.to_ascii_uppercase()))
        .await
        .map_err(|e| e.to_string())?
}

/// Drop every embedding and index the chosen folders again. The name index (Tier 0) is untouched.
#[tauri::command]
pub async fn tier1_rebuild(h: tauri::State<'_, tier1::Handle>) -> Result<(), String> {
    let t = h.get()?;
    tauri::async_runtime::spawn_blocking(move || {
        let meta = embedder::index_meta(&Manifest::embedded().llama.build);
        t.rebuild_with(|s| {
            s.reset_in_place(&meta)
                .map_err(|e| format!("reset store: {e}"))
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Drop every cached "Extract text" result (Settings › Maintenance). The next extraction of the
/// same content re-parses; nothing else changes (no rebuild, no re-embed). Returns rows removed.
#[tauri::command]
pub async fn parse_cache_clear(h: tauri::State<'_, tier1::Handle>) -> Result<u64, String> {
    let t = h.get()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut s = t.store.lock().unwrap_or_else(|e| e.into_inner());
        s.clear_parse_cache().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn detail(kind: &'static str) -> Tier0Detail {
        Tier0Detail {
            kind,
            uptime_s: Some(5),
            volumes: vec![],
        }
    }

    #[test]
    fn rescan_only_with_live_searchd() {
        let live = tier0_dto(detail("searchd"), "running".into());
        assert!(live.can_rescan && live.rescan_hint.is_none());
        for k in ["demo", "unavailable"] {
            let d = tier0_dto(detail(k), "stopped".into());
            assert!(!d.can_rescan, "{k}");
            assert!(d.rescan_hint.is_some(), "{k}");
        }
    }

    #[test]
    fn probe_returns_the_answer_and_frees_the_slot() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let d = probe(&BUSY, Duration::from_secs(5), || detail("searchd"));
        assert_eq!(d.kind, "searchd");
        assert!(!BUSY.load(Ordering::SeqCst));
    }

    #[test]
    fn probe_times_out_and_does_not_pile_up() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let (release, wait) = mpsc::channel::<()>();
        let d = probe(&BUSY, Duration::from_millis(50), move || {
            CALLS.fetch_add(1, Ordering::SeqCst);
            let _ = wait.recv();
            detail("searchd")
        });
        assert_eq!(d.kind, "unavailable");
        // The stuck probe still owns the slot: the next poll answers immediately without a new thread.
        let d2 = probe(&BUSY, Duration::from_secs(5), || {
            CALLS.fetch_add(1, Ordering::SeqCst);
            detail("searchd")
        });
        assert_eq!(d2.kind, "unavailable");
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        drop(release); // lets the stuck thread finish
        for _ in 0..100 {
            if !BUSY.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!BUSY.load(Ordering::SeqCst));
    }

    #[test]
    fn verdict_setting_parses_into_kind_and_cosine() {
        let v = parse_verdict("kept:0.99973");
        assert_eq!((v.kind.as_str(), v.cos), ("kept", Some(0.99973)));
        let v = parse_verdict("moved:0.41");
        assert_eq!((v.kind.as_str(), v.cos), ("moved", Some(0.41)));
        for raw in ["current", "baselined", "no_baseline", "unverified"] {
            let v = parse_verdict(raw);
            assert_eq!((v.kind.as_str(), v.cos), (raw, None));
        }
        let v = parse_verdict("kept:not-a-number");
        assert_eq!(
            (v.kind.as_str(), v.cos),
            ("kept", None),
            "a broken cosine degrades to kind only"
        );
    }

    #[test]
    fn model_files_report_disk_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let man = Manifest::embedded();
        let none = model_files(&man, dir.path());
        assert_eq!(none.len(), 2);
        assert!(none
            .iter()
            .all(|f| f.bytes.is_none() && f.expected_bytes > 0));
        assert_eq!(
            none.iter().map(|f| f.role).collect::<Vec<_>>(),
            ["model", "mmproj"]
        );
        std::fs::write(dir.path().join(&none[0].name), b"12345").unwrap();
        let some = model_files(&man, dir.path());
        assert_eq!(some[0].bytes, Some(5));
        assert_eq!(some[1].bytes, None);
    }

    #[test]
    fn models_section_without_a_data_root() {
        let det = Detected {
            backend: winseek_llama::Backend::Cpu,
            gpu_name: None,
            driver_version: None,
        };
        let m = models_section(
            None,
            &Manifest::embedded(),
            &det,
            RuntimeInfo {
                running: true,
                port: Some(8123),
                unload_in_s: Some(90),
            },
            ParserState::default(),
            tier1::RerankStatus {
                present: false,
                enabled: false,
                state: "off",
                reason: None,
            },
        );
        assert!(!m.llama_present && m.files.is_empty());
        assert_eq!(
            (
                m.server.running,
                m.server.port,
                m.server.unload_in_s,
                m.server.idle_unload_s
            ),
            (true, Some(8123), Some(90), 120)
        );
        assert_eq!(m.model_id, "embeddinggemma-2");
    }

    #[test]
    fn pdfium_section_reports_install_override_or_missing() {
        let man = Manifest::embedded();
        let dir = tempfile::tempdir().unwrap();
        let none = pdfium_section(Some(dir.path()), &man, None);
        assert_eq!(
            (none.present, none.source, none.bytes),
            (false, "missing", None)
        );
        assert_eq!(
            (none.build.as_str(), none.expected_bytes),
            ("7881", 3_733_154)
        );
        let dll = pdfium_path(dir.path(), &man.pdfium);
        std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
        std::fs::write(&dll, b"12345").unwrap();
        let inst = pdfium_section(Some(dir.path()), &man, None);
        assert_eq!(
            (inst.present, inst.source, inst.bytes),
            (true, "installed", Some(5))
        );
        let dev = dir.path().join("dev.dll");
        std::fs::write(&dev, b"123").unwrap();
        let ov = pdfium_section(Some(dir.path()), &man, Some(dev.as_os_str()));
        assert_eq!(
            (ov.present, ov.source, ov.bytes),
            (true, "override", Some(3))
        );
        assert_eq!(pdfium_section(None, &man, None).source, "missing");
    }

    #[test]
    fn queue_counts_text_only_files_as_waiting() {
        let mut s = Store::open_in_memory(&embedder::index_meta("test")).unwrap();
        let key = |n| winseek_store::FileKey {
            vol_guid: "{v}".into(),
            frn: n,
        };
        let id = s.upsert_file(&key(1), r"C:.pdf", 1, 1, "pdf").unwrap();
        let pend = [winseek_store::PendingVec {
            chunk: 0,
            kind: winseek_store::VecKind::Text,
            locator: None,
        }];
        s.complete_text_only(id, "h", &pend, &[(0, "words".into())])
            .unwrap();
        s.upsert_file(&key(2), r"C:.pdf", 1, 1, "pdf").unwrap();
        let t = Tier1::new(
            s,
            Box::new(NoModels),
            Box::new(tier1::parser::NoParser),
            winseek_store::Scopes::default(),
        );
        let page = tier1_section(Some(&t), None);
        let st = page.stats.unwrap();
        assert_eq!((st.pending, st.text_only, st.done), (1, 1, 0));
        assert_eq!(page.queue, 2);
        assert_eq!(page.coverage, Some(0.0));
    }

    #[test]
    fn progress_holds_monotonic_across_edits_and_resets_on_rebuild() {
        let meta = embedder::index_meta("test");
        let mut s = Store::open_in_memory(&meta).unwrap();
        let key = |n| winseek_store::FileKey {
            vol_guid: "{v}".into(),
            frn: n,
        };
        let vec = || vec![1.0f32; meta.dims as usize];
        let complete = |s: &mut Store, id: winseek_store::FileId, n: u64| {
            s.complete(
                id,
                &format!("h{n}"),
                &[winseek_store::ChunkVec {
                    chunk: 0,
                    kind: winseek_store::VecKind::Image,
                    locator: None,
                    vec: vec(),
                }],
                &[],
            )
            .unwrap();
        };
        // Four files: two done, two waiting.
        let mut ids = Vec::new();
        for n in 1..=4u64 {
            let id = s
                .upsert_file(&key(n), &format!(r"C:\Pics\{n}.jpg"), 1, 1, "image")
                .unwrap();
            if n <= 2 {
                complete(&mut s, id, n);
            }
            ids.push(id);
        }
        let t = Tier1::new(
            s,
            Box::new(NoModels),
            Box::new(tier1::parser::NoParser),
            winseek_store::Scopes::default(),
        );
        let page = tier1_section(Some(&t), None);
        let p = page.progress.expect("progress is reported");
        assert_eq!((p.done, p.total), (2, 4));
        assert_eq!(page.coverage, Some(0.5));
        // One pending file finishes.
        {
            let mut s = t.store.lock().unwrap();
            complete(&mut s, ids[2], 3);
        }
        let page = tier1_section(Some(&t), None);
        assert_eq!(page.progress.map(|p| (p.done, p.total)), Some((3, 4)));
        assert_eq!(page.coverage, Some(0.75));
        // A done file is modified and drops back to pending: the numbers must not move back.
        {
            let mut s = t.store.lock().unwrap();
            s.upsert_file(&key(1), r"C:\Pics\1.jpg", 2, 2, "image")
                .unwrap();
        }
        let page = tier1_section(Some(&t), None);
        assert_eq!(page.progress.map(|p| (p.done, p.total)), Some((3, 4)));
        assert_eq!(page.coverage, Some(0.75));
        // A pending file fails: still counted as finished, total unchanged.
        {
            let mut s = t.store.lock().unwrap();
            s.fail(ids[3], "bad").unwrap();
        }
        let page = tier1_section(Some(&t), None);
        assert_eq!(page.progress.map(|p| (p.done, p.total)), Some((3, 4)));
        // A rebuild (new generation) resets the run: all four files are waiting again.
        t.rebuild_with(|s| s.reset_in_place(&meta).map_err(|e| e.to_string()))
            .unwrap();
        let page = tier1_section(Some(&t), None);
        let p = page.progress.expect("progress is reported");
        assert_eq!((p.done, p.total), (0, 4));
        assert_eq!(page.coverage, Some(0.0));
    }

    struct NoModels;
    impl tier1::embedder::Embedder for NoModels {
        fn embed_images(&mut self, _: &[Vec<u8>]) -> tier1::embedder::Result<Vec<Vec<f32>>> {
            Err(tier1::embedder::EmbedError::ModelsMissing)
        }
        fn embed_query(&mut self, _: &str) -> tier1::embedder::Result<Vec<f32>> {
            Err(tier1::embedder::EmbedError::ModelsMissing)
        }
        fn meta(&self) -> winseek_store::IndexMeta {
            embedder::index_meta("test")
        }
        fn models_present(&self) -> bool {
            false
        }
    }

    #[test]
    fn ocr_unavailable_follows_the_store_setting() {
        let mut s = Store::open_in_memory(&embedder::index_meta("test")).unwrap();
        assert!(!ocr_unavailable(&s));
        s.set_setting(tier1::process::SETTING_OCR_UNAVAILABLE, Some("1"))
            .unwrap();
        assert!(ocr_unavailable(&s));
        s.set_setting(tier1::process::SETTING_OCR_UNAVAILABLE, None)
            .unwrap();
        assert!(!ocr_unavailable(&s));
    }

    #[test]
    fn dto_json_shape() {
        let t1 = tier1_section(None, Some("open store: locked".into()));
        let page = StatusPageDto {
            tier0: tier0_dto(
                Tier0Detail {
                    kind: "searchd",
                    uptime_s: Some(61),
                    volumes: vec![VolumeDetail {
                        letter: "C".into(),
                        files: 10,
                        folders: 2,
                        state: "error".into(),
                        done: None,
                        total: None,
                        error: Some("journal".into()),
                        fs: "NTFS".into(),
                        monitor: "usn".into(),
                    }],
                },
                "running".into(),
            ),
            tier1: t1,
            models: models_section(
                None,
                &Manifest::embedded(),
                &Detected {
                    backend: winseek_llama::Backend::Vulkan,
                    gpu_name: Some("GPU".into()),
                    driver_version: None,
                },
                RuntimeInfo::default(),
                ParserState::default(),
                tier1::RerankStatus {
                    present: true,
                    enabled: false,
                    state: "off",
                    reason: Some("needs a graphics card"),
                },
            ),
        };
        let v = serde_json::to_value(&page).unwrap();
        assert_eq!(v["tier0"]["source"], "searchd");
        assert_eq!(v["tier0"]["volumes"][0]["error"], "journal");
        assert_eq!(v["tier0"]["can_rescan"], true);
        assert_eq!(v["tier1"]["state"], "unavailable");
        assert_eq!(v["tier1"]["error"], "open store: locked");
        assert_eq!(v["tier1"]["can_rebuild"], false);
        assert_eq!(v["tier1"]["ocr_unavailable"], false);
        assert!(v["tier1"]["coverage"].is_null() && v["tier1"]["eta_s"].is_null());
        assert!(v["tier1"]["progress"].is_null());
        assert_eq!(v["models"]["backend"], "vulkan");
        assert_eq!(v["models"]["pdfium"]["build"], "7881");
        assert_eq!(v["models"]["server"]["running"], false);
        assert_eq!(v["models"]["server"]["idle_unload_s"], 120);
        assert_eq!(v["models"]["parser"]["model_id"], "paddleocr-vl-1.8");
        assert_eq!(v["models"]["parser"]["queue"]["queued"], 0);
        assert_eq!(v["models"]["parser"]["queue"]["skipped"], 0);
        assert!(
            v["models"]["parser"]["rate"].is_null() && v["models"]["parser"]["eta_s"].is_null()
        );
        assert_eq!(v["models"]["parser"]["profile"], "balanced");
        assert_eq!(v["models"]["parser"]["routing"]["provisional"], false);
        assert_eq!(v["models"]["reranker"]["model_id"], "qwen3-reranker-0.6b");
        assert_eq!(v["models"]["reranker"]["present"], true);
        assert_eq!(v["models"]["reranker"]["enabled"], false);
        assert_eq!(v["models"]["reranker"]["state"], "off");
        assert_eq!(v["models"]["reranker"]["reason"], "needs a graphics card");
        assert!(v["models"]["reranker"]["files"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn parser_section_reports_files_server_queue_and_profile() {
        let man = Manifest::embedded();
        let dir = tempfile::tempdir().unwrap();
        let models = embedder::models_dir(dir.path());
        std::fs::create_dir_all(&models).unwrap();
        let state = ParserState {
            rt: RuntimeInfo {
                running: true,
                port: Some(9001),
                unload_in_s: Some(42),
            },
            counts: ParseCounts {
                queued: 7,
                done: 3,
                failed: 1,
                skipped: 2,
            },
            profile: Profile::Fast,
            present: false,
            rate: Some(0.25),
            run: Some(winseek_store::ParseRun {
                started_unix: 0,
                done: 4,
                failed: 0,
                skipped: 0,
                left: 7,
                total: 11,
                ended_unix: None,
            }),
            live: None,
        };
        let none = parser_section(Some(dir.path()), &man, state.clone());
        assert_eq!(none.files.len(), 3);
        assert!(none
            .files
            .iter()
            .all(|f| f.bytes.is_none() && f.expected_bytes > 0));
        assert_eq!(
            none.files.iter().map(|f| f.role).collect::<Vec<_>>(),
            ["model", "mmproj", "layout"]
        );
        assert_eq!(none.files[0].name, "PaddleOCR-VL-1.8-GGUF.gguf");
        assert_eq!(none.files[2].name, "PP-DocLayoutV4.onnx");
        assert_eq!(
            (
                none.server.running,
                none.server.port,
                none.server.unload_in_s,
                none.server.idle_unload_s
            ),
            (true, Some(9001), Some(42), 120)
        );
        assert_eq!(
            none.queue,
            ParserQueueDto {
                queued: 7,
                done: 3,
                failed: 1,
                skipped: 2
            }
        );
        assert_eq!(
            (none.rate, none.eta_s),
            (Some(0.25), Some(28)),
            "7 queued pages at 0.25 pages/s"
        );
        assert_eq!(
            none.run.map(|r| (r.done, r.left, r.total)),
            Some((4, 7, 11)),
            "the run rides along"
        );
        assert_eq!((none.profile, none.present), ("fast", false));
        assert_eq!(
            (
                none.routing.doc_min,
                none.routing.doc_margin,
                none.routing.screenshot_min_chars
            ),
            (0.60, 0.04, 200)
        );
        assert!(
            !none.routing.provisional,
            "measured with winseek-eval route"
        );
        std::fs::write(models.join(&none.files[1].name), b"abc").unwrap();
        let some = parser_section(Some(dir.path()), &man, state);
        assert_eq!((some.files[0].bytes, some.files[1].bytes), (None, Some(3)));
        assert!(parser_section(None, &man, ParserState::default())
            .files
            .is_empty());

        // A stale trailing rate falls back to the run average for the ETA: 6 pages in 30 s
        // (vision parsing is slow enough that the minute-window rate keeps going stale).
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let slow = ParserState {
            counts: ParseCounts {
                queued: 30,
                done: 6,
                failed: 0,
                skipped: 0,
            },
            rate: None,
            run: Some(winseek_store::ParseRun {
                started_unix: now - 30,
                done: 6,
                failed: 0,
                skipped: 0,
                left: 30,
                total: 36,
                ended_unix: None,
            }),
            ..ParserState::default()
        };
        let s = parser_section(None, &man, slow);
        assert!(s.rate.is_none(), "the trailing rate stays null");
        assert_eq!(s.run.unwrap().avg_rate, Some(0.2));
        assert_eq!(
            s.eta_s,
            Some(150),
            "30 pages left at the 0.2 pages/s run average"
        );

        let reading = parser_section(
            None,
            &man,
            ParserState {
                live: Some(crate::tier1::parse_pass::ParseLive {
                    path: r"C:\x\scan.pdf".into(),
                    pages: 4,
                    at: std::time::Instant::now(),
                }),
                ..ParserState::default()
            },
        );
        assert_eq!(
            reading.live.map(|l| (l.pages, l.path)),
            Some((4, r"C:\x\scan.pdf".to_string()))
        );
    }
}
