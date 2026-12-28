import { parseMode, type ViewMode, type ViewState } from "./viewMode";
import type { Behavior, BehaviorState } from "./windowBehavior";
import type { Backend, Catalog, CleanupPreview, CleanupRule, CleanupRun, DictProgress, DictResult, DiskUsage, SystemRunResult, UsageDetail, AgentConfig, AgentLogEntry, AgentPathState, Collection, DupGroup, Hit, HitBox, Hotkeys, IgnoreList, ImportReport, IndexHours, LaunchCfg, LaunchCounts, LaunchHit, LibImage, McpPath, NearState, ParsedDoc, PreviewInfo, ModelsDone, FsDelta, ModelsPlan, ModelsProgress, Profile, RerankSet, SemanticResult, ServiceState, ThumbBatch, TlPick, TlRow, TlSummary, StatusPage, Tier1Status, FolderEstimate, Opened, UpdateCheck, UpdateProgress } from "./types";

interface TauriGlobal {
  core: {
    invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
    /** A message pipe from Rust (the picture streamer's batches). */
    Channel: new <T>() => { onmessage: (m: T) => void };
  };
  event: { listen<T = unknown>(ev: string, cb: (e: { payload: T }) => void): Promise<() => void> };
  window: { getCurrentWindow(): { hide(): Promise<void> } };
}
declare global {
  interface Window {
    __TAURI__?: TauriGlobal;
  }
}

export const inTauri = typeof window !== "undefined" && !!window.__TAURI__;

/** Bytes of a previewable file (media, and .docx family for the pane's Word renderer), streamed
 *  by the wsfile protocol with Range support. */
export function wsFileUrl(path: string, ver?: number | null): string {
  return `http://wsfile.localhost/?p=${encodeURIComponent(path)}${ver ? `&v=${ver}` : ""}`;
}

/** What `src` carries for a preview kind: media plays/zooms from the raw bytes; Word documents
 *  hand them to the docx renderer; everything else has no byte view. */
function mediaSrc(kind: string, path: string, ver?: number | null): string | null {
  return kind === "image" || kind === "video" || kind === "audio" || kind === "document" ? wsFileUrl(path, ver) : null;
}

function tauriBackend(t: TauriGlobal): Backend {
  const inv = t.core.invoke;
  return {
    search: (a) => inv("search", a),
    kindCounts: (query, kinds) => inv<number[]>("kind_counts", { query, kinds }),
    status: () => inv("status"),
    appVersion: () => inv<string>("app_version").catch(() => null),
    driveSpace: (letters) => inv("drive_space", { letters }),
    recent: (limit) => inv("recent", { limit }),
    openPath: (path) => inv("open_path", { path }),
    openAt: (path, at) => inv<Opened>("open_at_position", { path, page: at.page ?? null, seconds: at.seconds ?? null, line: at.line ?? null }),
    revealPath: (path) => inv("reveal_path", { path }),
    copyPath: (path) => inv("copy_path", { path }),
    openExternal: (url) => inv("open_external", { url }),
    copyFiles: (paths) => inv("copy_files", { paths }),
    recycle: (paths) => inv("recycle", { paths }),
    restoreRecycled: (paths) => inv("restore_recycled", { paths }),
    renamePath: (path, newName) => inv("rename_path", { path, newName }),
    showContextMenu: (path, x, y) => inv("show_context_menu", { path, x, y }),
    showProperties: (path) => inv("show_properties", { path }),
    openTerminal: (dir) => inv("open_terminal", { dir }),
    startDrag: (paths) => inv("start_drag", { paths }),
    thumbsOpen: (onBatch) => {
      const ch = new t.core.Channel<ThumbBatch>();
      ch.onmessage = onBatch;
      return inv<number>("thumbs_open", { onBatch: ch });
    },
    thumbsWant: (gen, items) => inv("thumbs_want", { gen, items }),
    thumbsAck: (gen, b) => inv("thumbs_ack", { gen, b }),
    iconUrl: (path, isDir, thumb, size) =>
      `http://wsicon.localhost/?p=${encodeURIComponent(path)}&d=${isDir ? 1 : 0}&s=${size ?? (thumb ? 40 : 32)}&t=${thumb ? 1 : 0}`,
    hide: () => t.window.getCurrentWindow().hide(),
    onShown: (cb) => t.event.listen("popup-shown", cb),
    serviceState: () => inv<ServiceState>("service_state"),
    installService: () => inv("install_service"),
    startService: () => inv("start_service"),
    accentPalette: () => inv("accent_palette"),
    tier1Status: () => inv<Tier1Status>("tier1_status"),
    tier1SetScopes: (include, exclude) => inv<number>("tier1_set_scopes", { include, exclude }),
    tier1RemoveFolder: (path) => inv<number>("tier1_remove_folder", { path }),
    tier1Estimate: (path) => inv<FolderEstimate>("tier1_estimate", { path }),
    updatesCheck: () => inv<UpdateCheck>("updates_check"),
    updatesInstall: (version) => inv("updates_install", { version }),
    tier1Pause: (paused) => inv("tier1_pause", { paused }),
    tier1GetIgnore: () => inv<IgnoreList>("tier1_get_ignore"),
    tier1SetIgnore: (list) => inv<IgnoreList>("tier1_set_ignore", { list }),
    tier1GetIndexCode: () => inv<boolean>("tier1_get_index_code"),
    tier1SetIndexCode: (on) => inv<boolean>("tier1_set_index_code", { on }),
    previewInfo: async (path) => {
      const i = await inv<PreviewInfo>("preview_info", { path });
      // `v` = the file's mtime: an edited file asks under a new url, so the webview never reuses its cached bytes.
      const v = i.mtime ?? 0;
      const big = (isDir: boolean) => `http://wsicon.localhost/?p=${encodeURIComponent(path)}&d=${isDir ? 1 : 0}&s=512&t=1${v ? `&v=${v}` : ""}`;
      return {
        ...i,
        src: mediaSrc(i.kind, path, v),
        thumb: i.kind === "text" ? null : big(i.kind === "folder"),
      };
    },
    semanticSearch: (query, k, offset) => inv<SemanticResult>("semantic_search", { query, k, offset: offset ?? 0 }),
    parserPresent: () => inv<boolean>("parser_present"),
    parseDocument: (path, page, force) =>
      inv<ParsedDoc>("parse_document", { path, page: page ?? null, force: force ?? false }),
    copyTextHtml: (text, html) => inv("copy_text_html", { text, html: html ?? null }),
    getProfile: () => inv<Profile>("get_profile"),
    setProfile: (profile) => inv<Profile>("set_profile", { profile }),
    getProcessorOnly: () => inv<boolean>("get_processor_only"),
    setProcessorOnly: (on) => inv<boolean>("set_processor_only", { on }),
    getIndexHours: () => inv<IndexHours>("get_index_hours"),
    setIndexHours: (hours) => inv<IndexHours>("set_index_hours", { hours }),
    previewPdfBoxes: (path, page, query) => inv<HitBox[]>("preview_pdf_boxes", { path, page, query }),
    previewPdfPage: async (path, page, width) => {
      // The command answers with raw bytes (an ArrayBuffer), not a JSON number array.
      const bytes = await inv<ArrayBuffer | number[]>("preview_pdf_page", { path, page, width });
      return new Blob([bytes instanceof ArrayBuffer ? bytes : new Uint8Array(bytes)], { type: "image/png" });
    },
    statusPage: () => inv<StatusPage>("status_page"),
    rescanVolume: (letter) => inv("rescan_volume", { letter }),
    tier1Rebuild: () => inv("tier1_rebuild"),
    parseCacheClear: () => inv<number>("parse_cache_clear"),
    autostartGet: () => inv<boolean>("autostart_get"),
    autostartSet: (on) => inv<boolean>("autostart_set", { on }),
    modelsPlan: () => inv<ModelsPlan>("models_plan"),
    modelsDownload: (includeParser, groups) => inv("models_download", { includeParser: !!includeParser, groups: groups ?? null }),
    modelsCancel: () => inv("models_cancel"),
    modelsImport: () => inv<ImportReport | null>("models_import"),
    rerankSetEnabled: (enabled) => inv<RerankSet>("rerank_set_enabled", { enabled }),
    ffmpegRetry: () => inv("ffmpeg_retry"),
    onModelsProgress: (cb) => t.event.listen<ModelsProgress>("models-progress", (e) => cb(e.payload)),
    onModelsDone: (cb) => t.event.listen<ModelsDone>("models-done", (e) => cb(e.payload)),
    onSourceChanged: (cb) => t.event.listen("source-changed", cb),
    onFsDelta: (cb) => t.event.listen<FsDelta>("fs-delta", (e) => cb(e.payload)),
    onOpenStatus: (cb) => t.event.listen("open-status", cb),
    onUpdateProgress: (cb) => t.event.listen<UpdateProgress>("update-progress", (e) => cb(e.payload)),
    agentGetConfig: () => inv<AgentConfig>("agent_get_config"),
    agentSetConfig: (cfg) => inv<AgentConfig>("agent_set_config", { cfg }),
    agentLog: (limit) => inv<AgentLogEntry[]>("agent_log", { limit }),
    agentClearLog: () => inv("agent_clear_log"),
    agentMcpPath: () => inv<McpPath>("agent_mcp_path"),
    agentPathStatus: () => inv<AgentPathState>("agent_path_status"),
    agentPathSet: (enabled) => inv<AgentPathState>("agent_path_set", { enabled }),
    viewGet: () => inv<ViewState>("view_get"),
    viewSetDefault: (mode) => inv<ViewState>("view_set_default", { mode }),
    viewSetCurrent: (mode) => inv<ViewMode>("view_set_current", { mode }),
    onViewChanged: (cb) => t.event.listen<ViewMode>("view-changed", (e) => cb(parseMode(e.payload))),
    behaviorGet: () => inv<BehaviorState>("behavior_get"),
    behaviorSet: (behavior: Behavior) => inv<BehaviorState>("behavior_set", { behavior }),
    onBehaviorChanged: (cb) => t.event.listen<BehaviorState>("behavior-changed", (e) => cb(e.payload)),
    dismiss: () => inv("dismiss_popup"),
    closeWindow: () => inv("close_popup"),
    toggleMaximize: () => inv("toggle_maximize"),
    hotkeysGet: () => inv<Hotkeys>("hotkeys_get"),
    hotkeysSet: (which, combo) => inv<Hotkeys>("hotkeys_set", { which, combo }),
    hotkeysCapture: (on) => inv<void>("hotkeys_capture", { on }),
    onSysSpace: (cb) => t.event.listen<{ shift: boolean }>("hotkey-sys-space", (e) => cb(e.payload.shift)),
    onHotkeysChanged: (cb) => t.event.listen<Hotkeys>("hotkeys-changed", (e) => cb(e.payload)),
    onSetQuery: (cb) => t.event.listen<{ query: string; origin?: "selection" | "clipboard" }>("set-query", (e) => cb(e.payload)),
    onLookupEmpty: (cb) => t.event.listen("lookup-empty", () => cb()),
    openLibrary: () => inv("open_library"),
    openPopup: () => inv("open_popup"),
    movePopup: () => inv("move_popup"),
    minimize: () => inv("minimize_popup"),
    launchSearch: (query, limit) => inv<LaunchHit[]>("launch_search", { query, limit }),
    launchRun: (id, query, admin) => inv("launch_run", { id, query, admin }),
    launchRecord: (id, query) => inv("launch_record", { id, query }),
    launchReveal: (id) => inv("launch_reveal", { id }),
    launchCopy: (id) => inv("launch_copy", { id }),
    launchHide: (id) => inv("launch_hide", { id }),
    launchUnhide: (id) => inv("launch_unhide", { id }),
    launchReindex: () => inv("launch_reindex"),
    launchGetConfig: () => inv<LaunchCfg>("launch_get_config"),
    launchSetConfig: (cfg) => inv<LaunchCfg>("launch_set_config", { cfg }),
    launchClearHistory: () => inv("launch_clear_history"),
    launchCounts: () => inv<LaunchCounts>("launch_counts"),
    onLaunchCatalogChanged: (cb) => t.event.listen("launch-catalog-changed", cb),
    appIconUrl: (aumid, size) => `http://wsicon.localhost/?a=${encodeURIComponent(aumid)}&s=${size}`,
    libraryImages: () => inv<LibImage[]>("library_images"),
    libraryTimelineLoad: () => inv<number>("library_timeline_load"),
    libraryTimelineView: (load, view, q, hidden) => inv<TlSummary | null>("library_timeline_view", { load, view, q, hidden }),
    libraryTimelineRows: (rev, start, count) => inv<TlRow[] | null>("library_timeline_rows", { rev, start, count }),
    libraryTimelinePick: (rev, ranges, withPaths) => inv<TlPick | null>("library_timeline_pick", { rev, ranges, withPaths }),
    libraryCollections: () => inv<Collection[]>("library_collections"),
    librarySetCollections: (list) => inv<Collection[]>("library_set_collections", { list }),
    libraryCollection: (query, threshold, cap, exclude, graphics) =>
      inv<SemanticResult>("library_collection", { query, threshold, cap, exclude: exclude ?? [], graphics: graphics ?? false }),
    libraryDupGroups: () => inv<DupGroup[]>("library_dup_groups"),
    libraryNearStart: (threshold) => inv("library_near_start", { threshold }),
    libraryNearPoll: () => inv<NearState>("library_near_poll"),
    libraryBigFiles: (limit) => inv<Hit[]>("library_big_files", { limit }),
    diskUsage: (path, limit) => inv<DiskUsage>("disk_usage", { path, limit: limit ?? 0 }),
    diskUsageDetail: (path, topFiles) => inv<UsageDetail>("disk_usage_detail", { path, topFiles: topFiles ?? 100 }),
    cleanupCatalog: () => inv<CleanupRule[]>("cleanup_catalog"),
    cleanupScanRule: (ruleId) => inv<CleanupRule>("cleanup_scan_rule", { ruleId }),
    cleanupPreview: (ruleId) => inv<CleanupPreview>("cleanup_preview", { ruleId }),
    cleanupDelete: (ruleIds) => inv<CleanupRun>("cleanup_delete", { ruleIds }),
    cleanupRunSystem: (ruleId) => inv<SystemRunResult>("cleanup_run_system", { ruleId }),
    dictLookup: (word) => inv<DictResult>("dict_lookup", { word }),
    dictCatalog: () => inv<Catalog>("dict_catalog"),
    dictSetSources: (cfg) => inv<Catalog>("dict_set_sources", { cfg }),
    dictInstall: (lang) => inv<Catalog>("dict_install", { lang }),
    dictRemove: (id) => inv<Catalog>("dict_remove", { id }),
    dictImportStardict: (path, lang) => inv<Catalog>("dict_import_stardict", { path, lang }),
    onDictProgress: (cb) => t.event.listen<DictProgress>("dict-progress", (e) => cb(e.payload)),
    dictOpenFolder: () => inv("dict_open_folder"),
    dictVocabList: () => inv<string[]>("dict_vocab_list"),
    dictVocabToggle: (word) => inv<string[]>("dict_vocab_toggle", { word }),
    dictRecentList: () => inv<string[]>("dict_recent_list"),
    dictWordOfDay: (date) => inv<string | null>("dict_word_of_day", { date }),
    libraryDims: (paths) => inv<([number, number] | null)[]>("library_dims", { paths }),
  };
}

/** Real Tauri bridge inside the app; mock data source in a plain browser. */
export async function loadBackend(): Promise<Backend> {
  if (window.__TAURI__) return tauriBackend(window.__TAURI__);
  return (await import("./mock")).mockBackend;
}
