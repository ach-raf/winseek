export interface Hit {
  name: string;
  path: string;
  is_dir: boolean;
  size: number | null;
  mtime: number | null; // unix ms
}
export interface SearchResult {
  total: number;
  hits: Hit[];
  elapsed_us: number;
}
export interface VolumeStatus {
  letter: string;
  files: number;
  folders: number;
  state: string;
  /** Scan progress (entries seen / expected); null/absent when not scanning. */
  done?: number | null;
  total?: number | null;
}
export type ServiceState = "not_installed" | "stopped" | "starting" | "running" | "stopping" | "unknown";
export type Tier1State = "models_missing" | "idle" | "indexing" | "paused" | "unavailable";
export type PausedReason = "user" | "battery" | "fullscreen" | "hours";
/** "Index only at set hours": `start`/`end` are minutes after midnight, across midnight when
 *  `end` comes first; equal means all day. The hours are kept while `on` is false. */
export interface IndexHours {
  on: boolean;
  start: number;
  end: number;
}
/** Monotonic progress of the current indexing run: finished files (done + failed) out of the
 *  run's high-water total. Never goes backward within a run; reset by a rebuild / scope change. */
export interface IndexProgress {
  done: number;
  total: number;
}

export interface Tier1Status {
  state: Tier1State;
  stats: {
    files: number; pending: number; done: number; failed: number; skipped: number; vectors: number;
    /** Text is searchable but the vectors wait for the models ("text searchable, waiting for models"). */
    text_only: number;
  } | null;
  progress: IndexProgress | null;
  include: string[];
  exclude: string[];
  /** Unchecked folders: kept in the list (rows kept for an instant re-check), not indexed or searched. */
  disabled: string[];
  error: string | null;
  paused_reason: PausedReason | null;
}
/** A folder measured on this PC before it is added to the indexed folders. */
export interface FolderEstimate {
  path: string;
  files: number; images: number; pdfs: number; docs: number; code: number; bytes: number;
  /** First-pass seconds; null when nothing could be measured yet. */
  secs: number | null;
  /** The real time is longer than `secs`. */
  lower_bound: boolean;
  /** The folder walk hit its time budget: counts are partial. */
  capped: boolean;
  /** "observed": this PC's own indexing speed; "sampled": timed reading only; "none". */
  basis: "observed" | "sampled" | "none";
  rate: number | null;
}
export interface UpdateInfo {
  /** The release version, without the leading v (e.g. "0.5.0"). */
  version: string;
  /** The release page on GitHub (release notes, or a manual download). */
  page: string;
  /** The installer's size in bytes (0: the release has no Windows installer). */
  bytes: number;
  /** False when the release carries no installer to run; `page` is the way in. */
  installable: boolean;
}
export interface UpdateCheck {
  /** This build's version. */
  current: string;
  /** A newer release, when one was found. */
  update: UpdateInfo | null;
}
export interface UpdateProgress {
  phase: "download" | "verify" | "launch";
  /** Bytes received (or verified) so far. */
  got: number;
  total: number;
}
export interface Opened {
  /** The app that was steered to the position; null when the file opened the plain way. */
  app: string | null;
  positioned: boolean;
}
export interface SemanticHit {
  path: string;
  /** The final score relative to the best hit of the list (1 = the top one). */
  score: number;
  /** The final score itself, on the relevance gate's scale (a meaning hit starts at 4; the words found in the file add a bonus). */
  rank?: number;
  /** On-disk size / modified time (unix ms), when the file could be stat-ed. */
  size?: number | null;
  mtime?: number | null;
  /** Extracted text (OCR / PDF / text file) around the query words, with matches wrapped in [ ]. */
  snippet?: string | null;
  /** PDF page (1-based) the hit is on. */
  page?: number | null;
  /** Audio / video: the moment (seconds) the matching window or frame starts; the preview seeks there. */
  at?: number | null;
  /** Code hit: the 1-based line the matching stretch starts at; Enter opens the file there (VS Code / Notepad++). */
  line?: number | null;
  /** "text": found in the extracted text only (e.g. before the models are installed); "code": a hit of a `code:` query (separate code index); default "meaning". */
  source?: "meaning" | "text" | "code";
  /** Where the query words sit on the image / PDF page (fractions 0-1); only boxes that contain a query word. */
  boxes?: HitBox[] | null;
  /** Reranker probability that the file answers the query (0..1); null when it was not re-checked. Shown as the match badge. */
  rerank?: number | null;
}
/** A rectangle on an image or PDF page, as fractions 0-1 of its size. */
export interface HitBox {
  x: number;
  y: number;
  w: number;
  h: number;
}
/** Performance profile (Settings): how long the image / document models stay on the graphics card. */
export type Profile = "low" | "balanced" | "fast";
/** What "Extract text" returns for an image or one PDF page. */
export interface ParsedDoc {
  markdown: string;
  tables: { html: string; tsv: string }[];
  elements_count: number;
  /** Answered from the persistent extraction cache (same content and page parsed before — possibly in an earlier session). */
  cached: boolean;
}
/** Searches of one stream supersede each other (typing on); different streams never do. No stream = never superseded. */
export type SearchStream = "list" | "pics" | "tail" | "picgrid";

export interface SemanticResult {
  state: string;
  hits: SemanticHit[];
  /** Hits in the whole list this page is cut from ("Show all" pages); else the hits returned. */
  total?: number;
  /** More relevant files exist than were returned. */
  more?: boolean;
  /** The optional reranker re-checked the top hits (they carry `rerank`). */
  reranked?: boolean;
}
export interface PlanItem {
  name: string;
  /** null: the manifest has no size for this item (llama.cpp zips). */
  bytes: number | null;
  present: boolean;
  /** Not part of the default setup (the document parser): offered as a checkbox, not counted in the total. */
  optional?: boolean;
  /** Which Settings row (component) the item belongs to. */
  group: ModelGroup;
}
/** One component of search by meaning: the llama.cpp build, the embedding model, pdfium, the optional parser. */
export type ModelGroup = "llama" | "embedder" | "pdfium" | "parser" | "reranker";
/** Tier 1 ignore list: folder/file names skipped anywhere inside the indexed folders. */
export interface IgnoreList {
  list: string[];
  defaults: string[];
}
export interface ModelsPlan {
  backend: "cuda12" | "vulkan" | "cpu";
  gpu: string | null;
  driver: string | null;
  items: PlanItem[];
  total_bytes_missing: number;
  size_unknown: boolean;
  downloading: boolean;
}
export interface ModelsProgress {
  item: string;
  downloaded: number;
  total: number | null;
  overall_downloaded: number;
  overall_total: number;
}
/** One coalesced batch of file-system changes (backend event `fs-delta`, ~150 ms windows).
 *  Paths are Windows-style exactly as the index reports them; compare case-insensitively.
 *  `overflow` = too much changed to list (or the feed dropped and resynced): treat every cached
 *  list as possibly stale and refetch the usual way. */
export interface FsDelta {
  removed: string[];
  renamed: { from: string; to: string }[];
  added: string[];
  modified: string[];
  /** Parent folders of everything above, deduped (drive roots included), capped. */
  dirs: string[];
  overflow: boolean;
}

export interface ModelsDone {
  ok: boolean;
  error: string | null;
}
/** Result of picking local model files: installed item names, and picked files that matched no pinned model. */
export interface ImportReport {
  imported: string[];
  rejected: string[];
}
/** One volume of the name index, as the status page shows it. */
export interface VolumeDetail {
  letter: string;
  files: number;
  folders: number;
  state: "live" | "scanning" | "rescanning" | "error" | "demo";
  done: number | null;
  total: number | null;
  error: string | null;
  /** Filesystem ("NTFS", "FAT32", "exFAT", "ReFS"); "" when unknown. */
  fs: string;
  /** How the volume is kept live; "" when unknown. */
  monitor: "usn" | "folder_watch" | "";
}
export interface StatusTier0 {
  source: "searchd" | "demo" | "unavailable";
  service: ServiceState;
  uptime_s: number | null;
  volumes: VolumeDetail[];
  can_rescan: boolean;
  /** Tooltip for the disabled Rescan button. */
  rescan_hint: string | null;
}
export interface StatusTier1 {
  state: Tier1State;
  paused_reason: PausedReason | null;
  error: string | null;
  stats: Tier1Status["stats"];
  /** High-water finished / total of the current indexing run, 0..1. */
  coverage: number | null;
  /** Monotonic progress of the current indexing run. */
  progress: IndexProgress | null;
  /** Files waiting to be embedded. */
  queue: number;
  /** Files per second over the last minute; null when idle or unknown. */
  rate: number | null;
  eta_s: number | null;
  can_rebuild: boolean;
  /** Pages held by the on-demand extraction cache (the preview's "Extract text" results). */
  parse_cache_pages: number;
  /** No Windows OCR language is installed, so screenshot text is not read. */
  ocr_unavailable: boolean;
  /** Queued files that cannot run yet, and what they wait for. */
  waiting: StatusWaiting[];
  /** Failed files grouped by error message, biggest group first. */
  failed_reasons: StatusReason[];
  /** Skipped files grouped by reason code, biggest group first. */
  skipped_reasons: StatusReason[];
  /** The audio / video tool (ffmpeg): where its automatic download stands; null when nothing waits for it. */
  ffmpeg: StatusFfmpeg | null;
  /** Whether the meaning index matches this build; null when the worker is unavailable. */
  index: StatusIndex | null;
}
export interface StatusFfmpeg {
  state: "idle" | "downloading" | "failed";
  downloaded: number;
  total: number;
  error: string | null;
}
export interface StatusWaiting {
  kind: "pdf" | "audio" | "video" | string;
  count: number;
  why: "pdf_reader_missing" | "pdf_reader_broken" | "ffmpeg_missing" | string;
}
export interface StatusReason {
  reason: string;
  count: number;
  /** A few example paths. */
  examples: string[];
  /** Raw technical detail per example, for a tooltip; never shown as the sentence. */
  details?: string[];
}
export interface StatusModelFile {
  name: string;
  role: "model" | "mmproj" | "layout";
  expected_bytes: number;
  /** On-disk size; null when the file is missing. */
  bytes: number | null;
}
/** The pinned pdfium runtime that reads PDFs. */
export interface StatusPdfium {
  build: string;
  present: boolean;
  source: "installed" | "override" | "missing";
  expected_bytes: number;
  /** On-disk size of the DLL; null when missing. */
  bytes: number | null;
}
/** Optional result refiner (reranker model). `state`: off / warming (loading) / ready / error. */
export type RerankState = "off" | "warming" | "ready" | "error";
export interface StatusReranker {
  model_id: string;
  present: boolean;
  enabled: boolean;
  state: RerankState;
  /** Why it cannot run on this machine ("needs a graphics card"); absent when it can. */
  reason?: string;
  files: StatusModelFile[];
}
/** Answer of `rerank_set_enabled`. */
export interface RerankSet {
  present: boolean;
  enabled: boolean;
  state: RerankState;
}
/** The document parser (PaddleOCR-VL-1.8) as the status page shows it. */
export interface StatusParser {
  model_id: string;
  /** Model files and a llama build are on disk, so it can run. */
  present: boolean;
  files: StatusModelFile[];
  server: { running: boolean; port: number | null; unload_in_s: number | null; idle_unload_s: number };
  queue: { queued: number; done: number; failed: number; skipped: number };
  /** Pages per second over the last minute of parsing; null when the parser was not recently working. */
  rate: number | null;
  /** Seconds until the parse queue drains at that rate; null when idle or unknown. */
  eta_s: number | null;
  profile: Profile;
  /** Which images go to the parser. Guesses until the evaluation has tuned them. */
  routing: { doc_min: number; doc_margin: number; screenshot_min_chars: number; provisional: boolean };
  /** The current burst of work since the queue filled (null on stores older than the feature). */
  run: StatusParserRun | null;
  /** The page batch in flight right now, if any. */
  live: StatusParserLive | null;
}
/** Progress of the current / most recent parse run: counted since the queue filled, not lifetime. */
export interface StatusParserRun {
  started_unix: number;
  done: number;
  failed: number;
  skipped: number;
  /** Pages still waiting. */
  left: number;
  /** Everything this run will have handled once `left` reaches zero. */
  total: number;
  /** Unix seconds when the queue drained; null while the run is going. */
  ended_unix: number | null;
  /** Average pages per second over the run so far; steady even when single pages take minutes. */
  avg_rate: number | null;
}
/** The page batch the parser is reading right now. */
export interface StatusParserLive {
  /** Path of the file whose batch went in flight first (a batch mixes files). */
  path: string;
  /** Pages of this batch. */
  pages: number;
  /** Seconds since the batch was picked up. */
  age_s: number;
}
/** The meaning index stamp vs. what this build expects, plus the last probe verdict. */
export interface StatusIndex {
  stamp: StatusIndexMeta;
  current: StatusIndexMeta;
  /** "current": stamp matches this build; "build_drift": only the engine build differs; "mismatch": model / quant / budget / dims differ. */
  state: "current" | "build_drift" | "mismatch";
  verdict: StatusIndexVerdict | null;
  /** App version that last opened / verified this index. */
  app_version: string | null;
  /** Unix seconds when the current index content was created or re-stamped. */
  stamped_unix: number | null;
  /** True when this build cannot use the index as-is (a rebuild starts by itself). */
  needs_rebuild: boolean;
}
export interface StatusIndexMeta {
  model_id: string;
  llama_build: string;
  quant: string;
  image_budget: number;
  dims: number;
}
export interface StatusIndexVerdict {
  /** "current" | "baselined" | "kept" | "moved" | "no_baseline" | "unverified" */
  kind: string;
  /** Worst probe cosine, for kept / moved. */
  cos: number | null;
}
export interface StatusModels {
  llama_build: string;
  backend: "cuda12" | "vulkan" | "cpu";
  gpu: string | null;
  llama_present: boolean;
  model_id: string;
  profile: string;
  quant: string;
  files: StatusModelFile[];
  pdfium: StatusPdfium;
  server: { running: boolean; port: number | null; unload_in_s: number | null; idle_unload_s: number };
  parser: StatusParser;
  reranker: StatusReranker;
}
export interface StatusPage {
  tier0: StatusTier0;
  tier1: StatusTier1;
  models: StatusModels;
}
export type PreviewKind = "image" | "video" | "audio" | "text" | "document" | "pdf" | "folder" | "other";
export interface PreviewExif {
  /** "2024-05-03 14:22:10" */
  date: string | null;
  camera: string | null;
  /** The file carries GPS coordinates (they are not shown). */
  gps: boolean;
}
export interface PreviewImage {
  width: number | null;
  height: number | null;
  /** Show the shell thumbnail (`PreviewInfo.thumb`) instead of the file bytes. */
  thumb: boolean;
  exif: PreviewExif | null;
}
export interface PreviewText {
  content: string;
  truncated: boolean;
  encoding: string;
}
export interface PreviewPdf {
  /** Page count; null when the engine is missing or the file cannot be opened (encrypted, corrupt). */
  pages: number | null;
  /** pdfium is installed (false while it is still being downloaded). */
  engine: boolean;
}
/** `preview_info` result. `src` / `thumb` are URLs filled in by the backend wrapper (null when unavailable). */
export interface PreviewInfo {
  kind: PreviewKind;
  name: string;
  path: string;
  ext: string;
  size: number | null;
  mtime: number | null;
  ctime: number | null;
  image: PreviewImage | null;
  text: PreviewText | null;
  pdf?: PreviewPdf | null;
  /** Streamable file URL (image / video / audio). */
  src: string | null;
  /** Large shell thumbnail / icon URL. */
  thumb: string | null;
}
/** "settings" is a launcher-only scope (the name index is not searched); "apps" filters the name
 *  index to exe/msi AND keeps the launcher's app rows; "files" is everything but folders. */
export type Filter = "all" | "meaning" | "files" | "images" | "docs" | "video" | "audio" | "folders" | "apps" | "settings";
export type Sort = "rel" | "name" | "size" | "date" | "name_desc" | "size_asc" | "date_asc" | "type" | "type_desc";

export type MenuResult = "rename" | "deleted" | "invoked" | "cancelled" | "never_index";

// ---- launcher (apps, Windows settings, system commands — mirrors launch::item serde shapes) ----
export type LaunchKind = "app" | "setting" | "command";
export type LaunchTarget =
  | { t: "aumid"; aumid: string; path: string | null }
  | { t: "path"; path: string; args: string | null }
  | { t: "uri"; uri: string }
  | { t: "exec"; exe: string; args: string[] }
  | { t: "cmd"; name: string };
export interface LaunchItem {
  id: string;
  kind: LaunchKind;
  title: string;
  subtitle: string;
  keywords: string[];
  target: LaunchTarget;
  /** Settings glyph (Segoe Fluent Icons char) when there is no file icon. */
  icon: string | null;
  admin_ok: boolean;
}
export interface LaunchHit {
  item: LaunchItem;
  score: number;
  /** Char ranges into the title for highlighting. */
  ranges: [number, number][];
  /** Needs the second-Enter confirmation (shutdown / restart / sign out / empty bin). */
  confirm: boolean;
}
export interface LaunchCfg {
  apps: boolean;
  settings: boolean;
  commands: boolean;
  /** Portable programs found by sweeping the file index for .exe files (backend catalog). */
  portable: boolean;
  path: boolean;
  hide_uninstallers: boolean;
  folders: string[];
  hidden: string[];
  /** Your own shortcuts: alias typed -> text in an app title / exe name. */
  aliases?: Record<string, string>;
}
/** The rebindable global hotkeys; each a canonical combo ("Ctrl+Alt+Space") or null. */
export interface Hotkeys {
  popup: string | null;
  library: string | null;
  clipboard: string | null;
  /** System-wide Look Up: the word selected in the foreground app (or the clipboard). */
  lookup: string | null;
}
/** Agent access: strictly read-only, so the only switch is on/off plus which contents may be read. */
export interface AgentConfig {
  enabled: boolean;
  /** "indexed": only the "Search by meaning" folders; "any": every file winseek can open. */
  content: "indexed" | "any";
}
/** One agent call in the activity log (paths intact, long text args already cut). */
export interface AgentLogEntry {
  ts_ms: number;
  client: string;
  tool: string;
  args: Record<string, unknown>;
  ok: boolean;
  count?: number;
  error?: string;
  ms: number;
}
export interface McpPath {
  path: string;
  exists: boolean;
}
/** Where the command-line tools live and whether that directory is on PATH. */
export interface AgentPathState {
  dir: string;
  user_path: boolean;
  machine_path: boolean;
}
export interface LaunchCounts {
  apps: number;
  settings: number;
  commands: number;
}

// ---- library window ----
export interface LibImage {
  path: string;
  size: number;
  /** Modified time, unix ms. */
  mtime: number;
  /** Pixel size; 0 when the file could not be read. */
  w: number;
  h: number;
  /** "graphic" = app / game / web assets (icons, logos, sprites): hidden unless asked for. */
  class: ImgClass;
}
export type ImgClass = "photo" | "screenshot" | "graphic";

// ---- library timeline (the photo list stays in the backend; the page holds sections and the rows on screen) ----
/** One month of the filtered timeline. */
export interface TlSection {
  /** "2025-03" */
  key: string;
  /** "March 2025" */
  label: string;
  year: number;
  /** 0-11 */
  month: number;
  count: number;
  bytes: number;
}
export interface TlCounts { all: number; photos: number; screenshots: number; graphics: number }
/** The filtered list as the backend holds it now. `rev` names this exact list: range / pick calls for another rev answer null. */
export interface TlSummary {
  rev: number;
  total: number;
  /** Per view over everything not hidden (the tab badges). */
  counts: TlCounts;
  sections: TlSection[];
}
export interface TlRow { path: string; size: number; mtime: number }
export interface TlPick { count: number; bytes: number; paths: string[] }
/** A saved semantic query. `rule: "screenshots"` selects by file name instead of by meaning. */
export interface Collection {
  name: string;
  query: string;
  /** Strictness dial (0.4 loose .. 0.9 strict). */
  threshold: number;
  rule?: "screenshots" | null;
  /** Files removed from the collection by hand (full paths); their copies stay out too. */
  exclude?: string[];
  /** Also let icons and app graphics in. */
  graphics?: boolean;
}
export interface DupMember {
  path: string;
  size: number;
  mtime: number;
  /** Cosine similarity to the group's newest member (near-duplicates only). */
  sim: number | null;
}
export interface DupGroup {
  id: string;
  /** Newest first. */
  members: DupMember[];
  /** Bytes freed by keeping only the largest member. */
  reclaimable: number;
}
export interface NearState {
  state: "idle" | "running" | "done" | "error";
  done: number;
  total: number;
  groups: DupGroup[];
  error: string | null;
}

/** One sense of an entry. `gloss_lang` names the language the definition itself is written in. */
export interface DictSense {
  ord: number;
  gloss: string;
  gloss_lang: string;
  tags: string;
  examples: string[];
  synset: string | null;
}
/** A same-language synonym / antonym / derived word. */
export interface DictRelated { kind: string; lemma: string }
/** A lemma in another language (word-aligned translation row). */
export interface DictTranslation { target_lang: string; lemma: string }
/** One headword + part of speech inside a source. */
export interface DictEntry {
  headword: string;
  pos: string;
  ipa: string | null;
  senses: DictSense[];
  related: DictRelated[];
  translations: DictTranslation[];
}
/** One dictionary source's answer. `via_form` is set when an inflected form matched
 *  ("chevaux" -> "cheval"). `linked` names the words of the glosses this pack itself can
 *  answer for: the card renders them as cross-reference links. */
export interface SourceHit {
  /** The config key of the pack that answered: a language, or an imported pack's file stem. */
  id: string;
  lang: string;
  name: string;
  kind: string;
  source: string;
  license: string;
  via_form: string | null;
  entries: DictEntry[];
  linked?: string[];
}
/** A "did you mean" word when no source has a hit. */
export interface DictSuggestion { word: string; norm: string; lang: string }
/** One lookup over every enabled source, in the user's order (empty `sources` = miss). */
export interface DictResult {
  word: string;
  norm: string;
  sources: SourceHit[];
  suggestions: DictSuggestion[];
}
/** `%LOCALAPPDATA%\winseek\dicts.json`: source order and which sources answer. Keys are source
 *  ids: the language for a built or downloaded pack, the file stem for an imported dictionary. */
export interface SourceCfg { version: number; order: string[]; enabled: string[] }
/** One row of the dictionary catalog (Settings › Dictionary). `state` is derived from the
 *  file itself: a pack from before schema 3 is `update`, never opened. */
export interface SourceRow {
  /** The config key: `en`, `fr`, … or an imported pack's file stem (two English
   *  dictionaries are two rows). */
  id: string;
  lang: string;
  name: string;
  kind: string;
  source: string;
  license: string;
  license_text: string | null;
  file: string;
  /** Bytes on disk (0 when nothing is installed). */
  bytes: number;
  /** Bytes the build pins for a download (0 when this build does not offer one). */
  download_bytes: number;
  schema: string;
  state: "installed" | "update" | "download";
  installed: boolean;
  enabled: boolean;
  native: boolean;
}
export interface Catalog {
  schema: string;
  folder: string;
  base: string;
  sources: SourceRow[];
  cfg: SourceCfg;
}
/** A pack download in flight: `got` of `total` bytes for `lang` (Settings shows the percent). */
export interface DictProgress { lang: string; got: number; total: number }

// ---- Clean up: system caches (fixed allowlisted catalog; permanent deletion after confirmation) ----
export type CleanupTier = "safe" | "rebuildable" | "system";
export interface CleanupCommand { label: string; text: string }
export interface CleanupRule {
  id: string;
  title: string;
  tier: CleanupTier;
  /** `cache` = permanent delete of the allowlisted roots; `cleanmgr` / `dism` = elevated Windows tools. */
  kind: "cache" | "cleanmgr" | "dism";
  summary: string;
  /** What happens if it is deleted (re-download, slower first launch, permanent). */
  impact: string;
  /** What winseek is allowed to touch for this rule. */
  why: string;
  docs: string;
  /** Resolved existing allowlisted roots on this machine (empty for system rules). */
  roots: string[];
  size: number;
  count: number;
  available: boolean;
  commands: CleanupCommand[];
  needs_admin: boolean;
  /** Exact elevated command (system rules only). */
  action: string | null;
}
export interface CleanupPreviewEntry { path: string; size: number; is_dir: boolean; files: number; modified: number | null }
export interface CleanupPreview {
  rule_id: string;
  entries: CleanupPreviewEntry[];
  total: number;
  count: number;
  truncated: boolean;
}
export interface CleanupRuleResult {
  rule_id: string;
  title: string;
  freed: number;
  deleted: number;
  skipped: number;
  errors: number;
  skipped_samples: string[];
  error_samples: string[];
}
export interface CleanupRun {
  results: CleanupRuleResult[];
  freed: number;
  disk_free_before: number | null;
  disk_free_after: number | null;
  verified_freed: number | null;
  elapsed_ms: number;
}
export interface SystemRunResult { ok: boolean; message: string }

export interface Backend {
  /** `exclude`: full paths taken out of the stream before `offset` / `limit` and `total` apply (the picture
   *  grid lists its meaning matches first and pages the name matches without them, by exact offset). */
  search(a: { query: string; offset: number; limit: number; sort: Sort; filter: Filter; stream?: SearchStream; exclude?: string[] }): Promise<SearchResult>;

  status(): Promise<VolumeStatus[]>;
  /** The app's own version (Settings › General); null in the browser mock. */
  appVersion(): Promise<string | null>;
  /** Capacity of the given drive letters; a drive that does not answer is left out. */
  driveSpace(letters: string[]): Promise<DriveSpace[]>;
  recent(limit: number): Promise<Hit[]>;
  openPath(path: string): Promise<void>;
  /** Open a link from previewed content (Markdown, Word) in the default browser — never inside
   *  the webview, which would navigate the app's own page away. */
  openExternal(url: string): Promise<void>;
  /** Open at a PDF page, a media time (seconds) or a code line, in the default app when it can be steered
   *  (else VLC / mpv / MPC-HC / VS Code / Notepad++ when installed, else the plain open: `positioned` false). */
  openAt(path: string, at: { page?: number; seconds?: number; line?: number }): Promise<Opened>;
  revealPath(path: string): Promise<void>;
  copyPath(path: string): Promise<void>;
  copyFiles(paths: string[]): Promise<void>;
  recycle(paths: string[]): Promise<void>;
  restoreRecycled(paths: string[]): Promise<number>;
  renamePath(path: string, newName: string): Promise<string>;
  showContextMenu(path: string, x: number, y: number): Promise<MenuResult>;
  /** The Windows Properties sheet for one file (modeless; stays up after the popup hides). */
  showProperties(path: string): Promise<void>;
  /** Windows Terminal in the folder (cmd.exe fallback). */
  openTerminal(dir: string): Promise<void>;
  startDrag(paths: string[]): Promise<string>;
  /** Start a native window drag (the bars are the handle). */
  movePopup(): Promise<void>;
  /** Minimize the full window (its title bar button). */
  minimize(): Promise<void>;
  /** Maximize or restore the window (titlebar button / double-click). */
  toggleMaximize(): Promise<void>;
  /** Post-action / root-Escape dismiss: hides a Popup, keeps a Normal window open. */
  dismiss(): Promise<void>;
  /** The titlebar close button: follows the Close button behavior (hide to tray or quit). */
  closeWindow(): Promise<void>;
  /** Shell icon/thumbnail URL, or null when unavailable (mock) -> SVG glyph. */
  iconUrl(path: string, isDir: boolean, thumb: boolean, size?: number): string | null;
  /** Picture streaming for the tile grids (thumbStream.ts): opens this window's stream, returns its generation.
   *  Batches arrive on `onBatch`; their pixels are in the window's shared buffers (or `data`, in the mock). */
  thumbsOpen(onBatch: (b: ThumbBatch) => void): Promise<number>;
  /** The tiles wanted now, in priority order (replaces the previous list). */
  thumbsWant(gen: number, items: ThumbWant[]): Promise<void>;
  /** Shared buffer `b` was copied out and can be written again. */
  thumbsAck(gen: number, b: number): Promise<void>;
  hide(): Promise<void>;
  onShown(cb: () => void): Promise<() => void>;
  serviceState(): Promise<ServiceState>;
  /** Elevated install (one UAC prompt); rejects with a user-readable string. */
  installService(): Promise<void>;
  startService(): Promise<void>;
  /** Windows accent palette (8 x "#rrggbb", index 1 = Light2, 4 = Dark1) or null. */
  accentPalette(): Promise<string[] | null>;
  tier1Status(): Promise<Tier1Status>;
  /** Save the scope lists. A folder that just moved into `exclude` (skipped) has its already
   *  indexed files forgotten at once; returns how many. */
  tier1SetScopes(include: string[], exclude: string[]): Promise<number>;
  /** Remove a folder for good: out of the scopes, its indexed files forgotten. Returns how many files were removed. */
  tier1RemoveFolder(path: string): Promise<number>;
  /** User pause (wins over the automatic battery / full-screen pause). */
  /** Count a folder and time a sample of it on this machine before it is added. */
  tier1Estimate(path: string): Promise<FolderEstimate>;
  tier1Pause(paused: boolean): Promise<void>;
  tier1GetIgnore(): Promise<IgnoreList>;
  /** `null` resets to the defaults; an empty list is a valid choice. Returns what was saved. */
  tier1SetIgnore(list: string[] | null): Promise<IgnoreList>;
  /** Opt-in: also index source-code text (honours .gitignore). Default off. */
  tier1GetIndexCode(): Promise<boolean>;
  /** Returns the saved value. Turning it off forgets already indexed code files. */
  tier1SetIndexCode(on: boolean): Promise<boolean>;
  /** Never rejects with anything but a user-readable string ("File not found"). */
  previewInfo(path: string): Promise<PreviewInfo>;
  /** The best `k` hits; with `k` over 200 or an `offset`, a page of every relevant file ("Show all"). */
  semanticSearch(query: string, k: number, offset?: number): Promise<SemanticResult>;
  /** Are the document parser's files installed? The preview offers its actions only then. */
  parserPresent(): Promise<boolean>;
  /** Read an image or one PDF page (1-based, ignored for images) with the document parser. Answers
   *  instantly from the persistent extraction cache when this content was parsed before; `force`
   *  skips the cache and re-parses. Takes a few seconds only on a miss. */
  parseDocument(path: string, page?: number, force?: boolean): Promise<ParsedDoc>;
  /** Put text on the clipboard, with an HTML twin (a table) when given. */
  copyTextHtml(text: string, html?: string | null): Promise<void>;
  getProfile(): Promise<Profile>;
  /** Saves and applies; resolves to what was saved. */
  setProfile(profile: Profile): Promise<Profile>;
  /** "Run the embedding models on the processor": never use the graphics card for embeddings. */
  getProcessorOnly(): Promise<boolean>;
  /** Saves and applies the processor-only setting; resolves to what was saved. */
  setProcessorOnly(on: boolean): Promise<boolean>;
  /** "Index only at set hours": the saved switch and hours (minutes after midnight). */
  getIndexHours(): Promise<IndexHours>;
  /** Saves and applies at once; resolves to the normalized value saved (hours kept while off). */
  setIndexHours(hours: IndexHours): Promise<IndexHours>;
  /** One PDF page (1-based) rendered about `width` px wide; PNG (or SVG in the mock) as a Blob. */
  previewPdfPage(path: string, page: number, width: number): Promise<Blob>;
  /** Where the query words sit on one PDF page's text layer (fractions 0-1), for hits with no stored boxes. */
  previewPdfBoxes(path: string, page: number, query: string): Promise<HitBox[]>;
  /** Everything the status page shows. Never rejects because searchd is down (tier0.source says so). */
  statusPage(): Promise<StatusPage>;
  /** Ask searchd to rebuild one volume's name index. */
  rescanVolume(letter: string): Promise<void>;
  /** Drop all embeddings and index the chosen folders again. Never touches the name index. */
  tier1Rebuild(): Promise<void>;
  /** Drop every cached "Extract text" result. Returns the pages removed. */
  parseCacheClear(): Promise<number>;
  /** "Check for updates": asks GitHub for the releases list. Nothing is ever checked on its own. */
  updatesCheck(): Promise<UpdateCheck>;
  /** After the offer: verify the release's installer, run it, and exit (the installer reopens winseek). */
  updatesInstall(version: string): Promise<void>;
  autostartGet(): Promise<boolean>;
  /** Resolves to the state after the change. */
  autostartSet(on: boolean): Promise<boolean>;
  modelsPlan(): Promise<ModelsPlan>;
  /** Starts the background download (`includeParser`: also the optional document parser; `groups`: only these
   *  components, as a Settings row asks); progress arrives via onModelsProgress / onModelsDone. */
  modelsDownload(includeParser?: boolean, groups?: ModelGroup[]): Promise<void>;
  /** Aborts but keeps partial files; a later modelsDownload resumes. */
  modelsCancel(): Promise<void>;
  /** Pick already-downloaded model files to verify and install; null when the picker was cancelled. */
  modelsImport(): Promise<ImportReport | null>;
  /** Turns the optional result refiner on or off (graphics card only); resolves to its state after the change. */
  rerankSetEnabled(enabled: boolean): Promise<RerankSet>;
  /** Try the audio / video tool (ffmpeg) download again now. */
  ffmpegRetry(): Promise<void>;
  onModelsProgress(cb: (p: ModelsProgress) => void): Promise<() => void>;
  onModelsDone(cb: (d: ModelsDone) => void): Promise<() => void>;
  /** Fired when the app swaps from demo data to the real searchd source. */
  onSourceChanged(cb: () => void): Promise<() => void>;
  /** One coalesced batch of file-system changes pushed by the backend (~150 ms windows). The single
   *  signal every screen uses to patch its own cached data in place instead of refetching. */
  onFsDelta(cb: (d: FsDelta) => void): Promise<() => void>;
  /** Show (or create) the library window. */
  openLibrary(): Promise<void>;
  /** Back from the library: show the popup again. */
  openPopup(): Promise<void>;
  // ---- dictionary ----
  /** One lookup over every enabled source, in the user's order; `sources` is empty on a miss. */
  dictLookup(word: string): Promise<DictResult>;
  /** Installed + offerable packs, and the user's order/enabled config. */
  dictCatalog(): Promise<Catalog>;
  /** Persist source order/enabled and return the new catalog. */
  dictSetSources(cfg: SourceCfg): Promise<Catalog>;
  /** Download and checksum a language pack; resolves to the catalog after the install. */
  dictInstall(lang: string): Promise<Catalog>;
  /** Bytes arriving for the pack being installed (`dict-progress`). */
  onDictProgress(cb: (p: DictProgress) => void): Promise<() => void>;
  /** Remove a source by id (any installed pack, English included). */
  dictRemove(id: string): Promise<Catalog>;
  /** Import a StarDict dictionary by its `.ifo` path; `lang` is the language it answers in. */
  dictImportStardict(path: string, lang: string): Promise<Catalog>;
  /** Open the folder the packs live in (manual installs and removals). */
  dictOpenFolder(): Promise<void>;
  /** The starred words, newest first (bounded 500). */
  dictVocabList(): Promise<string[]>;
  /** Star / unstar a word; answers with the whole list. */
  dictVocabToggle(word: string): Promise<string[]>;
  /** Words looked up recently (hits only, newest first, bounded 50). */
  dictRecentList(): Promise<string[]>;
  /** The English word of the day for the UI's local `YYYY-MM-DD`. */
  dictWordOfDay(date: string): Promise<string | null>;
  // ---- launcher ----
  launchSearch(query: string, limit: number): Promise<LaunchHit[]>;
  /** Totals of the query per type chip, in the order of `kinds` — one call for all of them. */
  kindCounts(query: string, kinds: Filter[]): Promise<number[]>;
  launchRun(id: string, query: string, admin: boolean): Promise<void>;
  /** Record a pick the UI handled itself (winseek Settings / Library). */
  launchRecord(id: string, query: string): Promise<void>;
  launchReveal(id: string): Promise<void>;
  launchCopy(id: string): Promise<void>;
  launchHide(id: string): Promise<void>;
  launchUnhide(id: string): Promise<void>;
  launchReindex(): Promise<void>;
  launchGetConfig(): Promise<LaunchCfg>;
  /** Saves; the backend re-enumerates on its own when a source changed. */
  launchSetConfig(cfg: LaunchCfg): Promise<LaunchCfg>;
  launchClearHistory(): Promise<void>;
  launchCounts(): Promise<LaunchCounts>;
  /** Fired after a background re-enumeration swapped the catalog. */
  onLaunchCatalogChanged(cb: () => void): Promise<() => void>;
  /** Shell icon URL for a store / start-menu app id. */
  appIconUrl(aumid: string, size: number): string | null;
  /** Every indexed image, newest first. Only Collections and Clean up read this whole list; the timeline does not. */
  libraryImages(): Promise<LibImage[]>;
  /** (Re)read the timeline's base list into the backend; resolves to the id of this load. */
  libraryTimelineLoad(): Promise<number>;
  /** Build the filtered view (view tab, name filter, files sent to the Recycle Bin) of load `load`; null when that load is no longer current. */
  libraryTimelineView(load: number, view: string, q: string, hidden: string[]): Promise<TlSummary | null>;
  /** Rows [start, start + count) of the view `rev` (path / size / mtime), or null when `rev` is stale. */
  libraryTimelineRows(rev: number, start: number, count: number): Promise<TlRow[] | null>;
  /** Count / bytes (and paths when asked) of inclusive index ranges of view `rev`, or null when stale. */
  libraryTimelinePick(rev: number, ranges: [number, number][], withPaths: boolean): Promise<TlPick | null>;
  libraryCollections(): Promise<Collection[]>;
  /** Validates and saves the list; resolves to what was stored. */
  librarySetCollections(list: Collection[]): Promise<Collection[]>;
  /** What belongs to a description at this strictness (at most `cap`, <= 500), minus `exclude`. */
  libraryCollection(query: string, threshold: number, cap: number, exclude?: string[], graphics?: boolean): Promise<SemanticResult>;
  /** Byte-identical files (same content hash), biggest saving first. */
  libraryDupGroups(): Promise<DupGroup[]>;
  /** Start (or restart) the background near-duplicate scan. */
  libraryNearStart(threshold: number): Promise<void>;
  libraryNearPoll(): Promise<NearState>;
  /** The largest files under the user's profile (name index, sorted by size). */
  libraryBigFiles(limit: number): Promise<Hit[]>;
  /** Where the space went under a folder ("" = every drive), from the name index; also what the drive itself has free. */
  diskUsage(path: string, limit?: number): Promise<DiskUsage>;
  /** File types and biggest files under a folder (walks the subtree: ask only when shown). */
  diskUsageDetail(path: string, topFiles?: number): Promise<UsageDetail>;
  /** The cleanup catalog (metadata only, no folder walking): renders before any measuring starts. */
  cleanupCatalog(): Promise<CleanupRule[]>;
  /** Measure one cleanup rule on this machine (read-only); cache rows fill in as these resolve. */
  cleanupScanRule(ruleId: string): Promise<CleanupRule>;
  /** Exact contents a cache rule would permanently delete right now (capped list for the UI). */
  cleanupPreview(ruleId: string): Promise<CleanupPreview>;
  /** Permanently delete the selected cache rules after the UI confirmed; files in use are skipped and reported. */
  cleanupDelete(ruleIds: string[]): Promise<CleanupRun>;
  /** Run an elevated Windows cleanup tool (cleanmgr / DISM) after the UI confirmed. */
  cleanupRunSystem(ruleId: string): Promise<SystemRunResult>;
  /** Pixel sizes read from the file headers (null: unknown format). */
  libraryDims(paths: string[]): Promise<([number, number] | null)[]>;
  /** The tray's "Status" item asks the popup to show the status page. */
  onOpenStatus(cb: () => void): Promise<() => void>;
  /** An update install is downloading / verifying / starting the installer. */
  onUpdateProgress(cb: (p: UpdateProgress) => void): Promise<() => void>;
  // ---- agents (strictly read-only MCP access) ----
  agentGetConfig(): Promise<AgentConfig>;
  /** Saves and applies without a restart. */
  agentSetConfig(cfg: AgentConfig): Promise<AgentConfig>;
  /** The last `limit` calls, oldest last. */
  agentLog(limit: number): Promise<AgentLogEntry[]>;
  agentClearLog(): Promise<void>;
  /** Where winseek-mcp.exe lives next to the app (exists=false in dev builds). */
  agentMcpPath(): Promise<McpPath>;
  /** Whether the install directory (winseek-cli, winseek-mcp) is on PATH. */
  agentPathStatus(): Promise<AgentPathState>;
  /** Adds/removes the install directory to/from the user PATH (machine PATH is the installer's). */
  agentPathSet(enabled: boolean): Promise<AgentPathState>;
  // ---- view mode (compact popup / full window / full screen) ----
  viewGet(): Promise<import("./viewMode").ViewState>;
  /** Saves what the hotkey opens next time. */
  viewSetDefault(mode: import("./viewMode").ViewMode): Promise<import("./viewMode").ViewState>;
  /** Switches the window now (resize + reposition) without changing the saved default. */
  viewSetCurrent(mode: import("./viewMode").ViewMode): Promise<import("./viewMode").ViewMode>;
  onViewChanged(cb: (m: import("./viewMode").ViewMode) => void): Promise<() => void>;
  // ---- window behavior (Popup vs Normal window + individual switches) ----
  behaviorGet(): Promise<import("./windowBehavior").BehaviorState>;
  /** Saves the switches and applies them to the live window now. */
  behaviorSet(b: import("./windowBehavior").Behavior): Promise<import("./windowBehavior").BehaviorState>;
  onBehaviorChanged(cb: (s: import("./windowBehavior").BehaviorState) => void): Promise<() => void>;
  // ---- global hotkeys (rebindable) ----
  hotkeysGet(): Promise<Hotkeys>;
  /** Registers the new combination (or unbinds with null); rejects with a user-facing message
   *  when another app owns it — the previous shortcut keeps working. */
  hotkeysSet(which: "popup" | "library" | "clipboard" | "lookup", combo: string | null): Promise<Hotkeys>;
  /** Release (true) / restore (false) every global hotkey while the recorder is open. */
  hotkeysCapture(on: boolean): Promise<void>;
  /** Fired after any binding changed (also from another window). */
  /** Alt+Space pressed while the recorder is open: WebView2 never delivers it as a keydown, so the
   *  native side reports it (shift = Shift was held too). */
  onSysSpace(cb: (shift: boolean) => void): Promise<() => void>;
  onHotkeysChanged(cb: (h: Hotkeys) => void): Promise<() => void>;
  /** The clipboard hotkey shows the popup with the clipboard text as the query.
   *  `origin` is set by the Look Up hotkey, which tags the definition card with its source. */
  onSetQuery(cb: (p: { query: string; origin?: "selection" | "clipboard" }) => void): Promise<() => void>;
  /** The Look Up hotkey found nothing selected and nothing on the clipboard: hint, never a dialog. */
  onLookupEmpty(cb: () => void): Promise<() => void>;
}

/** Bytes on one drive (sidebar card). */
export interface DriveSpace { letter: string; total: number; free: number; /** Volume label; empty when the drive has none. */ label?: string }
/** One child of a folder in the disk-usage view. `kind`: 0 other, 1 pictures, 2 video, 3 audio, 4 documents, 5 archives, 6 code, 7 programs and system (a folder: what most of its bytes are). */
export interface UsageEntry { name: string; path: string; is_dir: boolean; kind: number; size: number; files: number; folders: number; mtime: number | null }
export interface UsageType { ext: string; kind: number; bytes: number; files: number }
export interface DiskUsage {
  path: string;
  size: number;
  files: number;
  folders: number;
  entries: UsageEntry[];
  /** Children the service left out of `entries`, and the bytes they hold together. */
  more: number;
  more_size: number;
  /** Bytes per file category under the folder (index = `UsageEntry.kind`). */
  cats: number[];
  /** False while the service knows this roll-up sits behind the index (a change landed, the
   *  rebuild has not run yet); the screen reads again until it is true. */
  fresh?: boolean;
  /** Only for the drive list and a drive root: what the drive itself has free. */
  drives: DriveSpace[];
}
export interface UsageDetail { path: string; types: UsageType[]; biggest: Hit[]; fresh?: boolean }

/** One tile the grid wants: `[key, path, width px, height px, need, visible]`. `need` bit 1 = the instant level
 *  (what the disk already has), bit 2 = the picture decoded at tile size; `visible` 1 = on screen, 0 = just beyond. */
export type ThumbWant = [key: string, path: string, w: number, h: number, need: number, visible: 0 | 1];
/** One finished picture: level `l` (1 instant, 2 decoded), `w` x `h` RGBA at byte `o` (`n` bytes) of the batch's
 *  buffer; `f` = 1: no picture at this level. */
export interface ThumbItem { k: string; l: 1 | 2; w: number; h: number; o: number; n: number; f: 0 | 1 }
/** Pictures in shared buffer `b` of stream generation `g` (`data`: the pixels inline, mock only). */
export interface ThumbBatch { g: number; b: number; items: ThumbItem[]; data?: ArrayBuffer }
