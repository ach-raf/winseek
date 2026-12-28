// Browser-preview backend (used when not running inside Tauri): mirrors the Rust
// MockSource shapes so `npm run dev` in a normal browser shows a working popup.
import { mockThumbStream } from "./mockThumbs";
import { clampMinute, indexHoursBlocks } from "./indexHours";
import { buildLibrary, tileUrl, type LibFile } from "./mockLibrary";
import { buildSynth, synthIndex } from "./mockSynth";
import { buildUsageTree, mockDiskUsage, mockFolderStats, mockUsageDetail, type UsageTree } from "./mockUsage";
import type { ViewMode, ViewState } from "./viewMode";
import { presetOf, type Behavior, type BehaviorState } from "./windowBehavior";
import type { AgentConfig, AgentLogEntry, AgentPathState, Backend, Catalog, CleanupPreview, CleanupRule, CleanupRun, Collection, DictProgress, DictResult, DupGroup, Filter, Hit, Hotkeys, ImportReport, IndexHours, LaunchCfg, LaunchHit, LaunchItem, LaunchKind, LaunchTarget, LibImage, SourceCfg, SourceRow, TlCounts, TlPick, TlRow, TlSection, TlSummary, McpPath, NearState, ModelGroup, ModelsDone, ModelsPlan, ModelsProgress, PausedReason, ParsedDoc, PreviewInfo, Profile, RerankSet, RerankState, SemanticHit, ServiceState, Sort, StatusPage, Tier1Status, VolumeDetail, VolumeStatus, FolderEstimate, Opened, UpdateCheck, UpdateProgress } from "./types";

const WORDS = ["invoice","report","budget","holiday","photo","screenshot","meeting","notes","draft","final","contract","resume","backup","project","design","summer","winter","family","tax","receipt","presentation","analysis","readme","config","archive","setup","installer","demo","logo","icon","paris","tokyo","berlin","wedding","birthday","lecture","thesis","model","dataset","export"];
const EXTS: [string, number][] = [["jpg",1],["png",1],["heic",1],["pdf",2],["docx",2],["xlsx",2],["txt",2],["md",2],["pptx",2],["mp4",3],["mkv",3],["mp3",4],["flac",4],["wav",4],["zip",0],["exe",0],["rs",0],["py",0],["json",0],["log",0]];
const ROOTS = ["C:\\Users\\User\\Documents","C:\\Users\\User\\Pictures","C:\\Users\\User\\Downloads","C:\\Users\\User\\Desktop","D:\\Projects\\winseek\\crates\\index\\src","D:\\Media\\Videos","D:\\Media\\Music","D:\\Archive\\2019\\Old Laptop Backup\\Documents"];
const SUBS = ["2024","2025","Work","Personal","Misc","Clients","Scans","Camera Roll"];

interface E { name: string; lower: string; path: string; dir: boolean; size: number; mtime: number; kind: number }

let seed = 0x9e3779b9;
const rnd = () => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) / 4294967296; };
const pick = <T,>(a: T[]): T => { const v = a[Math.floor(rnd() * a.length)]; if (v === undefined) throw new Error("pick from an empty pool"); return v; };

const EXT_KIND: Record<string, number> = Object.fromEntries(EXTS);
const dbKind = (name: string): number => {
  const i = name.lastIndexOf(".");
  return i > 0 ? EXT_KIND[name.slice(i + 1).toLowerCase()] ?? 0 : 0;
};
const CHILD_SUBS = ["Originals", "Drafts", "Final", "Attachments", "Review", "Backup"];

const DB: E[] = (() => {
  const now = Date.now();
  const out: E[] = [];
  const seen = new Set<string>();
  const add = (dir: string, name: string, isDir: boolean, size: number, mtime: number, kind: number): string | null => {
    const path = `${dir}\\${name}`;
    const low = path.toLowerCase();
    if (seen.has(low)) return null;
    seen.add(low);
    out.push({ name, lower: name.toLowerCase(), path, dir: isDir, size, mtime, kind });
    return path;
  };
  /** Give a folder believable contents: direct files plus two subfolders with their own files. */
  const addChildren = (folderPath: string, stem: string) => {
    const when = () => now - rnd() * 3e10;
    const file = (parent: string, name: string, bytes: number) => { add(parent, name, false, Math.round(bytes), when(), dbKind(name)); };
    file(folderPath, `${stem} notes.txt`, 2_000 + rnd() * 40_000);
    file(folderPath, `${stem} summary.pdf`, 120_000 + rnd() * 2_000_000);
    file(folderPath, `${stem} data.xlsx`, 40_000 + rnd() * 600_000);
    file(folderPath, `${stem} draft.docx`, 80_000 + rnd() * 900_000);
    file(folderPath, `IMG_${String(1000 + Math.floor(rnd() * 9000))}.jpg`, 900_000 + rnd() * 3_000_000);
    file(folderPath, `${stem} clip.mp4`, 25_000_000 + rnd() * 180_000_000);
    file(folderPath, `${stem} archive.zip`, 3_000_000 + rnd() * 40_000_000);
    const a = pick(CHILD_SUBS);
    let b = pick(CHILD_SUBS);
    if (b === a) b = CHILD_SUBS[(CHILD_SUBS.indexOf(a) + 1) % CHILD_SUBS.length] ?? a;
    for (const sub of [a, b]) {
      const subPath = add(folderPath, sub, true, 0, when(), 5) ?? `${folderPath}\\${sub}`;
      const low = sub.toLowerCase();
      file(subPath, `${stem} ${low}.pdf`, 100_000 + rnd() * 1_800_000);
      file(subPath, `${stem} ${low} notes.txt`, 1_000 + rnd() * 20_000);
      file(subPath, `${stem} ${low} preview.jpg`, 400_000 + rnd() * 2_400_000);
    }
  };
  for (let i = 0; i < 30000; i++) {
    const dir = `${pick(ROOTS)}\\${pick(SUBS)}`;
    if (i % 40 === 0) {
      const name = `${pick(WORDS)} ${pick(SUBS)}`;
      const folderPath = add(dir, name, true, 0, now - rnd() * 3e10, 5);
      if (folderPath) addChildren(folderPath, name.split(" ")[0] ?? "file");
      continue;
    }
    const [ext, kind] = pick(EXTS);
    const name = kind === 1 ? `IMG_${String(Math.floor(rnd() * 9999)).padStart(4, "0")}.${ext}` : `${pick(WORDS)}_${pick(WORDS)}_${Math.floor(rnd() * 100)}.${ext}`;
    const size = Math.floor(rnd() * 4e6 * (kind === 3 ? 300 : 1)) + 200;
    add(dir, name, false, size, now - Math.pow(rnd(), 3) * 3e10, kind);
  }
  return out;
})();

// ---- library window data (images over three years, duplicates, big files) ----
const LIB = buildLibrary(Date.now());
const libByPath = new Map<string, LibFile>();
for (const f of LIB) {
  libByPath.set(f.path, f);
  DB.push({ name: f.name, lower: f.name.toLowerCase(), path: f.path, dir: false, size: f.size, mtime: f.mtime, kind: f.kind });
}
// Pictures for trying picture search: some show a cat without saying so in their name, some are named
// for it, and many only hold the letters inside another word ("intricate", "location", "education").
const SHOWS = new Map<string, string>();
{
  const tiles = LIB.filter((f) => f.kind === 1 && f.tile);
  const add = (name: string, i: number, shows?: string) => {
    const path = `C:\\Users\\User\\Pictures\\Sorted\\${name}`;
    const src = tiles[(i * 37) % tiles.length];
    if (!src) return; // the tile pool is non-empty (the library always builds images)
    libByPath.set(path, { ...src, name, path });
    DB.push({ name, lower: name.toLowerCase(), path, dir: false, size: 400_000 + i * 9_137, mtime: Date.now() - (i + 1) * 4e8, kind: 1 });
    if (shows) SHOWS.set(path, shows);
  };
  ["cat.jpg", "my cat 2021.png", "cat_food.png", "Cats on the sofa.jpg", "category chart.png"].forEach((n, i) => add(n, i, i < 2 || i === 3 ? "cat" : undefined));
  for (let i = 0; i < 9; i++) add(`2018070${i}_1924${10 + i}.jpg`, 10 + i, "cat");
  for (let i = 0; i < 36; i++) add(`000${String(30 + i)}-armor, fantasy art, intricate details.png`, 30 + i);
  ["location map.png", "education poster.png", "scatter plot.png", "vacation 2023.jpg"].forEach((n, i) => add(n, 80 + i));
}
const livePaths = () => new Set(DB.map((e) => e.path));

// One cached merged usage tree (synthetic Clean up trees + the mock DB). Mutations bump the version
// so the next read — hit sizes, Clean up, the folder preview — sees the new state.
let dbUsageVersion = 0;
let usageTreeCache: UsageTree | null = null;
let usageTreeVersion = -1;
const usageTree = (): UsageTree => {
  if (!usageTreeCache || usageTreeVersion !== dbUsageVersion) {
    usageTreeCache = buildUsageTree(DB);
    usageTreeVersion = dbUsageVersion;
    console.info("[mock] usage tree rebuilt", { entries: DB.length, version: dbUsageVersion });
  }
  return usageTreeCache;
};

// A portable app without a Start-menu entry, so the launcher's portable-app promotion is visible.
for (const [name, size] of [["mpv.exe", 52e6], ["mpv.conf", 812], ["mpv-2.dll", 2.4e6]] as [string, number][]) {
  DB.push({ name, lower: name.toLowerCase(), path: `D:\\tools\\mpv\\${name}`, dir: false, size, mtime: Date.now() - 8e9, kind: name.endsWith(".exe") ? 0 : 5 });
}
let collections: Collection[] = [
  { name: "Receipts", query: "a photo of a paper receipt or invoice", threshold: 0.64 },
  { name: "Whiteboards", query: "a whiteboard with handwritten notes and diagrams", threshold: 0.61 },
  { name: "Memes", query: "a meme: an image with a funny caption", threshold: 0.63 },
  { name: "Documents to sign", query: "a contract or form with a signature line to sign", threshold: 0.63 },
  { name: "Screenshots", query: "", threshold: 0, rule: "screenshots" },
];
let nearStartedAt: number | null = null;
const NEAR_MS = 2400;

// ---- name-service simulation (query: ?installed=1 skips first run, ?stopped=1, ?fail=1, ?accent=1,
// ?searchd=down: running service that does not answer, ?volerr=1: volume H reports an error) ----
const params = new URLSearchParams(typeof location !== "undefined" ? location.search : "");
// ?photos=N: N synthetic timeline photos (typed-array columns, see mockSynth) for scroll checks at scale.
const SYNTH = (() => {
  const n = Math.min(3_000_000, Math.max(0, Number(params.get("photos")) || 0));
  return n > 0 ? buildSynth(n, Date.now()) : null;
})();
const synthTile = (i: number, cls: string) => ({ theme: cls === "screenshot" ? "screenshot" as const : "photo" as const, hue: (i * 37) % 360, variant: 0 });
const SCAN_MS = 4000;
/** `?scan=<ms>` stretches the mock's volume scan so the bottom jobs bar can be watched scanning
 *  in the browser (plain `?scan=1` keeps the normal 4 s). */
const MOCK_SCAN_MS = Math.max(SCAN_MS, Number(params.get("scan")) || 0);
const VOLS: { letter: string; files: number; folders: number; ms: number; fs: string; monitor: VolumeDetail["monitor"] }[] = [
  { letter: "C", files: 5210442, folders: 740569, ms: MOCK_SCAN_MS, fs: "NTFS", monitor: "usn" },
  { letter: "D", files: 3187604, folders: 512240, ms: MOCK_SCAN_MS * 0.8, fs: "NTFS", monitor: "usn" },
  { letter: "E", files: 18342, folders: 1207, ms: MOCK_SCAN_MS * 0.3, fs: "exFAT", monitor: "folder_watch" },
  { letter: "F", files: 684021, folders: 98330, ms: MOCK_SCAN_MS * 0.5, fs: "NTFS", monitor: "usn" },
  { letter: "G", files: 2401988, folders: 305911, ms: MOCK_SCAN_MS * 0.7, fs: "NTFS", monitor: "usn" },
  { letter: "H", files: 998120, folders: 206391, ms: MOCK_SCAN_MS * 0.6, fs: "NTFS", monitor: "usn" },
];
let svc: ServiceState = params.get("installed") === "1" ? "running" : params.get("stopped") === "1" ? "stopped" : "not_installed";
let scanStart: number | null = svc === "running" ? -Infinity : null; // when the "pipe" comes up
if (Number(params.get("scan")) > 0 && scanStart === null) scanStart = performance.now() + 300; // ?scan: scanning from boot
const listeners = new Set<() => void>();
function bringUp() {
  svc = "running";
  scanStart = performance.now() + 300; // pipe connects shortly after the service starts
  setTimeout(() => listeners.forEach((f) => f()), 300);
}

const bin: { e: E; at: number }[] = [];

// Folders report the bytes they hold (the real index adds up every file below them).
const toHit = (e: E): Hit => ({
  name: e.name, path: e.path, is_dir: e.dir,
  size: e.dir ? mockFolderStats(usageTree(), e.path)?.size ?? 0 : e.size,
  mtime: Math.floor(e.mtime),
});
/** Tier 0 `size:A..B` / `dm:A..B` terms (what the date / size chips are sent as). */
function rangeTerms(all: string[]): (e: E) => boolean {
  const num = (v: string, d: number) => (v === "" ? d : Number(v));
  const tests: ((e: E) => boolean)[] = [];
  for (const t of all) {
    const m = /^(size|dm):(\d*)\.\.(\d*)$/.exec(t);
    if (!m) continue;
    const lo = num(m[2] ?? "", -Infinity), hi = num(m[3] ?? "", Infinity); // \d* groups always match, possibly ""
    tests.push(m[1] === "size" ? (e) => !e.dir && e.size >= lo && e.size <= hi : (e) => e.mtime >= lo && e.mtime < hi);
  }
  return (e) => tests.every((f) => f(e));
}
const isRangeTerm = (t: string) => /^(size|dm):/.test(t);
/** The name index's `ws:` term: `w` begins a word of the (lower-case) name. */
const hasWord = (lower: string, w: string) => { for (let i = lower.indexOf(w); i >= 0; i = lower.indexOf(w, i + 1)) if (i === 0 || !/[a-z0-9]/.test(lower[i - 1] ?? "")) return true; return false; };
const okFilter = (e: E, f: Filter) => f === "all" || (f === "files" && !e.dir) || (f === "images" && e.kind === 1) || (f === "docs" && e.kind === 2) || (f === "video" && e.kind === 3) || (f === "audio" && e.kind === 4) || (f === "folders" && e.dir) || (f === "apps" && /\.(exe|msi)$/.test(e.lower));
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// ---- search-by-meaning simulation ----
// query: ?models=1 (models already installed, indexing runs), ?dlfail=1 (first download attempt fails at ~60%),
// ?unavailable=1 (Tier 1 store failed to open), ?battery=1 / ?fullscreen=1 (indexing auto-paused),
// ?gpu=vulkan|cpu (default: NVIDIA / CUDA), ?missing=llama,embedder,pdfium (with ?models=1: these parts are not
// installed, so Settings offers their download buttons)
const T1_FILES = 3880;
const T1_RATE = 120; // files per second once indexing runs
const TEXT_ONLY = 412; // documents + PDFs already searchable by text while the models are missing
const gpuParam = params.get("gpu");
const MOCK_BACKEND: ModelsPlan["backend"] = gpuParam === "cpu" ? "cpu" : gpuParam === "vulkan" ? "vulkan" : "cuda12";
type MockItem = { name: string; bytes: number | null; real: number; group: ModelGroup };
const MOCK_ITEMS: MockItem[] = [
  { name: `llama.cpp b11588 (${MOCK_BACKEND === "cuda12" ? "CUDA 12" : MOCK_BACKEND === "vulkan" ? "Vulkan" : "CPU"})`, bytes: null, real: MOCK_BACKEND === "cuda12" ? 210e6 : 40e6, group: "llama" },
  ...(MOCK_BACKEND === "cuda12" ? [{ name: "CUDA runtime libraries", bytes: null, real: 370e6, group: "llama" as const }] : []),
  { name: "EmbeddingGemma-2 model", bytes: 309855456, real: 309855456, group: "embedder" },
  { name: "EmbeddingGemma-2 vision projector", bytes: 554821024, real: 554821024, group: "embedder" },
  { name: "PDF engine (pdfium 7881)", bytes: 3733154, real: 3733154, group: "pdfium" },
];
// Optional document parser (PaddleOCR-VL-1.8 + PP-DocLayoutV4). ?parser=0: not installed, so the
// preview shows the disabled item and Setup offers the download.
const PARSER_ITEMS: MockItem[] = [
  { name: "Document parser model", bytes: 935768736, real: 935768736, group: "parser" },
  { name: "Document parser vision projector", bytes: 881770560, real: 881770560, group: "parser" },
  { name: "Layout model (PP-DocLayoutV4)", bytes: 136864450, real: 136864450, group: "parser" },
  { name: "Layout runtime (ONNX Runtime)", bytes: 220191089, real: 220191089, group: "parser" },
];
// Optional result refiner (Qwen3-Reranker). ?reranker=0: not installed, so Settings offers the download.
const RERANK_ITEMS: MockItem[] = [
  { name: "Reranker model", bytes: 495_000_000, real: 495_000_000, group: "reranker" },
];
const missingParam = new Set((params.get("missing") ?? "").split(",").filter(Boolean));
const parserInstalled = params.get("parser") !== "0" && !missingParam.has("parser");
const rerankerInstalled = params.get("reranker") !== "0" && !missingParam.has("reranker");
const rerankNoGpu = params.get("reranker") === "cpu"; // installed, but the machine has no graphics card
let rerankOn = params.get("reranker") === "on";
let rerankWarmAt = 0; // when it was switched on (it "warms up" for a couple of seconds)
let lastParseAt: number | null = null; // when the parser server was last used (it unloads after IDLE_UNLOAD_S)
let mockProfile: Profile = "balanced";
let mockProcessorOnly = false;
let mockIndexHours: IndexHours = { on: false, start: 60, end: 420 };
let modelsInstalled = params.get("models") === "1";
let autostart = true;
/** The Settings row's update-progress listener, so ?update=1 can drive the download label. */
let updateProg: ((p: UpdateProgress) => void) | null = null;
let dlRunning = false;
let dlCancel = false;
let dlFailOnce = params.get("dlfail") === "1";
const dlDone: Record<string, number> = {}; // bytes kept per item (partial files survive cancel / failure)
const progressCbs = new Set<(p: ModelsProgress) => void>();
const doneCbs = new Set<(d: ModelsDone) => void>();
const fsDeltaCbs = new Set<(d: import("./types").FsDelta) => void>();
/** Dev/verify hook: push a synthetic fs-delta into every listener (window.__mockFsDelta in the browser mock). */
export function emitMockFsDelta(d: import("./types").FsDelta): void { fsDeltaCbs.forEach((cb) => cb(d)); }
if (typeof window !== "undefined") (window as unknown as { __mockFsDelta?: typeof emitMockFsDelta }).__mockFsDelta = emitMockFsDelta;
let include = ["C:\\Users\\User\\Pictures", "C:\\Users\\User\\Documents", "C:\\Users\\User\\Desktop", "C:\\Users\\User\\Downloads"];
let disabled: string[] = []; // unchecked folders: kept in the list, not indexed (same park rule as the backend)
let exclude: string[] = [];
let userPaused = false;
// A representative slice of winseek_store::DEFAULT_IGNORE.
const IGNORE_DEFAULTS = [
  "AppData", "$RECYCLE.BIN", "Thumbs.db", ".ssh", ".gnupg", "*.kdbx", ".git", ".hg", ".svn", ".idea", ".vs", ".vscode",
  "node_modules", ".next", ".yarn", ".pnpm-store", "venv", ".venv", "__pycache__", "*.egg-info", "site-packages",
  ".pytest_cache", ".mypy_cache", "target", ".cargo", ".gradle", ".m2", ".mvn", "build", "dist", "out", "bin", "obj",
  "cmake-build-*", "bazel-*", "vendor", "Pods", "DerivedData", ".dart_tool", ".terraform",
];
let ignoreList: string[] | null = null;
let indexCode = false;
let indexed = 0;
let indexTick = performance.now();

const itemHave = (i: { name: string; real: number }) => (dlDone[i.name] ?? 0) >= i.real;
// Installed parts start out "downloaded": ?models=1 everything but ?missing=…, the parser unless ?parser=0.
for (const i of MOCK_ITEMS) if (modelsInstalled && !missingParam.has(i.group) && !(i.group === "pdfium" && params.get("pdfium") === "0")) dlDone[i.name] = i.real;
if (parserInstalled) for (const i of PARSER_ITEMS) dlDone[i.name] = i.real;
if (rerankerInstalled) for (const i of RERANK_ITEMS) dlDone[i.name] = i.real;
/** Search by meaning runs once the llama build and the embedding model are there. */
const coreHave = () => MOCK_ITEMS.filter((i) => i.group !== "pdfium").every(itemHave);
modelsInstalled = coreHave();
const groupHave = (g: ModelGroup) => [...MOCK_ITEMS, ...PARSER_ITEMS, ...RERANK_ITEMS].filter((i) => i.group === g).every(itemHave);
const parserHave = () => groupHave("parser");
const rerankerHave = () => groupHave("reranker");
const rerankState = (): RerankState => (!rerankerHave() || !rerankOn || rerankNoGpu ? "off" : performance.now() - rerankWarmAt < 2500 ? "warming" : "ready");
// ?pdfium=0 shows the "PDF reader is being downloaded" state; otherwise the engine is there (first run included).
const pdfiumHave = () => groupHave("pdfium") || (!modelsInstalled && params.get("pdfium") !== "0" && !missingParam.has("pdfium"));

async function runDownload(groups: ModelGroup[]) {
  dlRunning = true;
  dlCancel = false;
  // Only what is missing in the asked-for parts is downloaded.
  const items = [...MOCK_ITEMS, ...PARSER_ITEMS, ...RERANK_ITEMS].filter((i) => groups.includes(i.group) && !itemHave(i));
  const all = items.reduce((a, i) => a + i.real, 0);
  const fail = (error: string) => { dlRunning = false; doneCbs.forEach((f) => f({ ok: false, error })); };
  for (const item of items) {
    while ((dlDone[item.name] ?? 0) < item.real) {
      await sleep(100);
      if (dlCancel) return fail("cancelled");
      dlDone[item.name] = Math.min(item.real, (dlDone[item.name] ?? 0) + 30e6);
      const got = items.reduce((a, i) => a + (dlDone[i.name] ?? 0), 0);
      progressCbs.forEach((f) => f({ item: item.name, downloaded: dlDone[item.name] ?? 0, total: item.real, overall_downloaded: got, overall_total: all }));
      if (dlFailOnce && got / all > 0.6) { dlFailOnce = false; return fail("stalled: no data for 20s at 612345678 bytes"); }
    }
  }
  modelsInstalled = coreHave();
  indexTick = performance.now();
  dlRunning = false;
  doneCbs.forEach((f) => f({ ok: true, error: null }));
}

function t1Status(): Tier1Status {
  if (params.get("unavailable") === "1") {
    return { state: "unavailable", stats: null, progress: null, include: [], exclude: [], disabled: [], error: "open store: database is locked", paused_reason: null } as Tier1Status;
  }
  const d = new Date();
  const nowMin = d.getHours() * 60 + d.getMinutes();
  const reason: PausedReason | null = userPaused ? "user" : params.get("battery") === "1" ? "battery" : params.get("fullscreen") === "1" ? "fullscreen" : indexHoursBlocks(mockIndexHours, nowMin) ? "hours" : null;
  const now = performance.now();
  if (modelsInstalled && !reason) indexed = Math.min(T1_FILES, indexed + ((now - indexTick) / 1000) * T1_RATE);
  indexTick = now;
  const done = Math.floor(indexed);
  const failed = modelsInstalled && done > 100 ? 3 : 0;
  const state = !modelsInstalled ? "models_missing" : reason ? "paused" : done < T1_FILES ? "indexing" : "idle";
  return {
    state,
    // Before the models exist the documents / PDFs are still read: their text is searchable ("text only").
    stats: {
      files: T1_FILES, pending: T1_FILES - done - (modelsInstalled ? 0 : TEXT_ONLY), done, failed,
      skipped: 0, vectors: done, text_only: modelsInstalled ? 0 : TEXT_ONLY,
    },
    progress: { done: done + failed, total: T1_FILES },
    include: [...include], exclude: [...exclude], disabled: [...disabled], error: null, paused_reason: reason,
  };
}

// ---- status page ----
const SERVER_PORT = 51234;
const IDLE_UNLOAD_S = 120;
const rescanAt: Record<string, number> = {}; // letter -> performance.now() of the click
let lastEmbedAt: number | null = null; // last time the (fake) embedding server was busy
const bootAt = performance.now();
let rateSamples: { t: number; done: number }[] = [];

function mockStatusPage(): StatusPage {
  const now = performance.now();
  const t1 = t1Status();
  const down = params.get("searchd") === "down" && svc === "running";
  const up = svc === "running" && scanStart !== null && now >= scanStart;
  const source = down ? "unavailable" : up ? "searchd" : "demo";
  const volumes: VolumeDetail[] = down ? [] : !up
    ? [{ letter: "C", files: 12580243, folders: 1204511, state: "demo", done: null, total: null, error: null, fs: "", monitor: "" }]
    : VOLS.map((v): VolumeDetail => ({ ...volRow(v), fs: v.fs, monitor: v.monitor }));
  function volRow(v: (typeof VOLS)[number]): Omit<VolumeDetail, "fs" | "monitor"> {
    const total = v.files + v.folders;
    const el = now - (scanStart as number);
    const at = rescanAt[v.letter];
    const rs = at !== undefined ? now - at : Infinity;
    if (v.letter === "H" && params.get("volerr") === "1") {
      return { letter: "H", files: 0, folders: 0, state: "error", done: null, total: null, error: "USN journal is not active and could not be created (access denied)" };
    }
    if (rs < 1500) return { letter: v.letter, files: v.files, folders: v.folders, state: "rescanning", done: null, total: null, error: null };
    if (rs < 1500 + v.ms) {
      const p = 1 - Math.pow(1 - (rs - 1500) / v.ms, 2);
      return { letter: v.letter, files: 0, folders: 0, state: "scanning", done: Math.floor(total * p), total, error: null };
    }
    if (el >= v.ms) return { letter: v.letter, files: v.files, folders: v.folders, state: "live", done: null, total: null, error: null };
    const p = 1 - Math.pow(1 - el / v.ms, 2);
    return { letter: v.letter, files: 0, folders: 0, state: "scanning", done: Math.floor(total * p), total, error: null };
  }

  const s = t1.stats;
  const indexing = t1.state === "indexing";
  if (indexing) lastEmbedAt = now;
  // Rolling rate over the last ~60 s of samples, like the real worker.
  if (s) {
    rateSamples.push({ t: now, done: s.done });
    rateSamples = rateSamples.filter((x) => now - x.t <= 60000);
  }
  const first = rateSamples[0];
  const rate = indexing && s && first && now - first.t >= 1000 ? Math.max(0, (s.done - first.done) / ((now - first.t) / 1000)) || null : null;
  const queue = s ? s.pending + s.text_only : 0;
  const progress = t1.progress;
  const idleFor = lastEmbedAt === null ? Infinity : (now - lastEmbedAt) / 1000;
  const running = modelsInstalled && t1.state !== "unavailable" && idleFor < IDLE_UNLOAD_S;
  const bytes = (expected: number, name: string) => ((dlDone[name] ?? 0) >= expected ? expected : null);
  return {
    tier0: {
      source,
      service: svc,
      uptime_s: source === "searchd" ? Math.floor((now - bootAt) / 1000) + 5400 : null,
      volumes,
      can_rescan: source === "searchd",
      rescan_hint: source === "searchd" ? null : source === "demo" ? "Needs the name service, which is not running." : "The name service is not answering.",
    },
    tier1: {
      state: t1.state,
      paused_reason: t1.paused_reason,
      error: t1.error,
      stats: t1.stats,
      coverage: progress && progress.total > 0 ? progress.done / progress.total : null,
      progress,
      queue,
      rate: t1.state === "indexing" ? rate : null,
      eta_s: rate && queue > 0 ? Math.ceil(queue / rate) : null,
      can_rebuild: t1.state !== "unavailable",
      parse_cache_pages: parserHave() ? parsedCache.size : 0,
      ocr_unavailable: params.get("noocr") === "1",
      waiting: [],
      ffmpeg: null,
      index: {
        stamp: { model_id: "embeddinggemma-2", llama_build: "b11588", quant: "Q8_0", image_budget: 280, dims: 768 },
        current: { model_id: "embeddinggemma-2", llama_build: "b11588", quant: "Q8_0", image_budget: 280, dims: 768 },
        state: "build_drift",
        verdict: { kind: "moved", cos: 0.987 },
        app_version: "0.2.25",
        stamped_unix: Math.floor((Date.now() - 11 * 86400_000) / 1000),
        needs_rebuild: true,
      },
      failed_reasons: s && s.failed > 0
        ? [
            { reason: "damaged_image", count: Math.max(1, s.failed - 2), examples: ["C:\\Users\\you\\Pictures\\broken.jpg", "C:\\Users\\you\\Pictures\\cut-off.gif"], details: ["decode: invalid data", "decode: unexpected end"] },
            { reason: "damaged_video", count: s.failed > 2 ? 2 : 0, examples: ["C:\\Users\\you\\Videos\\half-download.mp4"], details: ["ffmpeg: Invalid data found when processing input"] },
          ].filter((g) => g.count > 0)
        : [],
      skipped_reasons: s && s.skipped > 0
        ? [{ reason: "no_text", count: s.skipped, examples: ["C:\\Users\\you\\Documents\\scan.pdf", "C:\\Users\\you\\Documents\\blank.docx"] }]
        : [],
    },
    models: {
      llama_build: "b11588",
      backend: MOCK_BACKEND,
      gpu: MOCK_BACKEND === "cuda12" ? "NVIDIA GeForce RTX 4070" : MOCK_BACKEND === "vulkan" ? "AMD Radeon RX 6600" : null,
      llama_present: groupHave("llama"),
      model_id: "embeddinggemma-2",
      profile: mockProfile,
      quant: "Q8_0",
      files: [
        { name: "embeddinggemma-2-Q8_0.gguf", role: "model", expected_bytes: 309855456, bytes: bytes(309855456, "EmbeddingGemma-2 model") },
        { name: "mmproj-embeddinggemma-2-Q8_0.gguf", role: "mmproj", expected_bytes: 554821024, bytes: bytes(554821024, "EmbeddingGemma-2 vision projector") },
      ],
      pdfium: pdfiumHave()
        ? { build: "7881", present: true, source: "installed", expected_bytes: 3733154, bytes: 8_104_960 }
        : { build: "7881", present: false, source: "missing", expected_bytes: 3733154, bytes: null },
      server: {
        running,
        port: running ? SERVER_PORT : null,
        unload_in_s: running ? Math.max(0, Math.round(IDLE_UNLOAD_S - idleFor)) : null,
        idle_unload_s: IDLE_UNLOAD_S,
      },
      reranker: {
        model_id: "qwen3-reranker-0.6b",
        present: rerankerHave(),
        enabled: rerankOn && !rerankNoGpu,
        state: rerankState(),
        ...(rerankNoGpu ? { reason: "needs a graphics card" } : {}),
        files: [
          { name: "Qwen3-Reranker-0.6B.Q8_0.gguf", role: "model", expected_bytes: 495000000, bytes: rerankerHave() ? 495000000 : null },
        ],
      },
      parser: {
        model_id: "paddleocr-vl-1.8",
        present: parserHave(),
        files: [
          { name: "PaddleOCR-VL-1.8-GGUF.gguf", role: "model", expected_bytes: 935768736, bytes: parserHave() ? 935768736 : null },
          { name: "PaddleOCR-VL-1.8-GGUF-mmproj.gguf", role: "mmproj", expected_bytes: 881770560, bytes: parserHave() ? 881770560 : null },
          { name: "PP-DocLayoutV4.onnx", role: "layout", expected_bytes: 136864450, bytes: parserHave() ? 136864450 : null },
        ],
        server: parserServer(now),
        queue: parserHave()
          ? { queued: modelsInstalled ? 3 : 0, done: modelsInstalled ? 41 : 0, failed: 0, skipped: 2 }
          : { queued: 0, done: 0, failed: 0, skipped: 0 },
        rate: parserHave() && modelsInstalled ? 0.15 : null,
        eta_s: parserHave() && modelsInstalled ? 20 : null,
        profile: mockProfile,
        routing: { doc_min: 0.6, doc_margin: 0.04, screenshot_min_chars: 200, provisional: false },
        run: parserHave() && modelsInstalled
          ? { started_unix: Math.floor((Date.now() - 4 * 600_000) / 1000), done: 24, failed: 0, skipped: 2, left: 3, total: 29, ended_unix: null, avg_rate: 0.1 }
          : { started_unix: Math.floor((Date.now() - 3 * 3600_000) / 1000), done: 36, failed: 0, skipped: 2, left: 0, total: 38, ended_unix: Math.floor((Date.now() - 2.4 * 3600_000) / 1000), avg_rate: null },
        live: parserHave() && modelsInstalled ? { path: "C:\\Users\\you\\Documents\\receipts\\invoice-4471.pdf", pages: 3, age_s: 4 } : null,
      },
    },
  };
}

function parserServer(now: number): StatusPage["models"]["parser"]["server"] {
  const idle = lastParseAt === null ? Infinity : (now - lastParseAt) / 1000;
  const running = idle < IDLE_UNLOAD_S;
  return { running, port: running ? SERVER_PORT + 1 : null, unload_in_s: running && mockProfile !== "fast" ? Math.max(0, Math.round(IDLE_UNLOAD_S - idle)) : null, idle_unload_s: IDLE_UNLOAD_S };
}

// What the parser "reads" from any image or page: an invoice with a table (a second table on even PDF pages).
const MOCK_TABLE_A = {
  html: "<table><tr><th>Item</th><th>Qty</th><th>Price</th></tr><tr><td>Graphics card</td><td>1</td><td>1,249.00</td></tr><tr><td>NVMe drive 2TB</td><td>2</td><td>310.00</td></tr><tr><td>Total due</td><td></td><td>1,869.00</td></tr></table>",
  tsv: "Item\tQty\tPrice\nGraphics card\t1\t1,249.00\nNVMe drive 2TB\t2\t310.00\nTotal due\t\t1,869.00",
};
const MOCK_TABLE_B = {
  html: "<table><tr><th>Month</th><th>Total</th></tr><tr><td>March</td><td>1,869.00</td></tr></table>",
  tsv: "Month\tTotal\nMarch\t1,869.00",
};
const MOCK_MARKDOWN = [
  "# Quarterly Invoice 4471",
  "Billed by Winseek Hardware Ltd, 12 Rue des Fleurs, Casablanca.",
  "| Item | Qty | Price |\n| --- | --- | --- |\n| Graphics card | 1 | 1,249.00 |\n| NVMe drive 2TB | 2 | 310.00 |\n| Total due |  | 1,869.00 |",
  "Page 1 of 1",
].join("\n\n");
const parsedCache = new Set<string>();

const hash01 = (s: string) => {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); }
  return ((h >>> 0) % 10000) / 10000;
};
const inScope = (path: string) => include.some((r) => path.toLowerCase().startsWith(r.toLowerCase() + "\\"));


// ---- Space preview: small generated samples (no files on disk in a plain browser) ----
const PV_IMG = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic"];
const PV_VIDEO = ["mp4", "mkv", "mov", "avi", "webm"];
const PV_AUDIO = ["mp3", "flac", "wav", "m4a", "ogg"];
const PV_TEXT = ["txt", "md", "log", "json", "rs", "py", "ts", "toml", "csv"];
const PV_DOC = ["docx", "xlsx", "pptx", "odt", "ods", "odp", "rtf"];
const PV_PAGES = (path: string) => 3 + Math.floor(hash01(path + "pages") * 14); // 3..16 pages
// Words per page that the mock "text layer" contains, so a semantic / text hit can name the page it is on.
const PDF_LINES = [
  "Invoice no. 2025-0142 total due 240.00 EUR",
  "Meeting notes: budget review and next steps",
  "Receipt Paris cafe 12.50 EUR thank you",
  "Quarterly report: revenue grew and costs fell",
];
const pdfPage = (path: string, line: number) => 1 + Math.floor(hash01(path + "|" + line) * (PV_PAGES(path) - 1));

function svgPdfPage(name: string, page: number, pages: number, width: number): string {
  const w = 595, h = 842;
  const lines = PDF_LINES.map((t, i) => `<text x="56" y="${150 + i * 34}" font-family="Segoe UI, sans-serif" font-size="15" fill="#333">${pdfPage(name, i) === page ? "&#9733; " : ""}${t}</text>`).join("");
  const bars = Array.from({ length: 14 }, (_, i) => `<rect x="56" y="${320 + i * 28}" width="${300 + Math.floor(hash01(name + page + i) * 180)}" height="8" rx="4" fill="#d9dce3"/>`).join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${Math.round(width * h / w)}" viewBox="0 0 ${w} ${h}">` +
    `<rect width="${w}" height="${h}" fill="#fff"/><rect x="28" y="28" width="${w - 56}" height="${h - 56}" fill="none" stroke="#e5e7ee"/>` +
    `<text x="56" y="86" font-family="Segoe UI, sans-serif" font-size="26" font-weight="700" fill="#1d2433">${name.replace(/[<>&]/g, "")}</text>` +
    `<text x="56" y="112" font-family="Segoe UI, sans-serif" font-size="13" fill="#7b8190">Page ${page} of ${pages}</text>${lines}${bars}</svg>`;
  return svg;
}
const pvExt = (n: string) => n.slice(n.lastIndexOf(".") + 1).toLowerCase();

function svgImage(name: string, w: number, h: number): string {
  const hue = Math.floor(hash01(name) * 360);
  const cells: string[] = [];
  for (let x = 0; x < w; x += 100) cells.push(`<path d="M${x} 0V${h}" />`);
  for (let y = 0; y < h; y += 100) cells.push(`<path d="M0 ${y}H${w}" />`);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue} 70% 62%)"/><stop offset="1" stop-color="hsl(${(hue + 70) % 360} 65% 38%)"/></linearGradient></defs>` +
    `<rect width="${w}" height="${h}" fill="url(#g)"/><g stroke="#fff" stroke-opacity=".25" stroke-width="2">${cells.join("")}</g>` +
    `<circle cx="${w / 2}" cy="${h / 2}" r="${h / 4}" fill="none" stroke="#fff" stroke-width="6"/>` +
    `<text x="${w / 2}" y="${h / 2 + 22}" font-family="Segoe UI, sans-serif" font-size="64" font-weight="700" fill="#fff" text-anchor="middle">${name.replace(/[<>&]/g, "")}</text>` +
    `<text x="24" y="${h - 24}" font-family="Segoe UI, sans-serif" font-size="36" fill="#fff" fill-opacity=".8">${w} x ${h}</text></svg>`;
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}

function sampleText(name: string, ext: string): string {
  const words = name.replace(/\.[^.]+$/, "").split(/[_\s-]+/).filter((w) => w && !/^\d+$/.test(w));
  const topic = words.join(" ") || "notes";
  const L: string[] = [];
  if (ext === "md") {
    // real GFM so the formatted Preview view has something to show
    const title = topic.replace(/\b\w/g, (c) => c.toUpperCase());
    const key = words[0] ?? "notes";
    L.push(`# ${title}`, "", `A formatted **Markdown** preview: _emphasis_, ${"`inline code`"}, a [link](https://example.com) and ~~struck~~ text.`, "",
      "## The plan", "", `- first point about ${key}`, "- second point", "  - nested point", "- [x] done task", "- [ ] open task", "",
      "> a quoted line worth reading twice", "", "```rust", "fn main() {", "    let total = 42; // the answer",
      "    println!(\"total: {total}\");", "}", "```", "", "## Numbers", "", "| Column | Value |", "| ------ | ----: |",
      "| invoices | 12 |", "| drafts | 3 |", "", `The summary of ${topic} closes the sample, and the word ${key} lands once more.`);
  } else if (ext === "json") {
    return JSON.stringify({ app: topic, version: 2, tags: words.slice(0, 3), sizes: [12, 34, 56], nested: { deep: true, note: "re-indented for the preview" } }, null, 2);
  } else if (ext === "rs" || ext === "py" || ext === "ts") {
    const id = words.join("_").toLowerCase() || "item";
    L.push("// sample file generated by the browser mock");
    for (let i = 0; i < 60; i++) L.push(i % 7 === 0 ? `fn helper_${i}(x: u32) -> u32 {` : i % 7 === 6 ? "}" : `    let v${i} = x * ${i} + 1;`);
    L.push("", `/// ${topic}: the part a search for "${words[0] ?? "notes"}" lands on.`, `pub fn ${id}(input: &str) -> usize {`, `    input.split_whitespace().filter(|w| w.contains("${words[0] ?? "x"}")).count()`, "}");
    for (let i = 0; i < 40; i++) L.push(`// trailing line ${i}`);
  } else {
    L.push("Sample document", "===============", "");
    for (let i = 0; i < 70; i++) L.push(i % 9 === 8 ? "" : `Line ${i + 1}: the quick brown fox jumps over the lazy dog, again and again until the page is full.`);
    L.push("", `Summary of ${topic}`, `The ${topic} section is where the ${words[0] ?? "main"} figures are discussed in detail.`, `Totals for ${topic} are carried over to next quarter.`, "");
    for (let i = 0; i < 40; i++) L.push(`Appendix ${i + 1}: more filler text so that the first match is not at the top.`);
  }
  return L.join(String.fromCharCode(10));
}

function wavUrl(): string {
  const rate = 8000, n = rate * 2, buf = new ArrayBuffer(44 + n * 2), v = new DataView(buf);
  const w = (o: number, t: string) => { for (let i = 0; i < t.length; i++) v.setUint8(o + i, t.charCodeAt(i)); };
  w(0, "RIFF"); v.setUint32(4, 36 + n * 2, true); w(8, "WAVE"); w(12, "fmt "); v.setUint32(16, 16, true); v.setUint16(20, 1, true);
  v.setUint16(22, 1, true); v.setUint32(24, rate, true); v.setUint32(28, rate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
  w(36, "data"); v.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) v.setInt16(44 + i * 2, Math.sin((i / rate) * 2 * Math.PI * (i < rate ? 440 : 660)) * 6000, true);
  let bin = "";
  new Uint8Array(buf).forEach((b) => { bin += String.fromCharCode(b); });
  return "data:audio/wav;base64," + btoa(bin);
}

let videoUrl: Promise<string | null> | null = null;
/** ~2 s animated WebM drawn on a canvas and recorded in the browser (null when MediaRecorder is missing). */
function sampleVideo(): Promise<string | null> {
  videoUrl ??= new Promise((resolve) => {
    try {
      const c = document.createElement("canvas");
      c.width = 320; c.height = 180;
      const g = c.getContext("2d")!;
      const rec = new MediaRecorder(c.captureStream(25), { mimeType: "video/webm" });
      const parts: Blob[] = [];
      rec.ondataavailable = (e) => parts.push(e.data);
      rec.onstop = () => resolve(URL.createObjectURL(new Blob(parts, { type: "video/webm" })));
      const t0 = performance.now();
      const draw = () => {
        const t = (performance.now() - t0) / 1000;
        g.fillStyle = `hsl(${(t * 90) % 360} 60% 40%)`;
        g.fillRect(0, 0, 320, 180);
        g.fillStyle = "#fff";
        g.beginPath(); g.arc(160 + Math.cos(t * 4) * 90, 90 + Math.sin(t * 4) * 40, 22, 0, 7); g.fill();
        g.font = "600 20px sans-serif"; g.fillText(`mock video ${t.toFixed(1)}s`, 12, 28);
        if (t >= 2.2) { clearInterval(iv); rec.stop(); }
      };
      rec.start();
      const iv = setInterval(draw, 40); // not rAF: it is paused in background tabs
    } catch { resolve(null); }
  });
  return videoUrl;
}

async function mockPreview(path: string): Promise<PreviewInfo> {
  await sleep(40 + Math.random() * 60);
  const e = DB.find((x) => x.path === path);
  if (!e) throw new Error("File not found");
  const ext = pvExt(e.name);
  const base: PreviewInfo = {
    kind: "other", name: e.name, path, ext: e.dir ? "" : ext, size: e.dir ? null : e.size, mtime: Math.floor(e.mtime),
    ctime: Math.floor(e.mtime) - 86400000 * 3, image: null, text: null, src: null, thumb: null,
  };
  if (e.dir) return { ...base, kind: "folder" };
  if (PV_IMG.includes(ext)) {
    const lf = libByPath.get(path);
    const w = lf?.w || 1600, h = lf?.h || 1200;
    const shell = ext === "heic";
    const h1 = hash01(path);
    return {
      ...base, kind: "image", src: shell ? null : lf?.tile ? tileUrl(lf.tile, 1024) : svgImage(e.name, w, h),
      image: {
        width: w, height: h, thumb: shell,
        exif: ext === "jpg" || ext === "jpeg" || shell ? { date: "2025-07-1" + Math.floor(h1 * 9) + " 14:22:10", camera: h1 < 0.5 ? "Canon EOS R5" : "Apple iPhone 15 Pro", gps: h1 > 0.4 } : null,
      },
    };
  }
  if (PV_VIDEO.includes(ext)) return { ...base, kind: "video", src: await sampleVideo() };
  if (PV_AUDIO.includes(ext)) return { ...base, kind: "audio", src: wavUrl() };
  if (ext === "pdf") {
    const engine = pdfiumHave();
    return { ...base, kind: "pdf", pdf: { pages: engine && !/locked|secret/i.test(e.name) ? PV_PAGES(path) : null, engine } };
  }
  if (PV_TEXT.includes(ext)) return { ...base, kind: "text", text: { content: sampleText(e.name, ext), truncated: false, encoding: "UTF-8" } };
  if (PV_DOC.includes(ext)) {
    const content =
      `Document text (mock ${ext.toUpperCase()}): the words you search for are highlighted here, like in a text file.\n\n` +
      PDF_LINES.join("\n");
    return { ...base, kind: "document", text: { content, truncated: false, encoding: "UTF-8" }, src: ext === "docx" ? docxSampleUrl() : null };
  }
  return base;
}

// ---- a real minimal .docx for the mock's Word renderer -----------------------------------------------
// OOXML is a ZIP; the mock builds one with STORED entries (CRC-32, no compression) so the real
// docx-preview code path runs on screen exactly as it will in the app.

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xFFFFFFFF;
  for (let i = 0; i < bytes.length; i++) c = CRC_TABLE[(c ^ bytes[i]!) & 0xFF]! ^ (c >>> 8);
  return (c ^ 0xFFFFFFFF) >>> 0;
}

/** A tiny ZIP archive (store method only: local headers, data, central directory, EOCD). */
function zipStore(entries: { name: string; data: Uint8Array }[]): ArrayBuffer {
  const enc = new TextEncoder();
  const chunks: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  const u16 = (v: number) => [v & 0xFF, (v >>> 8) & 0xFF];
  const u32 = (v: number) => [v & 0xFF, (v >>> 8) & 0xFF, (v >>> 16) & 0xFF, (v >>> 24) & 0xFF];
  for (const e of entries) {
    const name = enc.encode(e.name);
    const crc = crc32(e.data);
    const local = new Uint8Array([0x50, 0x4B, 0x03, 0x04, ...u16(20), ...u16(0), ...u16(0), ...u16(0), ...u16(0),
      ...u32(crc), ...u32(e.data.length), ...u32(e.data.length), ...u16(name.length), ...u16(0), ...name]);
    chunks.push(local, e.data);
    central.push(new Uint8Array([0x50, 0x4B, 0x01, 0x02, ...u16(20), ...u16(20), ...u16(0), ...u16(0), ...u16(0), ...u16(0),
      ...u32(crc), ...u32(e.data.length), ...u32(e.data.length), ...u16(name.length), ...u16(0), ...u16(0), ...u16(0), ...u16(0),
      ...u32(0), ...u32(offset), ...name]));
    offset += local.length + e.data.length;
  }
  const dirSize = central.reduce((n, c) => n + c.length, 0);
  const eocd = new Uint8Array([0x50, 0x4B, 0x05, 0x06, ...u16(0), ...u16(0), ...u16(entries.length), ...u16(entries.length),
    ...u32(dirSize), ...u32(offset), ...u16(0)]);
  const out = new Uint8Array(offset + dirSize + eocd.length);
  let at = 0;
  for (const c of [...chunks, ...central, eocd]) { out.set(c, at); at += c.length; }
  return out.buffer as ArrayBuffer; // `out` owns its buffer end to end
}

let docxUrl: string | null = null;

/** The mock's stand-in Word file: a heading, bold text and a table, laid out by the real renderer. */
function docxSampleUrl(): string {
  if (docxUrl) return docxUrl;
  const enc = new TextEncoder();
  const documentXml =
    `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>` +
    `<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>` +
    `<w:p><w:r><w:rPr><w:b/><w:sz w:val="40"/></w:rPr><w:t>Quarterly report</w:t></w:r></w:p>` +
    `<w:p><w:r><w:t>Rendered by the same Word engine the app uses, so this page proves the real path: </w:t></w:r>` +
    `<w:r><w:rPr><w:b/></w:rPr><w:t>bold runs</w:t></w:r><w:r><w:t>, normal runs, and a table below.</w:t></w:r></w:p>` +
    `<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Qty</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Price</w:t></w:r></w:p></w:tc></w:tr>` +
    `<w:tr><w:tc><w:p><w:r><w:t>Graphics card</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>1,249.00</w:t></w:r></w:p></w:tc></w:tr>` +
    `<w:tr><w:tc><w:p><w:r><w:t>NVMe drive</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>310.00</w:t></w:r></w:p></w:tc></w:tr>` +
    `</w:tbl></w:body></w:document>`;
  const zip = zipStore([
    { name: "[Content_Types].xml", data: enc.encode(
      `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>` +
      `<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">` +
      `<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>` +
      `<Default Extension="xml" ContentType="application/xml"/>` +
      `<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>` +
      `</Types>`) },
    { name: "_rels/.rels", data: enc.encode(
      `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>` +
      `<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">` +
      `<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>` +
      `</Relationships>`) },
    { name: "word/document.xml", data: enc.encode(documentXml) },
  ]);
  docxUrl = URL.createObjectURL(new Blob([zip], { type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document" }));
  return docxUrl;
}

// ---- launcher (browser twin of launch:: in src-tauri): a small catalog + a simple scorer ----
const CONFIRM_CMDS = new Set(["restart", "shutdown", "signout", "empty_bin"]);
const launchItem = (id: string, kind: LaunchKind, title: string, subtitle: string, target: LaunchTarget, keywords: string[] = [], icon: string | null = null, admin_ok = false): LaunchItem =>
  ({ id, kind, title, subtitle, keywords, target, icon, admin_ok });
const LAUNCH_CATALOG: LaunchItem[] = [
  launchItem("app:mpv", "app", "mpv", "Start menu", { t: "path", path: "C:\\Program Files\\mpv\\mpv.exe", args: null }, ["mpv"], null, true),
  launchItem("app:vsc", "app", "Visual Studio Code", "Start menu", { t: "path", path: "C:\\Program Files\\Microsoft VS Code\\Code.exe", args: null }, ["code", "vscode"], null, true),
  launchItem("app:calc", "app", "Calculator", "Store app", { t: "aumid", aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", path: null }, ["calc"]),
  launchItem("app:firefox", "app", "Firefox", "Start menu", { t: "path", path: "C:\\Program Files\\Mozilla Firefox\\firefox.exe", args: null }, ["firefox"], null, true),
  launchItem("app:uninstall-firefox", "app", "Uninstall Firefox", "Start menu", { t: "path", path: "C:\\Program Files\\Mozilla Firefox\\uninstall\\helper.exe", args: null }, ["uninstall"], null, true),
  launchItem("set:ms-settings:bluetooth", "setting", "Bluetooth & devices", "Settings › Devices", { t: "uri", uri: "ms-settings:bluetooth" }, ["bt", "devices"], "\uE8F2"),
  launchItem("set:ms-settings:display", "setting", "Display", "Settings › System", { t: "uri", uri: "ms-settings:display" }, ["resolution", "scale"], "\uE7F4"),
  launchItem("set:ms-settings:nightlight", "setting", "Night light", "Settings › System", { t: "uri", uri: "ms-settings:nightlight" }, ["blue light", "warm"], "\uE706"),
  launchItem("set:ms-settings:colors", "setting", "Colors", "Settings › Personalization", { t: "uri", uri: "ms-settings:colors" }, ["dark mode", "light mode", "theme", "accent"], "\uE790"),
  launchItem("set:ms-settings:appsfeatures", "setting", "Apps & features", "Settings › Apps", { t: "uri", uri: "ms-settings:appsfeatures" }, ["uninstall", "programs"], "\uE71D"),
  launchItem("cmd:lock", "command", "Lock", "Locks this PC", { t: "cmd", name: "lock" }, ["lock screen"]),
  launchItem("cmd:shutdown", "command", "Shut down", "Shuts this PC down", { t: "cmd", name: "shutdown" }, ["power off", "turn off"]),
];
const launchCfg: LaunchCfg = { apps: true, settings: true, commands: true, portable: true, path: false, hide_uninstallers: true, folders: [], hidden: [] };
let agentCfg: AgentConfig = { enabled: false, content: "indexed" };
let agentPathUser = false; // the mock's fake user PATH
let viewDefault: ViewMode = "compact";
let viewCurrent: ViewMode = "compact";
const viewListeners = new Set<(m: ViewMode) => void>();
// Mirrors the presets in app/src-tauri/src/behavior.rs for the browser-preview backend.
const behaviorPresets: BehaviorState["presets"] = {
  popup: { hide_on_blur: true, always_on_top: true, taskbar: false, resizable: true, remember_bounds: false, close_to_tray: true, stay_open: false },
  normal: { hide_on_blur: false, always_on_top: false, taskbar: true, resizable: true, remember_bounds: true, close_to_tray: false, stay_open: true },
};
let behaviorValue: Behavior = { ...behaviorPresets.popup };
const behaviorListeners = new Set<(s: BehaviorState) => void>();
const behaviorSnapshot = (): BehaviorState => {
  const behavior = { ...behaviorValue };
  return { behavior, preset: presetOf(behavior, behaviorPresets), presets: { popup: { ...behaviorPresets.popup }, normal: { ...behaviorPresets.normal } } };
};
let hotkeys: Hotkeys = { popup: "Alt+Space", library: null, clipboard: null, lookup: null };
let agentLogRows: AgentLogEntry[] = [
  { ts_ms: Date.now() - 42_000, client: "claude-code", tool: "search_files", args: { query: "invoice", type: "docs", modified_after: "this_month" }, ok: true, count: 12, ms: 34 },
  { ts_ms: Date.now() - 30_000, client: "claude-code", tool: "read_text", args: { path: "C:\\Users\\User\\Documents\\invoice.pdf", max_chars: 20000 }, ok: true, ms: 210 },
  { ts_ms: Date.now() - 12_000, client: "cursor", tool: "search_by_meaning", args: { query: "screenshot of the login error" }, ok: false, error: "Agent access is off. Turn it on in winseek Settings › Agents.", ms: 2 },
];
const launchHist = new Map<string, number>();
/** Simple stand-in for the Rust matcher: exact > prefix > word-start > acronym > substring. */
function scoreLaunch(text: string, it: LaunchItem): number {
  const q = text.trim().toLowerCase();
  if (!q) return 0;
  let best = 0;
  const cands: [string, number][] = [[it.title.toLowerCase(), 100], ...it.keywords.map((k) => [k.toLowerCase(), 90] as [string, number])];
  const initials = it.title.split(/[\s&]+/).map((w) => w[0]).join("").toLowerCase();
  for (const [c, w] of cands) {
    let s = 0;
    if (c === q) s = 190;
    else if (c.startsWith(q)) s = 160;
    else if (initials.startsWith(q) && q.length > 1) s = 150;
    else if (c.split(/[\s&-]+/).some((wd) => wd.startsWith(q))) s = 140;
    else if (c.includes(q)) s = 100;
    if (s) best = Math.max(best, (s * w) / 100);
  }
  return Math.round(best);
}
const launchBoost = (query: string, id: string) => {
  const q = query.trim().toLowerCase().slice(0, 16);
  let best = 0;
  for (const [key, count] of launchHist) {
    const [prefix, picked] = key.split("\u{1}");
    if (picked === id && prefix !== undefined && q.startsWith(prefix)) best = Math.max(best, Math.min(160, count * 60));
  }
  return best;
};
const uninstallerish = (it: LaunchItem) => {
  const exe = it.target.t === "path" ? it.target.path : "";
  return /uninstall/i.test(it.title) || /unins/i.test(exe);
};
const launchCbs = new Set<() => void>();

// ---- timeline backend (same contract as tier1/timeline.rs: load a base, build a view, fetch rows by index) ----
interface TlBase { n: number; path(i: number): string; size(i: number): number; mtime(i: number): number; cls(i: number): "photo" | "screenshot" | "graphic" }
let tlBase: TlBase = { n: 0, path: () => "", size: () => 0, mtime: () => 0, cls: () => "photo" };
let tlLoad = 0, tlRev = 0;
let tlOrder: Uint32Array = new Uint32Array(0);
const tlLatency = Math.max(0, Number(params.get("lat") ?? 6) || 0);
const MONTH_NAMES = Array.from({ length: 12 }, (_, m) => new Intl.DateTimeFormat("en-US", { month: "long" }).format(new Date(2021, m, 15)));
const tlBaseFromLib = (): TlBase => {
  const live = livePaths();
  const rows = LIB.filter((f) => f.kind === 1 && live.has(f.path)).sort((a, b) => b.mtime - a.mtime).map((f) => ({
    path: f.path, size: f.size, mtime: f.mtime,
    // a slice of the mock library plays the app graphics a real Documents folder is full of
    cls: hash01("g|" + f.path) < 0.18 ? "graphic" as const : f.tile?.theme === "screenshot" ? "screenshot" as const : "photo" as const,
  }));
  return { n: rows.length, path: (i) => rows[i]!.path, size: (i) => rows[i]!.size, mtime: (i) => rows[i]!.mtime, cls: (i) => rows[i]!.cls };
};
const tlBaseFromSynth = (): TlBase => ({ n: SYNTH!.n, path: (i) => SYNTH!.path(i), size: (i) => SYNTH!.size[i]!, mtime: (i) => SYNTH!.mtime[i]!, cls: (i) => SYNTH!.className(i) });

// ---- the million-picture test word ------------------------------------------------------------------
// A search for "anime" (any form the app sends: `anime`, `ws:anime`, with a drive or `ext:` term) also matches
// ANIME_N synthetic pictures, made from their position on demand (never held as a list), so the picture grid
// can be tried at a million matches in the browser. They come after the ordinary mock rows, in name order,
// whatever the sort. `?anime=N` sets how many (0 = none). A few dozen of them, and some pictures whose name
// does not say "anime", are also meaning hits for the query, so the grid has meaning matches to lead with.
const ANIME_N = Math.max(0, Number(params.get("anime") ?? 1_000_000));
const ANIME_DIR = "C:\\Users\\demo\\Pictures\\Anime";
const animeName = (n: number) => `anime ${String(n).padStart(7, "0")}.jpg`;
const animePath = (n: number) => `${ANIME_DIR}\\batch ${String(Math.floor(n / 1000)).padStart(4, "0")}\\${animeName(n)}`;
const animeHit = (n: number): Hit => ({ name: animeName(n), path: animePath(n), is_dir: false, size: 180_000 + ((n * 7919) % 3_200_000), mtime: Date.UTC(2025, 0, 1) - n * 60_000 });
/** The position a path names among the synthetic pictures, or -1. */
const animeAt = (lowPath: string): number => {
  const m = /\\batch \d{4}\\anime (\d{7})\.jpg$/.exec(lowPath);
  const n = m ? Number(m[1]) : -1;
  return m && lowPath.startsWith(ANIME_DIR.toLowerCase() + "\\") && n < ANIME_N && lowPath === animePath(n).toLowerCase() ? n : -1;
};
/** A path as an exclude list compares it (the name index's rule): lower case, backslashes, no trailing separator. */
const normPath = (p: string) => p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
/** Do the synthetic pictures answer these (lower-case, range-free) terms? Only when one of them asks for "anime". */
function animeMatches(terms: string[], exts: string[], filter: Filter): boolean {
  if (!ANIME_N || !(filter === "all" || filter === "files" || filter === "images")) return false;
  if (exts.length && !exts.includes("jpg")) return false;
  const name = "anime 0000000.jpg", path = animePath(0).toLowerCase();
  const ok = (t: string): boolean => (t.startsWith("!") ? !ok(t.slice(1))
    : t.startsWith("ws:") ? hasWord(name, t.slice(3))
    : (t.includes("\\") ? path : name).includes(t));
  return terms.some((t) => !t.startsWith("!") && t.includes("anime")) && terms.every(ok);
}
/** Synthetic pictures `offset..offset+limit` with the `skip` positions (ascending) taken out first. */
function animeWindow(offset: number, limit: number, skip: number[]): Hit[] {
  let raw = offset, k = 0;
  while (k < skip.length && skip[k]! <= raw) { raw++; k++; } // every left-out row at or before it pushes it on
  const out: Hit[] = [];
  for (let n = raw; n < ANIME_N && out.length < limit; n++) {
    if (k < skip.length && skip[k] === n) { k++; continue; }
    out.push(animeHit(n));
  }
  return out;
}
/** The meaning hits the synthetic pictures add for an "anime" query: some named anime, some not. */
function animeMeaning(q: string): SemanticHit[] {
  if (!ANIME_N || !q.split(/\s+/).includes("anime")) return [];
  const named = [3, 41, 777, 12_345, 250_000, 499_999, 500_000, 754_321, 999_999].filter((n) => n < ANIME_N)
    .map((n, i): SemanticHit => ({ path: animePath(n), score: 0.7 - i * 0.03, size: animeHit(n).size, mtime: animeHit(n).mtime, source: "meaning" }));
  const unnamed = Array.from({ length: 12 }, (_, i): SemanticHit => ({
    path: `C:\\Users\\demo\\Pictures\\Fan art\\sketch ${String(i + 1).padStart(3, "0")}.png`, score: 0.62 - i * 0.02, size: 640_000 + i * 1000, mtime: Date.UTC(2025, 5, 1) - i * 86_400_000, source: "meaning",
  }));
  return [...named, ...unnamed];
}

/** Browser preview of the dictionary catalog: the downloaded English pack, one installable
 *  language, and a pack from the previous schema so every Settings state (Installed /
 *  Download / Update) has a row. S4 styles them; S2 only needs them to exist. */
const mockSources: SourceRow[] = [
  { id: "en", lang: "en", name: "English", kind: "builtin", source: "WordNet 3.0 + CMUdict", license: "WordNet 3.0 licence", license_text: "WordNet 3.0 Copyright 2006 by Princeton University. All rights reserved.", file: "dict-en.db", bytes: 53_305_344, download_bytes: 0, schema: "3", state: "installed", installed: true, enabled: true, native: false },
  { id: "dict-imp-websters-1913", lang: "en", name: "Webster's 1913", kind: "imported", source: "websters-1913.ifo", license: "user-supplied", license_text: "Public domain: Webster's Revised Unabridged Dictionary, 1913.", file: "dict-imp-websters-1913.db", bytes: 26_480_640, download_bytes: 0, schema: "3", state: "installed", installed: true, enabled: false, native: false },
  { id: "fr", lang: "fr", name: "French", kind: "language", source: "WordNet + OMW", license: "WOLF · CeCILL-C", license_text: null, file: "dict-fr.db", bytes: 0, download_bytes: 7_356_416, schema: "3", state: "download", installed: false, enabled: false, native: true },
  { id: "es", lang: "es", name: "Spanish", kind: "language", source: "WordNet + OMW", license: "Spanish (MCR) · CC BY 3.0", license_text: null, file: "dict-es.db", bytes: 4_399_104, download_bytes: 0, schema: "2", state: "update", installed: false, enabled: false, native: true },
];
const mockCfg: SourceCfg = { version: 1, order: ["en", "dict-imp-websters-1913", "fr", "es"], enabled: ["en"] };
/** Browser preview of `dict-progress`: Settings sees a download move, not jump from idle to done. */
const dictProgressCbs = new Set<(p: DictProgress) => void>();
// Saved words / recent lookups / word of the day, in memory for the preview.
const mockVocab = ["serendipity", "cheval"];
const mockRecent = ["bank", "chevaux"];
const MOCK_WOD = "serendipity";

const GB = 1024 ** 3;
const cleanupDefs: CleanupRule[] = [
  {
    id: "nvidia-dxcache", title: "NVIDIA DirectX shader cache", tier: "safe", kind: "cache",
    summary: "Compiled shaders NVIDIA keeps for your games and apps", impact: "Games rebuild their shaders on next launch; the first launch after cleaning may be slower.",
    why: "Only the cache folders listed below are touched.", docs: "https://support.microsoft.com/en-us/windows/experience/storage-filemanagement/manage-drive-space-with-storage-sense",
    roots: ["C:\\Users\\User\\AppData\\Local\\NVIDIA\\DXCache"], size: 22.6 * GB, count: 4146, available: true, needs_admin: false, action: null,
    commands: [
      { label: "Preview (PowerShell, deletes nothing)", text: "Get-ChildItem -LiteralPath 'C:\\Users\\User\\AppData\\Local\\NVIDIA\\DXCache' -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -WhatIf" },
      { label: "Delete the folders' contents (PowerShell)", text: "Get-ChildItem -LiteralPath 'C:\\Users\\User\\AppData\\Local\\NVIDIA\\DXCache' -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue" },
    ],
  },
  {
    id: "pip-cache", title: "pip cache", tier: "safe", kind: "cache",
    summary: "Downloaded Python wheels and HTTP metadata", impact: "pip downloads packages again next time you install or build something.",
    why: "Only the cache folders listed below are touched.", docs: "https://pip.pypa.io/en/stable/cli/pip_cache/",
    roots: ["C:\\Users\\User\\AppData\\Local\\pip\\Cache"], size: 13.4 * GB, count: 12580, available: true, needs_admin: false, action: null,
    commands: [
      { label: "See cache size", text: "py -m pip cache info" },
      { label: "Clear the pip cache", text: "py -m pip cache purge" },
    ],
  },
  {
    id: "lm-studio", title: "LM Studio models", tier: "rebuildable", kind: "cache",
    summary: "Local LLM models LM Studio downloaded", impact: "LM Studio must download the models again before you can chat with them.",
    why: "Only the cache folders listed below are touched.", docs: "https://lmstudio.ai/docs",
    roots: ["C:\\Users\\User\\.cache\\lm-studio"], size: 25.3 * GB, count: 38, available: true, needs_admin: false, action: null,
    commands: [{ label: "Delete the folders' contents (PowerShell)", text: "Get-ChildItem -LiteralPath 'C:\\Users\\User\\.cache\\lm-studio' -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force" }],
  },
  {
    id: "hf-cache", title: "Hugging Face models", tier: "rebuildable", kind: "cache",
    summary: "Models, datasets and spaces downloaded through Hugging Face", impact: "Hugging Face downloads them again the next time a model is needed.",
    why: "Only the cache folders listed below are touched.", docs: "https://huggingface.co/docs/huggingface_hub/guides/manage-cache",
    roots: ["C:\\Users\\User\\.cache\\huggingface\\hub"], size: 16.7 * GB, count: 912, available: true, needs_admin: false, action: null,
    commands: [{ label: "List cached models", text: "hf cache ls" }, { label: "Preview cleanup (deletes nothing)", text: "hf cache prune --dry-run" }],
  },
  {
    id: "windows-cleanmgr", title: "Windows Disk Cleanup (system files)", tier: "system", kind: "cleanmgr",
    summary: "Microsoft's own tool for Windows Update cleanup, previous installations, Delivery Optimization and more.",
    impact: "Opens Windows Disk Cleanup as administrator. You pick the categories inside it; cleaning there is permanent.",
    why: "Winseek only opens Microsoft's tool (cleanmgr.exe); Windows shows and deletes the files, never winseek.",
    docs: "https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/cleanmgr",
    roots: [], size: 0, count: 0, available: true, needs_admin: true, action: "cleanmgr.exe /d C:",
    commands: [{ label: "Choose categories and save a preset (opens a window)", text: "cleanmgr /sageset:1" }, { label: "Run the saved preset", text: "cleanmgr /sagerun:1" }],
  },
  {
    id: "winsxs-dism", title: "Windows component store (WinSxS)", tier: "system", kind: "dism",
    summary: "Removes superseded Windows update components that Microsoft's DISM tool marks safe to clean.",
    impact: "Runs DISM as administrator. Already-installed updates cannot be uninstalled afterwards. Never delete WinSxS files by hand.",
    why: "Winseek only runs Microsoft's DISM cleanup command; it never deletes anything inside Windows\\WinSxS itself.",
    docs: "https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/clean-up-the-winsxs-folder?view=windows-11",
    roots: [], size: 0, count: 0, available: true, needs_admin: true, action: "Dism.exe /Online /Cleanup-Image /StartComponentCleanup",
    commands: [{ label: "Analyze the component store (admin terminal)", text: "Dism.exe /Online /Cleanup-Image /AnalyzeComponentStore" }],
  },
];
const cleanupSizes: Record<string, number> = Object.fromEntries(cleanupDefs.map((r) => [r.id, r.size]));

export const mockBackend: Backend = {
  async kindCounts(query, kinds) {
    return Promise.all(
      kinds.map(async (f) => (await this.search({ query, offset: 0, limit: 0, sort: "rel", filter: f })).total)
    );
  },
  async search({ query, offset, limit, sort, filter, exclude }) {
    const t0 = performance.now();
    // ?big=9000000: every typed search matches that many synthetic rows (row N is "file 000000N"), to exercise
    // the huge-list path (scrollbar jumps, paging, eviction) without a real index.
    const big = Number(params.get("big") ?? 0);
    if (big > 0 && query.trim() !== "" && filter === "all") {
      const rev = sort === "name_desc" || sort === "date_asc" || sort === "size_asc";
      const hits: Hit[] = [];
      for (let i = offset; i < Math.min(big, offset + limit); i++) {
        const n = rev ? big - 1 - i : i;
        const name = `file ${String(n).padStart(8, "0")}.txt`;
        hits.push({ name, path: `C:\\Data\\bucket ${Math.floor(n / 1000)}\\${name}`, is_dir: false, size: (big - n) * 3, mtime: Date.now() - n * 60_000 });
      }
      await sleep(Number(params.get("slow") ?? 8)); // ?slow=ms makes the index answer slowly (jank tests)
      return { total: big, hits, elapsed_us: Math.round((performance.now() - t0) * 1000) };
    }
    const all = query.toLowerCase().split(/\s+/).filter(Boolean);
    const exts = all.filter((t) => t.startsWith("ext:")).flatMap((t) => t.slice(4).split(/[;,]/)); // Tier 0 `ext:pdf`
    const terms = all.filter((t) => !t.startsWith("ext:") && !isRangeTerm(t));
    const inRange = rangeTerms(all);
    const m = DB.filter((e) => inRange(e) && okFilter(e, filter) && (!exts.length || exts.some((x) => e.lower.endsWith("." + x))) && terms.every((t) => (t.startsWith("!ws:") ? !hasWord(e.lower, t.slice(4)) : t.startsWith("ws:") ? hasWord(e.lower, t.slice(3)) : (t.includes("\\") ? e.path.toLowerCase() : e.lower).includes(t)))); // a term with a backslash is a path match (the drive scope)
    const s: Sort = sort === "rel" && terms.length === 0 ? "date" : sort;
    if (s === "name") m.sort((a, b) => a.lower.localeCompare(b.lower));
    else if (s === "name_desc") m.sort((a, b) => b.lower.localeCompare(a.lower));
    else if (s === "size") m.sort((a, b) => (toHit(b).size ?? 0) - (toHit(a).size ?? 0)); // folders by what they hold
    else if (s === "size_asc") m.sort((a, b) => (toHit(a).size ?? 0) - (toHit(b).size ?? 0));
    else if (s === "date") m.sort((a, b) => b.mtime - a.mtime);
    else if (s === "date_asc") m.sort((a, b) => a.mtime - b.mtime);
    else if (s === "type" || s === "type_desc") {
      const ty = (e: (typeof m)[number]) => (toHit(e).is_dir ? "" : e.lower.slice(e.lower.lastIndexOf(".") + 1));
      m.sort((a, b) => (ty(a).localeCompare(ty(b)) || a.lower.localeCompare(b.lower)) * (s === "type" ? 1 : -1));
    }
    else m.sort((a, b) => Number(b.lower.startsWith(terms[0] ?? "")) - Number(a.lower.startsWith(terms[0] ?? "")) || a.lower.length - b.lower.length); // "rel" only gets here with terms (empty became "date" above)
    // `exclude` leaves paths out before the window and the total, like the name index. Skipped
    // folders do NOT belong here: skipping only takes a folder out of search by meaning.
    const ex = new Set((exclude ?? []).map(normPath));
    const rows = ex.size ? m.filter((e) => !ex.has(normPath(e.path))) : m;
    const syn = !all.some(isRangeTerm) && animeMatches(terms, exts, filter) // not with size / date chips
      ? Array.from(ex, animeAt).filter((n) => n >= 0).sort((a, b) => a - b) : null;
    const head = rows.slice(offset, offset + limit).map(toHit);
    const hits = syn ? head.concat(animeWindow(Math.max(0, offset - rows.length), limit - head.length, syn)) : head;
    await sleep(Number(params.get("slow") ?? 8)); // ?slow=ms makes the index answer slowly (jank tests)
    return { total: rows.length + (syn ? ANIME_N - syn.length : 0), hits, elapsed_us: Math.round((performance.now() - t0) * 1000) };
  },
  async driveSpace(letters) {
    const GB = 1024 ** 3;
    const known: Record<string, [number, number]> = { C: [931 * GB, 41 * GB], H: [1863 * GB, 1122 * GB], E: [119 * GB, 96 * GB] };
    return letters.flatMap((l) => { const k = known[l]; return k ? [{ letter: l, total: k[0], free: k[1] }] : []; });
  },
  async status(): Promise<VolumeStatus[]> {
    if (scanStart === null || performance.now() < scanStart) return [{ letter: "C", files: 0, folders: 0, state: "demo" }];
    const el = performance.now() - scanStart;
    return VOLS.map((v) => {
      const total = v.files + v.folders;
      if (el >= v.ms) return { letter: v.letter, files: v.files, folders: v.folders, state: "live", done: null, total: null };
      const p = 1 - Math.pow(1 - el / v.ms, 2);
      return { letter: v.letter, files: 0, folders: 0, state: "scanning", done: Math.floor(total * p), total };
    });
  },
  async appVersion() { return null; }, // the browser mock has no package info; Settings hides the row
  async recent(limit) { return [...DB].filter((e) => !e.dir).sort((a, b) => b.mtime - a.mtime).slice(0, limit).map(toHit); },
  async openPath(p) { console.info("[mock] open", p); },
  async openExternal(url) { console.info("[mock] open external", url); },
  async openAt(p, at): Promise<Opened> { console.info("[mock] open at", p, at); return { app: null, positioned: false }; },
  async revealPath(p) { console.info("[mock] reveal", p); },
  async copyPath(p) { try { await navigator.clipboard.writeText(p); } catch { /* ignore */ } console.info("[mock] copy", p); },
  async copyFiles(p) { console.info("[mock] copy files", p); },
  async recycle(paths) {
    for (const path of paths) {
      const i = DB.findIndex((e) => e.path === path);
      if (i < 0) throw new Error("File not found");
      bin.push({ e: DB.splice(i, 1)[0]!, at: Date.now() }); // i is a proven hit (checked just above)
    }
    dbUsageVersion++;
    console.info("[mock] recycle", paths);
  },
  async restoreRecycled(paths) {
    let n = 0;
    for (const path of paths) {
      let k = -1;
      bin.forEach((b, i) => { if (b.e.path === path && (k < 0 || b.at >= (bin[k]?.at ?? -Infinity))) k = i; });
      if (k >= 0) { DB.push(bin.splice(k, 1)[0]!.e); n++; } // k was found by the scan above
    }
    if (n > 0) dbUsageVersion++;
    console.info("[mock] restore", paths, n);
    return n;
  },
  async renamePath(path, newName) {
    if (!newName.trim() || /[\\/:*?"<>|]/.test(newName)) throw new Error("Invalid file name");
    const e = DB.find((x) => x.path === path);
    if (!e) throw new Error("File not found");
    const np = path.slice(0, path.lastIndexOf("\\") + 1) + newName;
    if (DB.some((x) => x.path === np)) throw new Error("A file with that name already exists");
    e.name = newName; e.lower = newName.toLowerCase(); e.path = np;
    dbUsageVersion++;
    console.info("[mock] rename", path, "->", np);
    return np;
  },
  async showContextMenu(path, x, y) {
    console.info("[mock] context menu", path, x, y);
    // ?neverindex=1: the menu's own "Never index this folder" row answers, so scripts can drive the skip flow
    if (params.get("neverindex") === "1") return "never_index";
    return "cancelled";
  },
  async showProperties(path) { console.info("[mock] properties", path); },
  async openTerminal(dir) { console.info("[mock] terminal in", dir); },
  async startDrag(paths) { console.info("[mock] start drag", paths); return "none"; },
  async viewGet(): Promise<ViewState> { return { default_view: viewDefault, current: viewCurrent }; },
  async viewSetDefault(mode): Promise<ViewState> { viewDefault = mode; return { default_view: viewDefault, current: viewCurrent }; },
  async viewSetCurrent(mode): Promise<ViewMode> { viewCurrent = mode; viewListeners.forEach((f) => f(mode)); return mode; },
  async onViewChanged(cb) { viewListeners.add(cb); return () => { viewListeners.delete(cb); }; },
  async behaviorGet() { return behaviorSnapshot(); },
  async behaviorSet(behavior): Promise<BehaviorState> {
    behaviorValue = { ...behavior };
    const snap = behaviorSnapshot();
    behaviorListeners.forEach((f) => f(snap));
    return snap;
  },
  async onBehaviorChanged(cb) { behaviorListeners.add(cb); return () => { behaviorListeners.delete(cb); }; },
  async movePopup() { console.info("[mock] window drag (no-op in browser)"); },
  async minimize() { console.info("[mock] minimize (no-op in browser)"); },
  async toggleMaximize() { console.info("[mock] toggle maximize (no-op in browser)"); },
  async dismiss() { console.info("[mock] dismiss"); },
  async closeWindow() { console.info("[mock] close window"); },
  // ---- launcher ----
  async launchSearch(query, limit): Promise<LaunchHit[]> {
    await sleep(2);
    const items = LAUNCH_CATALOG.filter((it) => {
      if (it.kind === "app" && !launchCfg.apps) return false;
      if (it.kind === "setting" && !launchCfg.settings) return false;
      if (it.kind === "command" && !launchCfg.commands) return false;
      if (launchCfg.hidden.includes(it.id)) return false;
      if (launchCfg.hide_uninstallers && uninstallerish(it)) return false;
      return true;
    });
    return items
      .map((item) => ({ item, score: scoreLaunch(query, item) + launchBoost(query, item.id), ranges: [], confirm: false }))
      .filter((h) => h.score > 0)
      .map((h) => (h.item.kind === "command" && h.item.target.t === "cmd" ? { ...h, confirm: CONFIRM_CMDS.has(h.item.target.name) } : h))
      .sort((a, b) => b.score - a.score || a.item.title.localeCompare(b.item.title))
      .slice(0, limit);
  },
  async launchRun(id, query) {
    const it = LAUNCH_CATALOG.find((i) => i.id === id);
    console.info("[mock] launch", id, it?.title);
    const q = query.trim().toLowerCase().slice(0, 16);
    for (let n = 1; n <= q.length; n++) {
      const key = `${q.slice(0, n)}\u{1}${id}`;
      launchHist.set(key, (launchHist.get(key) ?? 0) + 1);
    }
  },
  async launchRecord(id, query) { await mockBackend.launchRun(id, query, false); },
  async launchReveal(id) { console.info("[mock] launch reveal", id); },
  async launchCopy(id) {
    const it = LAUNCH_CATALOG.find((i) => i.id === id);
    if (!it) return;
    const target = it.target.t === "aumid" ? it.target.aumid : it.target.t === "uri" ? it.target.uri : it.target.t === "path" ? it.target.path : it.target.t === "exec" ? [it.target.exe, ...it.target.args].join(" ") : id;
    try { await navigator.clipboard.writeText(target); } catch { /* headless */ }
    console.info("[mock] launch copy", target);
  },
  async launchHide(id) { if (!launchCfg.hidden.includes(id)) launchCfg.hidden.push(id); launchCbs.forEach((f) => f()); },
  async launchUnhide(id) { launchCfg.hidden = launchCfg.hidden.filter((h) => h !== id); launchCbs.forEach((f) => f()); },
  async launchReindex() { console.info("[mock] launch reindex"); launchCbs.forEach((f) => f()); },
  async launchGetConfig() { return { ...launchCfg, hidden: [...launchCfg.hidden], folders: [...launchCfg.folders] }; },
  async launchSetConfig(cfg) {
    Object.assign(launchCfg, cfg, { hidden: [...cfg.hidden], folders: [...cfg.folders] });
    launchCbs.forEach((f) => f());
    return mockBackend.launchGetConfig();
  },
  async launchClearHistory() { launchHist.clear(); },
  async launchCounts() {
    return {
      apps: LAUNCH_CATALOG.filter((i) => i.kind === "app" && !(launchCfg.hide_uninstallers && uninstallerish(i))).length,
      settings: LAUNCH_CATALOG.filter((i) => i.kind === "setting").length,
      commands: LAUNCH_CATALOG.filter((i) => i.kind === "command").length,
    };
  },
  async onLaunchCatalogChanged(cb) { launchCbs.add(cb); return () => { launchCbs.delete(cb); }; },
  appIconUrl() { return null; }, // the mock has no shell: icons fall back to the glyph/initial
  ...mockThumbStream(),
  iconUrl(path, _isDir, thumb, size) {
    // three sizes like the real cache: the 32 px placeholder tier, 256, 512
    const px = size && size <= 48 ? 32 : size && size > 300 ? 512 : 256;
    if (SYNTH && thumb) {
      const si = synthIndex(path);
      if (si >= 0 && si < SYNTH.n) return tileUrl(synthTile(si, SYNTH.className(si)), px);
    }
    const f = libByPath.get(path);
    return f?.tile && thumb ? tileUrl(f.tile, px) : null;
  },
  async hide() { console.info("[mock] hide"); },
  async onShown() { return () => {}; },
  async serviceState() { return svc; },
  async installService() {
    await sleep(1500);
    if (params.get("fail") === "1") throw new Error("Installation cancelled");
    bringUp();
  },
  async startService() { await sleep(500); bringUp(); },
  async accentPalette() {
    return params.get("accent") === "1"
      ? ["#d6c6f5", "#b9a0ee", "#9a78e2", "#7b52d3", "#6038b8", "#4a2a93", "#351d6b", "#201040"]
      : null;
  },
  async tier1Status() { return t1Status(); },
  async tier1SetScopes(inc, exc) {
    await sleep(30);
    // Unchecked roots park in `disabled` so they stay in the list (matches the backend).
    const parked = include.filter((p) => !inc.some((i) => i.toLowerCase() === p.toLowerCase()));
    disabled = [...disabled, ...parked].filter(
      (d, ix, all) => !inc.some((i) => i.toLowerCase() === d.toLowerCase())
        && all.findIndex((x) => x.toLowerCase() === d.toLowerCase()) === ix,
    );
    const prev = exclude;
    include = [...inc]; exclude = [...exc];
    // A folder that just moved into `exclude` has its already-indexed files forgotten at once,
    // like the backend (the mock counts its corpus rows under the fresh prefixes).
    const fresh = exc.filter((p) => !prev.some((x) => x.toLowerCase() === p.toLowerCase()));
    if (!fresh.length) return 0;
    const under = (path: string, root: string) => {
      const n = normPath(path), r = normPath(root);
      return n === r || n.startsWith(r + "\\");
    };
    return DB.filter((e) => !e.dir && fresh.some((p) => under(e.path, p))).length;
  },
  async tier1RemoveFolder(path) {
    await sleep(30);
    const p = path.trim().replace(/[/\\]+$/, "").toLowerCase();
    include = include.filter((i) => i.replace(/[/\\]+$/, "").toLowerCase() !== p);
    disabled = disabled.filter((i) => i.replace(/[/\\]+$/, "").toLowerCase() !== p);
    return 0; // the mock keeps no per-folder row counts
  },
  async tier1Pause(p) { userPaused = p; },
  async tier1GetIgnore() { return { list: [...(ignoreList ?? IGNORE_DEFAULTS)], defaults: [...IGNORE_DEFAULTS] }; },
  async tier1SetIgnore(list) {
    await sleep(30);
    const seen = new Set<string>();
    ignoreList = list === null ? null
      : list.map((s) => s.trim()).filter((s) => s && !seen.has(s.toLowerCase()) && !!seen.add(s.toLowerCase()));
    return { list: [...(ignoreList ?? IGNORE_DEFAULTS)], defaults: [...IGNORE_DEFAULTS] };
  },
  async tier1GetIndexCode() { return indexCode; },
  async tier1SetIndexCode(on) { await sleep(30); indexCode = on; return indexCode; },
  previewInfo: mockPreview,
  async semanticSearch(query, k, offset = 0) {
    const st = t1Status().state;
    if (st === "unavailable") return { state: "unavailable", hits: [] };
    const textHits = (): SemanticHit[] => {
      // The words found in the "text layer" of PDFs (and OCR text), with the page they are on.
      const words = query.toLowerCase().split(/\s+/).map((t) => t.replace(/[^a-z0-9]/g, "")).filter((t) => t.length > 1);
      if (!words.length) return [];
      const re = new RegExp(`(${words.join("|")})`, "gi");
      const out: SemanticHit[] = [];
      for (const e of DB) {
        if (e.dir || pvExt(e.name) !== "pdf" || !inScope(e.path)) continue;
        for (let i = 0; i < PDF_LINES.length; i++) {
          const line = PDF_LINES[i];
          if (!line || !words.some((w) => line.toLowerCase().includes(w)) || hash01(e.path + "|has|" + i) > 0.5) continue;
          out.push({ path: e.path, score: 0, size: e.size, mtime: Math.floor(e.mtime), snippet: line.replace(re, "[$1]"), page: pdfPage(e.path, i), source: "text" });
          break;
        }
      }
      return out;
    };
    if (/^\s*code:/i.test(query)) {
      await sleep(40);
      const words = query.replace(/^\s*code:/i, "").toLowerCase().split(/\s+/).filter(Boolean);
      const src = DB.filter((e) => !e.dir && /\.(rs|ts|tsx|py|js)$/i.test(e.name) && inScope(e.path) && (!words.length || words.some((w) => e.name.toLowerCase().includes(w))));
      const all: SemanticHit[] = indexCode ? src.map((e) => ({ path: e.path, score: 0, size: e.size, mtime: Math.floor(e.mtime), snippet: `fn [${words[0] ?? "main"}]() {`, source: "code" as const })) : [];
      const hits = all.slice(offset, offset + Math.max(1, k));
      return { state: st, hits, total: all.length, more: offset + hits.length < all.length };
    }
    if (!modelsInstalled) {
      await sleep(30);
      const all = textHits();
      const hits = all.slice(offset, offset + Math.max(1, k));
      return { state: "models_missing", hits, total: all.length, more: offset + hits.length < all.length };
    }
    await sleep(60 + Math.random() * 60);
    const q = query.toLowerCase().trim();
    const terms = q.split(/\s+/).filter(Boolean);
    if (!q) return { state: st, hits: [] };
    // Fake "image embeddings": stable pseudo-scores per (query, file); files whose name also matches a term
    // rank high (the overview shows a file once, in its best section).
    // Every third hit also carries OCR-style text, like a screenshot or scanned page would.
    const OCR = ["Invoice no. 2025-0142 total due 240.00 EUR", "Meeting notes: budget review and next steps", "Receipt Paris cafe 12.50 EUR thank you"];
    const all: SemanticHit[] = DB.filter((e) => e.kind === 1 && inScope(e.path))
      .map((e): SemanticHit => {
        const h = hash01(q + "|" + e.path);
        const text = hash01(e.path) < 0.34 ? OCR[Math.floor(hash01(e.path + "t") * OCR.length)] : null;
        const snippet = text && terms.length ? text.replace(new RegExp(`(${terms.map((t) => t.replace(/[^a-z0-9]/g, "")).filter(Boolean).join("|") || "$^"})`, "gi"), "[$1]") : null;
        // The OCR-style hits also say where the words sit on the picture: two highlight boxes.
        const by = 0.12 + 0.5 * hash01(e.path + "|box");
        const boxes = snippet ? [{ x: 0.12, y: by, w: 0.42, h: 0.06 }, { x: 0.12, y: by + 0.12, w: 0.58, h: 0.06 }] : null;
        return {
          path: e.path, score: 0.1 + 0.2 * h + (terms.some((t) => t.replace(/s$/, "") === SHOWS.get(e.path)) ? 0.45 + 0.2 * h : 0),
          size: e.size, mtime: Math.floor(e.mtime), snippet: snippet && snippet.includes("[") ? snippet : null,
          boxes: snippet && snippet.includes("[") ? boxes : null,
        };
      })
      .concat(textHits().map((h) => ({ ...h, score: 0.2 + 0.25 * hash01(h.path), source: "meaning" as const })))
      .concat(animeMeaning(q))
      // Like the app's calibrated gate: only what clearly stands out is returned, never "the least unrelated".
      .filter((h) => h.score >= 0.297)
      .sort((a, b) => b.score - a.score)
      // The app sends two numbers: the score on the gate's scale, and the same relative to the best hit.
      .map((h, _i, arr) => ({ ...h, rank: 4 + (h.score - 0.297) * 12, score: Math.max(0.01, h.score / arr[0]!.score) })); // map only runs when arr is non-empty
    // Like the app: a small first page is the quick top-k, anything else a page of the whole list.
    // With the optional refiner on, the top 10 are re-checked: they carry a 0..1 probability instead of the relative score.
    const refined = rerankState() === "ready" && all.length > 0;
    if (refined) all.slice(0, 10).forEach((h, i) => { h.rerank = Math.max(0.05, 0.96 - i * 0.085 - 0.05 * hash01(q + "|rr|" + h.path)); });
    const hits = all.slice(offset, offset + Math.max(1, k));
    const deep = offset > 0 || k > 200;
    return { state: st, hits, total: deep ? all.length : hits.length, more: offset + hits.length < all.length, reranked: refined };
  },
  async parserPresent() { await sleep(20); return parserHave(); },
  async parseDocument(path, page, force): Promise<ParsedDoc> {
    if (!parserHave()) throw new Error("The document parser is not installed. Add it in Setup.");
    const key = `${path}#${page ?? 0}`;
    const cached = !force && parsedCache.has(key);
    await sleep(cached ? 40 : 800);
    parsedCache.add(key);
    lastParseAt = performance.now();
    const two = !!page && page % 2 === 0;
    return {
      markdown: two ? `${MOCK_MARKDOWN}\n\n| Month | Total |\n| --- | --- |\n| March | 1,869.00 |` : MOCK_MARKDOWN,
      tables: two ? [MOCK_TABLE_A, MOCK_TABLE_B] : [MOCK_TABLE_A],
      elements_count: two ? 5 : 4,
      cached,
    };
  },
  async copyTextHtml(text, html) {
    console.info("[mock] copy text", { text, html });
    try { await navigator.clipboard.writeText(text); } catch { /* clipboard may be blocked in a plain browser */ }
  },
  async getProfile() { await sleep(20); return mockProfile; },
  async setProfile(profile) { await sleep(40); mockProfile = profile; return mockProfile; },
  async getProcessorOnly() { await sleep(15); return mockProcessorOnly; },
  async setProcessorOnly(on) { await sleep(30); mockProcessorOnly = on; return mockProcessorOnly; },
  async getIndexHours() { await sleep(15); return { ...mockIndexHours }; },
  async setIndexHours(hours) {
    await sleep(30);
    mockIndexHours = { on: hours.on, start: clampMinute(hours.start), end: clampMinute(hours.end) };
    return { ...mockIndexHours };
  },
  async previewPdfBoxes(path, page, query) {
    await sleep(30);
    const e = DB.find((x) => x.path === path);
    if (!e) throw new Error("File not found");
    const terms = query.toLowerCase().split(/[^a-z0-9]+/).filter((t) => t.length > 1);
    // Same coordinates as svgPdfPage draws its lines (page 595x842, line i baseline 150+i*34).
    return PDF_LINES.flatMap((t, i) => {
      if (pdfPage(path, i) !== page || !terms.some((q) => t.toLowerCase().includes(q))) return [];
      return [{ x: 50 / 595, y: (150 + i * 34 - 14) / 842, w: (40 + t.length * 7) / 595, h: 20 / 842 }];
    });
  },
  async previewPdfPage(path, page, width) {
    await sleep(60 + Math.random() * 80);
    const e = DB.find((x) => x.path === path);
    if (!e) throw new Error("File not found");
    const pages = PV_PAGES(path);
    if (page < 1 || page > pages) throw new Error(`page ${page} of ${pages}`);
    return new Blob([svgPdfPage(e.name, page, pages, width)], { type: "image/svg+xml" });
  },
  // ?statusdelay=<ms> slows the read like the real backend's IPC roundtrip, so search jumps into
  // Status can be verified against rows that arrive late (the plain mock answers in 20ms).
  async statusPage() { await sleep(20 + Number(params.get("statusdelay") ?? 0)); return mockStatusPage(); },
  async rescanVolume(letter) {
    await sleep(60);
    if (svc !== "running" || params.get("searchd") === "down") throw new Error("The name service is not running");
    if (!VOLS.some((v) => v.letter === letter)) throw new Error(`volume ${letter}: is not indexed`);
    rescanAt[letter] = performance.now();
  },
  async tier1Rebuild() {
    await sleep(120);
    if (params.get("unavailable") === "1") throw new Error("Search by meaning is unavailable");
    indexed = 0;
    indexTick = performance.now();
    rateSamples = [];
  },
  async parseCacheClear() {
    await sleep(60);
    const n = parsedCache.size;
    parsedCache.clear();
    return n;
  },
  async tier1Estimate(path): Promise<FolderEstimate> {
    await sleep(400);
    return { path, files: 1840, images: 1500, pdfs: 120, docs: 220, code: 0, bytes: 6.2 * 1024 ** 3, secs: 1260, lower_bound: false, capped: false, basis: "observed", rate: 1.5 };
  },
  // ?update=1 offers a fake newer release so the whole check → offer → install path is visible in
  // the browser mock (the desktop app is the only place that really installs).
  async updatesCheck(): Promise<UpdateCheck> {
    await sleep(400);
    return params.get("update") === "1"
      ? { current: "0.4.0", update: { version: "0.5.0", page: "https://github.com/ach-raf/winseek/releases", bytes: 9_400_000, installable: params.get("noinstaller") !== "1" } }
      : { current: "0.4.0", update: null };
  },
  async updatesInstall(): Promise<void> {
    const total = 9_400_000;
    for (let i = 1; i <= 10; i++) { updateProg?.( { phase: "download", got: (total * i) / 10, total }); await sleep(220); }
    updateProg?.({ phase: "verify", got: total, total });
    await sleep(700);
    throw new Error("only the desktop app can install an update");
  },
  async autostartGet() { return autostart; },
  async autostartSet(on) { await sleep(30); autostart = on; return autostart; },
  async agentGetConfig(): Promise<AgentConfig> { await sleep(15); return { ...agentCfg }; },
  async agentSetConfig(cfg): Promise<AgentConfig> {
    await sleep(30);
    agentCfg = { ...cfg };
    return { ...agentCfg };
  },
  async agentLog(limit): Promise<AgentLogEntry[]> {
    await sleep(15);
    return agentLogRows.slice(-limit);
  },
  async agentClearLog() { await sleep(20); agentLogRows = []; },
  async hotkeysGet(): Promise<Hotkeys> { await sleep(10); return { ...hotkeys }; },
  async hotkeysCapture(): Promise<void> {},
  async hotkeysSet(which, combo): Promise<Hotkeys> {
    await sleep(60);
    if (combo && combo === hotkeys.popup && which !== "popup") throw new Error("That shortcut is taken by another app. The previous shortcut still works.");
    hotkeys = { ...hotkeys, [which]: combo };
    return { ...hotkeys };
  },
  async onSysSpace() { return () => {}; },
  async onHotkeysChanged() { return () => {}; },
  async onSetQuery() { return () => {}; },
  async onLookupEmpty() { return () => {}; },
  async agentMcpPath(): Promise<McpPath> {
    await sleep(10);
    return { path: "C:\\Program Files\\winseek\\winseek-mcp.exe", exists: true };
  },
  async agentPathStatus(): Promise<AgentPathState> {
    await sleep(10);
    return { dir: "C:\\Program Files\\winseek", user_path: agentPathUser, machine_path: false };
  },
  async agentPathSet(enabled): Promise<AgentPathState> {
    await sleep(60);
    agentPathUser = enabled;
    return { dir: "C:\\Program Files\\winseek", user_path: agentPathUser, machine_path: false };
  },
  async modelsPlan(): Promise<ModelsPlan> {
    await sleep(MOCK_BACKEND === "cpu" ? 100 : 600); // GPU detection takes a moment
    const items: ModelsPlan["items"] = [
      ...MOCK_ITEMS.map((i) => ({ name: i.name, bytes: i.bytes, present: itemHave(i), group: i.group })),
      ...PARSER_ITEMS.map((i) => ({ name: i.name, bytes: i.bytes, present: itemHave(i), optional: true, group: i.group })),
      ...RERANK_ITEMS.map((i) => ({ name: i.name, bytes: i.bytes, present: itemHave(i), optional: true, group: i.group })),
    ];
    return {
      backend: MOCK_BACKEND,
      gpu: MOCK_BACKEND === "cuda12" ? "NVIDIA GeForce RTX 4070" : MOCK_BACKEND === "vulkan" ? "AMD Radeon RX 6600" : null,
      driver: MOCK_BACKEND === "cuda12" ? "560.94" : null,
      items,
      total_bytes_missing: items.filter((i) => !i.present && !i.optional).reduce((a, i) => a + (i.bytes ?? 0), 0),
      size_unknown: items.some((i) => !i.present && !i.optional && i.bytes == null),
      downloading: dlRunning,
    };
  },
  async modelsDownload(includeParser, groups) {
    if (dlRunning) throw new Error("A download is already running");
    void runDownload(groups ?? ["llama", "embedder", "pdfium", ...(includeParser ? ["parser" as const] : [])]);
  },
  async modelsCancel() { dlCancel = true; },
  async modelsImport(): Promise<ImportReport | null> {
    await sleep(350);
    const imported: string[] = [];
    for (const i of MOCK_ITEMS.filter((x) => x.group === "embedder" && !itemHave(x))) {
      dlDone[i.name] = i.real;
      imported.push(i.name);
    }
    modelsInstalled = coreHave();
    return { imported, rejected: [] };
  },
  async rerankSetEnabled(enabled): Promise<RerankSet> {
    await sleep(60);
    if (!rerankerHave()) throw new Error("The result refiner is not installed.");
    if (enabled && !rerankOn) rerankWarmAt = performance.now();
    rerankOn = enabled && !rerankNoGpu;
    return { present: true, enabled: rerankOn, state: rerankState() };
  },
  async ffmpegRetry() {},
  async onModelsProgress(cb) { progressCbs.add(cb); return () => { progressCbs.delete(cb); }; },
  async onModelsDone(cb) { doneCbs.add(cb); return () => { doneCbs.delete(cb); }; },
  async onSourceChanged(cb) { listeners.add(cb); return () => { listeners.delete(cb); }; },
  async onFsDelta(cb) {
    fsDeltaCbs.add(cb);
    return () => { fsDeltaCbs.delete(cb); };
  },
  async openLibrary() { window.open(`${location.pathname}?view=library`, "winseek-library"); },
  async openPopup() { console.info("[mock] openPopup"); location.href = location.pathname; },
  async libraryImages(): Promise<LibImage[]> {
    await sleep(30);
    if (SYNTH) {
      const out: LibImage[] = new Array(SYNTH.n);
      for (let i = 0; i < SYNTH.n; i++) out[i] = { path: SYNTH.path(i), size: SYNTH.size[i]!, mtime: SYNTH.mtime[i]!, w: 4000, h: 3000, class: SYNTH.className(i) };
      return out;
    }
    const live = livePaths();
    return LIB.filter((f) => f.kind === 1 && live.has(f.path)).sort((a, b) => b.mtime - a.mtime).map((f) => ({
      path: f.path, size: f.size, mtime: f.mtime, w: f.w, h: f.h,
      // a slice of the mock library plays the app graphics a real Documents folder is full of
      class: hash01("g|" + f.path) < 0.18 ? "graphic" as const : f.tile?.theme === "screenshot" ? "screenshot" as const : "photo" as const,
    }));
  },
  async libraryTimelineLoad(): Promise<number> {
    await sleep(30);
    tlBase = SYNTH ? tlBaseFromSynth() : tlBaseFromLib();
    tlOrder = new Uint32Array(0);
    return ++tlLoad;
  },
  async libraryTimelineView(load, view, q, hidden): Promise<TlSummary | null> {
    await sleep(20);
    if (load !== tlLoad) return null;
    const gone = new Set(hidden);
    const needle = q.trim().toLowerCase();
    const order = new Uint32Array(tlBase.n);
    let len = 0;
    const counts: TlCounts = { all: 0, photos: 0, screenshots: 0, graphics: 0 };
    const sections: TlSection[] = [];
    let last: TlSection | null = null;
    for (let i = 0; i < tlBase.n; i++) {
      const path = tlBase.path(i);
      if (gone.size > 0 && gone.has(path)) continue;
      const c = tlBase.cls(i);
      if (c === "graphic") counts.graphics++; else { counts.all++; if (c === "photo") counts.photos++; else counts.screenshots++; }
      const inView = view === "photos" ? c === "photo" : view === "screenshots" ? c === "screenshot" : view === "graphics" ? c === "graphic" : c !== "graphic";
      if (!inView) continue;
      if (needle && !path.slice(path.lastIndexOf("\\") + 1).toLowerCase().includes(needle)) continue;
      const d = new Date(tlBase.mtime(i));
      const year = d.getFullYear(), month = d.getMonth();
      const key = `${year}-${String(month + 1).padStart(2, "0")}`;
      if (!last || last.key !== key) { last = { key, label: `${MONTH_NAMES[month] ?? ""} ${year}`, year, month, count: 0, bytes: 0 }; sections.push(last); }
      last.count++; last.bytes += tlBase.size(i);
      order[len++] = i;
    }
    tlOrder = order.slice(0, len);
    return { rev: ++tlRev, total: len, counts, sections };
  },
  async libraryTimelineRows(rev, start, count): Promise<TlRow[] | null> {
    await sleep(tlLatency + Math.random() * tlLatency);
    if (rev !== tlRev) return null;
    const end = Math.min(tlOrder.length, start + Math.min(count, 1024));
    const out: TlRow[] = [];
    for (let k = Math.min(start, end); k < end; k++) { const i = tlOrder[k]!; out.push({ path: tlBase.path(i), size: tlBase.size(i), mtime: tlBase.mtime(i) }); }
    return out;
  },
  async libraryTimelinePick(rev, ranges, withPaths): Promise<TlPick | null> {
    await sleep(tlLatency);
    if (rev !== tlRev) return null;
    const out: TlPick = { count: 0, bytes: 0, paths: [] };
    for (const [a, b] of ranges) {
      for (let k = a; k <= Math.min(b, tlOrder.length - 1); k++) {
        const i = tlOrder[k]!;
        out.count++; out.bytes += tlBase.size(i);
        if (withPaths) out.paths.push(tlBase.path(i));
      }
    }
    return out;
  },
  async libraryCollections() { return collections.map((c) => ({ ...c })); },
  async librarySetCollections(list) {
    await sleep(30);
    const seen = new Set<string>();
    const out = list.map((c) => ({ ...c, name: c.name.trim(), query: c.query.trim(), threshold: Math.max(-1, Math.min(1, c.threshold)) }));
    for (const c of out) {
      if (!c.name || c.name.length > 60) throw new Error("A collection needs a name of 1 to 60 characters");
      if (!c.rule && !c.query) throw new Error(`"${c.name}" needs a search phrase`);
      if (seen.has(c.name.toLowerCase())) throw new Error(`There is already a collection named "${c.name}"`);
      seen.add(c.name.toLowerCase());
    }
    collections = out;
    return out.map((c) => ({ ...c }));
  },
  async libraryCollection(query, threshold, cap, exclude, graphics) {
    const gone = new Set((exclude ?? []).map((p) => p.toLowerCase()));
    const st = t1Status().state;
    if (!modelsInstalled || st === "unavailable") return { state: st === "unavailable" ? "unavailable" : "models_missing", hits: [] };
    await sleep(80 + Math.random() * 80);
    const q = query.toLowerCase();
    const want = /receipt|invoice/.test(q) ? "receipt" : /whiteboard/.test(q) ? "whiteboard" : /meme|funny/.test(q) ? "meme" : /sign|contract|form/.test(q) ? "document" : /screenshot/.test(q) ? "screenshot" : null;
    const live = livePaths();
    const hits = LIB.filter((f) => f.kind === 1 && f.tile && live.has(f.path) && !gone.has(f.path.toLowerCase()) && (graphics || hash01("g|" + f.path) >= 0.18))
      .map((f) => {
        const h = hash01(q + "|" + f.path);
        // the range real EmbeddingGemma-2 image/query cosines live in (members ~0.61-0.75, photos ~0.46-0.62)
        const score = want ? (f.tile!.theme === want ? 0.64 + 0.1 * h : 0.46 + 0.14 * h) : 0.46 + 0.2 * h;
        return { path: f.path, score, size: f.size, mtime: Math.floor(f.mtime), snippet: null };
      })
      .filter((h) => h.score >= threshold)
      .sort((a, b) => b.score - a.score)
      .slice(0, Math.max(1, Math.min(cap, 500)));
    return { state: st, hits };
  },
  async libraryDupGroups(): Promise<DupGroup[]> {
    await sleep(40);
    const live = livePaths();
    const by = new Map<string, LibFile[]>();
    for (const f of LIB) if (f.dupKey && live.has(f.path)) by.set(f.dupKey, [...(by.get(f.dupKey) ?? []), f]);
    return [...by.entries()].filter(([, m]) => m.length > 1).map(([id, m]) => {
      const members = m.sort((a, b) => b.mtime - a.mtime).map((f) => ({ path: f.path, size: f.size, mtime: f.mtime, sim: null }));
      return { id, members, reclaimable: members.reduce((a, x) => a + x.size, 0) - Math.max(...members.map((x) => x.size)) };
    }).sort((a, b) => b.reclaimable - a.reclaimable);
  },
  async libraryNearStart() { nearStartedAt = performance.now(); },
  async libraryNearPoll(): Promise<NearState> {
    if (nearStartedAt === null) return { state: "idle", done: 0, total: 0, groups: [], error: null };
    const total = LIB.filter((f) => f.kind === 1).length;
    const frac = Math.min(1, (performance.now() - nearStartedAt) / NEAR_MS);
    if (frac < 1) return { state: "running", done: Math.floor(total * frac), total, groups: [], error: null };
    const live = livePaths();
    const by = new Map<string, LibFile[]>();
    for (const f of LIB) if (f.nearKey && live.has(f.path)) by.set(f.nearKey, [...(by.get(f.nearKey) ?? []), f]);
    const groups: DupGroup[] = [...by.entries()].filter(([, m]) => m.length > 1).map(([id, m]) => {
      const members = m.sort((a, b) => b.mtime - a.mtime).map((f) => ({ path: f.path, size: f.size, mtime: f.mtime, sim: f.tile!.variant === 0 ? 1 : 0.998 - f.tile!.variant * 0.01 }));
      return { id, members, reclaimable: members.reduce((a, x) => a + x.size, 0) - Math.max(...members.map((x) => x.size)) };
    }).sort((a, b) => b.members.length - a.members.length || (b.members[0]?.mtime ?? 0) - (a.members[0]?.mtime ?? 0));
    return { state: "done", done: total, total, groups, error: null };
  },
  async libraryBigFiles(limit) {
    await sleep(40);
    return DB.filter((e) => !e.dir && e.path.startsWith("C:\\Users\\User\\")).sort((a, b) => b.size - a.size).slice(0, limit).map(toHit);
  },
  async diskUsage(path, limit) {
    await sleep(25);
    return mockDiskUsage(path, limit, usageTree());
  },
  async diskUsageDetail(path, topFiles) {
    await sleep(120);
    return mockUsageDetail(path, topFiles, usageTree());
  },
  async cleanupCatalog() {
    await sleep(30);
    // Metadata only, like the real command: sizes stay 0 until each rule is measured.
    return cleanupDefs.map((r) => ({ ...r, size: 0, count: 0 }));
  },
  async cleanupScanRule(ruleId) {
    const r = cleanupDefs.find((x) => x.id === ruleId);
    if (!r) throw new Error(`Unknown cleanup rule: ${ruleId}`);
    // Staggered delays so the browser preview shows rows filling in one by one.
    const idx = cleanupDefs.indexOf(r);
    await sleep(r.kind === "cache" ? 150 + ((idx * 131) % 900) : 10);
    const size = cleanupSizes[r.id] ?? r.size;
    return { ...r, size, available: r.kind !== "cache" || size > 0 };
  },
  async cleanupPreview(ruleId): Promise<CleanupPreview> {
    await sleep(90);
    const r = cleanupDefs.find((x) => x.id === ruleId);
    if (!r) return { rule_id: ruleId, entries: [], total: 0, count: 0, truncated: false };
    const root = r.roots[0] ?? "C:\\";
    const total = cleanupSizes[ruleId] ?? r.size;
    const parts = [0.42, 0.23, 0.16, 0.09, 0.06, 0.04];
    const entries = total === 0 ? [] : parts.map((p, i) => ({
      path: `${root}\\${i === 0 ? "data" : `item-${i}`}${i % 2 === 0 ? ".bin" : ""}`,
      size: i === parts.length - 1 ? total - parts.slice(0, i).reduce((a, x) => a + Math.round(total * x), 0) : Math.round(total * p),
      is_dir: i % 2 === 1, files: i % 2 === 1 ? 120 + i * 37 : 1, modified: Date.now() - (i + 3) * 86_400_000,
    }));
    return { rule_id: ruleId, entries, total, count: r.count, truncated: total > 0 };
  },
  async cleanupDelete(ruleIds): Promise<CleanupRun> {
    await sleep(400);
    const results = ruleIds.flatMap((id) => {
      const r = cleanupDefs.find((x) => x.id === id);
      if (!r) return [];
      const freed = cleanupSizes[id] ?? 0;
      cleanupSizes[id] = 0;
      return [{ rule_id: id, title: r.title, freed, deleted: r.count, skipped: 0, errors: 0, skipped_samples: [], error_samples: [] }];
    });
    const freed = results.reduce((a, x) => a + x.freed, 0);
    return { results, freed, disk_free_before: 85 * 1024 ** 3, disk_free_after: 85 * 1024 ** 3 + freed, verified_freed: freed, elapsed_ms: 400 };
  },
  async cleanupRunSystem(ruleId): Promise<{ ok: boolean; message: string }> {
    await sleep(150);
    const r = cleanupDefs.find((x) => x.id === ruleId);
    return r?.kind === "cache"
      ? { ok: false, message: `Unknown system cleanup action: ${ruleId}` }
      : { ok: true, message: `[mock] Would run: ${r?.action ?? ruleId}` };
  },
  async libraryDims(paths) { return paths.map((p) => { const f = libByPath.get(p); return f && f.w ? [f.w, f.h] as [number, number] : null; }); },
  async dictLookup(word): Promise<DictResult> {
    const w = word.trim().toLowerCase();
    const empty: DictResult = { word, norm: w, sources: [], suggestions: [] };
    if (w === "bank") {
      return {
        word, norm: w, suggestions: [],
        sources: [
          { id: "en", lang: "en", name: "English", kind: "builtin", source: "WordNet 3.0 + CMUdict", license: "WordNet 3.0 licence", via_form: null, linked: ["financial", "institution", "money", "lending", "slope", "water", "pilot", "aircraft"], entries: [
            { headword: "bank", pos: "n", ipa: "bæŋk", related: [{ kind: "synonym", lemma: "depository financial institution" }, { kind: "synonym", lemma: "banking concern" }], translations: [{ target_lang: "es", lemma: "banco" }, { target_lang: "fr", lemma: "banque" }],
              senses: [
                { ord: 0, gloss: "a financial institution that accepts deposits and channels the money into lending activities", gloss_lang: "en", tags: "", examples: ["he cashed a check at the bank"], synset: "08420278-n" },
                { ord: 1, gloss: "sloping land (especially the slope beside a body of water)", gloss_lang: "en", tags: "", examples: [], synset: "09213565-n" },
              ] },
            { headword: "bank", pos: "v", ipa: "bæŋk", related: [], translations: [], senses: [
              { ord: 0, gloss: "tip laterally", gloss_lang: "en", tags: "", examples: ["the pilot had to bank the aircraft"], synset: "02084432-v" },
            ] },
          ] },
          { id: "dict-imp-websters-1913", lang: "en", name: "Webster's 1913", kind: "imported", source: "websters-1913.ifo", license: "user-supplied", via_form: null, entries: [
            { headword: "bank", pos: "n", ipa: null, related: [], translations: [], senses: [
              { ord: 0, gloss: "A mound, pile, or ridge of earth, raised above the surrounding level.", gloss_lang: "en", tags: "", examples: [], synset: null },
            ] },
          ] },
          { id: "fr", lang: "fr", name: "French", kind: "language", source: "WordNet + OMW", license: "WOLF · CeCILL-C", via_form: null, linked: ["établissement", "financier", "dépôts", "crédits"], entries: [
            { headword: "banque", pos: "n", ipa: "bɑ̃k", related: [{ kind: "synonym", lemma: "établissement bancaire" }], translations: [{ target_lang: "en", lemma: "bank" }], senses: [
              { ord: 0, gloss: "établissement financier qui reçoit des dépôts et accorde des crédits", gloss_lang: "fr", tags: "", examples: [], synset: "08420278-n" },
            ] },
          ] },
        ],
      };
    }
    if (w === "chevaux") {
      // The inflected form matched through the pack's `form` table: the card says so.
      return {
        word, norm: w, suggestions: [],
        sources: [
          { id: "fr", lang: "fr", name: "French", kind: "language", source: "WordNet + OMW", license: "WOLF · CeCILL-C", via_form: "chevaux", entries: [
            { headword: "cheval", pos: "n", ipa: "ʃəval", related: [{ kind: "synonym", lemma: "canasson" }], translations: [{ target_lang: "en", lemma: "horse" }], senses: [
              { ord: 0, gloss: "grand mammifère domestique utilisé comme monture", gloss_lang: "fr", tags: "", examples: [], synset: "02374451-n" },
            ] },
          ] },
        ],
      };
    }
    if (w === "كتاب") {
      return {
        word, norm: w, suggestions: [],
        sources: [
          { id: "ar", lang: "ar", name: "Arabic", kind: "language", source: "WordNet + OMW", license: "Arabic WordNet · CC BY-SA 3.0", via_form: null, entries: [
            { headword: "كتاب", pos: "n", ipa: null, related: [], translations: [{ target_lang: "en", lemma: "book" }], senses: [
              { ord: 0, gloss: "عمل مكتوب أو مؤلَّف تمّ نشره", gloss_lang: "ar", tags: "", examples: [], synset: "06410904-n" },
            ] },
          ] },
        ],
      };
    }
    if (w === "serendipity") {
      return {
        word, norm: w, suggestions: [],
        sources: [{ id: "en", lang: "en", name: "English", kind: "builtin", source: "WordNet 3.0 + CMUdict", license: "WordNet 3.0 licence", via_form: null, entries: [
          { headword: "serendipity", pos: "n", ipa: "ˌsɛɹənˈdɪpəti", related: [], translations: [], senses: [
            { ord: 0, gloss: "good luck in making unexpected and fortunate discoveries", gloss_lang: "en", tags: "", examples: [], synset: "07317621-n" },
          ] },
        ] }],
      };
    }
    return { ...empty, suggestions: [
      { word: "chevalier", norm: "chevalier", lang: "fr" },
      { word: "cheval glass", norm: "cheval glass", lang: "fr" },
      { word: "cheval-de-frise", norm: "cheval-de-frise", lang: "fr" },
    ] };
  },
  async dictCatalog(): Promise<Catalog> {
    return {
      schema: "3",
      folder: "%LOCALAPPDATA%\\winseek\\dicts",
      base: "https://github.com/ach-raf/winseek-dicts/releases/download/dicts-v3/",
      sources: mockSources.map((s) => ({ ...s })),
      cfg: { ...mockCfg, order: [...mockCfg.order], enabled: [...mockCfg.enabled] },
    };
  },
  async dictSetSources(cfg) {
    mockCfg.version = cfg.version;
    mockCfg.order = [...cfg.order];
    mockCfg.enabled = [...cfg.enabled];
    for (const s of mockSources) s.enabled = mockCfg.enabled.includes(s.id);
    return this.dictCatalog();
  },
  async dictInstall(lang) {
    const p = mockSources.find((x) => x.id === lang);
    const total = p?.download_bytes || 5_000_000;
    for (let step = 1; step <= 5; step++) {
      await sleep(100);
      dictProgressCbs.forEach((f) => f({ lang, got: Math.round((total * step) / 5), total }));
    }
    if (p) {
      p.state = "installed";
      p.installed = true;
      p.schema = "3";
      p.bytes = p.download_bytes || 5_000_000;
      if (!mockCfg.enabled.includes(lang)) mockCfg.enabled.push(lang);
      if (!mockCfg.order.includes(lang)) mockCfg.order.push(lang);
      p.enabled = true;
    }
    return this.dictCatalog();
  },
  async onDictProgress(cb) { dictProgressCbs.add(cb); return () => { dictProgressCbs.delete(cb); }; },
  /** A StarDict import as the preview: the file becomes a source row with its language. */
  async dictImportStardict(path, lang) {
    const base = (path.split(/[\\/]/).pop() ?? "dictionary").replace(/\.ifo$/i, "") || "dictionary";
    const id = "dict-imp-" + (base.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "dictionary");
    if (!mockSources.some((s) => s.id === id)) {
      mockSources.push({
        id, lang, name: base, kind: "imported", source: base + ".ifo", license: "user-supplied",
        license_text: null, file: id + ".db", bytes: 2_400_000, download_bytes: 0, schema: "3",
        state: "installed", installed: true, enabled: true, native: false,
      });
      mockCfg.order.push(id);
      mockCfg.enabled.push(id);
    }
    return this.dictCatalog();
  },
  async dictRemove(id) {
    const at = mockSources.findIndex((x) => x.id === id);
    if (at >= 0 && mockSources[at]!.kind === "imported") {
      mockSources.splice(at, 1);
    } else if (at >= 0) {
      const p = mockSources[at]!;
      p.state = p.download_bytes > 0 ? "download" : "update";
      p.installed = false;
      p.enabled = false;
      p.bytes = 0;
    }
    mockCfg.enabled = mockCfg.enabled.filter((l) => l !== id);
    mockCfg.order = mockCfg.order.filter((l) => l !== id);
    return this.dictCatalog();
  },
  async dictOpenFolder() {},
  async dictVocabList() { return [...mockVocab]; },
  async dictVocabToggle(word) {
    const key = word.trim().toLowerCase();
    if (!key) return [...mockVocab];
    const at = mockVocab.findIndex((w) => w.toLowerCase() === key);
    if (at >= 0) mockVocab.splice(at, 1);
    else mockVocab.unshift(word.trim());
    return [...mockVocab];
  },
  async dictRecentList() { return [...mockRecent]; },
  async dictWordOfDay() { return MOCK_WOD; },
  async onOpenStatus() { return () => {}; },
  async onUpdateProgress(cb) { updateProg = cb; return () => { if (updateProg === cb) updateProg = null; }; },};

// Verification hook (browser/dev only — the Tauri app never loads this module): counts the calls the
// library round-trips make, so a Playwright round can assert that switching screens does not refetch
// everything. Kept in mock.ts so the shipped app carries no counting code.
export const mockCalls: Record<string, number> = {};
const COUNTED = ["search", "kindCounts", "launchSearch", "libraryImages", "libraryTimelineLoad", "libraryTimelineView", "libraryTimelineRows", "libraryCollections", "libraryCollection", "libraryDupGroups", "libraryBigFiles", "diskUsage", "status", "agentLog", "driveSpace", "libraryNearPoll"] as const;
for (const m of COUNTED) {
  const fn = mockBackend[m].bind(mockBackend) as (...args: unknown[]) => unknown;
  (mockBackend as unknown as Record<string, (...args: unknown[]) => unknown>)[m] = (...args: unknown[]) => {
    mockCalls[m] = (mockCalls[m] ?? 0) + 1;
    return fn(...args);
  };
}
if (typeof window !== "undefined") (window as unknown as Record<string, unknown>).__mockCalls = mockCalls;
