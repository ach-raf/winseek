import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Backend, CleanupCommand, CleanupPreview, CleanupPreviewEntry, CleanupRule, CleanupRun, CleanupTier, SystemRunResult } from "./types";
import { errText, formatSize } from "./format";
import { qk } from "./qk";
import { ICheck, IChevL, ICopy, IRefresh } from "./icons";
import { actionLabel, cleanupTotals, deleteConfirmLabel, groupRows, progressRows, resultLine, selectionTotals, TIER_META, TIER_ORDER, type CleanupRowState } from "./cleanupLogic";

const num = (n: number) => n.toLocaleString("en-US");
const cmdKey = (c: CleanupCommand) => c.label + "\u0000" + c.text;

/**
 * Clean up → Caches & system. A curated, allowlisted cleanup catalog with two comfort levels:
 * "Let winseek clean" (review, preview, confirm, permanent delete, verified report) and "Show me
 * commands" (exact commands for this PC; nothing runs here). There is no automatic/scheduled
 * cleanup: the user is always the trigger, and nothing is deleted before the confirmation screen.
 */
export function SystemCleanup({ backend, lead, active, onError }: {
  backend: Backend;
  /** The Clean up mode tabs (Suggestions | Caches & system | Disk space) shown at the start of the top bar. */
  lead?: ReactNode;
  /** This tab is the visible one (Library keep-alive): false mutes the window key handling. */
  active: boolean;
  onError: (e: unknown) => void;
}) {
  const qc = useQueryClient();
  const [mode, setMode] = useState<"clean" | "guide">("clean");
  const [view, setView] = useState<"home" | "detail" | "confirm" | "result">("home");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [openRuleId, setOpenRuleId] = useState<string | null>(null);
  const [confirmIds, setConfirmIds] = useState<string[] | null>(null);
  const [confirmSystemId, setConfirmSystemId] = useState<string | null>(null);
  const [run, setRun] = useState<CleanupRun | null>(null);
  const [sysRun, setSysRun] = useState<{ rule: CleanupRule; result: SystemRunResult } | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionErr, setActionErr] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  // Progressive scan: the catalog (metadata) renders at once, then each cache rule is measured
  // by its own query so rows fill in as folders finish — no waiting for the slowest cache.
  const catalogQ = useQuery({ queryKey: qk.cleanupCatalog, queryFn: () => backend.cleanupCatalog() });
  const catalog = catalogQ.isError ? null : catalogQ.data ?? null;
  const cacheRules = useMemo(() => (catalog ?? []).filter((r) => r.kind === "cache"), [catalog]);
  const measureQs = useQueries({
    queries: cacheRules.map((r) => ({
      queryKey: qk.cleanupRule(r.id),
      queryFn: () => backend.cleanupScanRule(r.id),
    })),
  });
  const measured = useMemo(() => {
    const m = new Map<string, CleanupRule>();
    cacheRules.forEach((r, i) => {
      const q = measureQs[i];
      if (q?.data && !q.isError) m.set(r.id, q.data);
    });
    return m;
  }, [cacheRules, measureQs]);
  const failed = useMemo(() => {
    const m = new Map<string, string>();
    cacheRules.forEach((r, i) => {
      const q = measureQs[i];
      if (q?.isError) m.set(r.id, errText(q.error));
    });
    return m;
  }, [cacheRules, measureQs]);
  const failedIds = useMemo(() => new Set(failed.keys()), [failed]);
  const fetchingIds = useMemo(() => {
    const s = new Set<string>();
    cacheRules.forEach((r, i) => {
      if (measureQs[i]?.isFetching) s.add(r.id);
    });
    return s;
  }, [cacheRules, measureQs]);
  const rows = useMemo(() => (catalog ? progressRows(catalog, measured, failedIds) : []), [catalog, measured, failedIds]);
  const rules = useMemo(() => (catalog ? catalog.map((r) => measured.get(r.id) ?? r) : null), [catalog, measured]);
  const shown = useMemo(() => rows.map((row) => row.rule), [rows]);
  const groups = useMemo(() => groupRows(rows), [rows]);
  const totals = useMemo(() => selectionTotals(shown, picked), [shown, picked]);
  const sizeTotals = useMemo(() => cleanupTotals(catalog ?? [], measured), [catalog, measured]);
  const cacheTotal = cacheRules.length;
  const resolvedCaches = measured.size + failedIds.size;
  const pendingCaches = Math.max(0, cacheTotal - resolvedCaches);
  const scanning = catalogQ.isFetching || measureQs.some((q) => q.isFetching);

  const detailRule = openRuleId && rules ? rules.find((r) => r.id === openRuleId) ?? null : null;
  const previewQ = useQuery({
    queryKey: qk.cleanupPreview(openRuleId ?? ""),
    queryFn: () => backend.cleanupPreview(openRuleId!),
    enabled: view === "detail" && !!detailRule && detailRule.kind === "cache",
  });
  const detailPreview = view === "detail" && previewQ.data?.rule_id === openRuleId ? previewQ.data : null;

  const checkIds = useMemo(() => confirmIds ?? [], [confirmIds]);
  const confirmQs = useQueries({
    queries: checkIds.map((id) => ({
      queryKey: qk.cleanupPreview(id),
      queryFn: () => backend.cleanupPreview(id),
    })),
  });
  const previewById = useMemo(() => {
    const m = new Map<string, CleanupPreview>();
    checkIds.forEach((id, i) => {
      const d = confirmQs[i]?.data;
      if (d) m.set(id, d);
    });
    return m;
  }, [checkIds, confirmQs]);
  const confirmRules = useMemo(
    () => checkIds.map((id) => rules?.find((r) => r.id === id)).filter((r): r is CleanupRule => !!r),
    [checkIds, rules],
  );
  const confirmBytes = useMemo(
    () => confirmRules.reduce((a, r) => a + (previewById.get(r.id)?.total ?? r.size), 0),
    [confirmRules, previewById],
  );
  const confirmFiles = useMemo(
    () => confirmRules.reduce((a, r) => a + (previewById.get(r.id)?.count ?? r.count), 0),
    [confirmRules, previewById],
  );
  const confirmErr = confirmQs.find((q) => q.error)?.error ?? null;
  const previewsReady = checkIds.length > 0 && checkIds.every((id) => previewById.has(id));

  const sysRule = confirmSystemId && rules ? rules.find((r) => r.id === confirmSystemId) ?? null : null;

  const copy = useCallback((text: string) => {
    backend.copyTextHtml(text).then(() => {
      setCopiedKey(text);
      window.setTimeout(() => setCopiedKey((k) => (k === text ? null : k)), 1800);
    }).catch(onError);
  }, [backend, onError]);

  const onOpenDocs = useCallback((url: string) => {
    backend.openExternal(url).catch(onError);
  }, [backend, onError]);

  const openDetail = useCallback((id: string) => {
    setOpenRuleId(id);
    setActionErr(null);
    setView("detail");
  }, []);

  const startDelete = useCallback((ids: string[]) => {
    if (ids.length === 0) return;
    setConfirmIds(ids);
    setConfirmSystemId(null);
    setActionErr(null);
    setView("confirm");
  }, []);

  const startSystem = useCallback((id: string) => {
    setOpenRuleId(id);
    setConfirmSystemId(id);
    setConfirmIds(null);
    setActionErr(null);
    setView("confirm");
  }, []);

  const cancelConfirm = useCallback(() => {
    if (busy) return; // a delete / Windows tool is in flight; let the result land first
    const wasSystem = confirmSystemId !== null;
    setConfirmIds(null);
    setActionErr(null);
    if (wasSystem) {
      setConfirmSystemId(null);
      setView("detail");
    } else {
      setView("home");
    }
  }, [busy, confirmSystemId]);

  const again = useCallback(() => {
    setRun(null);
    setSysRun(null);
    setPicked(new Set());
    setConfirmIds(null);
    setConfirmSystemId(null);
    setOpenRuleId(null);
    setActionErr(null);
    setBusy(false);
    setView("home");
    void qc.invalidateQueries({ queryKey: ["cleanup"] });
  }, [qc]);

  const doDelete = useCallback(async () => {
    if (!confirmIds || confirmIds.length === 0) return;
    setBusy(true);
    setActionErr(null);
    try {
      const res = await backend.cleanupDelete(confirmIds);
      console.info("cleanup: deleted", res.results.length, "rules, freed", res.freed, "bytes");
      setRun(res);
      setSysRun(null);
      setPicked(new Set());
      setConfirmIds(null);
      setView("result");
      void qc.invalidateQueries({ queryKey: ["cleanup"] });
    } catch (e) {
      console.error("cleanup: delete failed", e);
      setActionErr(errText(e));
    } finally {
      setBusy(false);
    }
  }, [backend, confirmIds, qc]);

  const doSystem = useCallback(async () => {
    if (!confirmSystemId || !sysRule) return;
    setBusy(true);
    setActionErr(null);
    try {
      const result = await backend.cleanupRunSystem(confirmSystemId);
      console.info("cleanup: system action", confirmSystemId, result.ok, result.message);
      setSysRun({ rule: sysRule, result });
      setRun(null);
      setConfirmSystemId(null);
      setView("result");
      void qc.invalidateQueries({ queryKey: ["cleanup"] });
    } catch (e) {
      console.error("cleanup: system action failed", e);
      setActionErr(errText(e));
    } finally {
      setBusy(false);
    }
  }, [backend, confirmSystemId, qc, sysRule]);

  // Esc / Alt+Left backs out of a drill-in or confirmation, never out of the whole Library page.
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key !== "Escape" && !(e.altKey && e.key === "ArrowLeft")) return;
      if (view === "home") return;
      // Capture phase: the Library's own Esc handler (bubble, mounted earlier) must not take the
      // key and leave the page while a drill-in or confirmation is open.
      e.preventDefault();
      e.stopPropagation();
      if (view === "confirm") { cancelConfirm(); return; }
      if (view === "detail") { setView("home"); return; }
      if (view === "result") { again(); }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active, view, cancelConfirm, again]);

  const toggle = useCallback((id: string) => {
    setPicked((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  }, []);

  const bar = (title: string, summary: string, onBack: () => void, extra?: ReactNode) => (
    <div className="cl-sub">
      <button className="btn sm" onClick={onBack} title="Back (Esc)"><IChevL size={14} />Caches &amp; system</button>
      <b>{title}</b>
      <span className="cl-sumtxt">{summary}</span>
      <span className="sp" />
      {extra}
    </div>
  );

  const modeTabs = (
    <div className="dseg sc-seg" role="tablist" aria-label="How to clean">
      <button role="tab" aria-selected={mode === "clean"} className={mode === "clean" ? "on" : ""} onClick={() => setMode("clean")}>Let winseek clean</button>
      <button role="tab" aria-selected={mode === "guide"} className={mode === "guide" ? "on" : ""} onClick={() => setMode("guide")}>Show me commands</button>
    </div>
  );

  // ---- detail: one rule, exact preview, commands, action button -----------------------------------
  if (view === "detail" && detailRule) {
    const r = detailRule;
    const isCache = r.kind === "cache";
    return (
      <div className="cl">
        {bar(r.title, `${TIER_META[r.tier].pill}${r.size > 0 ? ` · ${formatSize(r.size)} · ${num(r.count)} files` : ""}`, () => setView("home"))}
        <div className="sc-page">
          <div className="sc-detail">
            <section className="card sc-block">
              <h4>{r.title} <span className={`sc-pill ${r.tier}`}>{TIER_META[r.tier].pill}</span></h4>
              <p className="sc-lead">{r.summary}</p>
              <p className="sc-small"><b>What happens if you delete it:</b> {r.impact}</p>
            </section>
            <section className="card sc-block">
              <h4>What winseek touches</h4>
              <p className="sc-small">{r.why}</p>
              {r.roots.length > 0 && (
                <ul className="sc-roots">
                  {r.roots.map((root) => <li key={root}><code title={root}>{root}</code></li>)}
                </ul>
              )}
              {r.action && (
                <p className="sc-small">The action button runs as administrator:</p>
              )}
              {r.action && <pre className="sc-code">{r.action}</pre>}
            </section>
            {isCache && (
              <section className="card sc-block">
                <h4>Exactly what will be deleted <span>{detailPreview ? `${num(detailPreview.count)} files · ${formatSize(detailPreview.total)}` : ""}</span></h4>
                {previewQ.isLoading && <div className="cl-none"><span className="spin" aria-label="Reading folder" /> Reading the folders…</div>}
                {previewQ.isError && <div className="sc-err">Could not read these folders: {errText(previewQ.error)}</div>}
                {detailPreview && detailPreview.entries.length === 0 && <div className="cl-none">Nothing to delete right now.</div>}
                {detailPreview && detailPreview.entries.length > 0 && (
                  <>
                    <p className="sc-small">Read from disk just now. Only the contents of the folders above are removed; other apps' data and your files are not touched. Files in use are skipped and reported.</p>
                    <PreviewList entries={detailPreview.entries} />
                    {detailPreview.truncated && (
                      <div className="sc-small">Showing the {num(detailPreview.entries.length)} largest entries — {num(detailPreview.count)} files ({formatSize(detailPreview.total)}) in total will be deleted.</div>
                    )}
                  </>
                )}
              </section>
            )}
            <CommandsBlock commands={r.commands} copiedKey={copiedKey} onCopy={copy} onDocs={() => onOpenDocs(r.docs)} />
          </div>
        </div>
        <footer className="sc-foot">
          <span className="sc-foot-note">{isCache ? "Permanent deletion after you confirm on the next screen." : "Requires administrator permission (UAC)."}</span>
          <span className="sp" />
          <button className="btn secondary" onClick={() => setView("home")}>Cancel</button>
          {isCache ? (
            <button className="btn danger" disabled={!detailPreview || previewQ.isError || detailPreview.total === 0} onClick={() => startDelete([r.id])}>
              {actionLabel(r)}{detailPreview ? ` · ${formatSize(detailPreview.total)}` : ""}
            </button>
          ) : (
            <button className="btn danger" onClick={() => startSystem(r.id)}>{actionLabel(r)}</button>
          )}
        </footer>
      </div>
    );
  }

  // ---- confirmation: the last screen before anything is deleted / a system tool runs -----------
  if (view === "confirm" && sysRule) {
    const r = sysRule;
    return (
      <div className="cl">
        {bar("Confirm Windows cleanup", `${r.title} · administrator`, cancelConfirm)}
        <div className="sc-page">
          <div className="sc-confirm card">
            <h3>{r.kind === "cleanmgr" ? "Open Windows Disk Cleanup as administrator?" : "Run Microsoft's DISM cleanup as administrator?"}</h3>
            <p className="sc-lead">Windows will ask you to allow this (UAC). You can cancel that prompt and nothing will run.</p>
            <dl className="sc-facts">
              <div><dt>Exact command</dt><dd><code>{r.action ?? ""}</code></dd></div>
              <div><dt>What happens</dt><dd>{r.impact}</dd></div>
              <div><dt>Why this is safe</dt><dd>{r.why}</dd></div>
              {r.kind === "cleanmgr" && <div><dt>What to expect</dt><dd>Windows' own Disk Cleanup window opens. Pick the categories there; Windows shows each size and asks before deleting. Run the scan again afterwards.</dd></div>}
              {r.kind === "dism" && <div><dt>What to expect</dt><dd>A console window shows DISM's progress. It can take several minutes and this action cannot be undone.</dd></div>}
            </dl>
            {actionErr && <div className="sc-err" role="alert">{actionErr}</div>}
          </div>
        </div>
        <footer className="sc-foot">
          <span className="sc-foot-note">Winseek runs Microsoft's tool — not any deletion of its own.</span>
          <span className="sp" />
          <button className="btn secondary" autoFocus disabled={busy} onClick={cancelConfirm}>Cancel</button>
          <button className="btn danger" disabled={busy} onClick={() => void doSystem()}>
            {busy ? (r.kind === "dism" ? "Running DISM — see the console window…" : "Opening…") : (r.kind === "cleanmgr" ? "Open as administrator" : "Run DISM cleanup as administrator")}
          </button>
        </footer>
      </div>
    );
  }

  if (view === "confirm") {
    const totalBytes = confirmBytes;
    return (
      <div className="cl">
        {bar("Confirm permanent deletion", `${confirmRules.length} ${confirmRules.length === 1 ? "category" : "categories"} · ${num(confirmFiles)} files · ${formatSize(totalBytes)}`, cancelConfirm)}
        <div className="sc-page">
          <div className="sc-confirm card">
            <h3>Permanently delete {formatSize(totalBytes)}?</h3>
            <p className="sc-lead">These files are deleted immediately — they are <b>not</b> moved to the Recycle Bin. Winseek removes exactly the contents shown below and nothing else. Files in use are skipped and listed in the report afterwards.</p>
            {confirmErr && <div className="sc-err" role="alert">Could not read the exact file list: {errText(confirmErr)}</div>}
            <ul className="sc-confirm-list">
              {confirmRules.map((r) => {
                const pv = previewById.get(r.id);
                return (
                  <li key={r.id}>
                    <div className="sc-confirm-rule">
                      <b>{r.title}</b>
                      <span className={`sc-pill ${r.tier}`}>{TIER_META[r.tier].pill}</span>
                      <span className="sc-confirm-size">{pv ? `${num(pv.count)} files · ${formatSize(pv.total)}` : "reading file list…"}</span>
                    </div>
                    <ul className="sc-roots">
                      {r.roots.map((root) => <li key={root}><code title={root}>{root}</code></li>)}
                    </ul>
                    {pv && pv.entries.length > 0 && (
                      <>
                        <PreviewList entries={pv.entries.slice(0, 4)} />
                        {(pv.truncated || pv.entries.length > 4) && (
                          <div className="sc-small">… and more — {num(pv.count)} files ({formatSize(pv.total)}) in total. Open Details for the full preview and commands.</div>
                        )}
                      </>
                    )}
                  </li>
                );
              })}
            </ul>
            {actionErr && <div className="sc-err" role="alert">{actionErr}</div>}
          </div>
        </div>
        <footer className="sc-foot">
          <span className="sc-foot-note">Permanent — this cannot be undone.</span>
          <span className="sp" />
          <button className="btn secondary" autoFocus disabled={busy} onClick={cancelConfirm}>Cancel</button>
          <button className="btn danger" disabled={busy || !previewsReady || !!confirmErr} onClick={() => void doDelete()}>
            {busy ? "Deleting…" : !previewsReady ? "Reading exact file list…" : deleteConfirmLabel(confirmRules.length, formatSize(totalBytes))}
          </button>
        </footer>
      </div>
    );
  }

  // ---- result: what actually happened, verified -------------------------------------------------
  if (view === "result" && (run || sysRun)) {
    const title = sysRun ? sysRun.rule.title : "Cleanup finished";
    return (
      <div className="cl">
        {bar(title, sysRun ? (sysRun.result.ok ? "Done" : "Finished with a warning") : `${formatSize(run!.freed)} removed`, again)}
        <div className="sc-page">
          {sysRun && (
            <div className={"card sc-block sc-result " + (sysRun.result.ok ? "ok" : "warn")}>
              <h4>{sysRun.result.ok ? "Windows tool finished" : "Windows tool reported a problem"}</h4>
              <p className="sc-lead">{sysRun.result.message}</p>
              <p className="sc-small">Command: <code>{sysRun.rule.action ?? sysRun.rule.id}</code></p>
            </div>
          )}
          {run && (
            <>
              <div className="card sc-block sc-result ok">
                <h4>Deleted <span>{formatSize(run.freed)}</span></h4>
                {run.disk_free_before !== null && run.disk_free_after !== null && run.verified_freed !== null && (
                  <p className="sc-small">
                    Free space measured before and after: {formatSize(run.disk_free_before)} → {formatSize(run.disk_free_after)}
                    {" "}({run.verified_freed >= 0 ? "+" : "−"}{formatSize(Math.abs(run.verified_freed))}). Other programs may write at the same time, so the measured change can differ slightly from the bytes removed.
                  </p>
                )}
                <p className="sc-small">Deleted files are gone permanently. Apps rebuild or re-download these caches the next time they need them.</p>
              </div>
              <ul className="sc-results">
                {run.results.map((rr) => (
                  <li key={rr.rule_id}>
                    <div className="sc-result-row">
                      <b>{rr.title}</b>
                      <span>{formatSize(rr.freed)}</span>
                    </div>
                    <div className="sc-small">{resultLine(rr)}</div>
                    {rr.skipped_samples.length > 0 && (
                      <div className="sc-small sc-skip">
                        Files in use (kept): {rr.skipped_samples.slice(0, 4).map((p) => p.split("\\").pop() || p).join(", ")}
                        {rr.skipped > 4 ? `, +${num(rr.skipped - 4)} more` : ""}
                        <span className="sc-skip-detail"> — close the app using them and run the scan again to remove them.</span>
                      </div>
                    )}
                    {rr.error_samples.length > 0 && (
                      <ul className="sc-errs">
                        {rr.error_samples.slice(0, 4).map((s) => <li key={s}><code title={s}>{s}</code></li>)}
                        {rr.errors > 4 && <li>… and {num(rr.errors - 4)} more failures</li>}
                      </ul>
                    )}
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
        <footer className="sc-foot">
          <span className="sc-foot-note">Run the scan again to refresh the sizes.</span>
          <span className="sp" />
          <button className="btn primary" onClick={again}>Scan again</button>
        </footer>
      </div>
    );
  }

  // ---- home: summary, review list or command guide ----------------------------------------------
  const total = sizeTotals.safe + sizeTotals.rebuildable;
  const fig = (n: number) => (measured.size === 0 && pendingCaches > 0 ? "…" : formatSize(n));
  return (
    <div className="cl">
      <div className="cl-modes">
        {lead}
        {modeTabs}
        <span className="sp" />
        {!catalogQ.isLoading && pendingCaches > 0 && (
          <span className="sc-progress" role="status" aria-live="polite">
            <span className="spin" aria-hidden="true" />Measuring caches… {resolvedCaches} of {cacheTotal}
          </span>
        )}
        <button className="btn sm su-ref" onClick={() => void qc.invalidateQueries({ queryKey: ["cleanup"] })} title="Measure again" disabled={scanning}>
          <IRefresh size={14} />{scanning ? "Scanning…" : "Rescan"}
        </button>
      </div>

      {catalogQ.isLoading && (
        <div className="lg-empty"><span className="spin" aria-label="Loading cleanup categories" /><strong>Loading cleanup categories…</strong><span>Sizes fill in as each folder is measured — nothing is deleted while scanning.</span></div>
      )}

      {catalogQ.isError && (
        <div className="lg-empty">
          <strong>Could not scan the caches</strong>
          <span>{errText(catalogQ.error)}</span>
          <button className="btn sm" onClick={() => void catalogQ.refetch()}>Try again</button>
        </div>
      )}

      {catalog && rules && (
        <div className="sc-page">
          <div className="sc-top card">
            <div className="sc-figure hl"><small>Can be freed from caches &amp; leftovers</small><b>{fig(total)}</b></div>
            <div className="sc-figure"><small>Safe caches</small><b>{fig(sizeTotals.safe)}</b></div>
            <div className="sc-figure"><small>Re-downloadable</small><b>{fig(sizeTotals.rebuildable)}</b></div>
            <p className="sc-top-note">
              Winseek only touches the folders listed under each category. <b>Your own files</b> (Documents, Desktop, Pictures, Downloads) are never deleted here.
              {mode === "clean" ? " Nothing is deleted until you review and confirm — and deletion is permanent (not the Recycle Bin)." : " Winseek does not run anything in this view: copy a command and run it yourself."}
            </p>
          </div>

          {mode === "guide" ? (
            shown.length === 0
              ? <div className="lg-empty"><strong>Nothing found to clean</strong><span>No cache folders on this PC currently match the catalog.</span></div>
              : TIER_ORDER.map((tier) => {
                const list = groups[tier];
                if (list.length === 0) return null;
                return (
                  <section key={tier} className="sc-sec">
                    <div className="sc-sec-h"><h4>{TIER_META[tier].title}</h4><span>{TIER_META[tier].hint}</span></div>
                    {list.map((row) => (
                      <GuideCard
                        key={row.rule.id}
                        rule={row.rule}
                        state={row.state}
                        fetching={fetchingIds.has(row.rule.id)}
                        errorText={failed.get(row.rule.id)}
                        copiedKey={copiedKey}
                        onCopy={copy}
                        onOpen={() => openDetail(row.rule.id)}
                      />
                    ))}
                  </section>
                );
              })
          ) : (
            <>
              {TIER_ORDER.map((tier) => {
                const list = groups[tier];
                if (list.length === 0) return null;
                return (
                  <section key={tier} className="sc-sec">
                    <div className="sc-sec-h"><h4>{TIER_META[tier].title}</h4><span>{TIER_META[tier].hint}</span></div>
                    <div className="sc-list">
                      {list.map((row) => (
                        <RuleRow
                          key={row.rule.id}
                          rule={row.rule}
                          state={row.state}
                          fetching={fetchingIds.has(row.rule.id)}
                          errorText={failed.get(row.rule.id)}
                          on={row.rule.kind === "cache" && picked.has(row.rule.id)}
                          selected={row.rule.kind === "cache" && picked.has(row.rule.id)}
                          onToggle={() => toggle(row.rule.id)}
                          onOpen={() => openDetail(row.rule.id)}
                        />
                      ))}
                    </div>
                  </section>
                );
              })}
              <p className="sc-foot-note sc-bottom-note">
                Large files, duplicates and old screenshots from your own folders are in <b>Suggestions</b>. Winseek never cleans the registry, never deletes WinSxS by hand, and never runs anything automatically.
              </p>
            </>
          )}
        </div>
      )}

      {mode === "clean" && rules && totals.count > 0 && (
        <div className="selbar" role="region" aria-label="Selection">
          <span>{totals.count} {totals.count === 1 ? "category" : "categories"} selected · {formatSize(totals.bytes)} · {num(totals.files)} files</span>
          <button className="btn sm ghost" onClick={() => setPicked(new Set())}>Clear</button>
          <button className="btn danger" onClick={() => startDelete(totals.ids)}>Delete selected permanently…</button>
        </div>
      )}
    </div>
  );
}

function tierOrder(tier: CleanupTier) {
  return TIER_ORDER.indexOf(tier);
}

function RuleRow({ rule, state, fetching, errorText, on, selected, onToggle, onOpen }: {
  rule: CleanupRule;
  state: CleanupRowState;
  fetching: boolean;
  errorText?: string;
  on: boolean;
  selected: boolean;
  onToggle: () => void;
  onOpen: () => void;
}) {
  const isCache = rule.kind === "cache";
  const pending = isCache && state === "pending";
  const failed = isCache && state === "failed";
  return (
    <div className={"sc-row" + (selected ? " on" : "") + (pending ? " pending" : "") + (failed ? " failed" : "")}>
      {isCache ? (
        <button
          type="button"
          className={"ck" + (on ? " on" : "")}
          role="checkbox"
          aria-checked={on}
          aria-label={`Select ${rule.title}`}
          disabled={state !== "ready"}
          title={pending ? "Still measuring this folder" : failed ? "Could not measure this folder" : undefined}
          onClick={onToggle}
        ><ICheck size={12} /></button>
      ) : (
        <span className="sc-ck-sp" aria-hidden="true" />
      )}
      <div className="sc-row-main">
        <button type="button" className="sc-row-title" onClick={onOpen} title="Open details and exact file list">
          {rule.title}
          <span className={`sc-pill ${rule.tier}`}>{TIER_META[rule.tier].pill}</span>
        </button>
        <div className="sc-row-sum">{rule.summary}</div>
        <div className="sc-row-impact">{rule.impact}</div>
      </div>
      <div className="sc-size">
        {isCache ? pending ? (
          <>
            <b className="sc-measuring"><span className="spin" aria-hidden="true" />Measuring…</b>
            <small>reading folder</small>
          </>
        ) : failed ? (
          <>
            <b title={errorText}>—</b>
            <small className="sc-fail" title={errorText}>Couldn't measure</small>
          </>
        ) : (
          <>
            <b>{formatSize(rule.size)}{fetching && <span className="spin sc-refreshing" aria-label="Updating" />}</b>
            <small>{rule.count > 0 ? `${num(rule.count)} files` : ""}</small>
          </>
        ) : (
          <>
            <b>Windows tool</b>
            <small>admin</small>
          </>
        )}
      </div>
      <button className="btn sm" onClick={onOpen}>{isCache ? "Details" : "Review"}</button>
    </div>
  );
}

function PreviewList({ entries }: { entries: CleanupPreviewEntry[] }) {
  return (
    <ul className="sc-preview">
      {entries.map((e) => (
        <li key={e.path}>
          <code title={e.path}>{e.path}</code>
          <span>
            {e.is_dir && e.files > 1 ? `${num(e.files)} files · ` : ""}
            {formatSize(e.size)}
          </span>
        </li>
      ))}
    </ul>
  );
}

function CommandsBlock({ commands, copiedKey, onCopy, onDocs }: {
  commands: CleanupCommand[];
  copiedKey: string | null;
  onCopy: (text: string) => void;
  onDocs: () => void;
}) {
  return (
    <section className="card sc-block">
      <h4>Do it yourself — exact commands for this PC</h4>
      <p className="sc-small">Winseek does not run these for you. Copy one into PowerShell or Windows Terminal. Commands marked PowerShell delete the same folders Winseek would; the tool commands use the tool's own safe cleanup.</p>
      <ul className="sc-cmds">
        {commands.map((c) => (
          <li key={cmdKey(c)}>
            <div className="sc-cmd-h">
              <span>{c.label}</span>
              <button className="btn sm" onClick={() => onCopy(c.text)}>
                {copiedKey === c.text ? "Copied" : <><ICopy size={12} /> Copy</>}
              </button>
            </div>
            <pre className="sc-code">{c.text}</pre>
          </li>
        ))}
      </ul>
      <button className="btn sm quiet sc-docs" onClick={onDocs}>Official documentation</button>
    </section>
  );
}

function GuideCard({ rule, state, fetching, errorText, copiedKey, onCopy, onOpen }: {
  rule: CleanupRule;
  state: CleanupRowState;
  fetching: boolean;
  errorText?: string;
  copiedKey: string | null;
  onCopy: (text: string) => void;
  onOpen: () => void;
}) {
  const isCache = rule.kind === "cache";
  const pending = isCache && state === "pending";
  const failed = isCache && state === "failed";
  return (
    <article className="card sc-guide-card" data-tier={tierOrder(rule.tier)}>
      <div className="sc-guide-head">
        <div>
          <b>{rule.title}</b>
          <span className={`sc-pill ${rule.tier}`}>{TIER_META[rule.tier].pill}</span>
          <div className="sc-row-sum">{rule.summary}</div>
          <div className="sc-row-impact">{rule.impact}</div>
        </div>
        <div className="sc-guide-right">
          {!isCache ? <b>Windows tool</b> : pending ? (
            <b className="sc-measuring"><span className="spin" aria-hidden="true" />Measuring…</b>
          ) : failed ? (
            <><b title={errorText}>—</b><small className="sc-fail" title={errorText}>Couldn't measure</small></>
          ) : (
            <><b>{formatSize(rule.size)}{fetching && <span className="spin sc-refreshing" aria-label="Updating" />}</b>{rule.count > 0 && <small>{num(rule.count)} files</small>}</>
          )}
          <button className="btn sm" onClick={onOpen}>Details</button>
        </div>
      </div>
      {rule.roots.length > 0 && (
        <ul className="sc-roots sc-guide-roots">
          {rule.roots.map((root) => <li key={root}><code title={root}>{root}</code></li>)}
        </ul>
      )}
      <ul className="sc-cmds">
        {rule.commands.map((c) => (
          <li key={cmdKey(c)}>
            <div className="sc-cmd-h">
              <span>{c.label}</span>
              <button className="btn sm" onClick={() => onCopy(c.text)}>
                {copiedKey === c.text ? "Copied" : <><ICopy size={12} /> Copy</>}
              </button>
            </div>
            <pre className="sc-code">{c.text}</pre>
          </li>
        ))}
      </ul>
    </article>
  );
}
