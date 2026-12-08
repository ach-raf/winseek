import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { noteScroll } from "./thumbQueue";
import { PicTile, type PicTileEvents } from "./PicTile";
import { gridMetrics, type GridMetrics } from "./gridLogic";
import { compress } from "./sparseGrid";
import { extOf } from "./previewLogic";
import type { Backend, DictResult, Hit, LaunchHit, LaunchItem, SourceHit } from "./types";
import type { OvItem, OvSection, SectionId } from "./overviewLogic";
import { Hint } from "./Hint";
import { gridKey, matchPct, nicePath, reasonOf, secAt, secSize } from "./overviewLogic";
import { picBadge } from "./pictureRank";
import { launchPath } from "./launchLogic";
import { FileIcon } from "./FileIcon";
import { IChevL } from "./icons";
import { Snippet } from "./Semantic";
import { formatSize, kindOf, matchRanges, relDate } from "./format";

/** Highlights `ranges` when given (launcher hits carry exact char ranges), else finds `query`. */
export function Highlight({ text, query, ranges }: { text: string; query: string; ranges?: [number, number][] }) {
  const spans = ranges ?? matchRanges(text, query);
  if (!spans.length) return <>{text}</>;
  const out: React.ReactNode[] = [];
  let at = 0;
  spans.forEach(([s, e], i) => {
    if (s > at) out.push(text.slice(at, s));
    out.push(<mark key={i}>{text.slice(s, e)}</mark>);
    at = e;
  });
  if (at < text.length) out.push(text.slice(at));
  return <>{out}</>;
}

/** Shell icon size asked for: the Top result row draws a 52 px icon. */
const iconSize = (top: boolean) => (top ? 96 : undefined);

/** Icon source for a launcher item — one place for the rows, the tiles and the preview card:
 *  Store apps by AUMID, file-backed apps by their path, the rest fall back to FileIcon's glyph. */
export function launchIconSrc(backend: Backend, item: LaunchItem, big = false): string | null {
  return item.target.t === "aumid" ? backend.appIconUrl(item.target.aumid, big ? 96 : 32)
    : item.target.t === "path" ? backend.iconUrl(item.target.path, false, false, big ? 96 : undefined) : null;
}

/** The preview panel's card for a launcher selection: icon, title, source, the full wrapped
 *  path and the Enter hint — the raw subtitle used to render as one ugly unbreakable line. */
export function LaunchPreview({ backend, l }: { backend: Backend; l: LaunchHit }) {
  const item = l.item;
  const path = launchPath(item);
  return (
    <div className="none app">
      <FileIcon name={item.title} isDir={false} src={launchIconSrc(backend, item, true)} variant={item.kind} />
      <b>{item.title}</b>
      <span className="lsrc">{item.subtitle.split(" · ")[0]}</span>
      {path && <code className="lpath" title={path}>{path}</code>}
      <span className="lgo">Press Enter to {launchVerb(l).toLowerCase()} it.</span>
    </div>
  );
}

export function RenameInput({ initial, isDir, onCommit, onCancel }: {
  initial: string; isDir: boolean; onCommit: (name: string) => void; onCancel: () => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const dot = initial.lastIndexOf(".");
    const end = !isDir && dot > 0 ? dot : initial.length;
    const apply = () => { el.focus(); el.setSelectionRange(0, end); };
    apply();
    const t = window.setTimeout(apply, 0); // some engines re-select-all after a keyboard-initiated focus
    return () => window.clearTimeout(t);
  }, [initial, isDir]);
  const finish = (commit: boolean) => {
    if (done.current) return;
    done.current = true;
    if (commit) onCommit(ref.current!.value); else onCancel();
  };
  return (
    <input
      ref={ref}
      className="rename"
      defaultValue={initial}
      spellCheck={false}
      autoComplete="off"
      aria-label="New name"
      onKeyDown={(e) => {
        e.stopPropagation(); // global handler must not see keys while renaming
        if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); finish(true); }
        else if (e.key === "Escape" && !e.nativeEvent.isComposing) { e.preventDefault(); finish(false); }
      }}
      onBlur={() => finish(false)}
      onClick={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.stopPropagation()}
    />
  );
}

/** What the second Enter would do, shown while a confirm-gated row is armed. */
function confirmVerb(h: LaunchHit): string {
  const name = h.item.target.t === "cmd" ? h.item.target.name : "";
  return name === "restart" ? "restart" : name === "signout" ? "sign out" : name === "empty_bin" ? "empty the Recycle Bin" : "shut down";
}

/** The Enter verb of a launcher item ("Launch ↵", "Run ↵", "Open ↵"). */
export const launchVerb = (h: LaunchHit): string => (h.item.kind === "app" ? "Launch" : h.item.kind === "command" ? "Run" : "Open");

export interface ItemHandlers {
  /** Select (single click). */
  onSelect: (i: number) => void;
  /** Open (double click). */
  onOpen: (i: number) => void;
  onMenu: (i: number, e: React.MouseEvent) => void;
  onDown: (i: number, e: React.PointerEvent) => void;
  onRenameCommit: (i: number, name: string) => void;
  onRenameCancel: () => void;
}

/** The folder a file is in as a breadcrumb; the head shrinks with an ellipsis, the last folder stays whole. */
function PathSub({ path }: { path: string }) {
  const { head, tail } = nicePath(path);
  return <div className="sub path" dir="auto"><span className="head">{head}</span><span className="tail">{tail}</span></div>;
}

/** The compact rows' Type column: "Folder", or the extension in capitals ("File" without one). */
export function typeCell(name: string, isDir: boolean): string {
  if (isDir) return "Folder";
  const e = extOf(name);
  return e ? e.toUpperCase() : "File";
}

/** A file / folder row (also the virtualised list's row): 36 px icon, name + folder, date, size, "Open ↵" when selected. */
export const HitRow = memo(function HitRow({ hit, i, sel, query, backend, h, renaming, top, app, sem, title, y, fresh }: {
  hit: Hit; i: number; sel: boolean; query: string; backend: Backend; h: ItemHandlers; renaming: boolean;
  top?: boolean; app?: boolean; sem?: OvItem["sem"]; title?: string;
  /** The row just arrived through the live index: one flash-in animation. */
  fresh?: boolean;
  /** Virtualised list: the row's offset in px (it is absolutely positioned). */
  y?: number;
}) {
  const kind = kindOf(hit.name, hit.is_dir);
  const thumb = kind === "image" || kind === "video";
  const snippet = sem?.snippet;
  const pct = matchPct(sem);
  const reason = reasonOf(sem, kind === "image");
  return (
    <div className={"row" + (top ? " top" : "") + (sel ? " sel" : "") + (fresh ? " row-new" : "")} role="option" aria-selected={sel} style={y === undefined ? undefined : { transform: `translateY(${y}px)` }}
         data-sel={sel ? "1" : undefined} data-i={i} title={title ?? hit.path}
         onClick={renaming ? undefined : () => h.onSelect(i)} onDoubleClick={renaming ? undefined : () => h.onOpen(i)}
         onContextMenu={(e) => h.onMenu(i, e)} onPointerDown={(e) => h.onDown(i, e)}>
      <FileIcon name={hit.name} isDir={hit.is_dir} variant={app ? "app" : undefined} thumb={thumb}
                src={backend.iconUrl(hit.path, hit.is_dir, thumb, iconSize(!!top))} />
      <div className="tx">
        <div className={"nm" + (pct !== null && !renaming ? " hasp" : "")} dir="auto">
          {renaming
            ? <RenameInput initial={hit.name} isDir={hit.is_dir} onCommit={(n) => h.onRenameCommit(i, n)} onCancel={h.onRenameCancel} />
            : pct !== null ? <span className="nmt"><Highlight text={hit.name} query={query} /></span> : <Highlight text={hit.name} query={query} />}
          {pct !== null && <Hint text={reason ?? undefined} className="pct">{pct}% match</Hint>}
        </div>
        {snippet
          ? <div className="sub snip" title="Found inside the file"><Snippet text={snippet} /></div>
          : <PathSub path={hit.path} />}
      </div>
      <span className="ty">{typeCell(hit.name, hit.is_dir)}</span>
      <span className="dt">{relDate(hit.mtime)}</span>
      <span className="sz" title={hit.is_dir && hit.size !== null ? "Everything inside this folder" : undefined}>{formatSize(hit.size)}</span>
      <span className="go">{app ? "Launch" : "Open"} <kbd>{"↵"}</kbd></span>
    </div>
  );
});

/** A launcher row: an app, a Windows settings page or a system command. */
const LaunchRow = memo(function LaunchRow({ it, i, sel, query, backend, h, armed }: {
  it: OvItem; i: number; sel: boolean; query: string; backend: Backend; h: ItemHandlers; armed: string | null;
}) {
  const l = it.launch!;
  const item = l.item;
  const top = it.section === "top";
  const isArmed = armed === item.id;
  // Apps and settings have no preview to select for, so one click launches them.
  // Commands keep select-then-open: their open is confirm-gated.
  const oneClick = item.kind === "app" || item.kind === "setting";
  const src = launchIconSrc(backend, item, top);
  return (
    <div className={"row launch" + (top ? " top" : "") + (sel ? " sel" : "") + (isArmed ? " armed" : "")}
         role="option" aria-selected={sel} data-sel={sel ? "1" : undefined} data-i={i} title={item.subtitle}
         onClick={() => (oneClick ? h.onOpen(i) : h.onSelect(i))} onDoubleClick={() => h.onOpen(i)}
         onContextMenu={(e) => h.onMenu(i, e)} onPointerDown={(e) => h.onDown(i, e)}>
      <FileIcon name={item.title} isDir={false} src={src} variant={item.kind} />
      <div className="tx">
        <div className="nm" dir="auto"><Highlight text={item.title} query={query} ranges={l.ranges} /></div>
        <div className="sub">{isArmed ? `Press Enter again to ${confirmVerb(l)}` : item.subtitle}</div>
      </div>
      <span className="dt" />
      <span className="sz" />
      <span className="go">{launchVerb(l)} <kbd>{"↵"}</kbd></span>
    </div>
  );
});

/** Most used: an app tile. */
const AppTile = memo(function AppTile({ it, i, sel, backend, h }: { it: OvItem; i: number; sel: boolean; backend: Backend; h: ItemHandlers }) {
  const item = it.launch!.item;
  const src = launchIconSrc(backend, item, true);
  return (
    <div className={"atile" + (sel ? " sel" : "")} role="option" aria-selected={sel} aria-label={item.title}
         data-sel={sel ? "1" : undefined} data-i={i}
         onClick={() => h.onOpen(i)} onDoubleClick={() => h.onOpen(i)}
         onContextMenu={(e) => h.onMenu(i, e)} onPointerDown={(e) => h.onDown(i, e)}>
      <FileIcon name={item.title} isDir={false} src={src} variant={item.kind} />
      <span>{item.title}</span>
    </div>
  );
});

/** Pictures: a 4:3 tile. The badge says what put it there (what the picture shows, its name, or both) and
 *  how well it scores; a tile that is there for its name keeps the name on, with the word marked. */
/** The shared tile (PicTile) at the shared size: the thumbnail tier comes from the tile's css size (thumbPx). */
const BADGE = { both: "Picture", picture: "Picture", text: "Text inside", name: "Name" } as const;
const Tile = memo(function Tile({ it, i, sel, query, backend, ev, g }: { it: OvItem; i: number; sel: boolean; query: string; backend: Backend; ev: PicTileEvents; g: GridMetrics }) {
  const sem = it.sem;
  const pct = it.pct !== undefined ? it.pct : matchPct(sem);
  const reason = it.why !== undefined ? it.why : reasonOf(sem, true);
  const kind = picBadge({ sem, name: it.named ?? null });
  const named = it.named === "word" || it.named === "start" || it.section === "namepics";
  return (
    <PicTile backend={backend} i={i} path={it.hit.path} name={it.hit.name} mtime={it.hit.mtime} tileW={g.tileW} tileH={g.tileH}
             sel={sel} named={named} ev={ev}
             title={reason ? `${it.hit.path}
${reason}` : it.hit.path}
             badge={(kind || pct !== null) && (
               <span className={"tpct" + (kind ? " k-" + kind : "")}>
                 {kind && <b>{BADGE[kind]}</b>}{pct !== null && <i>{pct}%</i>}
               </span>
             )}
             caption={<Highlight text={it.hit.name} query={query} />} />
  );
});

/** A sparse grid's position whose chunk is not in yet: the tile's box and nothing else (no thumbnail asked for,
 *  no text), so the grid keeps its shape and a later answer only fills it in. */
const WaitTile = memo(function WaitTile({ i, sel, g }: { i: number; sel: boolean; g: GridMetrics }) {
  return <div className={"pt" + (sel ? " sel" : "")} data-i={i} data-sel={sel ? "1" : undefined} aria-hidden="true" style={{ width: g.tileW, height: g.tileH }} />;
});

/** WordNet parts of speech as the labels a reader expects. */
const POS_NAME: Record<string, string> = { n: "noun", v: "verb", a: "adjective", s: "adjective", r: "adverb" };

/** The dictionary name a chip shows: the first source of a ` + `-joined provenance, without the
 *  build note ("Wiktionary (Wiktextract)" -> "Wiktionary", "WordNet 3.0 + CMUdict" -> "WordNet 3.0"). */
function sourceName(hit: SourceHit): string {
  const first = hit.source.split(" + ")[0]?.trim() ?? "";
  return first.replace(/\s*\(.*\)\s*$/, "") || hit.kind;
}

/** A gloss with every word the pack itself can answer for rendered as a cross-reference.
 *  The backend returns the words verbatim; the split rule here is the same one (`[^\p{L}\p{M}\p{N}]`),
 *  so a token either matches or it does not — no normalisation in TypeScript. */
function GlossLinks({ text, linked, onWord }: { text: string; linked: Set<string>; onWord?: (word: string) => void }) {
  if (linked.size === 0) return <p className="dgloss">{text}</p>;
  const parts = text.split(/([^\p{L}\p{M}\p{N}]+)/u);
  return (
    <p className="dgloss">
      {parts.map((part, j) => (linked.has(part) ? (
        <button key={j} type="button" className="dlink" tabIndex={-1} title={`Look up “${part}”`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={(e) => { e.stopPropagation(); onWord?.(part); }}>{part}</button>
      ) : part))}
    </p>
  );
}

/** The dictionary entry: the first source with a hit, as a compact two-sense card that expands
 *  (Space / click) to every sense, its examples, clickable cross-reference words, and the
 *  translations the other installed sources know. A miss says so and offers suggestions; the
 *  full-window All view is S5. */
function DefinitionCard({ i, sel, d, open, h, onToggle, onWord, onMore }: {
  i: number; sel: boolean; d: DictResult; open: boolean; h: ItemHandlers;
  onToggle?: () => void; onWord?: (word: string) => void; onMore?: () => void;
}) {
  const hit = d.sources[0];
  const chips = d.suggestions.slice(0, 8);
  if (!hit) {
    return (
      <div className={"defn miss" + (sel ? " sel" : "")} role="option" aria-selected={sel} data-sel={sel ? "1" : undefined} data-i={i}
           aria-label={`No entry for ${d.word}`} onClick={() => h.onSelect(i)} onContextMenu={(e) => e.preventDefault()}>
        <div className="dhead">
          <span className="dword">{d.word}</span>
          <span className="dfrom">No entry</span>
        </div>
        <p className="dgloss">No entry for <b>{d.word}</b>{chips.length ? " — did you mean:" : "."}</p>
        {chips.length > 0 && (
          <p className="dsug">{chips.map((s) => (
            <button key={s.lang + "\u0000" + s.word} type="button" tabIndex={-1} title={`Look up “${s.word}”`}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={(e) => { e.stopPropagation(); onWord?.(s.word); }}>{s.word}</button>
          ))}</p>
        )}
      </div>
    );
  }
  const entries = hit.entries;
  const first = entries[0];
  const all = entries.flatMap((e) => e.senses.map((s) => ({ pos: e.pos, gloss: s.gloss, examples: s.examples })));
  const senses = open ? all : all.slice(0, 2);
  const chip = `${hit.name} · ${sourceName(hit)}`;
  const linked = new Set(hit.linked ?? []);
  const related = [...new Set(entries.flatMap((e) => e.related.map((r) => r.lemma)))];
  const translations = [...new Map(entries.flatMap((e) => e.translations).map((t) => [t.target_lang + "\u0000" + t.lemma, t])).values()];
  const others = d.sources.length - 1;
  return (
    <div className={"defn" + (sel ? " sel" : "")} role="option" aria-selected={sel} aria-label={`Definition: ${d.word}`} data-sel={sel ? "1" : undefined} data-i={i}
         onClick={() => { h.onSelect(i); onToggle?.(); }} onContextMenu={(e) => e.preventDefault()}>
      <div className="dhead">
        <span className="dword">{first?.headword ?? d.word}</span>
        {first?.ipa && <span className="dipa">/{first.ipa}/</span>}
        <span className="dfrom">{chip}</span>
        {hit.via_form && <span className="dfrom">{hit.via_form} → <b>{first?.headword}</b></span>}
        <span className="dhint">{open ? "Space collapses" : `${all.length} sense${all.length === 1 ? "" : "s"} · Space expands`}</span>
      </div>
      {senses.map((s, j) => (
        <div className="dsense" key={j}>
          <span className="dpos">{POS_NAME[s.pos] ?? s.pos}</span>
          <div className="dmain">
            <GlossLinks text={s.gloss} linked={linked} onWord={onWord} />
            {open && s.examples.map((ex, k) => <p className="dex" key={k}>“{ex}”</p>)}
          </div>
        </div>
      ))}
      {open && related.length > 0 && (
        <p className="dsyn">Also: {related.map((w) => (
          <button key={w} tabIndex={-1} title={`Look up “${w}”`} onMouseDown={(e) => e.preventDefault()}
                  onClick={(e) => { e.stopPropagation(); onWord?.(w); }}>{w}</button>
        ))}</p>
      )}
      {open && translations.length > 0 && (
        <p className="dtr">{translations.map((t) => <span key={t.target_lang + t.lemma}><i>{t.target_lang}</i>{t.lemma}</span>)}</p>
      )}
      {open && <p className="dlic">{hit.name} · {hit.license}</p>}
      {!open && all.length > 2 && <div className="dmore">+{all.length - 2} more sense{all.length - 2 === 1 ? "" : "s"} · click or Space</div>}
      {others > 0 && (
        <div className="dmore dmoresrc">
          <button type="button" tabIndex={-1} onMouseDown={(e) => e.preventDefault()}
                  onClick={(e) => { e.stopPropagation(); onMore?.(); }}>
            +{others} more source{others === 1 ? "" : "s"}
          </button>
        </div>
      )}
    </div>
  );
}

/** The calculator result card (replaces the Top result row). */
function CalcCard({ it, i, sel, expr, h }: { it: OvItem; i: number; sel: boolean; expr: string; h: ItemHandlers }) {
  return (
    <div className={"calc" + (sel ? " sel" : "")} role="option" aria-selected={sel} data-sel={sel ? "1" : undefined} data-i={i}
         onClick={() => h.onOpen(i)} onPointerDown={(e) => h.onDown(i, e)} onContextMenu={(e) => h.onMenu(i, e)}>
      <span className="ex">{expr} =</span>
      <span className="v">{it.calc}</span>
      <span className="k">Copy <kbd>{"↵"}</kbd></span>
    </div>
  );
}

/** Lists at least this long are windowed: only the rows near the viewport are in the page. */
const WIN_MIN = 80;
/** Drawn before the first measurement (enough to see a second row of any grid). */
const WIN_FIRST = 48;
/** Rows kept drawn above and below the viewport, so a fast scroll never shows a gap. */
const WIN_OVERSCAN = 4;

/**
 * A list or tile grid of any length that costs what is on screen: the rows near the viewport are
 * drawn, the rest is two spacers of the same height, so the scrollbar still spans everything.
 * The row height and the column count are read from the drawn items (the CSS stays in charge of
 * the layout); every item must carry `data-i` and all rows must be equally tall.
 */
function Windowed({ scrollRef, count, className, style, render, onMore, onView }: {
  scrollRef: React.RefObject<HTMLDivElement | null>; count: number; className: string; style?: CSSProperties;
  render: (from: number, to: number) => ReactNode;
  /** The window reached the last loaded rows: the owner may read more. */
  onMore?: () => void;
  /** The items on screen now, `[from, to)` without the overscan (a sparse grid reads its data near them). */
  onView?: (from: number, to: number) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [g, setG] = useState({ cols: 1, stride: 0, gap: 0, top: 0, viewH: 0 });
  const [scrollTop, setScrollTop] = useState(0);
  const on = count >= WIN_MIN;
  // The spacers and what the last render drew, so a scroll event can re-place the rows on the spot (see `place`).
  const padB = useRef<HTMLDivElement>(null);
  const padA = useRef<HTMLDivElement>(null);
  const drawn = useRef({ a: 0, b: 0, rows: 0, g, live: false });

  /** The spacer heights for the exact scroll position `st`. A compressed list (a million pictures) moves its rows
   *  at a different speed than the scrollbar, so the rows' offset must follow every scroll event: waiting for the
   *  React render (a frame or more, longer while thumbnails stream) leaves the tiles at the native speed first and
   *  snaps them to their own after, a visible shake on every wheel tick. */
  const place = useCallback((st: number) => {
    const d = drawn.current, gg = d.g;
    if (!d.live || !gg.stride) return;
    const real = st - gg.top;
    const { y, h } = compress(real, d.rows * gg.stride - gg.gap, gg.viewH, (WIN_OVERSCAN + 2) * gg.stride);
    const shift = real - y;
    if (padB.current) padB.current.style.height = `${Math.max(0, d.a * gg.stride + shift - gg.gap)}px`;
    if (padA.current) padA.current.style.height = `${Math.max(0, h - (d.b + 1) * gg.stride - shift)}px`;
  }, []);

  const measure = useCallback(() => {
    const el = box.current, sc = scrollRef.current;
    if (!el || !sc) return;
    const els = el.querySelectorAll<HTMLElement>(":scope > [data-i]");
    if (!els.length) return;
    const y0 = els[0]!.getBoundingClientRect().top;
    let cols = 1;
    while (cols < els.length && Math.abs(els[cols]!.getBoundingClientRect().top - y0) < 0.5) cols++;
    if (cols >= els.length) return; // a single row is drawn: no second one to take the height from
    const stride = els[cols]!.getBoundingClientRect().top - y0; // fractional on purpose: it is multiplied by thousands of rows
    const cs = getComputedStyle(el);
    const gap = parseFloat(cs.rowGap) || 0;
    const top = el.getBoundingClientRect().top + (parseFloat(cs.paddingTop) || 0) - sc.getBoundingClientRect().top + sc.scrollTop;
    const viewH = sc.clientHeight;
    setG((p) => (p.cols === cols && Math.abs(p.stride - stride) < 0.01 && p.gap === gap && Math.abs(p.top - top) < 0.5 && p.viewH === viewH
      ? p : { cols, stride, gap, top, viewH }));
  }, [scrollRef]);

  useLayoutEffect(() => { if (on) measure(); }, [on, measure, className]);
  useEffect(() => {
    const sc = scrollRef.current;
    if (!sc || !on) return;
    let raf = 0;
    const onScroll = () => {
      noteScroll(sc.scrollTop);
      place(sc.scrollTop);
      if (raf === 0) raf = requestAnimationFrame(() => { raf = 0; setScrollTop(sc.scrollTop); }); // one update per frame
    };
    setScrollTop(sc.scrollTop);
    sc.addEventListener("scroll", onScroll, { passive: true });
    const ro = new ResizeObserver(measure);
    ro.observe(sc);
    if (box.current) ro.observe(box.current);
    return () => { sc.removeEventListener("scroll", onScroll); cancelAnimationFrame(raf); ro.disconnect(); };
  }, [scrollRef, on, measure, place]);

  let from = 0, to = count, before = 0, after = 0;
  let seenFrom = 0, seenTo = to;
  if (on && !g.stride) to = seenTo = Math.min(count, WIN_FIRST);
  else if (on) {
    const rows = Math.ceil(count / g.cols);
    // A list taller than the browser draws (a million pictures) is drawn compressed (sparseGrid's compress):
    // `y` is the list offset the viewport shows, `shift` how far the drawn rows sit from their own offset.
    const real = scrollTop - g.top;
    const { y, h } = compress(real, rows * g.stride - g.gap, g.viewH, (WIN_OVERSCAN + 2) * g.stride);
    const shift = real - y;
    const r0 = Math.max(0, Math.min(rows - 1, Math.floor(y / g.stride)));
    seenFrom = r0 * g.cols;
    seenTo = Math.min(count, Math.max(r0 + 1, Math.ceil((y + g.viewH) / g.stride)) * g.cols);
    const a = Math.max(0, Math.min(rows - 1, Math.floor(y / g.stride) - WIN_OVERSCAN));
    const b = Math.max(a, Math.min(rows - 1, Math.ceil((y + g.viewH) / g.stride) + WIN_OVERSCAN));
    from = a * g.cols;
    to = Math.min(count, (b + 1) * g.cols);
    drawn.current = { a, b, rows, g, live: true };
    // A spacer stands for whole rows; the gap after it is the grid's own.
    before = a * g.stride + shift - g.gap;
    after = h - (b + 1) * g.stride - shift;
  }
  if (!(on && g.stride)) drawn.current.live = false;
  // After every render the spacers follow the live scroll position, not the one the render was made from.
  useLayoutEffect(() => { const sc = scrollRef.current; if (sc) place(sc.scrollTop); });
  const nearEnd = on && !!g.stride && to >= count - g.cols * 6;
  useEffect(() => { if (nearEnd) onMore?.(); }, [nearEnd, count, onMore]);
  useEffect(() => { onView?.(seenFrom, seenTo); }, [seenFrom, seenTo, onView]);
  return (
    <div ref={box} className={className + (on ? " win" : "")} style={style}>
      {before > 0 && <div ref={padB} className="win-pad" style={{ height: before }} />}
      {render(from, to)}
      {after > 0 && <div ref={padA} className="win-pad" style={{ height: after }} />}
    </div>
  );
}

function SectionHead({ s, expanded, loading, onBack, onExpand, onToggleWeak, onToggleFold }: { s: OvSection; expanded: boolean; loading: boolean; onBack: () => void; onExpand: (id: SectionId) => void; onToggleWeak?: () => void; onToggleFold?: (id: SectionId) => void }): ReactNode {
  if (s.fold) {
    const toggle = s.id.startsWith("k:") ? () => onToggleFold?.(s.id) : onToggleWeak;
    return (
      <div className="sh">
        <button className="more weak-toggle" tabIndex={-1} aria-expanded={s.fold.open} onMouseDown={(e) => e.preventDefault()} onClick={toggle}>
          {s.fold.open ? "▾" : "▸"} {s.title}
          {s.count && <i>{s.total.toLocaleString("en-US")}</i>}
        </button>
      </div>
    );
  }
  return (
    <div className="sh">
      {expanded ? (
        <button className="back" tabIndex={-1} onMouseDown={(e) => e.preventDefault()} onClick={onBack} aria-label={`Back to all results from ${s.title}`}>
          <IChevL size={14} /><span>{s.title}</span><i>{s.total.toLocaleString("en-US")}</i>
          {loading && <i className="busy" role="status">finding more</i>}
        </button>
      ) : (
        <span>{s.title}{s.count && <i>{s.total.toLocaleString("en-US")}</i>}{s.count && loading && <i className="busy" role="status">finding more</i>}{s.refined && <i className="refined" title="The best matches were double-checked for a closer fit">Refined</i>}</span>
      )}
      {(s.note || s.more) && (
        <small>
          {s.note}
          {s.more && (
            <button className="more" tabIndex={-1} onMouseDown={(e) => e.preventDefault()} onClick={() => onExpand(s.id)}>
              Show all{!s.open && s.total > s.items.length ? ` ${s.total.toLocaleString("en-US")}` : ""}
            </button>
          )}
        </small>
      )}
    </div>
  );
}

/** Content width of the pictures grid (0 until one is drawn), re-read when the list resizes (window, scrollbar). */
function useGridInner(scrollRef: React.RefObject<HTMLDivElement | null>, active: boolean): number {
  const [w, setW] = useState(0);
  useLayoutEffect(() => {
    const sc = scrollRef.current;
    if (!sc || !active) return;
    const measure = () => {
      const g = sc.querySelector<HTMLElement>(".picgrid");
      if (!g) return;
      const cs = getComputedStyle(g);
      const v = g.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
      setW((p) => (Math.abs(p - v) < 0.5 ? p : v));
    };
    const ro = new ResizeObserver(measure);
    ro.observe(sc);
    measure();
    return () => ro.disconnect();
  }, [scrollRef, active]);
  return w;
}

export function Overview({ onMore, onGridCols, sections, sel, renaming, query, backend, expanded, loading, handlers, onExpand, onBack, onToggleWeak, onToggleFold, scrollRef, armed, lead, defOpen, onDefToggle, onDefWord, onDefMore }: {
  /** A plain picture grid (the "Other names containing" fold) scrolled near the end of what is loaded. A sparse
   *  grid never asks: it has every position from the start and reads by chunk itself (`sparse.view`). */
  onMore?: () => void;
  /** The pictures grid's column count (gridMetrics of its measured width) changed: keyboard moves follow it. */
  onGridCols?: (cols: number) => void;
  sections: OvSection[]; sel: number; renaming: boolean; query: string; backend: Backend; expanded: boolean;
  /** "Show all" is still reading pages: the list keeps growing. */
  loading?: boolean;
  handlers: ItemHandlers; onExpand: (id: SectionId) => void; onBack: () => void; onToggleWeak?: () => void;
  /** Fold / unfold one kind group ("k:<kind>"). */
  onToggleFold?: (id: SectionId) => void;
  scrollRef: React.RefObject<HTMLDivElement | null>; armed: string | null;
  /** Static content above the sections (the home's search suggestions); scrolls with the list. */
  lead?: ReactNode;
  /** The definition card is expanded (all senses, examples, synonyms, translations). */
  defOpen?: boolean;
  onDefToggle?: () => void;
  /** A synonym was clicked: look that word up. */
  onDefWord?: (word: string) => void;
  /** "+N more sources" was clicked: open the full window's dictionary view. */
  onDefMore?: () => void;
}) {
  // Section offsets, derived up front: a mutation inside the JSX map closure would be a
  // render-phase write the React compiler can't prove (and would flag).
  const starts: number[] = [];
  let acc = 0;
  for (const s of sections) { starts.push(acc); acc += secSize(s); }
  // The shared picture grid: exact-size tiles, as many columns as fit (gridMetrics), the same tile as the Library's.
  const hasPics = sections.some((s) => s.id === "images" || s.id === "namepics");
  const innerW = useGridInner(scrollRef, hasPics);
  // One object per width: the memoised tiles compare it by identity.
  const gm = useMemo(() => gridMetrics(innerW, Infinity, true), [innerW]);
  const cols = innerW > 0 ? gm.cols : 0;
  useEffect(() => { if (cols > 0) onGridCols?.(cols); }, [cols, onGridCols]);
  const picEv = useMemo<PicTileEvents>(() => ({
    onClick: (i) => handlers.onSelect(i),
    onDoubleClick: (i) => handlers.onOpen(i),
    onContextMenu: (i, e) => handlers.onMenu(i, e),
    onPointerDown: (i, e) => handlers.onDown(i, e),
  }), [handlers]);
  const gridStyle = { "--pic-cols": cols > 0 ? cols : "auto-fill", "--pic-w": `${gm.tileW}px`, "--pic-h": `${gm.tileH}px` } as CSSProperties;
  return (
    <div className="list ov" ref={scrollRef} role="listbox" aria-label="Results">
      {lead}
      {sections.map((s, si) => {
        const start = starts[si]!; // one offset per section, always in range
        const first = s.items[0];
        if (s.id === "top" && first?.calc !== undefined) {
          return <CalcCard key={s.id} it={first} i={start} sel={start === sel} expr={query.trim()} h={handlers} />;
        }
        if (s.id === "definition" && first?.def) {
          return <DefinitionCard key={s.id} i={start} sel={start === sel} d={first.def} open={!!defOpen} h={handlers}
                                 onToggle={onDefToggle} onWord={onDefWord} onMore={onDefMore} />;
        }
        return (
          <section key={s.id} className={"ov-sec s-" + s.id} aria-label={s.title}>
            {/* the home tiles need no visible label (aria-label keeps it for readers) */}
            {s.id !== "mostused" && <SectionHead s={s} expanded={expanded} loading={!!loading && (expanded || !!s.count)} onBack={onBack} onExpand={onExpand} onToggleWeak={onToggleWeak} onToggleFold={onToggleFold} />}
            {s.fold && !s.items.length ? null : s.id === "images" || s.id === "namepics" ? (
              // A sparse grid has its full length from the start; its data comes by chunk near the view (onView).
              <Windowed scrollRef={scrollRef} count={secSize(s)} className="grid photos picgrid" style={gridStyle}
                        onMore={s.sparse ? undefined : onMore} onView={s.sparse?.view} render={(from, to) => {
                const out: ReactNode[] = [];
                for (let j = from; j < to; j++) {
                  const it = secAt(s, j), i = start + j;
                  out.push(it
                    ? <Tile key={it.key} it={it} i={i} sel={i === sel} query={query} backend={backend} ev={picEv} g={gm} />
                    : <WaitTile key={gridKey(j - s.items.length)} i={i} sel={i === sel} g={gm} />);
                }
                return out;
              }} />
            ) : s.id === "mostused" ? (
              <div className="grid apps">
                {s.items.map((it, j) => <AppTile key={it.key} it={it} i={start + j} sel={start + j === sel} backend={backend} h={handlers} />)}
              </div>
            ) : (
              <Windowed scrollRef={scrollRef} count={s.items.length} className="rows" render={(from, to) =>
                s.items.slice(from, to).map((it, j0) => {
                  const j = from + j0;
                  return it.launch
                    ? <LaunchRow key={it.key} it={it} i={start + j} sel={start + j === sel} query={query} backend={backend} h={handlers} armed={armed} />
                    : <HitRow key={it.key} hit={it.hit} i={start + j} sel={start + j === sel} query={query} backend={backend} h={handlers}
                              renaming={renaming && start + j === sel} top={s.id === "top"} app={s.id === "apps"} sem={it.sem} />;
                })} />
            )}
          </section>
        );
      })}
    </div>
  );
}
