// The full window's Dictionary page: every matching source stacked in the user's order, a chip
// bar that filters the stack, cross-reference lookups with a bounded history, and the miss
// state. The card body is the popup's own (DictCard.tsx), so the two surfaces cannot drift.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { Backend, DictResult } from "./types";
import { MissBody, SourcePane, sourceChip } from "./DictCard";
import { IChevL, ISearch } from "./icons";

/** History depth: enough to retrace a reading session, cleared when the app exits (memory only). */
export const DICT_HISTORY = 50;

export default function Dictionary({ backend, active = true, ask, chrome, onBack, onError }: {
  backend: Backend;
  /** The page is visible; a hidden page owns no keys. */
  active?: boolean;
  /** A lookup the popup asked for ("+N more sources"); `seq` makes the same word ask again. */
  ask?: { word: string; seq: number } | null;
  chrome?: ReactNode;
  onBack?: () => void;
  onError?: (e: unknown) => void;
}) {
  const [q, setQ] = useState("");
  const [word, setWord] = useState("");
  const [res, setRes] = useState<DictResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [only, setOnly] = useState<string | null>(null);
  const [nav, setNav] = useState<{ words: string[]; at: number }>({ words: [], at: -1 });
  const inputRef = useRef<HTMLInputElement>(null);
  const lastSeq = useRef(0);

  /** Commit a word: the history is linear, so a lookup after stepping back drops the branch. */
  const go = useCallback((raw: string) => {
    const w = raw.trim();
    if (!w) return;
    setQ(w);
    setWord(w);
    setOnly(null);
    inputRef.current?.focus();
    setNav((n) => {
      const words = n.words.slice(0, n.at + 1);
      if (words[words.length - 1] !== w) words.push(w);
      const kept = words.slice(-DICT_HISTORY);
      return { words: kept, at: kept.length - 1 };
    });
  }, []);

  /** Back / forward through the lookups made on this page. */
  const step = useCallback((d: number) => {
    const at = nav.at + d;
    if (at < 0 || at >= nav.words.length) return;
    const w = nav.words[at]!;
    setNav({ words: nav.words, at });
    setQ(w);
    setWord(w);
    setOnly(null);
  }, [nav]);

  useEffect(() => {
    if (!ask || ask.seq === lastSeq.current) return;
    lastSeq.current = ask.seq;
    go(ask.word);
  }, [ask, go]);

  useEffect(() => {
    const w = word.trim();
    if (!w) { setRes(null); return; }
    let dead = false;
    setLoading(true);
    const t = window.setTimeout(() => {
      backend.dictLookup(w)
        .then((r) => { if (!dead) { setRes(r); setLoading(false); } })
        .catch((e: unknown) => { if (!dead) { setRes(null); setLoading(false); onError?.(e); } });
    }, 120);
    return () => { dead = true; window.clearTimeout(t); };
  }, [backend, word, onError]);

  const sources = res?.sources ?? [];
  const shown = useMemo(() => sources.filter((s) => only === null || s.lang === only), [sources, only]);
  const canBack = nav.at > 0;
  const canForward = nav.at >= 0 && nav.at < nav.words.length - 1;

  useEffect(() => {
    // A lookup asked from the popup focuses the box: the next word is one keystroke away.
    if (active && ask) inputRef.current?.focus();
  }, [active, ask]);

  // Alt+←/→ travels the history wherever the focus is on the page (a gloss link, a chip, the
  // list). The box handles its own keys, so it is skipped here to avoid stepping twice.
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (!e.altKey || (e.key !== "ArrowLeft" && e.key !== "ArrowRight")) return;
      if (e.target === inputRef.current) return;
      e.preventDefault();
      step(e.key === "ArrowLeft" ? -1 : 1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, step]);

  return (
    <div className="lib-main dict-page">
      <div className="tbar">
        <h1>Dictionary</h1>
        <span className="nfilter dictq">
          <ISearch size={14} />
          <input ref={inputRef} value={q} onChange={(e) => setQ(e.target.value)} spellCheck={false} autoComplete="off"
                 placeholder="Look up a word" aria-label="Look up a word"
                 onKeyDown={(e) => {
                   if (e.key === "Enter") { e.preventDefault(); go(q); return; }
                   if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
                     e.preventDefault();
                     step(e.key === "ArrowLeft" ? -1 : 1);
                   }
                 }} />
        </span>
        <span className="sp" />
        {nav.at >= 0 && (
          <span className="dnav">
            <button className="btn sm secondary" disabled={!canBack} title="Previous word (Alt+←)" aria-label="Previous word"
                    onClick={() => step(-1)}><IChevL size={12} /></button>
            <button className="btn sm secondary" disabled={!canForward} title="Next word (Alt+→)" aria-label="Next word"
                    onClick={() => step(1)}><IChevL size={12} className="flip" /></button>
          </span>
        )}
        {onBack && <button className="btn sm secondary" onClick={onBack} title="Back to the search (Esc)">Back to search</button>}
        {chrome}
      </div>
      <main className="lib-body dict-body">
        {!word && (
          <div className="none">
            <b>Look up a word</b>
            Type a word above, or pick one from a definition. English is built in; every other
            language answers once its pack is installed.
          </div>
        )}
        {word && loading && !res && <div className="none"><span className="spin" aria-label="Looking up" /><b>Looking up “{word}”…</b></div>}
        {word && res && sources.length === 0 && (
          <article className="defn miss dictpane">
            <MissBody word={res.word} suggestions={res.suggestions} onWord={go} />
          </article>
        )}
        {sources.length > 0 && (
          <>
            {sources.length > 1 && (
              <div className="dchips" role="tablist" aria-label="Sources">
                <button role="tab" aria-selected={only === null} className={only === null ? "on" : ""}
                        onClick={() => setOnly(null)}>All<i>{sources.length}</i></button>
                {sources.map((s) => (
                  <button key={s.lang} role="tab" aria-selected={only === s.lang} className={only === s.lang ? "on" : ""}
                          onClick={() => setOnly(only === s.lang ? null : s.lang)}>{sourceChip(s)}</button>
                ))}
              </div>
            )}
            {shown.map((s) => (
              <article className="defn dictpane" key={s.lang}>
                <div className="dpanetop">{s.name} · {s.lang.toUpperCase()} · {s.kind}</div>
                <SourcePane hit={s} word={res?.word ?? word} open onWord={go} hint={false} />
              </article>
            ))}
          </>
        )}
      </main>
    </div>
  );
}
