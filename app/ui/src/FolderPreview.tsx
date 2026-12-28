// The Search folder preview: the Clean up Disk space tree, rooted at the selected folder.
// Inline expansion, drilling into subfolders (with its own breadcrumb and Up), and the selected
// item's Open / Reveal / Copy path / context-menu actions share the app's normal callbacks.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Backend, Hit, UsageEntry } from "./types";
import { FolderTree, useFolderUsage, useStaleRetry } from "./FolderTree";
import { errText, formatSize } from "./format";
import { IChevL, IRefresh, IUp } from "./icons";
import { crumbs, flattenContents, parentPath, within } from "./spaceLogic";
import type { SelMod } from "./libraryLogic";

const num = (n: number) => n.toLocaleString("en-US");
const NO_HIDDEN: ReadonlySet<string> = new Set();
const hitOf = (e: UsageEntry): Hit => ({ name: e.name, path: e.path, is_dir: e.is_dir, size: e.size, mtime: e.mtime });

export interface FolderPreviewProps {
  backend: Backend;
  /** The selected search hit's folder; browsing stays inside it. */
  path: string;
  name: string;
  onOpenItem?: (hit: Hit) => void;
  onRevealItem?: (hit: Hit) => void;
  onCopyItem?: (hit: Hit) => void;
  onMenuItem?: (hit: Hit, x: number, y: number) => void;
}

export function FolderPreview({ backend, path: base, name, onOpenItem, onRevealItem, onCopyItem, onMenuItem }: FolderPreviewProps) {
  const [view, setView] = useState(base);
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const [sel, setSel] = useState<string | null>(null);
  const stageEl = useRef<HTMLDivElement>(null);
  const wantFocus = useRef(false);
  const paths = useMemo(() => [view, ...open], [view, open]);
  const { dirPaths, dirQs, get, err, staleKeys, landedAt, again } = useFolderUsage(backend, paths, NO_HIDDEN);
  const staleNow = useStaleRetry(staleKeys, landedAt);
  const data = get(view);
  const viewIdx = dirPaths.indexOf(view);
  const viewRawErr = viewIdx >= 0 ? dirQs[viewIdx]?.error : null;
  const viewErr = viewRawErr ? errText(viewRawErr) : null;
  const rows = useMemo(() => (get(view) ? flattenContents(view, get, open) : []), [view, get, open]);

  const baseLow = base.toLowerCase();
  const viewLow = view.toLowerCase();
  const atBase = viewLow === baseLow;

  // After drilling / going up (especially through a loading state), return keyboard focus to the tree.
  useEffect(() => {
    if (!wantFocus.current || !data) return;
    wantFocus.current = false;
    stageEl.current?.querySelector<HTMLElement>(".su-tree, .pv-fempty")?.focus({ preventScroll: true });
  }, [view, data]);

  const keep = (e: React.MouseEvent) => e.preventDefault();
  const toggle = useCallback((p: string) => {
    setOpen((s) => { const n = new Set(s); if (n.has(p)) n.delete(p); else n.add(p); return n; });
  }, []);
  const goView = useCallback((p: string) => {
    if (p.toLowerCase() === view.toLowerCase() || !within(base, p)) return;
    wantFocus.current = true;
    setView(p);
    setSel(null);
  }, [base, view]);
  const up = useCallback(() => {
    if (viewLow === baseLow) return;
    const p = parentPath(view);
    if (!p || !within(base, p)) return;
    wantFocus.current = true;
    setView(p);
    setSel(view);
  }, [base, baseLow, view, viewLow]);

  const pickRow = useCallback((e: UsageEntry, mod?: SelMod) => {
    setSel(e.path);
    if (!mod?.ctx && e.is_dir && (e.files > 0 || e.folders > 0)) toggle(e.path);
  }, [toggle]);
  const openEntry = useCallback((e: UsageEntry) => {
    if (e.is_dir) { goView(e.path); return; }
    onOpenItem?.(hitOf(e));
  }, [goView, onOpenItem]);
  const menuEntry = useCallback((e: UsageEntry, x: number, y: number) => {
    onMenuItem?.(hitOf(e), x, y);
  }, [onMenuItem]);

  const relCrumbs = useMemo(() => {
    const all = crumbs(view);
    const b = base.toLowerCase().replace(/[\\/]+$/, "");
    const i = all.findIndex((c) => c.path.toLowerCase().replace(/[\\/]+$/, "") === b);
    return i >= 0 ? all.slice(i) : all.slice(-1);
  }, [view, base]);

  const nodeRows = useMemo(() => rows.filter((r) => r.type === "node"), [rows]);
  const order = useMemo(() => nodeRows.map((r) => r.entry!.path), [nodeRows]);
  const selLow = sel?.toLowerCase() ?? null;
  const selIdx = selLow ? nodeRows.findIndex((r) => r.entry!.path.toLowerCase() === selLow) : -1;
  const selRow = selIdx >= 0 ? nodeRows[selIdx]!.entry! : null;
  const isOn = useCallback((p: string) => !!selLow && p.toLowerCase() === selLow, [selLow]);

  const goRow = (i: number) => {
    const r = nodeRows[Math.max(0, Math.min(nodeRows.length - 1, i))];
    if (r) setSel(r.entry!.path);
  };
  // The preview tree owns navigation keys while focused; Escape is left for the app so Quick Look
  // still closes, and Delete never bubbles into recycling the selected search hit.
  const onTreeKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const k = e.key;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (k === "Escape") return;
    if (k === "PageUp" || k === "PageDown" || k === "Delete") { e.stopPropagation(); return; }
    if (!(k === "ArrowDown" || k === "ArrowUp" || k === "ArrowLeft" || k === "ArrowRight" || k === "Home" || k === "End" || k === " " || k === "Enter" || k === "Backspace")) return;
    e.preventDefault();
    e.stopPropagation();
    const cur = selIdx >= 0 ? nodeRows[selIdx] : undefined;
    if (k === "ArrowDown") goRow(selIdx < 0 ? 0 : selIdx + 1);
    else if (k === "ArrowUp") goRow(selIdx < 0 ? 0 : selIdx - 1);
    else if (k === "Home") goRow(0);
    else if (k === "End") goRow(nodeRows.length - 1);
    else if (k === "ArrowRight") {
      if (cur?.entry!.is_dir) { if (!cur.open) toggle(cur.entry!.path); else goRow(selIdx + 1); }
    } else if (k === "ArrowLeft") {
      if (cur?.entry!.is_dir && cur.open) toggle(cur.entry!.path);
      else if (cur) {
        const pr = parentPath(cur.entry!.path).toLowerCase();
        const pi = nodeRows.findIndex((r) => r.entry!.path.toLowerCase() === pr);
        if (pi >= 0) goRow(pi);
      }
    } else if (k === " ") {
      if (cur?.entry!.is_dir && (cur.entry!.files > 0 || cur.entry!.folders > 0)) toggle(cur.entry!.path);
    } else if (k === "Enter") {
      if (cur) openEntry(cur.entry!);
    } else if (k === "Backspace") {
      up();
    }
  };

  return (
    <div className="pv-folder" ref={stageEl}>
      <div className="pv-fh">
        <button type="button" className="btn quiet pv-btn pv-up" disabled={atBase} onMouseDown={keep} onClick={up} title="Up one level (Backspace)"><IUp size={14} />Up</button>
        <nav className="pv-crumb" aria-label="Folder location" title={view}>
          {relCrumbs.map((c, i) => {
            const last = i === relCrumbs.length - 1;
            return (
              <span key={c.path || "root"} className={"pv-crumb-i" + (last ? " last" : "")}>
                {i > 0 && <i><IChevL size={12} /></i>}
                <button type="button" disabled={last} onMouseDown={keep} onClick={() => goView(c.path)} title={c.path || c.label}>{c.label}</button>
              </span>
            );
          })}
        </nav>
        {staleNow && <span className="pv-fstale" title="Folder sizes are updating"><span className="spin" aria-hidden />Updating</span>}
        <button type="button" className="btn quiet pv-btn pv-fref" onMouseDown={keep} onClick={again} title="Read the folder sizes again" aria-label="Refresh folder sizes"><IRefresh size={14} /></button>
      </div>
      {viewErr && !data ? (
        <div className="pv-fstate" role="alert">
          <b>Could not read this folder</b>
          <span>{viewErr}</span>
          <button type="button" className="btn quiet pv-btn" onMouseDown={keep} onClick={again}>Try again</button>
        </div>
      ) : !data ? (
        <div className="pv-fstate"><span className="spin" aria-label="Loading folder contents" /></div>
      ) : (
        <>
          {err && (
            <div className="pv-ferr" role="alert">
              <span>{err}</span>
              <button type="button" className="gd-link" onMouseDown={keep} onClick={again}>Try again</button>
            </div>
          )}
          <div className="pv-fsum">
            <b>{formatSize(data.size) || "0 B"}</b>
            <span>{num(data.files)} file{data.files === 1 ? "" : "s"} · {num(data.folders)} folder{data.folders === 1 ? "" : "s"}</span>
          </div>
          {rows.length === 0 ? (
            <div className="pv-fstate pv-fempty" tabIndex={0} onKeyDown={onTreeKey}><span>This folder is empty.</span></div>
          ) : (
            <FolderTree
              backend={backend} rows={rows} on={isOn} lead={sel} order={order} focus={view}
              onPick={pickRow} onToggle={toggle} onEnter={openEntry} onMenu={menuEntry}
              ariaLabel={`Contents of ${name}`} focusable onKeyDown={onTreeKey} resetKey={view}
            />
          )}
          {selRow && (selRow.is_dir || onOpenItem || onRevealItem || onCopyItem) && (
            <div className="pv-fsel">
              <div className="pv-fsel-info">
                <b title={selRow.path}>{selRow.name}</b>
                <small>{formatSize(selRow.size) || "0 B"}{selRow.is_dir ? ` · ${num(selRow.files)} file${selRow.files === 1 ? "" : "s"}` : ""}</small>
              </div>
              <div className="pv-fsel-btns">
                {selRow.is_dir
                  ? <button type="button" className="btn quiet pv-btn" onMouseDown={keep} onClick={() => openEntry(selRow)} title="Open this folder here (Enter)">Open here</button>
                  : onOpenItem && <button type="button" className="btn quiet pv-btn" onMouseDown={keep} onClick={() => openEntry(selRow)} title="Open the file (Enter)">Open</button>}
                {onRevealItem && <button type="button" className="btn quiet pv-btn" onMouseDown={keep} onClick={() => onRevealItem(hitOf(selRow))} title="Show in folder">Reveal</button>}
                {onCopyItem && <button type="button" className="btn quiet pv-btn" onMouseDown={keep} onClick={() => onCopyItem(hitOf(selRow))} title="Copy the full path">Copy path</button>}
              </div>
            </div>
          )}
        </>
      )}
    </div>
  );
}
