// Browser-preview disk usage: a small synthetic file system, rolled up the way the name service does it,
// merged with the mock file database so every folder in the mock search index has real contents.
import type { DiskUsage, UsageDetail, UsageEntry, UsageType } from "./types";

interface N { name: string; kids?: N[]; size?: number; kind?: number }

export interface MockDbEntry { name: string; path: string; dir: boolean; size: number; mtime: number; kind: number }
export interface UsageStat { size: number; files: number; folders: number }

const MB = 1024 * 1024;
const GB = 1024 * MB;
let seed = 0x2545f491;
const rnd = () => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) / 4294967296; };

const KIND_OF: Record<string, number> = {
  jpg: 1, png: 1, heic: 1, mp4: 2, mkv: 2, mov: 2, mp3: 3, flac: 3, pdf: 4, docx: 4, xlsx: 4, txt: 4, zip: 5, iso: 5, rar: 5,
  rs: 6, js: 6, json: 6, exe: 7, dll: 7, sys: 7, msi: 7, dat: 7,
};
const extOf = (name: string) => { const i = name.lastIndexOf("."); return i > 0 ? name.slice(i + 1).toLowerCase() : ""; };
const kindOf = (name: string) => KIND_OF[extOf(name)] ?? 0;

const f = (name: string, bytes: number): N => ({ name, size: Math.round(bytes) });
const d = (name: string, ...kids: N[]): N => ({ name, kids });
/** `count` files named `<stem> n.ext`, each about `avg` bytes. */
const many = (stem: string, ext: string, count: number, avg: number): N[] =>
  Array.from({ length: count }, (_, i) => f(`${stem} ${i + 1}.${ext}`, avg * (0.3 + rnd() * 1.4)));

const TREES: Record<string, N> = {
  C: d("C:",
    f("pagefile.sys", 6 * GB), f("hiberfil.sys", 3.2 * GB), f("swapfile.sys", 256 * MB),
    d("Windows",
      d("WinSxS", ...many("component", "dll", 60, 90 * MB)),
      d("System32", ...many("driver", "sys", 40, 40 * MB), ...many("lib", "dll", 80, 8 * MB)),
      d("Installer", ...many("package", "msi", 25, 120 * MB)),
      d("Fonts", ...many("font", "dat", 30, 6 * MB))),
    d("Program Files",
      d("Studio Suite", ...many("module", "dll", 70, 30 * MB), f("studio.exe", 410 * MB)),
      d("Game Launcher", ...many("asset", "dat", 24, 160 * MB)),
      d("Media Tools", ...many("codec", "dll", 30, 22 * MB))),
    d("Program Files (x86)", d("Browser", ...many("pack", "dat", 20, 55 * MB)), d("Office", ...many("module", "dll", 50, 18 * MB))),
    d("Users",
      d("User",
        d("Videos", ...many("Holiday clip", "mp4", 14, 1.4 * GB), ...many("Screen recording", "mkv", 22, 600 * MB)),
        d("Pictures", d("Camera Roll", ...many("IMG", "jpg", 400, 4.5 * MB)), d("Screenshots", ...many("Screenshot", "png", 220, 1.6 * MB))),
        d("Downloads", ...many("setup", "exe", 12, 380 * MB), ...many("archive", "zip", 18, 900 * MB), f("disk-image.iso", 5.4 * GB), ...many("paper", "pdf", 40, 6 * MB)),
        d("Documents", ...many("Report", "docx", 80, 2 * MB), ...many("Budget", "xlsx", 40, 3 * MB), ...many("Scan", "pdf", 60, 9 * MB)),
        d("Music", ...many("Track", "mp3", 300, 9 * MB), ...many("Album", "flac", 60, 38 * MB)),
        d("AppData", d("Local", d("Temp", ...many("cache", "dat", 120, 28 * MB)), d("Browser Cache", ...many("entry", "dat", 200, 9 * MB))), d("Roaming", ...many("config", "json", 40, 1 * MB))),
        d("Projects", d("winseek", d("target", ...many("artifact", "dll", 60, 70 * MB)), ...many("module", "rs", 200, 40 * 1024))),
        d("Desktop", ...many("note", "txt", 12, 20 * 1024), f("notes.pdf", 14 * MB))),
      d("Public", ...many("shared", "docx", 6, 1 * MB)))),
  D: d("D:",
    d("Backups", ...many("backup", "zip", 16, 4.2 * GB), f("system-image.iso", 18 * GB)),
    d("Games", d("Open World", ...many("pak", "dat", 40, 1.8 * GB)), d("Racing", ...many("pak", "dat", 22, 1.1 * GB))),
    d("Footage", ...many("Clip", "mov", 90, 2.4 * GB)),
    d("Archive", ...many("old", "rar", 30, 600 * MB))),
  E: d("E:", d("Photos", ...many("DSC", "jpg", 900, 6 * MB)), d("Music", ...many("Song", "mp3", 400, 8 * MB))),
  F: d("F:",
    d("Backup", ...many("disk-image", "bak", 12, 6.2 * GB), f("full-pc-image.wim", 42 * GB)),
    d("File History", ...many("snapshot", "zip", 60, 700 * MB))),
  G: d("G:",
    d("Movies", ...many("film", "mkv", 34, 4.7 * GB)),
    d("Series", ...many("episode", "mp4", 260, 1.2 * GB)),
    d("Concerts", ...many("recording", "flac", 90, 48 * MB))),
  H: d("H:",
    d("Scratch", ...many("render", "tmp", 220, 84 * MB)),
    d("Extract", ...many("unpacked", "exe", 24, 310 * MB)),
    f("pagefile.sys", 9 * GB)),
};

const MTIME = Date.now() - 40 * 86400000;
const GBd = 1024 ** 3;
const DRIVES = [
  { letter: "C", total: 931 * GBd, free: 41 * GBd, label: "Windows" },
  { letter: "D", total: 1863 * GBd, free: 612 * GBd, label: "Games" },
  { letter: "E", total: 119 * GBd, free: 52 * GBd, label: "" },
  { letter: "F", total: 3815 * GBd, free: 1902 * GBd, label: "Backup" },
  { letter: "G", total: 476940 * 1024 ** 2, free: 81410 * 1024 ** 2, label: "Media" },
  { letter: "H", total: 256061 * 1024 ** 2, free: 1933 * 1024 ** 2, label: "Scratch" },
];

// ---- unified tree ---------------------------------------------------------------------------------------------

interface Roll { size: number; files: number; folders: number; mtime: number | null; cats: number[]; kind: number }
interface UNode {
  name: string;
  path: string;
  dir: boolean;
  kids: Map<string, UNode>;
  mtime: number | null;
  size: number;
  kind: number;
  roll?: Roll;
}
export interface UsageTree { root: UNode; byPath: Map<string, UNode> }

/** Case-insensitive lookup key: forward slashes and redundant separators folded, trailing slash dropped. */
function normKey(p: string): string {
  let s = p.trim().replace(/\//g, "\\").replace(/\\+/g, "\\");
  if (!s) return "";
  if (/^[A-Za-z]:\\?$/.test(s)) return `${s.slice(0, 2)}\\`.toLowerCase();
  s = s.replace(/\\+$/, "");
  return s.toLowerCase();
}

const synthMtime = (name: string) => MTIME - ((name.length * 7919) % 400) * 86400000 / 4;

function synthNode(n: N, path: string): UNode {
  if (n.kids) {
    const kids = new Map<string, UNode>();
    for (const k of n.kids) {
      const kp = path.endsWith("\\") ? path + k.name : `${path}\\${k.name}`;
      kids.set(k.name.toLowerCase(), synthNode(k, kp));
    }
    return { name: n.name, path, dir: true, kids, mtime: null, size: 0, kind: 0 };
  }
  return { name: n.name, path, dir: false, kids: new Map(), mtime: synthMtime(n.name), size: n.size ?? 0, kind: kindOf(n.name) };
}

/** Merge the synthetic Clean up trees with the mock DB: every DB path (and folder implied by one) joins the tree. */
export function buildUsageTree(db: readonly MockDbEntry[]): UsageTree {
  const root: UNode = { name: "", path: "", dir: true, kids: new Map(), mtime: null, size: 0, kind: 0 };
  const byPath = new Map<string, UNode>([["", root]]);
  const index = (n: UNode) => {
    byPath.set(normKey(n.path), n);
    for (const k of n.kids.values()) index(k);
  };
  for (const t of Object.values(TREES)) {
    const node = synthNode(t, `${t.name}\\`);
    root.kids.set(node.name.toLowerCase(), node);
    index(node);
  }
  const addDir = (parent: UNode, seg: string, path: string): UNode => {
    const node: UNode = { name: seg, path, dir: true, kids: new Map(), mtime: null, size: 0, kind: 0 };
    parent.kids.set(seg.toLowerCase(), node);
    byPath.set(normKey(path), node);
    return node;
  };
  for (const e of db) {
    const raw = e.path.trim();
    if (!raw) continue;
    const key = normKey(raw);
    if (key === "" || byPath.has(key)) continue; // already in the synthetic tree or an earlier DB entry
    const parts = raw.replace(/\//g, "\\").split("\\").filter(Boolean);
    const drive = (parts[0] ?? "").toUpperCase();
    if (!/^[A-Z]:$/.test(drive) || parts.length < 2) continue;
    const drivePath = `${drive}\\`;
    let cur = byPath.get(normKey(drivePath)) ?? addDir(root, drive, drivePath);
    let curPath = cur.path;
    const segs = parts.slice(1);
    for (let i = 0; i < segs.length; i++) {
      const seg = segs[i]!.trim();
      if (!seg) break;
      const last = i === segs.length - 1;
      const k = seg.toLowerCase();
      const existing = cur.kids.get(k);
      if (existing) {
        if (!existing.dir) break; // a file already owns this path
        cur = existing;
        curPath = existing.path;
        continue;
      }
      const childPath = curPath.endsWith("\\") ? curPath + seg : `${curPath}\\${seg}`;
      if (last && !e.dir) {
        const file: UNode = { name: seg, path: childPath, dir: false, kids: new Map(), mtime: Math.floor(e.mtime), size: e.size, kind: kindOf(seg) };
        cur.kids.set(k, file);
        byPath.set(normKey(childPath), file);
      } else {
        const dir = addDir(cur, seg, childPath);
        cur = dir;
        curPath = dir.path;
      }
    }
  }
  return { root, byPath };
}

function roll(n: UNode): Roll {
  if (n.roll) return n.roll;
  if (!n.dir) {
    const cats = new Array<number>(8).fill(0);
    cats[n.kind] = n.size;
    return (n.roll = { size: n.size, files: 1, folders: 0, mtime: n.mtime, cats, kind: n.kind });
  }
  let size = 0, files = 0, folders = 0, mtime: number | null = null;
  const cats = new Array<number>(8).fill(0);
  for (const k of n.kids.values()) {
    const r = roll(k);
    size += r.size;
    files += r.files;
    folders += r.folders + (k.dir ? 1 : 0);
    if (r.mtime !== null && (mtime === null || r.mtime > mtime)) mtime = r.mtime;
    for (let i = 0; i < 8; i++) cats[i] = (cats[i] ?? 0) + (r.cats[i] ?? 0);
  }
  let best = 0;
  for (let i = 1; i < 8; i++) if ((cats[i] ?? 0) > (cats[best] ?? 0)) best = i;
  return (n.roll = { size, files, folders, mtime, cats, kind: (cats[best] ?? 0) > 0 ? best : 0 });
}

function entryOf(n: UNode): UsageEntry {
  const r = roll(n);
  return { name: n.name, path: n.path, is_dir: n.dir, kind: r.kind, size: r.size, files: r.files, folders: r.folders, mtime: n.dir ? null : n.mtime };
}

let syntheticTree: UsageTree | null = null;
const synthetic = () => (syntheticTree ??= buildUsageTree([]));

export function mockFolderStats(tree: UsageTree, path: string): UsageStat | null {
  const n = tree.byPath.get(normKey(path));
  if (!n?.dir) return null;
  const r = roll(n);
  return { size: r.size, files: r.files, folders: r.folders };
}

export function mockDiskUsage(path: string, limit = 400, tree: UsageTree = synthetic()): DiskUsage {
  const key = normKey(path);
  if (!key) {
    const entries = [...tree.root.kids.values()].map(entryOf).sort((a, b) => a.name.localeCompare(b.name));
    const cats = new Array<number>(8).fill(0);
    for (const k of tree.root.kids.values()) {
      const c = roll(k).cats;
      for (let i = 0; i < 8; i++) cats[i] = (cats[i] ?? 0) + (c[i] ?? 0);
    }
    return {
      path: "", size: entries.reduce((a, e) => a + e.size, 0), files: entries.reduce((a, e) => a + e.files, 0), folders: entries.reduce((a, e) => a + e.folders, 0),
      entries, more: 0, more_size: 0, cats, drives: DRIVES,
    };
  }
  const at = tree.byPath.get(key);
  if (!at?.dir) throw new Error(`${path} is not in the index.`);
  const all = [...at.kids.values()].map(entryOf).sort((a, b) => b.size - a.size);
  const cap = limit > 0 ? limit : 400;
  const r = roll(at);
  return {
    path: at.path, size: r.size, files: r.files, folders: r.folders,
    entries: all.slice(0, cap), more: Math.max(0, all.length - cap), more_size: all.slice(cap).reduce((a, e) => a + e.size, 0),
    cats: r.cats.slice(),
    drives: /^[A-Za-z]:\\?$/.test(at.path) ? DRIVES.filter((x) => at.path.toUpperCase().startsWith(x.letter)) : [],
  };
}

export function mockUsageDetail(path: string, topFiles = 100, tree: UsageTree = synthetic()): UsageDetail {
  const roots: UNode[] = [];
  if (path.trim()) {
    const n = tree.byPath.get(normKey(path));
    if (!n?.dir) throw new Error(`${path} is not in the index.`);
    roots.push(n);
  } else {
    roots.push(...tree.root.kids.values());
  }
  const types = new Map<string, UsageType>();
  const big: { name: string; path: string; size: number; mtime: number }[] = [];
  const walk = (n: UNode) => {
    if (!n.dir) {
      const ext = extOf(n.name);
      const t = types.get(ext) ?? { ext, kind: kindOf(n.name), bytes: 0, files: 0 };
      t.bytes += n.size;
      t.files++;
      types.set(ext, t);
      big.push({ name: n.name, path: n.path, size: n.size, mtime: n.mtime ?? MTIME });
      return;
    }
    for (const k of n.kids.values()) walk(k);
  };
  for (const n of roots) walk(n);
  return {
    path,
    types: [...types.values()].sort((a, b) => b.bytes - a.bytes).slice(0, 60),
    biggest: big.sort((a, b) => b.size - a.size).slice(0, topFiles).map((b) => ({ name: b.name, path: b.path, is_dir: false, size: b.size, mtime: b.mtime })),
  };
}
