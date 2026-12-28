// Shared folder tree pieces: the Clean up "Disk space" roll-up reads and its virtualized list.
// Search's folder preview and the Clean up screen both use these, so the rows, sizes, percent bars
// and expansion behaviour can never drift apart.
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useQueries, useQueryClient } from "@tanstack/react-query";
import type { Backend, DiskUsage, UsageEntry } from "./types";
import { qk, refreshSpace } from "./qk";
import { FileIcon } from "./FileIcon";
import { errText, formatSize } from "./format";
import { IChevL } from "./icons";
import { uniformRange, type SelMod } from "./libraryLogic";
import { KINDS, formatPct, pct, withoutHidden, type TreeRow } from "./spaceLogic";

const num = (n: number) => n.toLocaleString("en-US");
const kc = (k: number): CSSProperties => ({ "--kc": `var(--k${k in KINDS ? k : 0})` } as CSSProperties);
export const TREE_ROW_H = 32;

/** One shared react-query entry per folder roll-up; `get` reads it through the screen's hidden set. */
export function useFolderUsage(backend: Backend, paths: readonly string[], hidden: ReadonlySet<string>) {
  const qc = useQueryClient();
  const dirPaths = useMemo(() => [...new Set(paths)], [paths]);
  const dirQs = useQueries({
    queries: dirPaths.map((p) => ({
      queryKey: qk.spaceDir(p),
      queryFn: () => backend.diskUsage(p),
    })),
  });
  const dirData = useMemo(() => {
    const m = new Map<string, DiskUsage>();
    dirPaths.forEach((p, i) => { const d = dirQs[i]?.data; if (d) m.set(p, d); });
    return m;
  }, [dirPaths, dirQs]);
  const get = useCallback((p: string): DiskUsage | undefined => {
    const d = dirData.get(p);
    return d ? withoutHidden(d, hidden) : undefined;
  }, [dirData, hidden]);
  const rawErr = dirQs.find((q) => q.error)?.error;
  const err = rawErr ? errText(rawErr) : null;
  const staleKeys = useMemo(() => {
    const out: string[] = [];
    dirPaths.forEach((p, i) => { if (dirQs[i]?.data?.fresh === false) out.push(p); });
    return out;
  }, [dirPaths, dirQs]);
  const landedAt = dirQs.reduce((a, q) => Math.max(a, q.dataUpdatedAt), 0);
  const again = useCallback(() => { refreshSpace(qc); }, [qc]);
  return { dirPaths, dirQs, dirData, get, err, staleKeys, landedAt, again };
}

/** While a roll-up says `fresh: false`, read only the stale folders again every 1.5 s, bounded. */
export function useStaleRetry(staleKeys: readonly string[], landedAt: number): boolean {
  const qc = useQueryClient();
  const stale = staleKeys.length > 0;
  const staleSig = staleKeys.join("\0");
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (!stale) { setTries(0); return; }
    if (tries >= 8) return;
    const t = setTimeout(() => {
      setTries((n) => n + 1);
      for (const p of staleSig.split("\0")) if (p) void qc.invalidateQueries({ queryKey: qk.spaceDir(p), exact: true });
    }, 1500);
    return () => clearTimeout(t);
  }, [stale, staleSig, tries, landedAt, qc]);
  return stale;
}

export interface FolderTreeProps {
  backend: Backend;
  rows: TreeRow[];
  /** Whether a row is selected (multi-selection supported by Clean up). */
  on: (p: string) => boolean;
  /** The lead (keyboard / preview) row path. */
  lead: string | null;
  /** Visible row order for Shift-click ranges. */
  order: string[];
  /** The folder the treemap shows: gets a soft accent wash in Clean up. */
  focus: string;
  onPick: (e: UsageEntry, mod?: SelMod) => void;
  onToggle: (p: string) => void;
  onEnter: (e: UsageEntry) => void;
  onMenu: (e: UsageEntry, x: number, y: number) => void;
  ariaLabel?: string;
  /** Make the tree itself focusable and route keyboard events through `onKeyDown` (Search preview). */
  focusable?: boolean;
  onKeyDown?: (e: React.KeyboardEvent<HTMLDivElement>) => void;
  /** Reset the scroll position when this value changes (a preview drilled into another folder). */
  resetKey?: string;
  className?: string;
}

export function FolderTree({
  backend, rows, on, lead, order, focus, onPick, onToggle, onEnter, onMenu,
  ariaLabel = "Folders", focusable = false, onKeyDown, resetKey, className,
}: FolderTreeProps) {
  const box = useRef<HTMLDivElement | null>(null);
  const [top, setTop] = useState(0);
  const [h, setH] = useState(400);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setH(el.clientHeight));
    ro.observe(el); setH(el.clientHeight);
    return () => ro.disconnect();
  }, []);

  // A new folder in the preview is a fresh list: start at the top before the selection scroll runs.
  useEffect(() => {
    if (resetKey === undefined) return;
    const el = box.current;
    if (!el) return;
    el.scrollTop = 0;
    setTop(0);
  }, [resetKey]);

  const leadLow = lead?.toLowerCase();
  const idx = leadLow ? rows.findIndex((r) => r.type === "node" && r.entry!.path.toLowerCase() === leadLow) : -1;
  // keep the selection on screen when it moves (keyboard, a treemap click, "show in folder")
  useEffect(() => {
    const el = box.current;
    if (!el || idx < 0) return;
    if (idx * TREE_ROW_H < el.scrollTop) el.scrollTop = idx * TREE_ROW_H;
    else if ((idx + 1) * TREE_ROW_H > el.scrollTop + el.clientHeight) el.scrollTop = (idx + 1) * TREE_ROW_H - el.clientHeight;
  }, [idx, lead]);

  const focusBox = () => { if (focusable) box.current?.focus({ preventScroll: true }); };
  const [from, to] = uniformRange(rows.length, TREE_ROW_H, top, h);
  return (
    <div
      className={"su-tree" + (className ? " " + className : "")}
      ref={box}
      onScroll={(e) => setTop(e.currentTarget.scrollTop)}
      role="tree"
      aria-label={ariaLabel}
      tabIndex={focusable ? 0 : undefined}
      onKeyDown={focusable ? onKeyDown : undefined}
    >
      <div style={{ height: rows.length * TREE_ROW_H, position: "relative" }}>
        {rows.slice(from, to).map((r, k) => {
          const y = (from + k) * TREE_ROW_H;
          const pad = { paddingLeft: 8 + r.depth * 16 };
          if (r.type === "busy") return <div key={r.key} className="su-tr dim" style={{ top: y, height: TREE_ROW_H, ...pad }}><span className="spin" aria-label="Loading" /></div>;
          if (r.type === "more") return <div key={r.key} className="su-tr dim" style={{ top: y, height: TREE_ROW_H, ...pad }}><span className="su-car" />+ {num(r.more!.count)} smaller items · {formatSize(r.more!.size)}</div>;
          const e = r.entry!;
          const p = pct(e.size, r.base);
          const picked = on(e.path);
          const isLead = lead != null && e.path.toLowerCase() === leadLow;
          return (
            <div
              key={r.key} role="treeitem" aria-expanded={e.is_dir ? !!r.open : undefined} aria-selected={picked}
              className={"su-tr" + (picked ? " on" : "") + (isLead ? " lead" : "") + (e.path === focus ? " foc" : "")}
              style={{ top: y, height: TREE_ROW_H, ...pad, ...kc(e.kind) }}
              onClick={(ev) => { focusBox(); onPick(e, { ctrl: ev.ctrlKey, shift: ev.shiftKey, order }); }}
              onDoubleClick={() => { focusBox(); onEnter(e); }}
              onContextMenu={(ev) => { ev.preventDefault(); onPick(e, { ctx: true, order }); onMenu(e, ev.clientX, ev.clientY); }}
              title={`${e.path}\n${formatSize(e.size)} · ${num(e.files)} file${e.files === 1 ? "" : "s"}`}
            >
              {e.is_dir && (e.files > 0 || e.folders > 0)
                ? <button className={"su-car" + (r.open ? " open" : "")} tabIndex={-1} aria-label={r.open ? "Collapse" : "Expand"} onClick={(ev) => { ev.stopPropagation(); focusBox(); onToggle(e.path); }}><IChevL size={12} /></button>
                : <span className="su-car" />}
              <FileIcon name={e.name} isDir={e.is_dir} src={e.is_dir ? null : backend.iconUrl(e.path, false, false)} />
              <span className="su-tn">{e.name}</span>
              <span className="su-tp"><i style={{ width: `${Math.min(100, p)}%` }} /><em>{formatPct(p)}</em></span>
              <span className="su-ts">{formatSize(e.size) || "0 B"}</span>
            </div>
          );
        })}
      </div>
    </div>
  );
}
