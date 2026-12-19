// Custom themes (Settings › Appearance › Custom themes): a shelf of your own palettes, a shelf of
// ready-made ones to start from, and a theme studio with a large live preview of the app.
//
// The editor is built around one idea: every colour in the app is visible somewhere in the preview
// and every row names the part of the UI it paints. Hovering a row (or a part of the preview) lights
// up its mirror on the other side; clicking a part selects and reveals its row. Only the five core
// colours are shown at first — the rest sit behind "More colors" so the common tweak stays obvious.
// Every edit saves and repaints the whole app immediately.
//
// Colours ride on the base palette as inline custom properties, so the transparency, selection and
// rail formulas in base.css keep working untouched. Styles: settings.css (.ct-*, .tp-*, .mini).

import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import {
  ROLES, activeCustomTheme, currentConcreteTheme, customThemeRef, loadCustomThemes,
  makeCustomThemeId, normalizeThemeHex, removeCustomTheme, sanitizeCustomTheme,
  upsertCustomTheme, type ConcreteTheme, type CustomTheme, type ThemeId, type ThemeRole,
} from "./theme";
import { inkFor } from "./accent";
import { builtinPalettes } from "./builtinPalettes";
import { PRESETS } from "./themePresets";
import { ConfirmButton } from "./Confirm";
import { Grp } from "./settingsUi";

const DARK_BASES: ConcreteTheme[] = ["dark", "mocha", "dracula", "tokyo"];
const isDarkBase = (b: ConcreteTheme) => DARK_BASES.includes(b);

/** A palette as the shelf and the loader see it: a built-in, a ready-made one or a saved theme. */
type Source = { id: string; name: string; base: ConcreteTheme; accent: string; colors: Record<string, string>; tag?: string };

/** The few colours most people reach for first. The rest stay one click away under "More colors". */
const CORE_TOKENS = ["--bg-0", "--bg2-0", "--fg", "--side-0"] as const;
const DETAIL_TOKENS = ["--bg3-0", "--line", "--side-card-0", "--paper", "--fg2", "--fg3"] as const;

/** Plain-language "what changes" line for every editable colour. */
const ROLE_HINTS: Record<string, string> = {
  "--bg-0": "Main app background",
  "--bg2-0": "Result cards and panels",
  "--bg3-0": "Buttons, fields and controls",
  "--line": "Borders and dividers",
  "--side-0": "Sidebar behind navigation",
  "--side-card-0": "Cards inside the sidebar",
  "--paper": "Document preview sheets",
  "--fg": "Headings and main text",
  "--fg2": "Descriptions and details",
  "--fg3": "Hints and timestamps",
  "--tok-keyword": "Keywords like fn and return",
  "--tok-string": "Text values in quotes",
  "--tok-number": "Numbers and constants",
  "--tok-function": "Function and method names",
  "--tok-class": "Types and classes",
  "--tok-deleted": "Removed lines in diffs",
  "--tok-inserted": "Added lines in diffs",
};

const ACCENT_INFO = { label: "Accent", hint: "Buttons, selections and highlights" };

function roleInfo(token: string): { label: string; hint: string } {
  if (token === "accent") return ACCENT_INFO;
  const role = ROLES.find((r) => r.token === token);
  return { label: role?.label ?? token, hint: ROLE_HINTS[token] ?? "" };
}

function uniqueName(want: string, customs: CustomTheme[]): string {
  if (!customs.some((c) => c.name === want)) return want;
  let n = 2;
  while (customs.some((c) => c.name === `${want} ${n}`)) n += 1;
  return `${want} ${n}`;
}

/** Roles a palette of this base can carry (rail cards exist on dark bases only). */
function rolesFor(base: ConcreteTheme): ThemeRole[] {
  const dark = isDarkBase(base);
  return ROLES.filter((r) => !r.darkOnly || dark);
}

function recordFrom(src: Source, name: string): CustomTheme {
  const colors: Record<string, string> = {};
  for (const r of rolesFor(src.base)) { const v = src.colors[r.token]; if (v) colors[r.token] = v; }
  return {
    id: makeCustomThemeId(), name, base: src.base, accent: src.accent, baseAccent: src.accent,
    colors, baseColors: { ...colors }, createdAt: Date.now(),
  };
}

function savedSource(c: CustomTheme): Source {
  return { id: `saved-${c.id}`, name: c.name, base: c.base, accent: c.accent, colors: { ...c.baseColors, ...c.colors }, tag: "Yours" };
}

// ---------------------------------------------------------------------------------------------
// Small icons (inline so the feature brings no dependency)
// ---------------------------------------------------------------------------------------------

const icon = { viewBox: "0 0 24 24", width: 14, height: 14, fill: "none", stroke: "currentColor", strokeWidth: 2, strokeLinecap: "round", strokeLinejoin: "round", "aria-hidden": true } as const;

const BackIcon = () => <svg {...icon}><path d="m14 6-6 6 6 6" /></svg>;
const ChevronIcon = () => <svg {...icon}><path d="m6 9 6 6 6-6" /></svg>;
const CheckIcon = () => <svg {...icon} width={11} height={11} strokeWidth={2.6}><path d="m5 12 4 4L19 6" /></svg>;
const PlusIcon = () => <svg {...icon} width={13} height={13} strokeWidth={2.4}><path d="M12 5v14M5 12h14" /></svg>;
const ResetIcon = () => <svg {...icon} width={13} height={13}><path d="M4 4v6h6" /><path d="M5.2 15a7.5 7.5 0 1 0 1.5-7.3L4 10" /></svg>;
const SlidersIcon = () => <svg {...icon}><path d="M4 7h9m4 0h3M4 17h3m4 0h9M15 4v6M9 14v6" /></svg>;
const PaletteIcon = () => (
  <svg {...icon} width={19} height={19}>
    <path d="M12 3a9 9 0 1 0 0 18h1.2a2.3 2.3 0 0 0 1.7-3.8 2 2 0 0 1 1.6-3.2H18a3 3 0 0 0 3-3c0-4.4-4-8-9-8Z" />
    <circle cx="7.5" cy="11.5" r="1" fill="currentColor" stroke="none" /><circle cx="10" cy="7.5" r="1" fill="currentColor" stroke="none" />
    <circle cx="14.5" cy="7.5" r="1" fill="currentColor" stroke="none" />
  </svg>
);
const SearchGlyph = () => <svg {...icon} width={13} height={13}><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4 4" /></svg>;
const FileGlyph = () => <svg {...icon} width={13} height={13}><path d="M7 3h7l4 4v14H7z" /><path d="M14 3v4h4" /></svg>;

// ---------------------------------------------------------------------------------------------
// Palettes painted from a record, independent of the live theme
// ---------------------------------------------------------------------------------------------

type Look = { colors: Record<string, string>; accent: string; base: ConcreteTheme };

/** Everything the miniature and the studio preview need, as --m-* custom properties. */
function lookStyle(look: Look): CSSProperties {
  const dark = isDarkBase(look.base);
  const c = (t: string, fb: string) => look.colors[t] ?? fb;
  const bg = c("--bg-0", dark ? "#1b1c21" : "#e8eaee");
  const cards = c("--bg2-0", dark ? "#151619" : "#f5f6f8");
  const ctl = c("--bg3-0", dark ? "#282a31" : "#d8dbe2");
  const fg = c("--fg", dark ? "#f3f4f6" : "#1a1c22");
  const paper = c("--paper", "#f3f3f3");
  return {
    "--m-bg": bg, "--m-cards": cards, "--m-ctl": ctl, "--m-line": c("--line", ctl),
    "--m-rail": c("--side-0", bg), "--m-railc": c("--side-card-0", cards), "--m-paper": paper,
    "--m-paperink": inkFor(paper),
    "--m-fg": fg, "--m-fg2": c("--fg2", fg), "--m-fg3": c("--fg3", fg),
    "--m-acc": look.accent, "--m-ink": inkFor(look.accent),
    "--m-kw": c("--tok-keyword", fg), "--m-str": c("--tok-string", fg), "--m-num": c("--tok-number", fg),
    "--m-fn": c("--tok-function", fg), "--m-cls": c("--tok-class", fg),
    "--m-del": c("--tok-deleted", fg), "--m-ins": c("--tok-inserted", fg),
  } as CSSProperties;
}

/** A tiny app window painted from a palette alone — used on the theme cards. */
function Miniature({ look, compact }: { look: Look; compact?: boolean }) {
  return (
    <div className={"mini" + (compact ? " compact" : "")} style={lookStyle(look)} aria-hidden="true">
      <div className="mini-rail">
        <i className="mini-dot" />
        <i className="mini-bar on" /><i className="mini-bar" /><i className="mini-bar" />
        {isDarkBase(look.base) && <div className="mini-railc"><i /><i /></div>}
      </div>
      <div className="mini-main">
        <div className="mini-card">
          <b className="mini-h">{compact ? "" : "Invoice 2026.pdf"}</b>
          <span className="mini-t2">{compact ? "" : "Documents · 2.4 MB"}</span>
          <span className="mini-t3">{compact ? "" : "Modified yesterday"}</span>
          <div className="mini-sel"><i className="mini-acc" />{compact ? "" : "Selected result"}</div>
          <div className="mini-row">
            <span className="mini-btn">{compact ? "" : "Open"}</span>
            <span className="mini-chip">{compact ? "" : "Filter"}</span>
          </div>
          <div className="mini-hr" />
        </div>
        {!compact && (
          <div className="mini-code">
            <code><s className="k">fn</s> <s className="f">search</s>(<s className="c">Query</s>) {"{"}</code>
            <code>&nbsp;&nbsp;<s className="s">"name"</s>, <s className="n">42</s></code>
            <code><s className="d">− old line</s></code>
            <code><s className="i">+ new line</s></code>
          </div>
        )}
        <div className="mini-paper" />
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------------------------
// The studio preview: a larger, clickable mock of the app
// ---------------------------------------------------------------------------------------------

/** Every part carries `data-role` naming the colour it paints. One delegated handler finds the
 *  innermost part under the pointer, so clicking "the title" edits Text and clicking "the card"
 *  edits Cards. Hovering a part reports it upward; the matching colour row lights up. */
function ThemePreview({ look, hover, selected, onHover, onPick }: {
  look: Look;
  hover: string | null;
  selected: string | null;
  onHover: (token: string | null) => void;
  onPick: (token: string) => void;
}) {
  const dark = isDarkBase(look.base);
  const st = (token: string) => (token === selected ? " sel" : token === hover ? " hov" : "");
  const hit = (token: string) => ({
    "data-role": token,
    title: `${roleInfo(token).label} — ${roleInfo(token).hint}`,
  });
  const roleAt = (target: EventTarget | null): string | null => {
    if (!(target instanceof Element)) return null;
    return target.closest<HTMLElement>("[data-role]")?.dataset.role ?? null;
  };
  return (
    <div className="tp" style={lookStyle(look)} role="img"
         aria-label="Live preview of your theme. Its colours update as you edit them."
         onMouseOver={(e) => { const t = roleAt(e.target); if (t) onHover(t); }}
         onMouseLeave={() => onHover(null)}
         onClick={(e) => { const t = roleAt(e.target); if (t) onPick(t); }}>
      <div className={"tp-rail" + st("--side-0")} {...hit("--side-0")}>
        <div className="tp-brand">
          <span className={"tp-logo" + st("accent")} {...hit("accent")}><SearchGlyph /></span>
          <span>winseek</span>
        </div>
        <div className="tp-nav">
          <span className={"tp-navitem on" + st("accent")} {...hit("accent")}><i />Search</span>
          <span className="tp-navitem"><i />Timeline</span>
          <span className="tp-navitem"><i />Collections</span>
        </div>
        {dark && (
          <div className={"tp-railcard" + st("--side-card-0")} {...hit("--side-card-0")}>
            <span className="tp-rctop"><i className={"tp-rcdot" + st("accent")} {...hit("accent")} />Free space</span>
            <b className="tp-rcval">41 GB free</b>
            <span className="tp-meter"><i className={st("accent")} {...hit("accent")} /></span>
          </div>
        )}
      </div>

      <div className={"tp-main" + st("--bg-0")} {...hit("--bg-0")}>
        <div className={"tp-search" + st("--bg2-0")} {...hit("--bg2-0")}>
          <SearchGlyph />
          <span className={"tp-query" + st("--fg2")} {...hit("--fg2")}>Search apps, files and pictures</span>
          <span className={"tp-filter" + st("--bg3-0")} {...hit("--bg3-0")}>Filters</span>
        </div>

        <div className="tp-grid">
          <div className={"tp-card tp-results" + st("--bg2-0")} {...hit("--bg2-0")}>
            <div className="tp-cardhead">
              <span className={"tp-kicker" + st("--fg3")} {...hit("--fg3")}>Best match</span>
              <span className={"tp-hint" + st("--fg3")} {...hit("--fg3")}>3 results</span>
            </div>
            <div className={"tp-item picked" + st("accent")} {...hit("accent")}>
              <span className="tp-file"><FileGlyph /></span>
              <span className="tp-itemtxt">
                <b className={st("--fg")} {...hit("--fg")}>Invoice 2026.pdf</b>
                <span className={"tp-sub" + st("--fg2")} {...hit("--fg2")}>Documents · 2.4 MB</span>
                <span className={"tp-time" + st("--fg3")} {...hit("--fg3")}>Modified yesterday</span>
              </span>
            </div>
            <div className="tp-item dim">
              <span className="tp-file"><FileGlyph /></span>
              <span className="tp-itemtxt">
                <b className={st("--fg")} {...hit("--fg")}>Q4 budget.xlsx</b>
                <span className={"tp-sub" + st("--fg2")} {...hit("--fg2")}>Spreadsheets · 812 KB</span>
              </span>
            </div>
            <div className="tp-item dim tp-extra">
              <span className="tp-file"><FileGlyph /></span>
              <span className="tp-itemtxt">
                <b className={st("--fg")} {...hit("--fg")}>Meeting notes.md</b>
                <span className={"tp-sub" + st("--fg2")} {...hit("--fg2")}>Documents · 6 KB</span>
              </span>
            </div>
            <div className={"tp-sep" + st("--line")} {...hit("--line")} />
            <div className="tp-row">
              <span className={"tp-btn" + st("accent")} {...hit("accent")}>Open</span>
              <span className={"tp-btn ghost" + st("--bg3-0")} {...hit("--bg3-0")}>Filter</span>
              <span className={"tp-hint" + st("--fg3")} {...hit("--fg3")}>Enter to open</span>
            </div>
          </div>

          <div className="tp-side">
            <div className={"tp-card tp-code" + st("--bg2-0")} {...hit("--bg2-0")}>
              <div className="tp-cardhead">
                <span className={"tp-kicker" + st("--fg3")} {...hit("--fg3")}>Code preview</span>
                <span className={"tp-hint" + st("--fg3")} {...hit("--fg3")}>query.ts</span>
              </div>
              <pre className="tp-pre">
                <span><span className={"tp-tok k" + st("--tok-keyword")} {...hit("--tok-keyword")}>fn</span> <span className={"tp-tok f" + st("--tok-function")} {...hit("--tok-function")}>search</span>(<span className={"tp-tok c" + st("--tok-class")} {...hit("--tok-class")}>Query</span>) {"{"}</span>
                {"\n"}<span>  <span className={"tp-tok s" + st("--tok-string")} {...hit("--tok-string")}>"name"</span>, <span className={"tp-tok n" + st("--tok-number")} {...hit("--tok-number")}>42</span></span>
                {"\n"}<span className={"tp-tok d" + st("--tok-deleted")} {...hit("--tok-deleted")}>− old line</span>
                {"\n"}<span className={"tp-tok i" + st("--tok-inserted")} {...hit("--tok-inserted")}>+ new line</span>
              </pre>
            </div>
            <div className={"tp-doc" + st("--paper")} {...hit("--paper")}>
              <span className="tp-doclabel">Invoice 2026.pdf</span>
              <i /><i /><i /><i /><i />
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------------------------
// The shelf cards and list view
// ---------------------------------------------------------------------------------------------

/** A palette card: miniature, name, optional badge/tag, and (for saved themes) its actions. */
function ShelfCard({ name, tag, look, on, onClick, hint, actions, start }: {
  name: string; tag?: string; look: Look; on?: boolean; onClick: () => void; hint: string;
  actions?: ReactNode; start?: boolean;
}) {
  return (
    <div className={"ct-card" + (on ? " on" : "")}>
      <button type="button" className="ct-face" onClick={onClick} title={hint}
              aria-pressed={on === undefined ? undefined : on}>
        <span className="ct-thumb">
          <Miniature look={look} compact />
          {on && <span className="ct-badge"><CheckIcon /> In use</span>}
          {start && <span className="ct-plus" aria-hidden="true"><PlusIcon /></span>}
        </span>
        <span className="ct-cap">
          <span className="ct-cname">{name}</span>
          {!on && tag && <span className="ct-tag">{tag}</span>}
        </span>
      </button>
      {actions && <div className="ct-cacts">{actions}</div>}
    </div>
  );
}

export function CustomThemesBlock({ customs, activeId, onActivate, onListChange, onError }: {
  customs: CustomTheme[];
  /** The theme setting this window shows right now (the Theme row's value). */
  activeId: ThemeId;
  onActivate: (id: ThemeId) => void;
  onListChange: (list: CustomTheme[]) => void;
  onError: (e: unknown) => void;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [importText, setImportText] = useState("");
  const [importErr, setImportErr] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [shelf, setShelf] = useState<"dark" | "light">(() => {
    const b = activeCustomTheme()?.base ?? currentConcreteTheme() ?? "light";
    return isDarkBase(b) ? "dark" : "light";
  });

  const sources = useMemo<Source[]>(() => [...builtinPalettes().map((p) => ({ ...p, tag: "Built-in" })), ...PRESETS.map((p) => ({ ...p, tag: "Preset" }))], []);

  const refresh = () => onListChange(loadCustomThemes());
  const activate = (rec: CustomTheme) => onActivate(customThemeRef(rec.id));

  /** Save a patch and put this theme on screen, so the whole app repaints live even if another
   *  theme was picked above while the studio was open. */
  const patch = (rec: CustomTheme, p: Partial<CustomTheme>) => {
    upsertCustomTheme({ ...rec, ...p });
    refresh();
    onActivate(customThemeRef(rec.id));
  };

  const startFrom = (src: Source) => {
    const rec = recordFrom(src, uniqueName(src.name, customs));
    upsertCustomTheme(rec);
    refresh();
    activate(rec);
    setEditing(rec.id);
  };

  /** "New theme": start from the palette that's on screen right now. */
  const create = () => {
    const onScreen = activeCustomTheme();
    if (onScreen) return startFrom({ ...savedSource(onScreen), name: onScreen.name });
    const base = currentConcreteTheme() ?? "light";
    const accentNow = normalizeThemeHex(getComputedStyle(document.documentElement).getPropertyValue("--acc").trim());
    const known = sources.find((s) => s.base === base && s.id.startsWith("builtin-"));
    if (known) startFrom({ ...known, name: "My theme", accent: accentNow ?? known.accent });
  };

  const duplicate = (src: CustomTheme) => startFrom({ ...savedSource(src), name: src.name });

  /** Opening the editor puts the theme on screen too, so edits paint the app and preview live. */
  const edit = (rec: CustomTheme) => {
    activate(rec);
    setEditing(rec.id);
  };

  const remove = (rec: CustomTheme) => {
    removeCustomTheme(rec.id);
    refresh();
    if (activeId === customThemeRef(rec.id)) onActivate(rec.base);
    if (editing === rec.id) setEditing(null);
  };

  const exportTheme = (rec: CustomTheme) => {
    navigator.clipboard?.writeText(JSON.stringify(rec, null, 2))
      .then(() => {
        setCopied(rec.id);
        window.setTimeout(() => setCopied((c) => (c === rec.id ? null : c)), 1500);
      })
      .catch(onError);
  };

  const importNow = () => {
    const raw = importText.trim();
    if (!raw) return;
    let parsed: unknown;
    try { parsed = JSON.parse(raw); } catch { setImportErr("That text isn't JSON — use the Copy JSON button on a theme."); return; }
    const rec = sanitizeCustomTheme(parsed);
    if (!rec) { setImportErr("That text isn't a saved winseek theme."); return; }
    const fresh: CustomTheme = { ...rec, id: makeCustomThemeId(), name: uniqueName(rec.name, customs) };
    upsertCustomTheme(fresh);
    refresh();
    setImporting(false); setImportText(""); setImportErr(null);
    activate(fresh);
    setEditing(fresh.id);
  };

  const blockRef = useRef<HTMLDivElement>(null);
  /** Leaving the editor returns to the top of the custom-themes section, not wherever the old
   *  scroll position happened to leave the list. */
  const closeEditor = () => {
    setEditing(null);
    window.requestAnimationFrame(() => blockRef.current?.scrollIntoView({ block: "start" }));
  };

  const editingRec = editing ? customs.find((c) => c.id === editing) ?? null : null;
  const shown = sources.filter((s) => (shelf === "dark") === isDarkBase(s.base));

  return (
    <Grp id="custom-themes" title="Custom themes"
         note="Pick a saved theme to use it in every window. Every change is saved for you.">
      <div className="ct-root" ref={blockRef}>
        {editingRec ? (
          <ThemeEditor key={editingRec.id} rec={editingRec} customs={customs} sources={sources}
                       onPatch={(p) => patch(editingRec, p)} onClose={closeEditor}
                       onDuplicate={() => duplicate(editingRec)} onDelete={() => remove(editingRec)}
                       onExport={() => exportTheme(editingRec)} copied={copied === editingRec.id} />
        ) : (
          <div className="ct-wrap">
            <div className="ct-top">
              <div>
                <h4 className="ct-h">Your themes</h4>
                <p className="ct-sub">Pick one to use it everywhere, or open it to change any color.</p>
              </div>
              <span className="ct-new">
                <button type="button" className="gbtn" onClick={() => { setImporting((v) => !v); setImportErr(null); }}>Import</button>
                <button type="button" className="gbtn pri" onClick={create} title="Start a new theme from the look you're using now">+ New theme</button>
              </span>
            </div>

            {importing && (
              <div className="ct-import">
                <textarea className="ct-paste" rows={3} spellCheck={false} value={importText}
                          placeholder="Paste an exported theme here…" aria-label="Paste an exported theme"
                          onChange={(e) => { setImportText(e.target.value); setImportErr(null); }} />
                <div className="ct-importfoot">
                  <button type="button" className="gbtn pri" disabled={!importText.trim()} onClick={importNow}>Import theme</button>
                  <button type="button" className="ct-linkbtn" onClick={() => { setImporting(false); setImportErr(null); }}>Cancel</button>
                  {importErr && <span className="ct-err" role="alert">{importErr}</span>}
                </div>
              </div>
            )}

            {customs.length === 0 ? (
              <div className="ct-empty">
                <span className="ct-empty-ico"><PaletteIcon /></span>
                <div>
                  <b>No custom themes yet</b>
                  <span>Start from any palette below and we'll make an editable copy for you.</span>
                </div>
              </div>
            ) : (
              <div className="ct-shelf">
                {customs.map((rec) => {
                  const on = activeId === customThemeRef(rec.id);
                  return (
                    <ShelfCard key={rec.id} name={rec.name}
                               look={{ colors: { ...rec.baseColors, ...rec.colors }, accent: rec.accent, base: rec.base }}
                               on={on} onClick={() => activate(rec)} hint={on ? `${rec.name} is in use` : `Use ${rec.name}`}
                               actions={
                                 <span className="ct-cacts">
                                   <button type="button" className="ct-editbtn" onClick={() => edit(rec)}
                                           title={`Edit the colors of ${rec.name}`}>Edit</button>
                                   <button type="button" onClick={() => duplicate(rec)} title={`Make a copy of ${rec.name}`}>Copy</button>
                                   <ConfirmButton label="Delete" confirmLabel="Sure?" title={`Delete ${rec.name}`} onConfirm={() => remove(rec)} />
                                 </span>
                               } />
                  );
                })}
              </div>
            )}

            <div className="ct-start">
              <div className="ct-top">
                <div>
                  <h4 className="ct-h">Start from a palette</h4>
                  <p className="ct-sub">Choose a look you like — we'll make an editable copy.</p>
                </div>
                <div className="seg" role="radiogroup" aria-label="Palette mode">
                  {(["dark", "light"] as const).map((m) => (
                    <button key={m} type="button" role="radio" aria-checked={shelf === m} className={shelf === m ? "on" : ""} onClick={() => setShelf(m)}>
                      {m === "dark" ? "Dark" : "Light"}
                    </button>
                  ))}
                </div>
              </div>
              <div className="ct-shelf ct-shelf-start">
                {shown.map((s) => (
                  <ShelfCard key={s.id} name={s.name} tag={s.tag} look={s} start
                             onClick={() => startFrom(s)} hint={`Make an editable copy of ${s.name}`} />
                ))}
              </div>
            </div>
          </div>
        )}
      </div>
    </Grp>
  );
}

// ---------------------------------------------------------------------------------------------
// The studio editor
// ---------------------------------------------------------------------------------------------

/** The hex field on a colour row: shows the override (or the base as a placeholder), commits as
 *  soon as what's typed is a valid colour, keeps half-typed text until blur. */
function HexField({ label, value, placeholder, onSelect, onCommit }: {
  label: string; value: string; placeholder?: string; onSelect: () => void; onCommit: (hex: string) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = (raw: string) => {
    const norm = normalizeThemeHex(raw);
    if (norm) { setDraft(null); onCommit(norm); return true; }
    return false;
  };
  return (
    <input className="ct-hex" aria-label={label} spellCheck={false} maxLength={7}
           value={draft ?? value} placeholder={placeholder} title={`${label} — type #rrggbb`}
           onFocus={(e) => { onSelect(); e.currentTarget.select(); }}
           onClick={(e) => e.stopPropagation()}
           onChange={(e) => { if (!commit(e.target.value)) setDraft(e.target.value); }}
           onBlur={() => setDraft(null)}
           onKeyDown={(e) => { if (e.key === "Enter" && !commit(e.currentTarget.value)) setDraft(null); }} />
  );
}

/** One editable colour: swatch (opens the picker), plain name + what it paints, quiet hex field,
 *  reset. Hovering it reports upward so the matching part of the preview lights up. */
function ColorRow({ token, value, hexValue, placeholder, baseValue, changed, onSet, selected, hovered, onSelect, onHover }: {
  token: string; value: string; hexValue: string; placeholder?: string; baseValue: string;
  changed: boolean; onSet: (hex: string | null) => void; selected: boolean; hovered: boolean;
  onSelect: () => void; onHover: (on: boolean) => void;
}) {
  const info = roleInfo(token);
  const cur = normalizeThemeHex(value) ?? "#888888";
  return (
    <div className={"ct-row" + (selected ? " sel" : "") + (hovered && !selected ? " hov" : "")} data-token={token}
         onClick={onSelect} onMouseEnter={() => onHover(true)} onMouseLeave={() => onHover(false)}>
      <label className="ct-sw" style={{ background: cur }} title={`Pick ${info.label.toLowerCase()} color`}>
        <input type="color" value={cur} aria-label={`${info.label} color`} onFocus={onSelect} onChange={(e) => onSet(e.target.value)} />
      </label>
      <span className="ct-rowtxt">
        <span className="ct-rowname">
          {info.label}
          {changed && <i className="ct-changed" title="Changed from the starting palette" />}
        </span>
        <span className="ct-rowhint">{info.hint}</span>
      </span>
      <HexField label={`${info.label} hex color`} value={hexValue} placeholder={placeholder}
                onSelect={onSelect} onCommit={(h) => onSet(h)} />
      <button type="button" className="ct-reset" disabled={!changed} aria-label={`Reset ${info.label.toLowerCase()}`}
              title={changed ? `Reset to ${baseValue}` : "Using the starting color"}
              onClick={(e) => { e.stopPropagation(); onSet(null); }}><ResetIcon /></button>
    </div>
  );
}

function ThemeEditor({ rec, customs, sources, onPatch, onClose, onDuplicate, onDelete, onExport, copied }: {
  rec: CustomTheme;
  customs: CustomTheme[];
  sources: Source[];
  onPatch: (p: Partial<CustomTheme>) => void;
  onClose: () => void;
  onDuplicate: () => void;
  onDelete: () => void;
  onExport: () => void;
  copied: boolean;
}) {
  const dark = isDarkBase(rec.base);
  const roles = rolesFor(rec.base);
  const byToken = new Map(roles.map((r) => [r.token, r]));
  const pickRoles = (tokens: readonly string[]) => tokens.map((t) => byToken.get(t)).filter((r): r is ThemeRole => !!r);
  const coreRoles = pickRoles(CORE_TOKENS);
  const detailRoles = pickRoles(DETAIL_TOKENS);
  const codeRoles = roles.filter((r) => r.group === "code");
  const extraCount = detailRoles.length + codeRoles.length;

  const [selected, setSelected] = useState<string | null>(null);
  const [hover, setHover] = useState<string | null>(null);
  const [more, setMore] = useState(false);
  const [code, setCode] = useState(false);
  const [loader, setLoader] = useState(false);
  /** One-step undo for the two bulk actions (starting from a palette, resetting every colour). */
  const [undo, setUndo] = useState<{ text: string; strong?: string; before: Partial<CustomTheme> } | null>(null);
  const [shelf, setShelf] = useState<"dark" | "light">(dark ? "dark" : "light");
  const listRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<HTMLDivElement>(null);

  // Opening the studio (or switching to another theme while in it) starts at its top, so the name,
  // live preview and first colour rows are what the user sees first.
  useEffect(() => { editorRef.current?.scrollIntoView({ block: "start" }); }, []);

  // Bring a colour row into view when its part of the preview is clicked — after "More colors"
  // has had a chance to render (the state change runs first, this effect follows).
  useEffect(() => {
    if (!selected) return;
    const raf = window.requestAnimationFrame(() => {
      const el = listRef.current?.querySelector<HTMLElement>(`[data-token="${selected}"]`);
      el?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(raf);
  }, [selected, more, code]);

  const setColor = (token: string, hex: string | null) => {
    const baseHex = rec.baseColors[token];
    const colors = { ...rec.colors };
    if (!hex || (baseHex && hex === baseHex)) delete colors[token];
    else colors[token] = hex;
    onPatch({ colors });
  };

  const setAccent = (hex: string | null) => onPatch({ accent: hex ?? rec.baseAccent });

  /** Clicking a part of the preview selects its colour; hidden roles open their section first. */
  const selectRole = (token: string) => {
    setSelected(token);
    if (token === "accent" || coreRoles.some((r) => r.token === token)) return;
    setMore(true);
    if (token.startsWith("--tok-")) setCode(true);
  };

  const modified = rec.accent !== rec.baseAccent
    || roles.some((r) => rec.colors[r.token] && rec.colors[r.token] !== rec.baseColors[r.token]);

  const snapshot = (): Partial<CustomTheme> => ({
    base: rec.base, accent: rec.accent, baseAccent: rec.baseAccent, colors: rec.colors, baseColors: rec.baseColors,
  });

  const resetAll = () => {
    setUndo({ text: "Colors reset to the starting palette", before: snapshot() });
    onPatch({ colors: { ...rec.baseColors }, accent: rec.baseAccent });
  };

  const loadPalette = (s: Source) => {
    setUndo({ text: "Started from", strong: s.name, before: snapshot() });
    const colors: Record<string, string> = {};
    for (const r of rolesFor(s.base)) { const v = s.colors[r.token]; if (v) colors[r.token] = v; }
    onPatch({ base: s.base, accent: s.accent, baseAccent: s.accent, colors, baseColors: { ...colors } });
    setShelf(isDarkBase(s.base) ? "dark" : "light");
    setLoader(false);
    if (selected && selected !== "accent" && !rolesFor(s.base).some((r) => r.token === selected)) setSelected(null);
  };

  const renderRole = (role: ThemeRole) => {
    const baseHex = rec.baseColors[role.token] ?? "#888888";
    const override = rec.colors[role.token];
    const value = override ?? baseHex;
    const changed = !!override && override !== baseHex;
    return (
      <ColorRow key={role.token} token={role.token} value={value} hexValue={override ?? ""}
                placeholder={baseHex} baseValue={baseHex} changed={changed}
                onSet={(hex) => setColor(role.token, hex)}
                selected={selected === role.token} hovered={hover === role.token}
                onSelect={() => setSelected(role.token)}
                onHover={(on) => setHover((cur) => (on ? role.token : cur === role.token ? null : cur))} />
    );
  };

  const look: Look = { colors: { ...rec.baseColors, ...rec.colors }, accent: rec.accent, base: rec.base };
  const others = sources.concat(customs.filter((c) => c.id !== rec.id).map(savedSource))
    .filter((s) => (shelf === "dark") === isDarkBase(s.base));

  const shownToken = hover ?? selected;
  const shownInfo = shownToken ? roleInfo(shownToken) : null;
  const shownHex = shownToken
    ? (shownToken === "accent" ? rec.accent : rec.colors[shownToken] ?? rec.baseColors[shownToken])
    : null;

  return (
    <div className="ct-editor" ref={editorRef}>
      <div className="ct-ehead">
        <button type="button" className="ct-back" onClick={onClose}><BackIcon />Themes</button>
        <input className="ct-nameinput" value={rec.name} maxLength={40} aria-label="Theme name"
               placeholder="Name your theme" title="Theme name"
               onChange={(e) => onPatch({ name: e.target.value })}
               onBlur={(e) => { if (!e.target.value.trim()) onPatch({ name: "Custom theme" }); }} />
        <div className="ct-eacts">
          {modified && (
            <button type="button" className="ct-ghost" onClick={resetAll}
                    title="Reset every color to the starting palette">Reset colors</button>
          )}
          <button type="button" className="gbtn pri" onClick={onClose}>Done</button>
        </div>
      </div>

      <div className="ct-cols">
        <div className="ct-pvcol">
          <ThemePreview look={look} hover={hover} selected={selected} onHover={setHover} onPick={selectRole} />
          <p className="ct-pvcap">
            <span className="ct-pvcap-dot" style={{ background: shownHex ?? rec.accent }} />
            {shownInfo
              ? <span><b>{shownInfo.label}</b> — {shownInfo.hint}</span>
              : <span>Click any part of the preview to change its color.</span>}
          </p>
        </div>

        <div className="ct-panel" ref={listRef}>
          <div className="ct-phead">
            <div>
              <h4>Colors</h4>
              <p>Changes apply instantly and save automatically.</p>
            </div>
            <button type="button" className="ct-palbtn" aria-expanded={loader}
                    onClick={() => setLoader((v) => !v)}>{loader ? "Close" : "Start from…"}</button>
          </div>

          {undo && (
            <div className="ct-loaded">
              <span>{undo.text}{undo.strong && <> <b>{undo.strong}</b></>}</span>
              <button type="button" className="ct-link" onClick={() => { onPatch(undo.before); setUndo(null); }}>Undo</button>
            </div>
          )}

          {loader && (
            <div className="ct-loader">
              <div className="ct-loaderhead">
                <span>Start over from a palette</span>
                <div className="seg" role="radiogroup" aria-label="Palette mode">
                  {(["dark", "light"] as const).map((m) => (
                    <button key={m} type="button" role="radio" aria-checked={shelf === m} className={shelf === m ? "on" : ""} onClick={() => setShelf(m)}>
                      {m === "dark" ? "Dark" : "Light"}
                    </button>
                  ))}
                </div>
              </div>
              <div className="ct-chips">
                {others.map((s) => (
                  <button key={s.id} type="button" className="ct-chip" onClick={() => loadPalette(s)} title={`Replace every color with ${s.name}`}>
                    <span className="ct-strip" aria-hidden="true">
                      {["--bg-0", "--bg2-0", "--bg3-0", "--fg"].map((t) => <i key={t} style={{ background: s.colors[t] ?? "transparent" }} />)}
                      <i style={{ background: s.accent }} />
                    </span>
                    <span>{s.name}</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="ct-seclabel">Main colors</div>
          <div className="ct-core">
            <ColorRow token="accent" value={rec.accent} hexValue={rec.accent} placeholder={rec.baseAccent}
                      baseValue={rec.baseAccent} changed={rec.accent !== rec.baseAccent} onSet={setAccent}
                      selected={selected === "accent"} hovered={hover === "accent"}
                      onSelect={() => setSelected("accent")}
                      onHover={(on) => setHover((cur) => (on ? "accent" : cur === "accent" ? null : cur))} />
            {coreRoles.map(renderRole)}
          </div>

          <button type="button" className="ct-more" aria-expanded={more} aria-controls={more ? "ct-morebody" : undefined}
                  onClick={() => setMore((v) => !v)}>
            <span className="ct-more-ico"><SlidersIcon /></span>
            <span className="ct-more-txt">
              <b>{more ? "Hide extra colors" : "More colors"}</b>
              <small>Sidebar details, documents and code</small>
            </span>
            <span className="ct-more-count">{extraCount}</span>
            <ChevronIcon />
          </button>

          {more && (
            <div className="ct-morebody" id="ct-morebody">
              <div className="ct-seclabel">Surfaces &amp; details</div>
              {detailRoles.map(renderRole)}
              <button type="button" className="ct-codetoggle" aria-expanded={code} onClick={() => setCode((v) => !v)}>
                <span className="ct-codedots" aria-hidden="true">
                  {["--tok-keyword", "--tok-string", "--tok-number", "--tok-function"].map((t) => (
                    <i key={t} style={{ background: rec.colors[t] ?? rec.baseColors[t] ?? "var(--fg3)" }} />
                  ))}
                </span>
                <b>Code colors</b>
                <small>{code ? "Hide" : `${codeRoles.length} syntax colors`}</small>
                <ChevronIcon />
              </button>
              {code && <div className="ct-coderows">{codeRoles.map(renderRole)}</div>}
            </div>
          )}

          <div className="ct-pfoot">
            <button type="button" className="ct-linkbtn" onClick={onDuplicate} title="Make a copy of this theme">Duplicate</button>
            <button type="button" className="ct-linkbtn" onClick={onExport}
                    title="Copy this theme as text you can share or import">{copied ? "Copied" : "Copy JSON"}</button>
            <span className="ct-pfoot-sp" />
            <ConfirmButton label="Delete theme" confirmLabel="Click again to delete" title="Delete this theme" onConfirm={onDelete} />
          </div>
        </div>
      </div>
    </div>
  );
}
