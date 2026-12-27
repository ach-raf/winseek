import { useEffect, useImperativeHandle, useRef, useState } from "react";
import type { Models } from "./hooks";
import type { FolderEstimate, ModelsPlan, Tier1Status } from "./types";
import { checkFolders, estimateText, rootsCheckText, type RootsCheck } from "./estimateLogic";
import { formatSize } from "./format";
import { pausedText } from "./statusVerdict";
import { trapKey } from "./trap";
import { Grp, Row, XIcon } from "./settingsUi";
import { useConfirm } from "./Confirm";
import { removeFolderAsk } from "./confirmLogic";

const fmt = (n: number) => n.toLocaleString("en-US");

export function backendLine(plan: ModelsPlan): string {
  const how = plan.backend === "cuda12" ? "using CUDA" : plan.backend === "vulkan" ? "using Vulkan" : "using the CPU";
  return plan.gpu ? `${plan.gpu}, ${how}` : `No dedicated GPU found, ${how}`;
}

function Bar({ value, label }: { value: number | null; label: string }) {
  const pct = value == null ? 0 : Math.max(0, Math.min(100, value * 100));
  return (
    <div className={"bar" + (value == null ? " indet" : "")} role="progressbar" aria-label={label}
         aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(pct)}>
      <i style={{ width: pct + "%" }} />
    </div>
  );
}

type Pending = { path: string; est: FolderEstimate | null; err: string | null };

/** `estimate` measures a folder on this PC before it is added; without it a typed folder is added at once.
 *  `checkOnOpen` also measures the folders already listed when the component mounts (Setup opens). */
export function Folders({ t1, onChange, onRemove, estimate, checkOnOpen = false }: {
  t1: Tier1Status | null; onChange: (include: string[]) => void; onRemove: (path: string) => void;
  estimate?: (path: string) => Promise<FolderEstimate>;
  checkOnOpen?: boolean;
}) {
  const [pending, setPending] = useState<Pending | null>(null);
  const [known, setKnown] = useState<string[]>([]);
  const [text, setText] = useState("");
  const [rootsCheck, setRootsCheck] = useState<RootsCheck | null>(null);
  // Removal forgets what was indexed, so it asks first (the shared "are you sure" dialog).
  const rmConfirm = useConfirm();
  const include = t1?.include ?? [];
  const disabled = t1?.disabled ?? [];
  const includeKey = include.join("|");
  useEffect(() => {
    if (!checkOnOpen || !estimate) return;
    if (include.length === 0) {
      setRootsCheck(null);
      return;
    }
    let alive = true;
    // One folder at a time, so the disk is not hammered; a closed Setup stops the walk.
    void checkFolders(include, estimate, (s) => { if (alive) setRootsCheck(s); }, () => !alive);
    return () => { alive = false; };
  }, [checkOnOpen, Boolean(estimate), includeKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // Every folder the app knows: checked roots plus the unchecked ones — the unchecked live on
  // in the backend's persisted `disabled` list, so they stay in this list across restarts.
  // Unchecking keeps the entry; the × button (remove) drops it from both lists.
  useEffect(() => {
    setKnown((k) => {
      const add = [...include, ...disabled].filter((p) => !k.some((x) => x.toLowerCase() === p.toLowerCase()));
      return add.length ? [...k, ...add] : k;
    });
  }, [include.join("|"), disabled.join("|")]); // eslint-disable-line react-hooks/exhaustive-deps
  const on = (p: string) => include.some((x) => x.toLowerCase() === p.toLowerCase());
  const toggle = (p: string) => onChange(on(p) ? include.filter((x) => x.toLowerCase() !== p.toLowerCase()) : [...include, p]);
  const add = () => {
    const p = text.trim().replace(/^"(.*)"$/, "$1").replace(/[\\/]+$/, "");
    if (!p) return;
    setText("");
    if (on(p)) return;
    if (!estimate) { onChange([...include, p]); return; }
    // Measure first, then let the user decide: indexing a big folder can take hours.
    setPending({ path: p, est: null, err: null });
    estimate(p)
      .then((est) => setPending((c) => (c && c.path === p ? { path: p, est, err: null } : c)))
      .catch((e) => setPending((c) => (c && c.path === p ? { path: p, est: null, err: String(e) } : c)));
  };
  const confirm = () => { if (pending) onChange([...include, pending.path]); setPending(null); };
  const checkNote = rootsCheck ? rootsCheckText(rootsCheck) : null;
  // Removal is final (the backend forgets the folder's indexed files), unlike unchecking,
  // which keeps both the entry and the data for a quick re-check — hence the ask.
  const remove = (p: string) => {
    void rmConfirm.askIt(removeFolderAsk(p)).then((ok) => {
      if (!ok) return;
      setKnown((k) => k.filter((x) => x.toLowerCase() !== p.toLowerCase()));
      onRemove(p);
    });
  };
  return (
    <>
      <Grp title={`Folders to index${known.length > 0 ? ` · ${known.length}` : ""}`}>
      {/* the add box leads: it is the primary action, the list below is what is already there */}
      <div className="grow addrow">
        <input className="gin" value={text} onChange={(e) => setText(e.target.value)} placeholder="Add a folder, e.g. D:\Photos" aria-label="Add a folder"
               spellCheck={false} autoComplete="off"
               onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); e.stopPropagation(); add(); } }} />
        <button className="gbtn" onClick={add} disabled={!text.trim()}>Add</button>
      </div>
      {checkNote && <div className="idx-note" role="status">{checkNote}</div>}
      {pending && (
        <div className="grow stack" role="group" aria-label={`Add ${pending.path}?`}>
          <div className="idx-line"><b className="fpath" title={pending.path}>{pending.path}</b></div>
          <div className="idx-note" role="status" style={{ color: "var(--fg2)" }}>
            {pending.err ? `Could not measure this folder: ${pending.err}` : pending.est ? estimateText(pending.est) : "Measuring this folder on your PC…"}
          </div>
          <div className="addrow">
            <button className="gbtn" onClick={confirm} disabled={!pending.est && !pending.err}>{pending.err ? "Add anyway" : "Index this folder"}</button>
            <button className="gbtn" onClick={() => setPending(null)}>Cancel</button>
          </div>
        </div>
      )}
      {known.length > 0 && (
        <div className="glist">
          {known.map((p) => (
            <div className="grow prow" key={p}>
              <label className="fpath" title={p}>
                <input type="checkbox" checked={on(p)} onChange={() => toggle(p)} />
                <span>{p}</span>
              </label>
              <button className="fl-rm" onClick={() => remove(p)} aria-label={`Remove ${p}`}
                      title="Remove: stops indexing this folder and forgets the files already indexed">
                <XIcon />
              </button>
            </div>
          ))}
        </div>
      )}
      {known.length === 0 && <div className="grow none">No folders yet</div>}
      </Grp>
      {rmConfirm.node}
    </>
  );
}

function Indexing({ t1, onPause }: { t1: Tier1Status | null; onPause: (p: boolean) => void }) {
  if (!t1) return <div className="vols"><Bar value={null} label="Loading" /></div>;
  if (t1.state === "unavailable") return <div className="fr-error" role="alert">Search by meaning is unavailable: {t1.error ?? "unknown error"}</div>;
  const s = t1.stats;
  // Monotonic high-water progress from the worker (fallback to the raw counters for an old worker).
  const prog = t1.progress;
  const done = prog ? prog.done : s ? s.done + s.failed : 0;
  const total = prog ? prog.total : s ? s.done + s.failed + s.pending + s.text_only : 0;
  const frac = total > 0 ? Math.min(1, done / total) : null;
  const starting = t1.state === "models_missing";
  return (
    <Grp title="Indexing">
      <div className="grow stack">
        <div className="idx-line">
          <b>{starting ? "Starting…" : t1.state === "idle" && total > 0 && s!.pending === 0 ? "All caught up" : t1.state === "paused" ? "Indexing paused" : "Indexing in the background"}</b>
          <span className="nums">{s ? `${fmt(done)} of ${fmt(total)} files` : ""}</span>
        </div>
        <Bar value={starting ? null : (frac ?? 1)} label="Indexing progress" />
        {t1.paused_reason && <div className="idx-note" role="status">{pausedText(t1.paused_reason)}</div>}
        {s && s.failed > 0 && <div className="idx-note">{fmt(s.failed)} file{s.failed === 1 ? "" : "s"} could not be read</div>}
        {t1.error && <div className="fr-error" role="alert">{t1.error}</div>}
      </div>
      {(t1.state === "indexing" || t1.state === "paused") && (t1.paused_reason == null || t1.paused_reason === "user") && (
        <Row title={t1.paused_reason == null ? "Pause indexing" : "Resume indexing"}>
          <button className="gbtn" onClick={() => onPause(t1.paused_reason == null)}>{t1.paused_reason == null ? "Pause" : "Resume"}</button>
        </Row>
      )}
    </Grp>
  );
}

const PARSER_DESC = "Reads scanned pages, receipts and screenshots into text and tables, in 100+ languages, that you can search and copy";

export function Setup({ t1, models, indexed, onFolders, onRemoveFolder, onPause, onClose, primaryRef, estimate }: {
  t1: Tier1Status | null; models: Models; estimate?: (path: string) => Promise<FolderEstimate>;
  /** The name index the user already has — ticked as done so the setup never opens at zero. */
  indexed: { files: number; letters: string[] } | null;
  onFolders: (include: string[]) => void; onRemoveFolder: (path: string) => void; onPause: (p: boolean) => void; onClose: () => void;
  primaryRef: React.MutableRefObject<() => void>;
}) {
  const { plan, running, progress, interrupted } = models;
  // The optional document parser never blocks the default setup: it is a switch (and, once the rest is
  // installed, a separate offer).
  const [includeParser, setIncludeParser] = useState(false);
  // Only the parser: the optional result refiner is offered in Settings, never in the first-run setup.
  const optional = plan ? plan.items.filter((i) => i.optional && i.group === "parser") : [];
  const optMissing = optional.filter((i) => !i.present);
  const parserBytes = optMissing.reduce((a, i) => a + (i.bytes ?? 0), 0);
  const missing = plan ? plan.items.some((i) => !i.present && !i.optional) : false;
  const phase = running ? "downloading" : !plan ? "loading" : missing ? (interrupted ? "interrupted" : "choose") : "indexing";
  // The parent's Enter handler calls this ref; useImperativeHandle is the sanctioned way to write
  // a parent-provided ref during the commit (a render-phase write would trip the React compiler).
  useImperativeHandle(primaryRef, () => () => {
    if (phase === "choose" || phase === "interrupted") models.start(includeParser); else if (phase === "indexing") onClose();
  }, [phase, includeParser, models, onClose]);
  const root = useRef<HTMLElement>(null);
  const overall = progress && progress.overall_total > 0 ? progress.overall_downloaded / progress.overall_total : null;
  const cancelled = interrupted === "cancelled";
  // Goal gradient: what is already finished leads. Only real completions are ticked — never a fake start at zero.
  const modelsDone = phase === "indexing";
  const doneList = (
    <div className="done-list" role="list" aria-label="Already done">
      {indexed && indexed.files > 0 && (
        <div className="done-row" role="listitem">
          <i className="mdot ok" aria-hidden="true" />
          <span>Name index built — <b>{fmt(indexed.files)} files</b>{indexed.letters.length > 0 && <> on {indexed.letters.map((l) => l + ":").join(" ")}</>}</span>
          <em>you can already search by name</em>
        </div>
      )}
      {modelsDone && (
        <div className="done-row" role="listitem">
          <i className="mdot ok" aria-hidden="true" />
          <span>Meaning models downloaded</span>
          <em>reading folders in the background</em>
        </div>
      )}
    </div>
  );

  return (
    <section ref={root} className="firstrun setup" aria-label="Search by meaning setup"
             onKeyDown={(e) => { if ((e.target as Element | null)?.closest?.("dialog")) return; /* the confirm dialog owns the keys while open */ if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); } else trapKey(e); }}>
      <h2>Want search by meaning?</h2>
      <p>Search &ldquo;sunset at the beach&rdquo; and get beach photos, whatever they&rsquo;re named. Everything stays on this PC. Name search already works — this only adds meaning.</p>
      {doneList}

      <div className={phase === "choose" || phase === "interrupted" || phase === "loading" ? "setup-cols" : undefined}>
      {(phase === "choose" || phase === "interrupted" || phase === "loading") && <Folders t1={t1} onChange={onFolders} onRemove={onRemoveFolder} estimate={estimate} checkOnOpen />}

      {phase === "loading" && <div className="vols"><Bar value={null} label="Detecting your GPU" /><span className="muted">Detecting your GPU…</span></div>}

      {plan && (phase === "choose" || phase === "interrupted" || phase === "downloading") && (
        <Grp title={backendLine(plan)} note={phase !== "downloading" ? (
          <>Download {formatSize(plan.total_bytes_missing + (includeParser ? parserBytes : 0))}{plan.size_unknown ? " plus the llama.cpp runtime" : ""}</>
        ) : undefined}>
          {plan.items.filter((i) => !i.optional).map((i) => (
            <Row key={i.name} title={i.name}>
              <span className="val" title={i.present || i.bytes != null ? undefined : "The size is shown when the download starts"}>{i.present ? "Installed" : i.bytes != null ? formatSize(i.bytes) : "Size on start"}</span>
            </Row>
          ))}
          {optional.length > 0 && (
            <Row title="Document parser" desc={`Optional. ${PARSER_DESC}`}>
              <span className="val">{optMissing.length === 0 ? "Installed" : formatSize(parserBytes)}</span>
              {optMissing.length > 0 && phase !== "downloading" && (
                <label className="switch">
                  <input type="checkbox" checked={includeParser} onChange={(e) => setIncludeParser(e.target.checked)} aria-label="Also download the document parser" />
                </label>
              )}
            </Row>
          )}
        </Grp>
      )}
      </div>

      {phase === "downloading" && (
        <Grp title="Downloading">
          <div className="grow stack">
            <div className="idx-line">
              <b>{progress ? progress.item : "Starting…"}</b>
              <span className="nums">
                {progress ? `${formatSize(progress.overall_downloaded)} / ${formatSize(progress.overall_total)}` : ""}
              </span>
            </div>
            <Bar value={overall} label="Download progress" />
          </div>
        </Grp>
      )}

      {phase === "interrupted" && (
        <div className={cancelled ? "muted" : "fr-error"} role={cancelled ? "status" : "alert"}>
          {cancelled ? "Download paused. Resume continues where it stopped." : `Download failed: ${interrupted}. Resume continues where it stopped.`}
        </div>
      )}

      {phase === "indexing" && <Indexing t1={t1} onPause={onPause} />}

      {phase === "indexing" && optMissing.length > 0 && (
        <Grp title="Document parser">
          <Row title="Document parser" desc={`Optional. ${PARSER_DESC}`}>
            <span className="val">{formatSize(parserBytes)}</span>
            <button className="gbtn" onClick={() => models.start(true)}>Download</button>
          </Row>
        </Grp>
      )}

      <div className="actions">
        {(phase === "choose" || phase === "interrupted") && (
          <button className="btn primary" onClick={() => models.start(includeParser)} disabled={!plan}>
            {phase === "interrupted" ? "Resume download" : "Download"}
          </button>
        )}
        {phase === "downloading" && <button className="btn secondary" onClick={models.cancel}>Cancel</button>}
        {phase === "indexing" && <button className="btn primary" onClick={onClose}>Done</button>}
        {phase !== "indexing" && <button className="btn quiet" onClick={onClose}>{phase === "downloading" ? "Hide" : "Not now"}</button>}
      </div>
    </section>
  );
}
