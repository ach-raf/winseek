import { useCallback, useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { qk } from "./qk";
import type { Backend, StatusIndex, StatusModelFile, StatusModels, StatusPage, StatusParser, StatusReason, StatusTier0, StatusTier1, VolumeDetail } from "./types";
import { errText, formatClock, formatDate, formatDuration, formatPages, formatPercent, formatRate, formatSize } from "./format";
import { pausedText, plural, waitingText } from "./statusVerdict";
import { Grp, Row } from "./settingsUi";
import { fileName, reasonHint, reasonSentence } from "./reasonText";
import type { SettingsSection } from "./settingsNav";

const fmt = (n: number) => n.toLocaleString("en-US");
/** Reads the status page through the shared `qk.statusPage` entry: the Settings›Status panes and
 *  the bottom jobs bar are observers of one answer, so an open Settings never means a second
 *  poller in the same window. Polls every second while mounted (the page shows live tickers);
 *  the jobs bar's own observer drops to 5 s while nothing runs. */
export function useStatusPage(backend: Backend): [StatusPage | null, string | null, () => void] {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.statusPage, queryFn: () => backend.statusPage(), refetchInterval: 1000 });
  const load = useCallback(() => { void qc.invalidateQueries({ queryKey: qk.statusPage }); }, [qc]);
  return [q.data ?? null, q.error ? errText(q.error) : null, load];
}

export function Bar({ value, label }: { value: number | null; label: string }) {
  const pct = value == null ? 0 : Math.max(0, Math.min(100, value * 100));
  return (
    <div className={"bar" + (value == null ? " indet" : "")} role="progressbar" aria-label={label}
         aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(pct)}>
      <i style={{ width: pct + "%" }} />
    </div>
  );
}

/** A read-only key/value row (label left, value right). `sub` is a muted line under the row for
 *  text that changes: it lives on its own line, so it can never re-wrap the value column. */
function Kv({ k, children, title, sub }: { k: string; children: React.ReactNode; title?: string; sub?: React.ReactNode }) {
  return (
    <div className={"grow kv" + (sub ? " wrap" : "")} title={title}>
      <div className="gtxt"><b>{k}</b></div>
      <span className="val">{children}</span>
      {sub && <div className="gsub">{sub}</div>}
    </div>
  );
}

/** "exFAT · folder watch" / "NTFS · USN journal"; empty when searchd did not say. */
export const volKind = (v: VolumeDetail) =>
  !v.fs ? "" : v.monitor === "folder_watch" ? `${v.fs} · folder watch` : v.monitor === "usn" ? `${v.fs} · USN journal` : v.fs;

const volState = (v: VolumeDetail) =>
  v.state === "live" ? "Live" : v.state === "scanning" ? "Scanning" : v.state === "rescanning" ? "Rescanning" : v.state === "error" ? "Error" : "Demo data";

export function Names({ t0, busy, onRescan }: { t0: StatusTier0; busy: Set<string>; onRescan: (letter: string) => void }) {
  const head =
    t0.source === "searchd" ? `Running${t0.uptime_s != null ? ` for ${formatDuration(t0.uptime_s)}` : ""}`
    : t0.source === "demo" ? `${t0.service === "not_installed" ? "Not installed" : t0.service === "stopped" ? "Stopped" : "Not running"}. Showing demo data.`
    : "Not answering";
  return (
    <Grp id="s-names" title="File names" label="Names">
      <Row title="Name service" desc={
        <>
          <span className={"st-head " + (t0.source === "searchd" ? "s-live" : "s-warn")}><span className="dot" />{head}</span>
          {t0.source === "unavailable" && <span className="gline">Service state: {t0.service.replace("_", " ")}. This page keeps retrying.</span>}
        </>
      } />
      {t0.volumes.map((v) => {
        const working = v.state === "scanning" || v.state === "rescanning";
        const off = !t0.can_rescan || working || busy.has(v.letter);
        return (
          <div key={v.letter} className={"grow wrap s-" + v.state}>
            <div className="gtxt">
              <b>{v.letter}:</b>
              <span title={v.monitor === "folder_watch" ? "No change journal on this filesystem: changes are watched and the drive is rescanned when the watch overflows" : undefined}>
                {volKind(v) ? `${volKind(v)} · ` : ""}
                {v.state === "scanning" && v.total ? `${fmt(v.done ?? 0)} of ${fmt(v.total)} entries`
                  : v.state === "scanning" && v.done ? `${fmt(v.done)} entries`
                  : v.state === "error" ? "—" : `${fmt(v.files)} files · ${fmt(v.folders)} folders`}
              </span>
            </div>
            <div className="gctl">
              <span className="st-state"><span className="dot" />{volState(v)}</span>
              <button className="gbtn" disabled={off} onClick={() => onRescan(v.letter)}
                      title={!t0.can_rescan ? (t0.rescan_hint ?? "") : working ? "Already scanning" : `Rebuild the index of ${v.letter}: from scratch`}
                      aria-label={`Rescan ${v.letter}:`}>Rescan</button>
            </div>
            {v.state === "scanning" && v.total ? <div className="gsub"><Bar value={v.done != null ? v.done / v.total : null} label={`Scanning ${v.letter}:`} /></div> : null}
            {v.error && <div className="gsub"><span className="fr-error" role="alert">{v.error}</span></div>}
          </div>
        );
      })}
      {t0.volumes.length === 0 && <div className="grow none">No volumes to show</div>}
    </Grp>
  );
}

/** A count with the reasons behind it: hover shows the first, the arrow opens every reason, each as
 *  one plain sentence with example files that can be shown in their folder. */
function Reasons({ k, total, groups, title, onReveal }: { k: string; total: number | null; groups: StatusReason[]; title: string; onReveal?: (path: string) => void }) {
  if (total == null || total === 0 || groups.length === 0) return <Kv k={k} title={title}>{total == null ? "—" : fmt(total)}</Kv>;
  const shown = groups.reduce((a, g) => a + g.count, 0);
  return (
    <details className="reasons">
      <summary className="grow kv" title={groups.map((g) => reasonSentence(g.reason, g.count)).join("\n")}>
        <div className="gtxt"><b>{k}</b></div>
        <span className="val">{fmt(total)}</span>
      </summary>
      <ul>
        {groups.map((g) => {
          const hint = reasonHint(g.reason);
          return (
            <li key={g.reason}>
              <span className="why">{reasonSentence(g.reason, g.count)}
                {hint && <small>{hint}</small>}
                {g.examples.length > 0 && (
                  <small className="ex">
                    {g.examples.map((p, i) => {
                      const detail = g.details?.[i];
                      const tip = detail ? `${p}\n${detail}` : p;
                      return onReveal
                        ? <button key={p} type="button" className="exfile" title={tip} aria-label={`Show ${fileName(p)} in its folder`} onClick={() => onReveal(p)}>{fileName(p)}</button>
                        : <span key={p} className="exfile" title={tip}>{fileName(p)}</span>;
                    })}
                  </small>
                )}
              </span>
            </li>
          );
        })}
        {total > shown && <li><span className="why">{plural(total - shown, "more file", "more files")}</span></li>}
      </ul>
    </details>
  );
}

function stateLine(t: StatusTier1): string {
  return t.state === "unavailable" ? "Unavailable"
    : t.state === "models_missing"
      ? "Not set up. The model files are not downloaded yet." + (t.stats?.text_only ? " Text inside files is already searchable." : "")
    : t.paused_reason ? pausedText(t.paused_reason)
    : t.state === "indexing" ? "Indexing in the background"
    : t.queue > 0 ? waitingText(t) : "All caught up";
}

export function StatusMeaning({ t1, onSection, onResume, onRetryFfmpeg, onReveal }: { t1: StatusTier1; onSection?: (s: SettingsSection) => void; onResume?: () => void; onRetryFfmpeg?: () => void; onReveal?: (path: string) => void }) {
  const s = t1.stats;
  return (
    <Grp id="s-meaning" title="Search by meaning" label="Meaning">
      <Row title="State" desc={<span className={"st-head " + (t1.state === "indexing" || t1.state === "idle" ? "s-live" : "s-warn")}><span className="dot" />{stateLine(t1)}</span>}>
        {t1.paused_reason === "user" && onResume && <button className="gbtn pri" onClick={onResume}>Resume</button>}
        {t1.ffmpeg?.state === "failed" && onRetryFfmpeg && <button className="gbtn pri" onClick={onRetryFfmpeg}>Retry</button>}
      </Row>
      <IndexRow index={t1.index} />
      {/* Diagnostics never own the rebuild button; when the verdict says one is needed, point at the section that has it. */}
      {t1.index?.needs_rebuild && onSection && (
        <div className="grow"><button className="gchip" onClick={() => onSection("meaning")}>Rebuild → Search by meaning</button></div>
      )}
      {t1.state === "unavailable" ? (
        t1.error && <div className="grow"><span className="fr-error" role="alert">{t1.error}</span></div>
      ) : (
        <>
          <div className="grow stack">
            <div className="idx-line">
              <b>Coverage</b>
              <span className="nums">{t1.coverage == null ? "—" : formatPercent(t1.coverage)}</span>
            </div>
            <Bar value={t1.coverage} label="Indexing coverage" />
          </div>
          <Kv k="Embedded">{s ? fmt(s.done) : "—"}</Kv>
          <Kv k="Queue" title="Files waiting to be embedded">{s ? fmt(t1.queue) : "—"}</Kv>
          <Kv k="Text searchable, waiting for models" title="Their text is already searchable; the meaning vectors are added once the models are installed">
            {s ? fmt(s.text_only) : "—"}
          </Kv>
          <Reasons k="Failed" total={s ? s.failed : null} groups={t1.failed_reasons} title="Files that could not be read or embedded" onReveal={onReveal} />
          <Reasons k="Skipped" total={s ? s.skipped : null} groups={t1.skipped_reasons} title="Unsupported or legacy format, too large, no text, or ignored" onReveal={onReveal} />
          <Kv k="Files in scope">{s ? fmt(s.files) : "—"}</Kv>
          <Kv k="Speed" title="Files per second over the last minute">{t1.rate != null ? formatRate(t1.rate) : "—"}</Kv>
          <Kv k="Screenshot text recognition" title="Reads text in screenshots with Windows OCR">
            {t1.ocr_unavailable ? "unavailable — install a Windows OCR language (Settings › Time & language › Language)" : "on"}
          </Kv>
          <Kv k="Time left">{t1.eta_s != null ? `about ${formatDuration(t1.eta_s)}` : "—"}</Kv>
          {t1.error && <div className="grow"><span className="fr-error" role="alert">Last error: {t1.error}</span></div>}
        </>
      )}
    </Grp>
  );
}

/** The one rebuild control (Settings › Search by meaning › Maintenance). Status deep-links here
 *  instead of rendering its own copy, so there is exactly one mutation path. */
export function RebuildRow({ canRebuild, rebuilding, onRebuild }: { canRebuild: boolean; rebuilding: boolean; onRebuild: () => void }) {
  const [ask, setAsk] = useState(false);
  useEffect(() => { if (!canRebuild) setAsk(false); }, [canRebuild]);
  if (!ask) {
    return (
      <Row id="rebuild" title="Rebuild meaning index" desc="Forget every embedding and index the folders again">
        <button className="gbtn" disabled={!canRebuild || rebuilding} onClick={() => setAsk(true)}
                title={canRebuild ? "Forget every embedding and index the folders again" : "Search by meaning is not available"}>
          {rebuilding ? "Rebuilding…" : "Rebuild…"}
        </button>
      </Row>
    );
  }
  return (
    <div className="grow wrap" role="alertdialog" aria-label="Confirm rebuild">
      <div className="gtxt"><b>Delete the meaning index and embed every file again?</b><span>This can take a while. Name search is not affected.</span></div>
      <div className="gctl">
        <button className="gbtn pri" autoFocus onClick={() => { setAsk(false); onRebuild(); }}>Rebuild</button>
        <button className="gbtn" onClick={() => setAsk(false)}>Cancel</button>
      </div>
    </div>
  );
}

/** The on-demand extraction cache (Settings › Search by meaning › Maintenance): pages "Extract
 *  text" has already read, kept so re-opens answer instantly. Clearing only makes the next
 *  extraction re-run — it never touches the index or the embeddings. */
export function ParseCacheRow({ pages, disabled, onClear }: { pages: number; disabled: boolean; onClear: () => void }) {
  const [ask, setAsk] = useState(false);
  if (!ask) {
    return (
      <Row id="parseCache" title="Extracted text cache" desc={'Pages already read by "Extract text", kept for instant re-opens'}>
        <span className="rr-chip" role="status">{pages} {pages === 1 ? "page" : "pages"}</span>
        <button className="gbtn" disabled={disabled || pages === 0} onClick={() => setAsk(true)}
                title={pages > 0 ? "Drop the saved extractions; the next extract reads the parser again" : "Nothing cached yet"}>
          Clear…
        </button>
      </Row>
    );
  }
  return (
    <div className="grow wrap" role="alertdialog" aria-label="Confirm cache clear">
      <div className="gtxt"><b>Drop every saved extraction?</b><span>The next "Extract text" of the same content runs the parser again. Nothing else changes.</span></div>
      <div className="gctl">
        <button className="gbtn pri" autoFocus onClick={() => { setAsk(false); onClear(); }}>Clear</button>
        <button className="gbtn" onClick={() => setAsk(false)}>Cancel</button>
      </div>
    </div>
  );
}

const backendName = (m: StatusModels) => (m.backend === "cuda12" ? "CUDA 12" : m.backend === "vulkan" ? "Vulkan" : "CPU");

/** Whether the meaning index matches this build (Settings › Search by meaning and Status › Meaning).
 *  After an app update this is the row that answers "does my index need a rebuild?": the app
 *  compares the index stamp with what this build expects, and probe vectors decide a changed
 *  engine build. Rebuilds always start by themselves — the row only says what happened. */
export function IndexRow({ index }: { index: StatusIndex | null }) {
  if (!index) return null;
  const sub = [
    index.stamped_unix != null ? `Built ${formatDate(index.stamped_unix * 1000)}` : null,
    index.app_version ? `last checked with WinSeek ${index.app_version}` : null,
  ].filter(Boolean).join(" · ");
  const v = index.verdict;
  let value: string;
  let title = "Compares how the index was built with what this version expects.";
  if (index.state === "current") {
    value = "No rebuild needed";
  } else if (index.state === "build_drift") {
    if (v?.kind === "kept") {
      value = "Still compatible — no rebuild needed";
      title = `After the engine update the probe vectors still match (cosine ${v.cos?.toFixed(5) ?? "n/a"}): every embedding is kept.`;
    } else if (v && (v.kind === "moved" || v.kind === "no_baseline" || v.kind === "unverified")) {
      value = "Rebuilding for the new engine";
      title = "The engine update changed the embeddings, so the index is re-embedded automatically (see the progress above).";
    } else {
      value = "Engine updated — checked before the next indexing run";
      title = "This build was compiled with a different llama.cpp; the index is verified against probe vectors before it is reused.";
    }
  } else {
    value = "New format — re-embedding automatically";
    title = "This version uses a different index layout, so every file is embedded again (see the progress above).";
  }
  return (
    <Kv k="Index" title={title} sub={sub || undefined}>
      {value}
    </Kv>
  );
}

function Files({ files }: { files: StatusModelFile[] }) {
  return (
    <>
      {files.map((f) => (
        <Kv key={f.name} k={`${f.role === "model" ? "Model" : "Vision projector"} · ${f.name}`}>
          <span className={f.bytes == null ? "st-miss" : undefined}>
            {f.bytes == null ? `Missing (${formatSize(f.expected_bytes)})` : f.bytes === f.expected_bytes ? formatSize(f.bytes) : `${formatSize(f.bytes)} of ${formatSize(f.expected_bytes)}`}
          </span>
        </Kv>
      ))}
    </>
  );
}

const profileName = (p: StatusParser["profile"]) => p.charAt(0).toUpperCase() + p.slice(1);

/** One model / parser server row. The state stays a short value; the unload behaviour sits on its own
 *  muted line below, because the idle countdown ticks every poll (and busy polls omit it), which used
 *  to re-wrap the value between one and two lines every second. */
function ServerRow({ k, sv, fast }: { k: string; sv: StatusModels["server"]; fast: boolean }) {
  const sub = !sv.running ? `Starts when needed and unloads after ${formatDuration(sv.idle_unload_s)} idle.`
    : fast ? "Keeps models loaded while the app is open."
    : sv.unload_in_s != null ? `Frees GPU memory in ${formatClock(sv.unload_in_s)} if idle`
    : "Frees GPU memory when idle";
  return <Kv k={k} sub={sub}>{sv.running ? `Running${sv.port != null ? ` on port ${sv.port}` : ""}` : "Not running"}</Kv>;
}

/** The document parser: files, server, queue, profile and the routing thresholds. */
function ParserRows({ p }: { p: StatusParser }) {
  const sv = p.server;
  const q = p.queue;
  const r = p.routing;
  const run = p.run;
  const handled = run ? run.done + run.failed + run.skipped : 0;
  return (
    <Grp title="Document parser">
      <Kv k="Document parser" title="PaddleOCR-VL reads scans, receipts and screenshots into text and tables, in 100+ languages">
        {p.model_id}
        {p.present ? " · installed" : <span className="st-miss"> · not installed (optional, add it in Setup)</span>}
      </Kv>
      <ServerRow k="Parser server" sv={sv} fast={p.profile === "fast"} />
      {run && run.total > 0 && (
        <Kv k="Parse progress" title="The pages handled since this round of reading started — not the all-time total">
          {run.left > 0
            ? `${fmt(handled)} of ${fmt(run.total)} pages${run.left ? ` · ${fmt(run.left)} left` : ""}${run.failed ? ` · ${fmt(run.failed)} failed` : ""}`
            : run.ended_unix != null
            ? `${fmt(run.total)} pages read in ${formatDuration(Math.max(0, run.ended_unix - run.started_unix))}`
            : `${fmt(run.total)} pages read`}
        </Kv>
      )}
      {run && run.total > 0 && run.ended_unix == null && run.left > 0 && (
        <div className="grow stack">
          <div className="tl-strip" role="img"
               aria-label={`Parse timeline: ${fmt(handled)} pages read, ${fmt(p.live?.pages ?? 0)} reading now, ${fmt(Math.max(0, run.left - (p.live?.pages ?? 0)))} queued`}>
            <i className="tl-done" style={{ width: `${Math.min(100, (handled / run.total) * 100)}%` }} />
            <i className="tl-now" style={{ width: `${Math.min(100, ((p.live?.pages ?? 0) / run.total) * 100)}%` }} />
          </div>
          <div className="tl-key" aria-hidden="true">
            <span><i className="tl-done" />read</span>
            <span><i className="tl-now" />reading now</span>
            <span><i className="tl-q" />queued</span>
          </div>
        </div>
      )}
      {p.live && (
        <Kv k="Now reading" title="The page batch the document parser has in flight">
          {fileName(p.live.path)} · {fmt(p.live.pages)} {p.live.pages === 1 ? "page" : "pages"}
        </Kv>
      )}
      <Kv k="Parse queue" title="Images and scanned pages waiting for, finished by, skipped by, or given up on by the document parser">
        {fmt(q.queued)} queued · {fmt(q.done)} done · {fmt(q.skipped)} skipped · {fmt(q.failed)} failed
      </Kv>
      <Kv k="Parse speed" title="Pages per minute over the last minute, and how long the queue still needs">
        {p.rate != null
          ? `${formatPages(p.rate)}${p.eta_s != null && q.queued > 0 ? ` · about ${formatDuration(p.eta_s)} left` : ""}`
          : "—"}
      </Kv>
      <Kv k="Profile" title="Performance profile (Settings)">{profileName(p.profile)}</Kv>
      <Kv k="Parser routing thresholds" title="Which images go to the parser. Tuned = measured on a labelled set of documents and photos.">
        {r.provisional ? "provisional" : "tuned"} · document score ≥ {r.doc_min}, margin ≥ {r.doc_margin}, screenshots from {r.screenshot_min_chars} characters
      </Kv>
      <Files files={p.files} />
    </Grp>
  );
}

export function Models({ m }: { m: StatusModels }) {
  const sv = m.server;
  return (
    <>
      <Grp id="s-models" title="Models" label="Models">
        <Kv k="llama.cpp">
          {m.llama_build} · {backendName(m)}{m.gpu ? ` · ${m.gpu}` : ""}
          {!m.llama_present && <span className="st-miss"> · not installed</span>}
        </Kv>
        <Kv k="PDF engine" title="pdfium reads PDF text and draws the pages for scans and the preview">
          pdfium {m.pdfium.build}
          {m.pdfium.present
            ? ` · ${m.pdfium.source === "override" ? "dev override" : "installed"}${m.pdfium.bytes != null ? ` (${formatSize(m.pdfium.bytes)})` : ""}`
            : <span className="st-miss"> · not installed (downloads when a PDF is found, {formatSize(m.pdfium.expected_bytes)})</span>}
        </Kv>
        <Kv k="Embedder">{m.model_id} · {m.profile} profile · {m.quant}</Kv>
        <ServerRow k="Server" sv={sv} fast={m.profile === "fast"} />
        <Files files={m.files} />
      </Grp>
      <ParserRows p={m.parser} />
    </>
  );
}
