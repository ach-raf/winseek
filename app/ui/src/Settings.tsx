import { useCallback, useEffect, useMemo, useRef, useState, type ComponentType, type KeyboardEvent, type ReactNode } from "react";
import type { AgentConfig, AgentLogEntry, AgentPathState, Backend, Catalog, DictProgress, Hotkeys, IgnoreList, IndexHours, LaunchCfg, LaunchCounts, McpPath, ModelGroup, Profile, SourceCfg, SourceRow, StatusModels, StatusReranker, Tier1Status, UpdateCheck, UpdateProgress } from "./types";
import { cleanPath, useSessionState, useStoredValue, type Models } from "./hooks";
import { importNote, refinerView, rowAction, type RowAction } from "./modelRows";
import { argsPreview, pathNote, snippets } from "./agentLogic";
import { Bar, IndexRow, Models as ModelsPane, Names, ParseCacheRow, RebuildRow, StatusMeaning, useStatusPage } from "./Status";
import { errText, formatDate, formatDuration, formatPages, formatRate, formatSize } from "./format";
import { fileName } from "./reasonText";
import { eventToCombo } from "./hotkeyLogic";
import { Folders } from "./Setup";
import { pausedText, statusVerdict, waitingText } from "./statusVerdict";
import { indexHoursText, parseTimeText, timeText } from "./indexHours";
import { trapKey } from "./trap";
import { matches } from "./keymap";
import { SECTION_LABELS, searchSettings, type SettingEntry, type SettingsSection } from "./settingsNav";
import { ACCENTS, applyAccent, isHexAccent, loadAccent, saveAccent } from "./accent";
import { OPACITY_MAX, OPACITY_MIN, applyOpacity, loadOpacity, saveOpacity } from "./transparency";
import { customThemeRef, loadCustomThemes, loadTheme, saveTheme, THEMES, type CustomTheme, type ThemeId } from "./theme";
import { applyThemeChoice } from "./themeChoice";
import { CustomThemesBlock } from "./CustomThemes";
import type { ViewMode } from "./viewMode";
import { withField, type Behavior, type BehaviorField, type BehaviorPreset, type BehaviorState } from "./windowBehavior";
import { Grp, Row, Seg, Switch, XIcon } from "./settingsUi";
import { ConfirmButton, useConfirm } from "./Confirm";
import { IBook, IChevL, ICmd, IContrast, IFolderStroke, IGear, IGrid, IKeyboard, IPulse, ISearch, ISparkle } from "./icons";

const fmt = (n: number) => n.toLocaleString("en-US");
const lc = (s: string) => s.toLowerCase();

/** Split pasted text into names: commas, semicolons and new lines separate entries. */
function parseNames(text: string): string[] {
  return text.split(/[,;\r\n]+/).map((s) => s.trim().replace(/^"(.*)"$/, "$1").replace(/^[\\/]+|[\\/]+$/g, "")).filter(Boolean);
}

/** Skipped names shown before "Show all". */
const IG_PEEK = 28;

function IgnoredNames({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [ig, setIg] = useState<IgnoreList | null>(null);
  const [filter, setFilter] = useState("");
  const [text, setText] = useState("");
  const [bad, setBad] = useState<string | null>(null);
  const [more, setMore] = useSessionState("settings.ignoredAll", false); // the full list opens on request (it never scrolls inside the card): the choice survives leaving the section, but a restart collapses it again so no huge remembered list greets every launch
  useEffect(() => { backend.tier1GetIgnore().then(setIg).catch(onError); }, [backend, onError]);

  const save = useCallback((list: string[] | null) => { backend.tier1SetIgnore(list).then(setIg).catch(onError); }, [backend, onError]);
  const defaults = useMemo(() => new Set((ig?.defaults ?? []).map(lc)), [ig]);
  const isDefault = !!ig && ig.list.length === ig.defaults.length && ig.list.every((n) => defaults.has(lc(n)));
  const shown = useMemo(() => {
    const f = lc(filter.trim());
    return (ig?.list ?? []).filter((n) => !f || lc(n).includes(f));
  }, [ig, filter]);
  const removedDefaults = ig ? ig.defaults.filter((d) => !ig.list.some((n) => lc(n) === lc(d))).length : 0;

  const add = () => {
    if (!ig) return;
    const names = parseNames(text);
    if (!names.length) return;
    if (names.some((n) => /[\\/]/.test(n))) { setBad("Enter a folder or file name like \"out\", not a path."); return; }
    setBad(null);
    setText("");
    const have = new Set(ig.list.map(lc));
    const fresh = names.filter((n) => !have.has(lc(n)));
    if (fresh.length) save([...fresh, ...ig.list]);
  };
  const remove = (n: string) => ig && save(ig.list.filter((x) => x !== n));

  return (
    <Grp id="ignored" title="Skipped names" note={<>Skipped anywhere inside your folders. <code>*</code> and <code>?</code> are wildcards. Name search still finds them.</>}>
      <div className="grow addrow">
        <input className="gin" value={text} onChange={(e) => { setText(e.target.value); setBad(null); }} placeholder="Add names, e.g. Raw*, scratch" aria-label="Add ignored names"
               spellCheck={false} autoComplete="off"
               onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); e.stopPropagation(); add(); } }} />
        <button className="gbtn" onClick={add} disabled={!text.trim() || !ig}>Add</button>
      </div>
      {bad && <div className="grow"><span className="fr-error" role="alert">{bad}</span></div>}
      <div className="grow addrow">
        <input className="gin sm" value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter" aria-label="Filter ignored names"
               spellCheck={false} autoComplete="off" />
        <span className="nums">
          {ig ? `${fmt(ig.list.length)} name${ig.list.length === 1 ? "" : "s"}` : "Loading…"}
          {ig && (isDefault ? " · defaults" : removedDefaults ? ` · ${fmt(removedDefaults)} default${removedDefaults === 1 ? "" : "s"} removed` : "")}
        </span>
        <button className="gbtn" onClick={() => save(null)} disabled={!ig || isDefault}>Reset to defaults</button>
      </div>
      <div className="grow stack">
        <ul className="ig-list" aria-label="Ignored names">
          {(more || filter.trim() ? shown : shown.slice(0, IG_PEEK)).map((n) => (
            <li key={n} className={defaults.has(lc(n)) ? "" : "custom"} title={defaults.has(lc(n)) ? n : `${n} (added by you)`}>
              <span>{n}</span>
              <button className="ig-x" onClick={() => remove(n)} aria-label={`Stop ignoring ${n}`} title="Remove"><XIcon size={10} /></button>
            </li>
          ))}
          {ig && shown.length === 0 && <li className="none">{ig.list.length ? "No name matches the filter" : "Nothing is ignored"}</li>}
          {!filter.trim() && shown.length > IG_PEEK && (
            <li className="none">
              <button className="ig-more" onClick={() => setMore(!more)}>{more ? "Show fewer" : `Show all ${fmt(shown.length)}`}</button>
            </li>
          )}
        </ul>
      </div>
    </Grp>
  );
}

/** Folders the user told winseek to never index (the scopes' exclude list): their already-indexed
 *  files are forgotten at once and the subtree never turns up in search. Any folder row in the
 *  results offers the same via "Never index this folder". Reversible — removing hands the folder
 *  back to the crawler. */
function ExcludedFolders({ t1, onExcluded }: { t1: Tier1Status | null; onExcluded: (list: string[], msg: string) => void }) {
  const [text, setText] = useState("");
  const [bad, setBad] = useState<string | null>(null);
  const exclude = t1?.exclude ?? [];
  const add = () => {
    const p = cleanPath(text);
    if (!p) return;
    if ((t1?.include ?? []).some((x) => x.toLowerCase() === p.toLowerCase())) { setBad("That is an indexed folder — uncheck it in Folders above instead."); return; }
    if (exclude.some((x) => x.toLowerCase() === p.toLowerCase())) { setBad("Already skipped."); return; }
    setBad(null);
    setText("");
    onExcluded([...exclude, p], "Skipped —");
  };
  const remove = (p: string) => onExcluded(exclude.filter((x) => x !== p), "Indexing again — the crawler picks it up");
  return (
    <Grp id="excluded" title={`Skipped folders${exclude.length > 0 ? ` · ${exclude.length}` : ""}`}
         note={<>winseek stops reading these folders for search by meaning — their files drop out of the meaning results at once. Name search still finds them. The same works anywhere: right-click a folder in the results and pick “Never index this folder”.</>}>
      <div className="grow addrow">
        <input className="gin" value={text} onChange={(e) => { setText(e.target.value); setBad(null); }} placeholder="Add a folder to skip, e.g. C:\Users\you\Documents\Sports Interactive" aria-label="Add a skipped folder"
               spellCheck={false} autoComplete="off"
               onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); e.stopPropagation(); add(); } }} />
        <button className="gbtn" onClick={add} disabled={!text.trim()}>Add</button>
      </div>
      {bad && <div className="grow"><span className="fr-error" role="alert">{bad}</span></div>}
      {exclude.length > 0 ? (
        <div className="glist">
          {exclude.map((p) => (
            <div className="grow prow" key={p}>
              <span className="fpath" title={p}><span>{p}</span></span>
              <button className="fl-rm" onClick={() => remove(p)} aria-label={`Index ${p} again`} title="Remove: the folder is indexed again (the crawler picks it up)">
                <XIcon />
              </button>
            </div>
          ))}
        </div>
      ) : (
        <div className="grow none">Nothing is skipped</div>
      )}
    </Grp>
  );
}

function CodeToggle({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => { backend.tier1GetIndexCode().then(setOn).catch(onError); }, [backend, onError]);
  const change = (v: boolean) => {
    setOn(v);
    backend.tier1SetIndexCode(v).then(setOn).catch((e) => { setOn(!v); onError(e); });
  };
  return (
    <Grp title="Source code">
      <Row id="code" title="Index source code" desc="Search inside code files by what they say. Files ignored by .gitignore are left out. Search them with the code: prefix, e.g. code: parse config; they never show up in other searches.">
        <Switch checked={!!on} disabled={on === null} onChange={change} label="Index source code" />
      </Row>
    </Grp>
  );
}

/** "Index only at set hours": files are read only between the two times; search works all day.
 *  What changed meanwhile is picked up when the hours begin, and the times are kept while off. */
function IndexHoursToggle({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [hours, setHours] = useState<IndexHours | null>(null);
  useEffect(() => { backend.getIndexHours().then(setHours).catch(onError); }, [backend, onError]);
  const save = (next: IndexHours) => {
    const before = hours;
    setHours(next);
    backend.setIndexHours(next).then(setHours).catch((e) => { setHours(before); onError(e); });
  };
  const h = hours ?? { on: false, start: 60, end: 420 };
  const range = h.start === h.end ? "at any time"
    : h.start < h.end ? `between ${timeText(h.start)} and ${timeText(h.end)}`
    : `overnight, between ${timeText(h.start)} and ${timeText(h.end)}`;
  return (
    <Grp title="Indexing hours">
      <Row id="index-hours" title="Index only at set hours"
           desc={h.on
             ? `Files are read ${range}. What changed meanwhile is picked up when they begin. Search works all day.`
             : "Files are read only between the times you set, and what changed meanwhile is picked up when they begin. Search works all day."}>
        <Switch checked={h.on} disabled={hours === null} onChange={(on) => save({ ...h, on })} label="Index only at set hours" />
      </Row>
      <Row id="index-hours-times" title="From and to"
           desc={`${indexHoursText(h)}. The same start and end mean all day; an end earlier than the start runs overnight.`}>
        <span className="gbtns">
          <input type="time" className="gin sm" value={timeText(h.start)} disabled={hours === null} aria-label="Indexing starts at"
                 onChange={(e) => { const m = parseTimeText(e.target.value); if (m !== null) save({ ...h, start: m }); }} />
          <span>to</span>
          <input type="time" className="gin sm" value={timeText(h.end)} disabled={hours === null} aria-label="Indexing ends at"
                 onChange={(e) => { const m = parseTimeText(e.target.value); if (m !== null) save({ ...h, end: m }); }} />
        </span>
      </Row>
    </Grp>
  );
}

function AutostartRow({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => { backend.autostartGet().then(setOn).catch(onError); }, [backend, onError]);
  const change = (v: boolean) => {
    setOn(v);
    backend.autostartSet(v).then(setOn).catch((e) => { setOn(!v); onError(e); });
  };
  return (
    <Row id="autostart" title="Start with Windows" desc="Starts in the tray when you sign in, so the shortcut works right away">
      <Switch checked={!!on} disabled={on === null} onChange={change} label="Start with Windows" />
    </Row>
  );
}

/** Manual update check. Nothing is ever looked at on its own: the button asks GitHub for the
 *  public release list, and a newer release is only an offer — the installer downloads and runs
 *  only when the user says so ("Not now" leaves the build exactly as it is). */
function UpdatesRow({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [state, setState] = useState<UpdateCheck | null>(null);
  const [at, setAt] = useState<number | null>(null);
  const [busy, setBusy] = useState<"check" | "install" | null>(null);
  const [prog, setProg] = useState<UpdateProgress | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [declined, setDeclined] = useState(false);
  useEffect(() => {
    let off: (() => void) | undefined, dead = false;
    backend.onUpdateProgress(setProg).then((f) => (dead ? f() : (off = f)));
    return () => { dead = true; off?.(); };
  }, [backend]);
  const runCheck = () => {
    setBusy("check"); setErr(null); setProg(null); setDeclined(false);
    backend.updatesCheck()
      .then((r) => { setState(r); setAt(Date.now()); })
      .catch((e) => { setErr(errText(e)); onError(e); })
      .finally(() => setBusy(null));
  };
  const install = (v: string) => {
    setBusy("install"); setErr(null);
    // On success winseek exits so the installer can replace it; the promise never settles.
    backend.updatesInstall(v).catch((e) => { setErr(errText(e)); onError(e); setBusy(null); setProg(null); });
  };
  const u = state?.update ?? null;
  const pct = prog?.phase === "download" && prog.total > 0
    ? Math.min(100, Math.round((prog.got / prog.total) * 100)) : null;
  const label = busy !== "install" ? `Download and install (${formatSize(u?.bytes ?? 0)})`
    : prog?.phase === "verify" ? "Verifying…"
    : prog?.phase === "launch" ? "Starting…"
    : pct !== null ? `Downloading… ${pct}%` : "Downloading…";
  const note = err ? `Could not update: ${err}`
    : busy === "check" ? "Asking GitHub for the newest release…"
    : u ? declined
      ? `${u.version} is available. Nothing was downloaded — winseek ${state?.current} stays as it is.`
      : u.installable
        ? `${u.version} is available — you have ${state?.current}.`
        : `${u.version} is available — you have ${state?.current}; the release has no installer, so its page is the way in.`
    : state ? `You are on the newest version, ${state.current}${at ? ` (checked ${formatDate(at)})` : ""}.`
    : "Nothing is checked on its own.";
  return (
    <Row id="updates" title="Check for updates" desc={note}>
      {u && !declined && u.installable ? (
        <span className="gbtns">
          <button className="gbtn" disabled={busy !== null} onClick={() => install(u.version)}>{label}</button>
          <button className="gbtn" disabled={busy !== null} onClick={() => { setDeclined(true); setErr(null); }}>Not now</button>
        </span>
      ) : (
        <span className="gbtns">
          {u && <button className="gbtn" onClick={() => backend.openExternal(u.page).catch(onError)}>Release notes</button>}
          <button className="gbtn" disabled={busy !== null} onClick={runCheck}>{busy === "check" ? "Checking…" : "Check for updates"}</button>
        </span>
      )}
    </Row>
  );
}

/** The app's own version (Settings › General). Hidden in the browser mock, which has no package info. */
function VersionRow({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [v, setV] = useState<string | null>(null);
  useEffect(() => { backend.appVersion().then(setV).catch(onError); }, [backend, onError]);
  if (!v) return null;
  return <Row id="version" title="Version" desc={`winseek for Windows ${v}`} hint={`winseek v${v}`}><span className="val">{v}</span></Row>;
}

/** Accent colour swatches (Settings › Appearance). Applies at once and is remembered; the other
 *  window follows through the storage event (main.tsx). A custom theme that is on shows its own
 *  colour as an extra swatch — picking a preset hands the accent back to the user. */
function AccentRow() {
  const [cur, setCur] = useState<string>(() => loadAccent());
  const change = (next: string) => {
    setCur(next);
    applyAccent(next);
    saveAccent(next);
  };
  const hex = isHexAccent(cur) ? cur : null;
  return (
    <Row id="accent" title="Accent colour" desc="The highlight colour across winseek.">
      <div className="acc-swatches" role="radiogroup" aria-label="Accent colour">
        {ACCENTS.map((a) => (
          <button key={a.id} role="radio" aria-checked={cur === a.id} aria-label={a.label}
                  title={a.label} className={"acc-sw" + (cur === a.id ? " on" : "")}
                  style={{ background: a.hex }} onClick={() => change(a.id)} />
        ))}
        {hex && (
          <button role="radio" aria-checked aria-label="The theme's own colour" title="The theme's own colour"
                  className="acc-sw on" style={{ background: hex }} onClick={() => change(hex)} />
        )}
      </div>
    </Row>
  );
}

/** Window transparency slider (Settings › Appearance). Applies at once and is remembered; the
 *  other window follows through the storage event (main.tsx). 40% floor keeps text readable. */
function TransparencyRow() {
  const [pct, setPct] = useState<number>(() => loadOpacity());
  const change = (next: number) => {
    setPct(next);
    applyOpacity(next);
    saveOpacity(next);
  };
  return (
    <Row id="transparency" title="Window transparency" desc="How much of the desktop shows through winseek's windows.">
      <div className="op-row">
        <input type="range" min={OPACITY_MIN} max={OPACITY_MAX} step={5} value={pct} aria-label="Window transparency"
               onChange={(e) => change(Number(e.target.value))} />
        <span className="op-val">{pct}%</span>
      </div>
    </Row>
  );
}

/** Everything Appearance (Settings › Appearance): the Theme row — built-in palettes plus every
 *  saved custom theme — the accent swatches, the transparency slider, and the custom-theme
 *  editor below. The theme choice lives here so the Seg pills and the custom list can never
 *  disagree about what is on. Applies at once and is remembered; the other window follows
 *  through the storage events (main.tsx and this block's own listener). */
function AppearanceBlock({ onError }: { onError: (e: unknown) => void }) {
  const [themeId, setThemeId] = useState<ThemeId>(() => loadTheme());
  const [customs, setCustoms] = useState<CustomTheme[]>(() => loadCustomThemes());
  const change = (next: ThemeId) => {
    setThemeId(next);
    applyThemeChoice(next); // paints the palette; a custom theme also brings its own accent
    saveTheme(next);
  };
  // A theme renamed, recoloured or deleted in the other window: follow it here too.
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === "winseek.customThemes") setCustoms(loadCustomThemes());
      if (e.key === "winseek.theme") setThemeId(loadTheme());
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);
  // The Theme row lists the built-ins, plus whichever custom theme is in use so its pill shows as
  // selected. Saved custom themes live in their own shelf below instead of crowding this row.
  const activeCustom = customs.find((c) => customThemeRef(c.id) === themeId) ?? null;
  return (
    <>
      <Grp title="Appearance">
        <Row id="theme" title="Theme" desc="Pick a built-in palette. Your own themes are below.">
          <Seg value={themeId}
               options={[...THEMES, ...(activeCustom ? [{ id: customThemeRef(activeCustom.id), label: activeCustom.name }] : [])]}
               onChange={change} label="Theme" className="multi" />
        </Row>
        {activeCustom ? (
          <Row id="accent" title="Accent colour"
               desc={`Comes from “${activeCustom.name}”. Edit that theme below to change it.`}>
            <div className="acc-swatches">
              <span className="val" aria-label={`Theme accent ${activeCustom.accent}`}>{activeCustom.accent}</span>
              <span className="acc-sw on" style={{ background: activeCustom.accent }} aria-hidden="true" />
            </div>
          </Row>
        ) : (
          <AccentRow />
        )}
        <TransparencyRow />
      </Grp>
      <CustomThemesBlock customs={customs} activeId={themeId} onActivate={change}
                         onListChange={setCustoms} onError={onError} />
    </>
  );
}

const PROFILES: { id: Profile; label: string; blurb: string }[] = [
  { id: "low", label: "Light", blurb: "Least graphics memory. Slower on images and documents." },
  { id: "balanced", label: "Balanced", blurb: "Search runs on the processor; image and document models use the graphics card only while they work." },
  { id: "fast", label: "Fast", blurb: "Keeps models loaded while the app is open. Uses the most graphics memory." },
];

function Performance({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [p, setP] = useState<Profile | null>(null);
  const [proc, setProc] = useState<boolean | null>(null);
  useEffect(() => { backend.getProfile().then(setP).catch(onError); }, [backend, onError]);
  useEffect(() => { backend.getProcessorOnly().then(setProc).catch(onError); }, [backend, onError]);
  const change = (v: Profile) => {
    const before = p;
    setP(v);
    backend.setProfile(v).then(setP).catch((e) => { setP(before); onError(e); });
  };
  const changeProc = (on: boolean) => {
    const before = proc;
    setProc(on);
    backend.setProcessorOnly(on).then(setProc).catch((e) => { setProc(before); onError(e); });
  };
  const shown = p ?? "balanced";
  return (
    <Grp title="Performance" note="Applies to search by meaning: where the models run and how long they stay loaded. Name search is not affected.">
      <Row id="profile" title="Background work" desc={PROFILES.find((x) => x.id === shown)?.blurb}>
        <Seg value={shown} options={PROFILES} onChange={change} disabled={p === null} label="Performance profile" />
      </Row>
      <Row id="processor-only" title="Run on the processor" desc="Embeds images and documents on the processor only, never the graphics card. Slower, but avoids graphics-driver problems.">
        <Switch checked={proc ?? false} disabled={proc === null} onChange={changeProc} label="Run on the processor" />
      </Row>
    </Grp>
  );
}

const VIEW_OPTIONS: { id: ViewMode; label: string }[] = [
  { id: "compact", label: "Popup" },
  { id: "full", label: "Full window" },
  { id: "fullscreen", label: "Full screen" },
];
const PRESET_OPTIONS: { id: BehaviorPreset; label: string }[] = [
  { id: "popup", label: "Popup" },
  { id: "normal", label: "Normal window" },
];
const PRESET_DESC: Record<BehaviorPreset, string> = {
  popup: "A floating Spotlight box: stays on top, has no taskbar button, and hides when you click another app. Win+Arrow can still snap or fill the screen — winseek then switches to the full layout.",
  normal: "A regular Windows window: stays open when you click another app, gets a taskbar button, snaps with Win+Arrow and remembers its size and place.",
};

/** General › Window: the Popup vs Normal window preset, what the shortcut opens, and the
 *  individual behavior switches underneath (changing any switch makes it a custom mix). */
function WindowBehavior({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [st, setSt] = useState<BehaviorState | null>(null);
  const [defView, setDefView] = useState<ViewMode | null>(null);
  useEffect(() => {
    let off: (() => void) | undefined, dead = false;
    backend.behaviorGet().then((s) => { if (!dead) setSt(s); }).catch(onError);
    backend.onBehaviorChanged((s) => setSt(s)).then((u) => (dead ? u() : (off = u)));
    backend.viewGet().then((s) => { if (!dead) setDefView(s.default_view); }).catch(onError);
    return () => { dead = true; off?.(); };
  }, [backend, onError]);
  const b = st?.behavior;
  const save = (next: Behavior) => {
    const before = st;
    if (st) setSt({ ...st, behavior: next, preset: null });
    backend.behaviorSet(next).then(setSt).catch((e) => { setSt(before); onError(e); });
  };
  const pick = (preset: BehaviorPreset) => {
    if (!st) return;
    save({ ...st.presets[preset] });
  };
  const toggle = (field: BehaviorField) => (v: boolean) => {
    if (b) save(withField(b, field, v));
  };
  const pickDefault = (m: ViewMode) => {
    const before = defView;
    setDefView(m);
    backend.viewSetDefault(m).then((s) => setDefView(s.default_view)).catch((e) => { setDefView(before); onError(e); });
  };
  const closeToTray = b?.close_to_tray ?? true;
  return (
    <>
      <Row id="behavior" title="Behavior" desc={st?.preset ? PRESET_DESC[st.preset] : "A custom mix of the switches below."}>
        <Seg value={st?.preset ?? null} options={PRESET_OPTIONS} onChange={pick} disabled={!st} label="Window behavior" />
      </Row>
      <Row id="view" title="Open as" desc="What the shortcut opens. F11 cycles Popup → Full window → Full screen.">
        <Seg value={defView} options={VIEW_OPTIONS} onChange={pickDefault} disabled={defView === null} label="Default view" />
      </Row>
      <Row id="hide-on-blur" title="Hide when I click another app" desc="When off, the window stays open while you work in other apps.">
        <Switch checked={b?.hide_on_blur ?? true} disabled={!b} onChange={toggle("hide_on_blur")} label="Hide when I click another app" />
      </Row>
      <Row id="always-on-top" title="Always on top" desc="Keep the window above other apps.">
        <Switch checked={b?.always_on_top ?? true} disabled={!b} onChange={toggle("always_on_top")} label="Always on top" />
      </Row>
      <Row id="taskbar" title="Show in the taskbar" desc="Give winseek a taskbar button.">
        <Switch checked={b?.taskbar ?? false} disabled={!b} onChange={toggle("taskbar")} label="Show in the taskbar" />
      </Row>
      <Row id="resizable" title="Resizable and snap with Win+Arrow" desc="Let Windows resize and snap the window (Win+← → ↑ ↓). Off fixes its size.">
        <Switch checked={b?.resizable ?? true} disabled={!b} onChange={toggle("resizable")} label="Resizable and snap with Win+Arrow" />
      </Row>
      <Row id="remember-bounds" title="Remember size and position" desc="Reopen the window where you left it instead of centring it.">
        <Switch checked={b?.remember_bounds ?? false} disabled={!b} onChange={toggle("remember_bounds")} label="Remember size and position" />
      </Row>
      <Row id="stay-open" title="Stay open after opening a result" desc="When off, winseek hides after you open, reveal or copy a result, and on Escape at the top level.">
        <Switch checked={b?.stay_open ?? false} disabled={!b} onChange={toggle("stay_open")} label="Stay open after opening a result" />
      </Row>
      <Row id="close-button" title="Close button" desc="What the titlebar close button and Alt+F4 do.">
        <Seg value={b ? (closeToTray ? "hide" : "quit") : null} options={[{ id: "hide", label: "Hide to tray" }, { id: "quit", label: "Quit winseek" }]}
             onChange={(v) => { if (b) save(withField(b, "close_to_tray", v === "hide")); }} disabled={!b} label="Close button" />
      </Row>
    </>
  );
}

const engineName = (m: StatusModels) =>
  m.backend === "cpu" ? "the processor" : `${m.gpu ?? "the graphics card"} (${m.backend === "cuda12" ? "CUDA" : "Vulkan"})`;

/** One component: installed status, or what can be done about it (download, progress, retry). */
function ModelLine({ name, detail, act, optional, label, settingId, onGet, onCancel, extra, children }: {
  name: string; detail?: string; act: RowAction;
  /** Missing is fine (pdfium arrives with the first PDF, the parser is an extra): no warning mark. */
  optional?: boolean;
  /** Button verb: "Download" or "Install". */
  label: string;
  /** "Find a setting" jump target. */
  settingId?: string;
  onGet: () => void; onCancel: () => void;
  /** Shown in the control column once installed (a status chip and a switch). */
  extra?: ReactNode;
  children: ReactNode;
}) {
  const ok = act.kind === "installed" ? true : optional ? null : false;
  const size = (b: number | null) => (b != null ? ` · ${formatSize(b)}` : "");
  const paused = act.kind === "failed" && act.error === "cancelled";
  const desc: ReactNode = act.kind === "installed" ? children
    : act.kind === "downloading" ? (act.total > 0 ? `${formatSize(act.got)} of ${formatSize(act.total)}` : "Starting…")
    : act.kind === "waiting" ? "Waiting for the current download"
    : act.kind === "failed" ? (paused ? "Download paused. Resume continues where it stopped." : <span className="bad" role="alert">{`Download failed: ${act.error}. Retry continues where it stopped.`}</span>)
    : children;
  return (
    <div className="grow wrap" role="listitem" data-setting={settingId}>
      <div className="gtxt">
        <b><i className={"mdot " + (ok === true ? "ok" : ok === false ? "miss" : "opt")} aria-hidden />{name}{detail && <em> · {detail}</em>}</b>
        <span>{desc}</span>
      </div>
      <div className="gctl">
        {act.kind === "downloading" ? <button className="gbtn" onClick={onCancel}>Cancel</button>
          : act.kind === "failed" ? <button className="gbtn" onClick={onGet}>{paused ? "Resume" : "Retry"}{size(act.bytes)}</button>
          : act.kind === "download" ? <button className="gbtn" onClick={onGet}>{label}{size(act.bytes)}</button>
          : act.kind === "installed" ? extra ?? null
          : null}
      </div>
      {act.kind === "downloading" && <div className="gsub"><Bar value={act.frac} label={`Downloading ${name}`} /></div>}
    </div>
  );
}

/** The result refiner's switch and status chip (shown once its model is installed). */
function RefinerControl({ backend, r, onChanged }: { backend: Backend; r: StatusReranker; onChanged: () => void }) {
  const [pending, setPending] = useState<boolean | null>(null);
  const v = refinerView(r, pending);
  const change = (v: boolean) => {
    setPending(v);
    backend.rerankSetEnabled(v).catch(() => {}).finally(() => { setPending(null); onChanged(); });
  };
  return (
    <>
      <span className={"rr-chip" + v.cls} role="status">{v.text}</span>
      <Switch checked={v.on} disabled={v.disabled} onChange={change} label="Refine search results" />
    </>
  );
}

/** Search by meaning at a glance: what it is doing, how fast, and which models are installed / loaded.
 *  Also the engine's home section: model downloads, the performance profile and the rebuild live here. */
function Meaning({ backend, t1, models, onPause, onSetup, onError }: {
  backend: Backend; t1: Tier1Status | null; models: Models; onPause: (p: boolean) => void; onSetup: () => void; onError: (e: unknown) => void;
}) {
  const [page, , reload] = useStatusPage(backend);
  const { refreshPlan, running } = models;
  const [rebuilding, setRebuilding] = useState(false);
  const [importing, setImporting] = useState(false);
  const [note, setNote] = useState<ReturnType<typeof importNote> | null>(null);
  const rebuild = useCallback(() => {
    setRebuilding(true);
    backend.tier1Rebuild().then(reload).catch(onError).finally(() => setRebuilding(false));
  }, [backend, reload, onError]);
  const clearCache = useCallback(() => {
    backend.parseCacheClear().then(reload).catch(onError);
  }, [backend, reload, onError]);
  const useFiles = useCallback(() => {
    setImporting(true);
    setNote(null);
    backend.modelsImport()
      .then((r) => {
        if (!r) return; // the picker was closed: nothing to report
        setNote(importNote(r));
        refreshPlan();
        if (r.imported.length > 0) reload();
      })
      .catch(onError)
      .finally(() => setImporting(false));
  }, [backend, refreshPlan, reload, onError]);
  useEffect(() => { refreshPlan(); }, [refreshPlan]);
  // A download that ends (or fails) shows its result right away, not at the next status poll.
  const wasRunning = useRef(running);
  useEffect(() => { if (wasRunning.current && !running) reload(); wasRunning.current = running; }, [running, reload]);
  const st = page?.tier1;
  const m = page?.models;
  const s = st?.stats ?? t1?.stats;
  const off = !t1 || t1.state === "models_missing" || t1.state === "unavailable";
  const pr = st?.paused_reason ?? t1?.paused_reason ?? null;
  // Monotonic high-water progress from the worker (fallback to the raw counters for an old worker).
  const prog = st?.progress ?? t1?.progress ?? null;
  const done = prog ? prog.done : s ? s.done + s.failed : 0;
  const total = prog ? prog.total : s ? s.done + s.failed + s.pending + s.text_only : 0;
  // Document-parser progress: the enrichment pass that runs once the embed queue is empty. The
  // run (recorded since the queue filled) is the honest denominator; lifetime counts are the
  // fallback on stores older than the feature and for the all-time figure on the model line.
  const q = m?.parser.queue;
  const pRun = m?.parser.run ?? null;
  const pLeft = q?.queued ?? 0;
  const pFailed = q?.failed ?? 0;
  const lifeTotal = q ? q.queued + q.done + q.failed + q.skipped : 0;
  const lifeDone = lifeTotal - pLeft;
  const pTotal = pRun && pRun.total > 0 ? pRun.total : lifeTotal;
  const pDone = pRun ? pRun.done + pRun.failed + pRun.skipped : lifeDone;
  const pRate = m?.parser.rate ?? null;
  const pEta = m?.parser.eta_s ?? null;
  const indexing = st?.state === "indexing" || t1?.state === "indexing";
  const reading = indexing && s != null && s.pending + s.text_only === 0 && pLeft > 0;
  const head = !t1 ? "Loading…"
    : t1.state === "unavailable" ? `Unavailable: ${t1.error ?? "unknown error"}`
    : t1.state === "models_missing" ? "Not set up. The model files are not downloaded yet."
    : pr ? pausedText(pr)
    : reading ? "Reading documents"
    : indexing ? "Indexing"
    : s && s.pending > 0 ? (st ? waitingText(st) : "Waiting for work") : "All caught up";
  const live = !off && !pr;
  const files = m?.files ?? [];
  const embedOk = files.length > 0 && files.every((f) => f.bytes != null && f.bytes === f.expected_bytes);
  const embedSize = files.reduce((a, f) => a + (f.bytes ?? 0), 0);
  const sv = m?.server;
  const act = (g: ModelGroup, installed: boolean) => rowAction(g, installed, models);
  const get = (g: ModelGroup) => () => models.start(g === "parser", [g]);
  return (
    <>
      <Grp title="Search by meaning" label="Search by meaning">
        <Row id="meaning-status" title="Indexing" desc={<span className={"st-head " + (live ? "s-live" : "s-warn")}><span className="dot" />{head}</span>}>
          {off ? (
            t1?.state === "models_missing" && <button className="gbtn pri" onClick={onSetup}>Set up…</button>
          ) : (
            (pr == null || pr === "user") && (
              <button className="gbtn" onClick={() => onPause(pr == null)}>{pr == null ? "Pause" : "Resume"}</button>
            )
          )}
        </Row>
        <div data-setting="index-check"><IndexRow index={st?.index ?? null} /></div>
        {s && total > 0 && (
          <div className="grow stack">
            <div className="idx-line">
              <span className="nums"><b>{fmt(done)} of {fmt(total)} files</b></span>
              <span className="nums">
                {[st?.rate != null && st.rate > 0 ? formatRate(st.rate) : null,
                  st?.eta_s != null && live ? `about ${formatDuration(st.eta_s)} left` : null].filter(Boolean).join(" · ")}
              </span>
            </div>
            <Bar value={total ? Math.min(1, done / total) : null} label="Files indexed" />
          </div>
        )}
        {m?.parser.present && pTotal > 0 && (pLeft > 0 || pRate != null) && (
          <div className="grow stack">
            <div className="idx-line">
              <span className="nums"><b>{fmt(pDone)} of {fmt(pTotal)} {pTotal === 1 ? "page" : "pages"}</b></span>
              <span className="nums">
                {[pLeft > 0 ? `${fmt(pLeft)} left` : null,
                  pRate != null ? formatPages(pRate) : null,
                  pRate != null && pEta != null && pLeft > 0 && !pr ? `about ${formatDuration(pEta)} left` : null].filter(Boolean).join(" · ")}
              </span>
            </div>
            <Bar value={pTotal ? pDone / pTotal : null} label="Pages read by the document parser" />
            {m.parser.live && pLeft > 0 && (
              <div className="gsub">
                Reading {fileName(m.parser.live.path)} · {fmt(m.parser.live.pages)} {m.parser.live.pages === 1 ? "page" : "pages"} in this batch
              </div>
            )}
          </div>
        )}
        {m?.parser.present && pRun && pRun.ended_unix != null && pLeft === 0 && pRun.total > 0 && (
          <div className="grow stack"><div className="gsub">Last round: {fmt(pRun.total)} {pRun.total === 1 ? "page" : "pages"} read in {formatDuration(Math.max(0, pRun.ended_unix - pRun.started_unix))}</div></div>
        )}
      </Grp>
      {m && (
        <section className="grp" aria-label="Model downloads">
          <h3>Model downloads</h3>
          <div className="gcard" role="list">
            <ModelLine name={m.model_id} detail={`${m.quant}${embedSize ? `, ${formatSize(embedSize)}` : ""}`}
                       act={act("embedder", embedOk)} label="Download" settingId="model-embedder" onGet={get("embedder")} onCancel={models.cancel}>
              {!embedOk ? "Not downloaded"
                : sv?.running ? `Loaded on ${engineName(m)}`
                : `Installed · loads on ${engineName(m)} when there is work`}
            </ModelLine>
            <ModelLine name="llama.cpp" detail={m.llama_build}
                       act={act("llama", m.llama_present)} label="Download" settingId="model-llama" onGet={get("llama")} onCancel={models.cancel}>
              {m.llama_present ? `Installed · ${m.backend === "cuda12" ? "CUDA 12" : m.backend === "vulkan" ? "Vulkan" : "CPU"}` : "Not downloaded"}
            </ModelLine>
            <ModelLine name="PDF reader" detail={`pdfium ${m.pdfium.build}`} optional
                       act={act("pdfium", m.pdfium.present)} label="Download" settingId="model-pdfium" onGet={get("pdfium")} onCancel={models.cancel}>
              {m.pdfium.present ? "Installed" : "Downloads when a PDF is found"}
            </ModelLine>
            <ModelLine name="Document parser" detail={m.parser.model_id} optional
                       act={act("parser", m.parser.present)} label="Install" settingId="model-parser" onGet={get("parser")} onCancel={models.cancel}>
              {!m.parser.present ? "Optional"
                : pLeft > 0 ? `${m.parser.server.running ? "Loaded" : "Installed"} · ${fmt(lifeDone)} parsed · ${fmt(pLeft)} left${pFailed ? ` · ${fmt(pFailed)} failed` : ""}`
                : lifeTotal > 0 ? `Done · ${fmt(lifeTotal)} pages read${pFailed ? ` · ${fmt(pFailed)} failed` : ""}`
                : m.parser.server.running ? "Loaded" : "Installed"}
            </ModelLine>
            <ModelLine name="Result refiner" detail={m.reranker.model_id} optional
                       act={act("reranker", m.reranker.present)} label="Install" settingId="model-reranker" onGet={get("reranker")} onCancel={models.cancel}
                       extra={m.reranker.present ? <RefinerControl backend={backend} r={m.reranker} onChanged={reload} /> : undefined}>
              {m.reranker.present
                ? "Re-checks the top results for a closer match. Runs on the graphics card, about 0.5 GB."
                : "Optional. Search already works without it — this re-checks the top results for a closer match. Runs on the graphics card, about 0.5 GB."}
              {m.reranker.reason && <small className="rr-reason">{m.reranker.reason.charAt(0).toUpperCase() + m.reranker.reason.slice(1)}</small>}
            </ModelLine>
            <div className="grow wrap" role="listitem">
              <div className="gtxt">
                <b>Already downloaded the files?</b>
                <span>Pick the model files you saved to have winseek verify and use them instead of downloading.</span>
                {note && <span className={note.kind === "warn" ? "bad" : undefined} role="status">{note.text}</span>}
              </div>
              <div className="gctl">
                <button className="gbtn" onClick={useFiles} disabled={importing || running}>{importing ? "Checking files…" : "Use files…"}</button>
              </div>
            </div>
          </div>
        </section>
      )}
      <Performance backend={backend} onError={onError} />
      <Grp title="Maintenance">
        <RebuildRow canRebuild={!!st?.can_rebuild} rebuilding={rebuilding} onRebuild={rebuild} />
        <ParseCacheRow pages={st?.parse_cache_pages ?? 0} disabled={!st} onClear={clearCache} />
      </Grp>
      {st?.error && <div className="fr-error" role="alert">Last error: {st.error}</div>}
    </>
  );
}

/** The details fold choice: "auto" follows the verdict (open unless everything is fine); an
 *  explicit toggle is remembered like every other display preference (the settings section,
 *  kind folds, month folds), so coming back to Status keeps whatever the user last chose. */
type DetailsPref = "auto" | "open" | "closed";
const readDetailsPref = (raw: string | null): DetailsPref => (raw === "open" || raw === "closed" ? raw : "auto");
// The writer is hoisted so the stored-value setter keeps a stable identity (an inline arrow would
// re-identify every render and re-fire the reveal effect below, re-opening a just-hidden fold).
const writeDetailsPref = (v: DetailsPref) => v;

/** The Status page, embedded as a Settings section: names index, meaning index, models and files. */
function StatusSection({ backend, onError, onSection, revealTick = 0 }: { backend: Backend; onError: (e: unknown) => void; onSection: (s: SettingsSection) => void; revealTick?: number }) {
  const [page, err, reload] = useStatusPage(backend);
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [open, setOpen] = useStoredValue<DetailsPref>("winseek.statusDetails", readDetailsPref, writeDetailsPref);
  // A search result picked in the sidebar targets a group that lives behind the details fold, so
  // the fold must open before the jump effect can find and flash its row. The tick bumps once per
  // pick: a manual "Hide details" still works, and a later pick re-opens. The opened choice
  // persists — a pick named a row behind the fold, so the user wanted the details.
  useEffect(() => { if (revealTick > 0) setOpen("open"); }, [revealTick, setOpen]);

  const rescan = useCallback((letter: string) => {
    setBusy((b) => new Set(b).add(letter));
    backend.rescanVolume(letter).then(reload).catch(() => {}).finally(() => {
      setBusy((b) => { const n = new Set(b); n.delete(letter); return n; });
    });
  }, [backend, reload]);

  if (!page) {
    return err
      ? <div className="fr-error" role="alert">Could not read the status: {err}</div>
      : <Grp title="Status"><div className="grow stack"><Bar value={null} label="Loading" /></div></Grp>;
  }
  // One calm verdict up top; the groups stay, collapsed under it unless something needs attention
  // or the user's remembered choice says otherwise.
  const v = statusVerdict(page);
  const detailsOpen = open === "open" || (open === "auto" && v.tone !== "ok");
  return (
    <>
      <div className={"verdict " + v.tone} role="status">
        <span className="dot" aria-hidden="true" />
        <div className="vtx"><b>{v.headline}</b>{v.sub && <span className="vsub">{v.sub}</span>}</div>
      </div>
      <button type="button" className="st-toggle" aria-expanded={detailsOpen} onClick={() => setOpen(detailsOpen ? "closed" : "open")}>{detailsOpen ? "Hide details" : "Show details"}</button>
      {detailsOpen && (
        <>
          <Names t0={page.tier0} busy={busy} onRescan={rescan} />
          <StatusMeaning t1={page.tier1} onSection={onSection}
                         onResume={() => { backend.tier1Pause(false).then(reload).catch(onError); }}
                         onRetryFfmpeg={() => { backend.ffmpegRetry().then(reload).catch(onError); }}
                         onReveal={(p) => { backend.revealPath(p).catch(onError); }} />
          <ModelsPane m={page.models} />
        </>
      )}
    </>
  );
}

/** Settings › AI agents: the one read-only switch, content scope, copy-ready connect lines and
 *  the activity log (PRD A6). */
function AgentsSection({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [cfg, setCfg] = useState<AgentConfig | null>(null);
  const [mcp, setMcp] = useState<McpPath | null>(null);
  const [path, setPath] = useState<AgentPathState | null>(null);
  const [log, setLog] = useState<AgentLogEntry[] | null>(null);
  const reload = useCallback(() => {
    backend.agentGetConfig().then(setCfg).catch(onError);
    backend.agentMcpPath().then(setMcp).catch(onError);
    backend.agentPathStatus().then(setPath).catch(onError);
    backend.agentLog(50).then(setLog).catch(onError);
  }, [backend, onError]);
  // The log moves while an agent works; refresh while the section is on screen (a hidden
  // window does not need the log chasing it - the next tick after it is shown catches up).
  useEffect(() => {
    reload();
    const t = setInterval(() => { if (document.visibilityState === "visible") reload(); }, 3000);
    return () => clearInterval(t);
  }, [reload]);
  const change = (patch: Partial<AgentConfig>) => {
    if (!cfg) return;
    const next = { ...cfg, ...patch };
    setCfg(next);
    backend.agentSetConfig(next).then(setCfg).catch((e) => { onError(e); reload(); });
  };
  // The machine PATH is the installer's business; this switch manages the user PATH only.
  const changePath = (on: boolean) => {
    if (!path) return;
    setPath({ ...path, user_path: on });
    backend.agentPathSet(on).then(setPath).catch((e) => { onError(e); reload(); });
  };
  const snip = mcp ? snippets(mcp.path) : null;
  const copy = (text: string) => backend.copyTextHtml(text).catch(onError);
  const rows: [string, string][] = snip
    ? [["Claude Code", snip.claudeCode], ["Claude Desktop / Cursor", snip.desktop], ["VS Code (.vscode/mcp.json)", snip.vscode], ["Codex (~/.codex/config.toml)", snip.codex]]
    : [];
  return (
    <>
      <Grp title="AI agents" label="Agent access">
        <Row id="a-enabled" title="Let AI agents search your files" desc="Read-only: agents can search and read, never open, change or delete anything. Every call is logged.">
          <Switch checked={!!cfg?.enabled} disabled={cfg === null} onChange={(v) => change({ enabled: v })} label="Let AI agents search with winseek" />
        </Row>
        <Row id="a-content" title="Let agents read file contents" desc="Applies to reading text, parsing documents and photo details. Name search is always on.">
          <Seg value={cfg?.content ?? null} disabled={!cfg?.enabled} onChange={(v) => change({ content: v })} label="What agents may read"
               options={[{ id: "indexed", label: "Indexed folders" }, { id: "any", label: "Any file" }]} />
        </Row>
      </Grp>

      <Grp title="Command line" label="PATH">
        <Row id="a-path" title="Use winseek-cli from any terminal" desc="Puts the winseek folder on your PATH (winseek-cli, winseek-mcp). `winseek-cli path add` does the same from a shell.">
          <Switch checked={!!path?.user_path || !!path?.machine_path} disabled={path === null || !!path?.machine_path}
                  onChange={changePath} label="Add winseek to the PATH" />
        </Row>
        {path && <div className="grow"><span className="gnote">{pathNote(path)}</span></div>}
      </Grp>

      <Grp id="a-connect" title="Connect an agent">
        {mcp && !mcp.exists && (
          <div className="grow"><span className="gnote">winseek-mcp.exe is not installed next to the app yet (dev build). The snippets below still show where it will live.</span></div>
        )}
        {rows.map(([label, text]) => (
          <div className="grow stack" key={label}>
            <div className="idx-line">
              <b>{label}</b>
              <button className="gbtn" onClick={() => copy(text)}>Copy</button>
            </div>
            <code className="agent-snip" title={text}>{text}</code>
          </div>
        ))}
        {!snip && <div className="grow"><span className="gnote">Loading…</span></div>}
      </Grp>

      <Grp title="Activity">
        <Row id="a-log" title="Last 50 calls" desc="Who called what, and whether it worked. Paths are shown; file contents never are.">
          <ConfirmButton label="Clear log" confirmLabel="Sure? Clear the log"
                         onConfirm={() => backend.agentClearLog().then(reload).catch(onError)} disabled={!log || log.length === 0} />
        </Row>
        <div className="grow stack">
          <ul className="agent-log" aria-label="Agent activity">
            {(log ?? []).slice().reverse().map((e, i) => (
              <li key={`${e.ts_ms}-${i}`} title={e.error ?? undefined}>
                <span className={"dot " + (e.ok ? "s-live" : "s-warn")} aria-hidden />
                <span className="nums muted">{formatDate(e.ts_ms)}</span>
                <span className="nums">{e.client}</span>
                <code>{e.tool}</code>
                <span className="muted agent-args">{argsPreview(e.args)}</span>
                {!e.ok && <span className="fr-error agent-err">{e.error}</span>}
              </li>
            ))}
            {log && log.length === 0 && <li className="none">No agent calls yet</li>}
          </ul>
        </div>
      </Grp>
    </>
  );
}


const HOTKEY_ROWS: { which: keyof Hotkeys; label: string; blurb: string; optional: boolean }[] = [
  { which: "popup", label: "Shortcut", blurb: "Opens winseek from anywhere. Combine Ctrl, Alt, Shift or Win with a key.", optional: false },
  { which: "library", label: "Open the Library", blurb: "A second shortcut, straight to your photos", optional: true },
  { which: "clipboard", label: "Search the clipboard", blurb: "Opens winseek with whatever you copied as the query", optional: true },
  { which: "lookup", label: "Look up the selection", blurb: "Opens winseek with the word selected in the current app; falls back to the clipboard when nothing is selected", optional: true },
];

/** Settings › Shortcuts: the global hotkeys, each with a press-to-record field
 *  (PRD B9). Recording never swallows keys: every press is captured, Esc cancels, Backspace
 *  clears the held combo, Enter saves a captured combo, Save applies. Removing a bound optional
 *  shortcut goes through the shared are-you-sure gate (askIt below), then unbinds. */
function ShortcutsBlock({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [hk, setHk] = useState<Hotkeys | null>(null);
  const [rec, setRec] = useState<{ which: keyof Hotkeys; combo: string | null } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [saved, setSaved] = useState<keyof Hotkeys | null>(null);
  const flashT = useRef<number | undefined>(undefined);
  const { askIt, node: confirmNode } = useConfirm();
  useEffect(() => {
    let off: (() => void) | undefined, dead = false;
    backend.hotkeysGet().then(setHk).catch(onError);
    backend.onHotkeysChanged((h) => setHk(h)).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); window.clearTimeout(flashT.current); };
  }, [backend, onError]);
  // Global hotkeys are released while the recorder is open (else the current combo would fire
  // instead of being captured) and restored when it closes or Settings unmounts.
  const recOpen = rec !== null;
  useEffect(() => {
    if (!recOpen) return;
    void backend.hotkeysCapture(true).catch(() => {});
    return () => { void backend.hotkeysCapture(false).catch(() => {}); };
  }, [recOpen, backend]);
  const recWhich = rec?.which;
  useEffect(() => {
    if (!recWhich) return;
    let off: (() => void) | undefined, dead = false;
    backend.onSysSpace((shift) => setRec({ which: recWhich, combo: shift ? "Alt+Shift+Space" : "Alt+Space" }))
      .then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }, [recWhich, backend]);
  const save = async () => {
    if (!rec) return;
    try {
      setHk(await backend.hotkeysSet(rec.which, rec.combo));
      setErr(null);
      setSaved(rec.which); // the bound chip flashes green so the apply is visible
      window.clearTimeout(flashT.current);
      flashT.current = window.setTimeout(() => setSaved(null), 1200);
      setRec(null);
    } catch (e) {
      setErr(errText(e));
      setRec(null);
      backend.hotkeysGet().then(setHk).catch(onError);
    }
  };
  // The Remove button asks first (the shared are-you-sure gate), then unbinds through the same
  // hotkeysSet(which, null) command the recorder's Save would send — one mutation path for the
  // keymap. It never opens the recorder: recording is for choosing a new combination only.
  const remove = async (which: keyof Hotkeys, label: string) => {
    const ok = await askIt({
      title: `Remove the “${label}” shortcut?`,
      body: "winseek stops reacting to this key combination. You can set a new shortcut any time.",
      verb: "Remove",
    });
    if (!ok) return;
    try {
      setHk(await backend.hotkeysSet(which, null));
      setErr(null);
    } catch (e) {
      setErr(errText(e));
      backend.hotkeysGet().then(setHk).catch(onError);
    }
  };
  return (
    <Grp title="Shortcuts">
      {HOTKEY_ROWS.map((row) => {
        const bound = hk?.[row.which] ?? null;
        const recording = rec?.which === row.which;
        return (
          <Row key={row.which} id={`hotkey-${row.which}`} title={row.label} desc={row.blurb}>
            {recording ? (
              <span className="hk-line">
                <HkRec combo={rec.combo} onBlur={() => setRec(null)}
                       onKeyDown={(e) => {
                         e.preventDefault();
                         e.stopPropagation();
                         if (e.key === "Escape") { setRec(null); return; }
                         if (e.key === "Enter") { if (rec.combo) void save(); return; }
                         if (e.key === "Backspace") { setRec({ which: row.which, combo: null }); return; }
                         const c = eventToCombo(e);
                         if (c) setRec({ which: row.which, combo: c });
                       }} />
                {/* disabled until a combo is held: with nothing held, Save would unbind */}
                <button className="gbtn pri" disabled={!rec.combo} onMouseDown={(e) => e.preventDefault()} onClick={() => void save()}>Save</button>
                <button className="gbtn" onMouseDown={(e) => e.preventDefault()} onClick={() => setRec(null)}>Cancel</button>
              </span>
            ) : (
              <span className="hk-line">
                {bound ? <kbd className={"hk-cur" + (saved === row.which ? " hk-flash" : "")}>{bound}</kbd> : <span className="val">None</span>}
                <button className="gbtn" onMouseDown={(e) => e.preventDefault()} onClick={() => { setErr(null); setRec({ which: row.which, combo: null }); }}>
                  {bound ? "Change" : "Set"}
                </button>
                {row.optional && bound && (
                  <button className="gbtn danger" onMouseDown={(e) => e.preventDefault()} onClick={() => void remove(row.which, row.label)}>Remove</button>
                )}
              </span>
            )}
          </Row>
        );
      })}
      {err && <div className="grow"><span className="fr-error" role="alert">{err}</span></div>}
      {confirmNode}
    </Grp>
  );
}

/** The press-to-record field. Focused the moment it mounts — clicking Change lands here with no
 *  second click (both autoFocus and the effect, so the WebView focus race cannot win) — and shows
 *  its two states itself: pulsing accent ring while listening, steady ring + the captured keys
 *  with an "Enter saves" hint once a combo is held. */
function HkRec({ combo, onBlur, onKeyDown }: { combo: string | null; onBlur: () => void; onKeyDown: (e: KeyboardEvent<HTMLSpanElement>) => void }) {
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => { ref.current?.focus({ preventScroll: true }); }, []);
  return (
    <span ref={ref} className={"hk-rec" + (combo ? " has" : "")} tabIndex={0} autoFocus role="textbox"
          aria-label="Press a shortcut" onBlur={onBlur} onKeyDown={onKeyDown}>
      {combo ?? "Press keys…"}
      <span className="hk-esc">{combo ? "Enter saves · Esc cancels" : "Esc cancels"}</span>
    </span>
  );
}

export type { SettingsSection };

/** General first, engine next, add-ons, diagnostics last (the known order); Ctrl+1..8 follow it. */

/** Offline dictionary sources. Every pack, the English WordNet core included, is one download,
 *  managed here the way Dictionary.app manages its sources: nothing is bundled with the app.
 *  A pack from an older schema shows `Update`: it is never opened, so it cannot answer
 *  half-right. The first enabled source is the one the popup answers from; order and
 *  enablement are persisted through `dict_set_sources`, and every row re-renders from its
 *  answer. */
function DictionarySection({ backend, onError, onDictionary }: { backend: Backend; onError: (e: unknown) => void; onDictionary?: () => void }) {
  const [cat, setCat] = useState<Catalog | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [prog, setProg] = useState<DictProgress | null>(null);
  const [lic, setLic] = useState<string | null>(null);
  const [drag, setDrag] = useState<string | null>(null);
  const [saved, setSaved] = useState<number | null>(null);
  const [importPath, setImportPath] = useState("");
  const [importLang, setImportLang] = useState("");
  useEffect(() => { backend.dictCatalog().then(setCat).catch(onError); }, [backend, onError]);
  useEffect(() => { backend.dictVocabList().then((w) => setSaved(w.length)).catch(() => setSaved(0)); }, [backend]);
  useEffect(() => {
    let off = () => {};
    let dead = false;
    backend.onDictProgress((p) => setProg(p)).then((u) => (dead ? u() : (off = u))).catch(onError);
    return () => { dead = true; off(); };
  }, [backend, onError]);
  const install = (lang: string) => {
    setBusy(lang);
    setProg(null);
    backend.dictInstall(lang).then(setCat).catch(onError).finally(() => { setBusy(null); setProg(null); });
  };
  const remove = (id: string) => {
    setBusy(id);
    backend.dictRemove(id).then(setCat).catch(onError).finally(() => setBusy(null));
  };
  /** A StarDict download the user already has: the .ifo, with its .idx and .dict beside it. */
  const doImport = () => {
    const path = importPath.trim();
    const lang = importLang.trim();
    if (!path || !lang) return;
    setBusy("import");
    backend.dictImportStardict(path, lang).then((c) => { setCat(c); setImportPath(""); }).catch(onError).finally(() => setBusy(null));
  };
  const cfg = cat?.cfg;
  /** One write path: the backend persists and answers with the catalog every row renders from. */
  const save = (next: SourceCfg) => {
    setBusy("cfg");
    backend.dictSetSources(next).then(setCat).catch(onError).finally(() => setBusy(null));
  };
  const setEnabled = (id: string, on: boolean) => {
    if (!cfg) return;
    save({
      ...cfg,
      enabled: on ? [...cfg.enabled.filter((x) => x !== id), id] : cfg.enabled.filter((x) => x !== id),
    });
  };
  const builtin = (cat?.sources ?? []).filter((s) => s.kind === "builtin");
  const languages = (cat?.sources ?? []).filter((s) => s.kind !== "builtin");
  const installed = (cat?.sources ?? []).filter((s) => s.state === "installed");
  const firstEnabled = cfg?.order.find((id) => cfg.enabled.includes(id)) ?? null;
  const size = (p: SourceRow) => (p.bytes ? formatSize(p.bytes) : formatSize(p.download_bytes));
  /** Drop the dragged source in front of the row it landed on: `order` is the answer order, so
   *  this is the only list that changes and the catalog answers with the result. */
  const reorder = (from: string, to: string) => {
    if (!cfg || from === to) return;
    const order = installed.map((s) => s.id).filter((id) => id !== from);
    const at = order.indexOf(to);
    if (at < 0) return;
    order.splice(at, 0, from);
    save({ ...cfg, order });
  };
  const row = (p: SourceRow) => {
    const isDefault = firstEnabled === p.id;
    const downloading = busy === p.lang;
    const pct = downloading && prog && prog.lang === p.lang && prog.total > 0
      ? Math.min(100, Math.floor((prog.got / prog.total) * 100))
      : null;
    const onDisk = p.state === "installed";
    const kindNote = p.kind === "imported" ? p.lang.toUpperCase() : p.kind;
    const desc = onDisk
      ? `${size(p)} · ${p.license} · ${p.source || kindNote}`
      : p.state === "update"
        ? `Update needed: file is schema ${p.schema || "?"}, this build reads ${cat?.schema} · ${p.license}`
        : `${size(p)} download · ${p.license}`;
    return (
      <div key={p.id}>
        <div className={"grow dictrow" + (drag === p.id ? " dragging" : "")} data-id={p.id}
             draggable={onDisk && installed.length > 1}
             onDragStart={(e) => { setDrag(p.id); e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", p.id); }}
             onDragOver={(e) => { if (drag && drag !== p.id) { e.preventDefault(); e.dataTransfer.dropEffect = "move"; } }}
             onDrop={(e) => { e.preventDefault(); if (drag) reorder(drag, p.id); setDrag(null); }}
             onDragEnd={() => setDrag(null)}>
          <span className={"dhandle" + (onDisk && installed.length > 1 ? "" : " off")} aria-hidden="true"
                title={onDisk ? "Drag to change the answer order" : undefined}>⠿</span>
          <div className="gtxt">
            <b>{p.name}{p.kind === "builtin" && <span className="dkind">Core</span>}
              {isDefault && <span className="dbadge">Default</span>}</b>
            <span>{desc}</span>
          </div>
          <div className="gctl">
            {onDisk && (
              <Switch checked={p.enabled} disabled={busy !== null}
                      onChange={(on) => setEnabled(p.id, on)} label={`Answer from ${p.name}`} />
            )}
            {p.license_text && (
              <button className="gbtn" onClick={() => setLic(lic === p.id ? null : p.id)}>
                {lic === p.id ? "Hide licence" : "Licence"}
              </button>
            )}
            {onDisk
              ? <ConfirmButton label="Remove" confirmLabel="Sure? Remove" onConfirm={() => remove(p.id)} disabled={busy !== null} />
              : p.state === "update"
                ? (p.download_bytes > 0
                    ? <button className="gbtn" onClick={() => install(p.lang)} disabled={busy !== null}>{pct !== null ? `Downloading… ${pct}%` : "Update"}</button>
                    : <span className="nums" title="No build of this pack is published for this version yet">Update</span>)
                : <button className="gbtn" onClick={() => install(p.lang)} disabled={busy !== null}>{pct !== null ? `Downloading… ${pct}%` : "Download"}</button>}
          </div>
        </div>
        {lic === p.id && p.license_text && <p className="dlictext">{p.license_text}</p>}
      </div>
    );
  };
  return (
    <>
      <Grp id="dict-en" title="English" note="One download, then definitions, examples and pronunciation work offline. Nothing is bundled with the installer.">
        {builtin.map(row)}
        {!cat && <Row title="English dictionary" desc="Reading installed dictionaries…"><span /></Row>}
        {cat && builtin.length === 0 && <Row title="English dictionary" desc="Not offered by this build"><span className="nums">Missing</span></Row>}
      </Grp>
      <Grp id="dict-packs" title="Other languages" note="Each language is one download, then works offline: definitions in that language, plus its words for every English sense. Drag a pack to change which dictionary answers first; a pack from an older build shows Update. You can also add a StarDict dictionary you already have: point at its .ifo file (the .idx and .dict or .dict.dz must sit beside it) and name the language it answers in.">
        {languages.map(row)}
        <div className="grow addrow">
          <input className="gin code" value={importLang} spellCheck={false} aria-label="Language code for the dictionary"
                 placeholder="fr" onChange={(e) => setImportLang(e.target.value)} />
          <input className="gin" value={importPath} spellCheck={false} aria-label="StarDict .ifo file"
                 placeholder={"C:" + String.fromCharCode(92) + "dicts" + String.fromCharCode(92) + "dictionary.ifo"}
                 onChange={(e) => setImportPath(e.target.value)}
                 onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); doImport(); } }} />
          <button className="gbtn" onClick={doImport} disabled={busy !== null || !importPath.trim() || !importLang.trim()}>
            {busy === "import" ? "Importing…" : "Add dictionary"}
          </button>
        </div>
        {!cat && <Row title="Language packs" desc="Reading installed dictionaries…"><span /></Row>}
        {cat && languages.length === 0 && <Row title="Language packs" desc="No language packs are installed or offered by this build."><span /></Row>}
      </Grp>
      <Grp id="dict-folder" title="Storage" note="Packs are ordinary files here. You can also drop dict-<lang>.db in yourself.">
        <Row title="Dictionary folder" desc={cat?.folder ?? ""}>
          <button className="gbtn" onClick={() => void backend.dictOpenFolder().catch(onError)}>Open</button>
        </Row>
      </Grp>
      <Grp id="dict-vocab" title="Saved words" note="Star a word on its card to keep it. Saved words and recent lookups live in the Dictionary page, newest first.">
        <Row title="Saved words" desc={saved === null ? "Reading saved words…" : saved === 0 ? "Nothing starred yet" : `${saved} starred`}>
          <button className="gbtn" onClick={() => onDictionary?.()}>Open</button>
        </Row>
      </Grp>
    </>
  );
}

const NAV: { id: SettingsSection; label: string; icon: ComponentType }[] = [
  { id: "general", label: SECTION_LABELS.general, icon: IGear },
  { id: "appearance", label: SECTION_LABELS.appearance, icon: IContrast },
  { id: "shortcuts", label: SECTION_LABELS.shortcuts, icon: IKeyboard },
  { id: "indexing", label: SECTION_LABELS.indexing, icon: IFolderStroke },
  { id: "meaning", label: SECTION_LABELS.meaning, icon: ISparkle },
  { id: "launcher", label: SECTION_LABELS.launcher, icon: IGrid },
  { id: "dictionary", label: SECTION_LABELS.dictionary, icon: IBook },
  { id: "agents", label: SECTION_LABELS.agents, icon: ICmd },
  { id: "status", label: SECTION_LABELS.status, icon: IPulse },
];

/** A hidden catalog id ("app:d:\\games\\x\\steam.exe", "setting:bluetooth") as a name plus where it is. */
function hiddenLabel(id: string): { name: string; where: string } {
  const cut = id.indexOf(":");
  const kind = cut > 0 ? id.slice(0, cut) : "";
  const rest = cut > 0 ? id.slice(cut + 1) : id;
  const slash = rest.lastIndexOf("\\");
  if (slash < 0) return { name: rest, where: kind === "setting" ? "Windows setting" : kind === "cmd" || kind === "command" ? "Command" : "App" };
  return { name: rest.slice(slash + 1).replace(/\.(exe|lnk)$/i, ""), where: rest.slice(0, slash) };
}

/** Launcher (apps / settings / commands) switches, extra program folders, hidden items, counts. */
function LauncherSection({ backend, onError }: { backend: Backend; onError: (e: unknown) => void }) {
  const [cfg, setCfg] = useState<LaunchCfg | null>(null);
  const [counts, setCounts] = useState<LaunchCounts | null>(null);
  const [scanning, setScanning] = useState(false);
  const [folderText, setFolderText] = useState("");
  const reload = useCallback(() => {
    backend.launchGetConfig().then(setCfg).catch(onError);
    backend.launchCounts().then(setCounts).catch(onError);
  }, [backend, onError]);
  useEffect(() => {
    let off: (() => void) | undefined;
    reload();
    backend.onLaunchCatalogChanged(() => {
      setScanning(false);
      reload();
    }).then((u) => (off = u));
    return () => off?.();
  }, [backend, reload]);
  if (!cfg) return <Grp title="Apps and commands"><div className="grow"><span className="gnote">Loading…</span></div></Grp>;
  const save = (patch: Partial<LaunchCfg>) => {
    const next = { ...cfg, ...patch };
    setCfg(next);
    backend.launchSetConfig(next).then(setCfg).catch((e) => { onError(e); reload(); });
  };
  const addFolder = () => {
    const p = folderText.trim().replace(/^"(.*)"$/, "$1").replace(/[\\/]+$/, "");
    if (!p || cfg.folders.some((x) => lc(x) === lc(p))) return;
    setFolderText("");
    save({ folders: [...cfg.folders, p] });
  };
  const toggles: [keyof LaunchCfg, string, string][] = [
    ["apps", "Installed apps", "Start menu programs and Store apps, found by name, acronym or exe name"],
    ["settings", "Windows settings", "Settings pages and Control Panel items"],
    ["commands", "System commands", "Lock, sleep, restart, shut down, sign out, empty Recycle Bin"],
    ["portable", "Portable apps", "Programs that were never installed, found through the file index"],
    ["path", "Programs on your PATH", "Also list executables from the PATH folders. Off keeps the list short."],
    ["hide_uninstallers", "Hide uninstallers", "Installer and uninstaller entries never show up as apps"],
  ];
  return (
    <>
      <Grp title="Apps and commands" label="What the search box finds">
        {toggles.map(([key, title, hint]) => (
          <Row key={key} id={`l-${key === "hide_uninstallers" ? "uninstall" : key}`} title={title} desc={hint}>
            <Switch checked={!!cfg[key]} onChange={(v) => save({ [key]: v })} label={title} />
          </Row>
        ))}
      </Grp>

      <Grp id="l-folders" title="Extra program folders" note="Programs here are scanned up to four levels deep. Installing or removing apps re-scans automatically.">
        {cfg.folders.length > 0 && (
          <div className="glist">
            {cfg.folders.map((p) => (
              <div className="grow prow" key={p}>
                <span className="fpath" title={p}>{p}</span>
                <button className="fl-rm" onClick={() => save({ folders: cfg.folders.filter((x) => x !== p) })} aria-label={`Remove ${p}`}><XIcon /></button>
              </div>
            ))}
          </div>
        )}
        {cfg.folders.length === 0 && <div className="grow none">No extra folders</div>}
        <div className="grow addrow">
          <input className="gin" value={folderText} placeholder={"C:" + String.fromCharCode(92) + "tools"} spellCheck={false} aria-label="Folder to scan for programs"
                 onChange={(e) => setFolderText(e.target.value)}
                 onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); addFolder(); } }} />
          <button className="gbtn" onClick={addFolder}>Add</button>
        </div>
      </Grp>

      <Grp title="Catalog">
        <Row id="l-reindex" title={counts ? `${fmt(counts.apps)} apps · ${fmt(counts.settings)} settings · ${fmt(counts.commands)} commands` : "Counting…"}
             desc="Refreshes on its own when the Start menu changes">
          <button className="gbtn" disabled={scanning} onClick={() => { setScanning(true); backend.launchReindex(); }}>
            {scanning ? "Scanning…" : "Re-scan apps"}
          </button>
        </Row>
        {cfg.hidden.map((id) => {
          const h = hiddenLabel(id);
          return (
            <Row key={id} title={<>{h.name} <em>hidden from results</em></>} desc={h.where} hint={id}>
              <button className="gbtn" onClick={() => save({ hidden: cfg.hidden.filter((x) => x !== id) })}>Unhide</button>
            </Row>
          );
        })}
        <Row id="l-history" title="Usage history" desc="Results you pick get a boost next time. Clearing forgets that, not the catalog.">
          <ConfirmButton label="Clear" confirmLabel="Sure? Clear history"
                         onConfirm={() => backend.launchClearHistory().catch(onError)} />
        </Row>
      </Grp>
    </>
  );
}

export function Settings({ backend, t1, models, onFolders, onRemoveFolder, onExcluded, onPause, onSetup, onClose, onHide: _onHide, onLibrary, onDictionary, section, onSection, onError, embedded, chrome, escHint = "back to search" }: {
  backend: Backend; t1: Tier1Status | null; models: Models;
  onFolders: (include: string[]) => void; onRemoveFolder: (path: string) => void;
  /** Save a whole new skipped-folders list; `msg` is the toast when already-indexed files are forgotten. */
  onExcluded: (list: string[], msg: string) => void; onPause: (p: boolean) => void;
  /** onClose: back to search. onHide: hide the whole popup. */
  onSetup: () => void; onClose: () => void; onHide: () => void; onLibrary: () => void;
  /** Jump to the Dictionary page (Saved words). Omitted where there is no page to jump to. */
  onDictionary?: () => void;
  section: SettingsSection; onSection: (s: SettingsSection) => void; onError: (e: unknown) => void;
  /** Rendered in the full window beside the sidebar: no back button. */
  embedded?: boolean;
  /** Window controls, rendered at the right end of the top bar. */
  chrome?: ReactNode;
  /** What Esc does here (the footer hint): the search page, or back from Settings in the library window. */
  escHint?: string;
}) {
  const navRef = useRef<HTMLElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const findRef = useRef<HTMLInputElement>(null);
  const [find, setFind] = useState("");
  const [active, setActive] = useState(0);
  // The sidebar always lists every section; the find box searches the rows themselves instead.
  const results = useMemo(() => searchSettings(find), [find]);
  // The row a picked result scrolls to and flashes once its section has mounted.
  const pendingJump = useRef<string | null>(null);
  // The section the pick named, so a manual section switch can overtake a still-pending jump.
  const jumpSection = useRef<SettingsSection | null>(null);
  const [pendingTick, setPendingTick] = useState(0);
  // Bumped when a picked result lives in the Status section: its groups sit behind the details
  // fold, and StatusSection opens that fold on this signal before the jump looks for the row.
  const [statusReveal, setStatusReveal] = useState(0);
  const pick = (r: SettingEntry) => {
    onSection(r.section);
    setFind("");
    setActive(0);
    pendingJump.current = r.id;
    jumpSection.current = r.section;
    setPendingTick((t) => t + 1);
    if (r.section === "status") setStatusReveal((n) => n + 1);
  };
  useEffect(() => {
    // Landing on a section puts the focus on its list entry so the arrow keys work at once; typing in
    // the "find" box keeps its focus.
    if (document.activeElement === findRef.current) return;
    (navRef.current?.querySelector<HTMLElement>(".nv.on")
      ?? bodyRef.current?.querySelector<HTMLElement>("input, button"))?.focus();
  }, [section]);
  // A picked result lands after the section switch, and the row itself can land later still:
  // sections whose rows appear only after their first backend read (Status mounts on a
  // statusPage roundtrip) keep the row missing for hundreds of ms, and Status's groups sit
  // behind the details fold. Retry every frame within a 2s budget, scroll the row to the middle
  // and flash it once — then re-check twice, because a statusPage refetch replacing warm data
  // can land while the smooth scroll is running and grow the rows above the target, stopping
  // the scroll short of the row. Re-aim only when the row drifted out of the middle band.
  useEffect(() => {
    const id = pendingJump.current;
    if (!id) return;
    if (jumpSection.current !== section) { pendingJump.current = null; return; } // a manual section switch overtook the pick
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const started = performance.now();
    let raf = 0, flash = 0;
    const checks: number[] = [];
    const aim = (el: HTMLElement) => {
      el.scrollIntoView({ block: "center", behavior: reduced ? "auto" : "smooth" });
      if (el.classList.contains("flash")) return; // the first aim owns the one flash
      el.classList.add("flash");
      flash = window.setTimeout(() => el.classList.remove("flash"), 1400);
    };
    // True while the row sits around the middle of the pane, where the jump leaves it.
    const centered = (el: HTMLElement) => {
      const pane = bodyRef.current?.getBoundingClientRect();
      if (!pane) return true;
      const box = el.getBoundingClientRect();
      return Math.abs(box.top + box.height / 2 - (pane.top + pane.height / 2)) < pane.height * 0.25;
    };
    const look = () => {
      const el = bodyRef.current?.querySelector<HTMLElement>(`[data-setting="${CSS.escape(id)}"]`);
      if (el) {
        pendingJump.current = null;
        aim(el);
        // Once the animation had its run, and once more after late content: correct a scroll
        // that layout movement left short of the row.
        checks.push(window.setTimeout(() => { if (el.isConnected && !centered(el)) aim(el); }, 350));
        checks.push(window.setTimeout(() => { if (el.isConnected && !centered(el)) aim(el); }, 850));
      } else if (performance.now() - started < 2000) raf = requestAnimationFrame(look);
      else { pendingJump.current = null; console.info(`settings jump: no row for "${id}"`); }
    };
    raf = requestAnimationFrame(() => { raf = requestAnimationFrame(look); });
    return () => { cancelAnimationFrame(raf); window.clearTimeout(flash); checks.forEach((c) => window.clearTimeout(c)); };
  }, [section, pendingTick]);
  // Arrow keys walk the sidebar; the popup's global key handler skips everything inside panels.
  const navKey = (e: React.KeyboardEvent) => {
    const fwd = e.key === "ArrowDown" || e.key === "ArrowRight", back = e.key === "ArrowUp" || e.key === "ArrowLeft";
    if (!fwd && !back) return;
    e.preventDefault();
    const items = Array.from(navRef.current?.querySelectorAll<HTMLElement>(".nv") ?? []);
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = items[(at + (fwd ? 1 : items.length - 1)) % items.length];
    next?.focus();
  };
  // Ctrl+1..7 jump to a section (PRD B8); the section heading takes the focus. Ctrl+F finds a setting.
  const sectionKey = (e: React.KeyboardEvent) => {
    if (e.ctrlKey && !e.shiftKey && !e.altKey) {
      if (e.key.toLowerCase() === "f") { e.preventDefault(); e.stopPropagation(); findRef.current?.focus(); findRef.current?.select(); return; }
      const at = NAV.findIndex((_, i) => matches(e, `Ctrl+${i + 1}`));
      if (at >= 0) {
        e.preventDefault();
        e.stopPropagation();
        onSection(NAV[at]!.id);
        requestAnimationFrame(() => {
          const h = bodyRef.current?.querySelector<HTMLElement>(".grp h3");
          if (h) { h.setAttribute("tabindex", "-1"); h.focus({ preventScroll: true }); }
        });
        return;
      }
    }
    trapKey(e);
  };
  return (
    <section className={"firstrun settings" + (embedded ? " embedded" : "")} aria-label="Settings"
             onKeyDown={(e) => {
               if ((e.target as Element | null)?.closest?.("dialog")) return; // a confirm dialog owns the keys while open
               if (e.key === "Escape") {
                 e.preventDefault(); e.stopPropagation();
                 if (find) { setFind(""); return; } // the first Esc clears a search in progress
                 onClose();
               } else sectionKey(e);
             }}>
      <header className="tbar">
        {!embedded && (
          <button className="ibtn" onClick={onClose} title="Back to search (Esc)" aria-label="Back to search"><IChevL size={17} /></button>
        )}
        <h1>Settings</h1>
        <span className="sp" />
        {chrome}
      </header>
      <div className="settings-root">
        <aside className="snav-wrap">
          <label className="sfind">
            <ISearch size={16} />
            <input ref={findRef} className="sf" value={find} placeholder="Find a setting" aria-label="Find a setting" spellCheck={false} autoComplete="off"
                   onChange={(e) => { setFind(e.target.value); setActive(0); }}
                   onBlur={() => { setFind(""); setActive(0); }}
                   onKeyDown={(e) => {
                     if (e.key === "ArrowDown") { e.preventDefault(); if (results.length) setActive((a) => Math.min(a + 1, results.length - 1)); else navRef.current?.querySelector<HTMLElement>(".nv")?.focus(); }
                     else if (e.key === "ArrowUp") { e.preventDefault(); setActive((a) => Math.max(0, a - 1)); }
                     else if (e.key === "Enter" && results[active]) { e.preventDefault(); pick(results[active]); }
                   }} />
          </label>
          {find.trim() !== "" && (
            <ul className="sres" role="listbox" aria-label="Matching settings">
              {results.length === 0 && <li className="none">No setting matches</li>}
              {results.map((r, i) => (
                <li key={r.id} role="option" aria-selected={i === active} className={i === active ? "on" : ""}
                    onMouseDown={(e) => { e.preventDefault(); pick(r); }} onMouseEnter={() => setActive(i)}>
                  <span>{r.title}</span>
                  <i>{SECTION_LABELS[r.section]}</i>
                </li>
              ))}
            </ul>
          )}
          <nav ref={navRef} className="snav" aria-label="Settings sections" onKeyDown={navKey}>
            {NAV.map((s) => (
              <button key={s.id} role="tab" aria-selected={section === s.id}
                      className={"nv" + (section === s.id ? " on" : "")} onClick={() => onSection(s.id)}>
                <s.icon />
                {s.label}
              </button>
            ))}
          </nav>
        </aside>
        <div className="scont" ref={bodyRef}>
          {/* one 640px column in every host; the div only caps the width */}
          <div className="scols">
          {section === "meaning" && <Meaning backend={backend} t1={t1} models={models} onPause={onPause} onSetup={onSetup} onError={onError} />}
          {section === "indexing" && (
            <>
              <p className="gnote gnote-top">These folders also feed Search by meaning.</p>
              <div data-setting="folders"><Folders t1={t1} onChange={onFolders} onRemove={onRemoveFolder} estimate={backend.tier1Estimate} /></div>
              <ExcludedFolders t1={t1} onExcluded={onExcluded} />
              <CodeToggle backend={backend} onError={onError} />
            <IndexHoursToggle backend={backend} onError={onError} />
              <IgnoredNames backend={backend} onError={onError} />
            </>
          )}
          {section === "launcher" && <LauncherSection backend={backend} onError={onError} />}
          {section === "dictionary" && <DictionarySection backend={backend} onError={onError} onDictionary={onDictionary} />}
          {section === "agents" && <AgentsSection backend={backend} onError={onError} />}
          {section === "general" && (
            <>
              <Grp title="Startup">
                <AutostartRow backend={backend} onError={onError} />
              </Grp>
              <Grp title="Window" note="Applies right away — no restart needed.">
                <WindowBehavior backend={backend} onError={onError} />
              </Grp>
              <Grp title="Updates">
                <UpdatesRow backend={backend} onError={onError} />
                <VersionRow backend={backend} onError={onError} />
              </Grp>
              <Grp id="library" title="Library">
                <Row title="Photos and clean up" desc="Photos by month, collections, and finding near-duplicates or oversized files">
                  <button className="gbtn" onClick={onLibrary}>Open</button>
                </Row>
              </Grp>
            </>
          )}
          {section === "appearance" && <AppearanceBlock onError={onError} />}
          {section === "shortcuts" && <ShortcutsBlock backend={backend} onError={onError} />}
          {section === "status" && <StatusSection backend={backend} onError={onError} onSection={onSection} revealTick={statusReveal} />}
          </div>
        </div>
        <footer className="set-foot">
          <span>Changes are saved right away.</span>
          <span><kbd>Esc</kbd> {escHint} · <kbd>Ctrl</kbd> <kbd>F</kbd> find a setting</span>
        </footer>
      </div>
    </section>
  );
}
