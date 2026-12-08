// The dictionary card, shared by the popup's Definition row and the full window's Dictionary
// page. One markup, two surfaces: the popup wraps `SourcePane`/`MissBody` in a selectable row,
// the full window stacks one `SourcePane` per matching source. Styles live in search.css.
import type { DictResult, DictSuggestion, SourceHit } from "./types";

/** Parts of speech as the labels a reader expects. */
export const POS_NAME: Record<string, string> = { n: "noun", v: "verb", a: "adjective", s: "adjective", r: "adverb" };

/** The dictionary name a chip shows: the first source of a ` + `-joined provenance, without the
 *  build note ("Wiktionary (Wiktextract)" -> "Wiktionary", "WordNet 3.0 + CMUdict" -> "WordNet 3.0"). */
export function sourceName(hit: SourceHit): string {
  const first = hit.source.split(" + ")[0]?.trim() ?? "";
  return first.replace(/\s*\(.*\)\s*$/, "") || hit.kind;
}

/** `English · WordNet 3.0`, the source chip both surfaces show. An imported dictionary's name
 *  is its provenance: the file on disk adds nothing a reader wants in a chip. */
export function sourceChip(hit: SourceHit): string {
  if (hit.kind === "imported") return hit.name;
  return `${hit.name} · ${sourceName(hit)}`;
}

/** A gloss with every word the pack itself can answer for rendered as a cross-reference.
 *  The backend returns the words verbatim; the split rule here is the same one
 *  (`[^\p{L}\p{M}\p{N}]`), so a token either matches or it does not — no normalisation in
 *  TypeScript. */
export function GlossLinks({ text, linked, onWord }: { text: string; linked: Set<string>; onWord?: (word: string) => void }) {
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

/** The star in the card header: one word, saved or not (Dictionary.app's vocabulary list). */
function StarButton({ on, toggle, word }: { on: boolean; toggle: () => void; word: string }) {
  return (
    <button type="button" className={"dstar" + (on ? " on" : "")} tabIndex={-1} aria-pressed={on}
            title={on ? `Remove “${word}” from Saved words` : `Save “${word}”`}
            aria-label={on ? `Remove ${word} from Saved words` : `Save ${word}`}
            onMouseDown={(e) => e.preventDefault()}
            onClick={(e) => { e.stopPropagation(); toggle(); }}>
      <svg viewBox="0 0 24 24" width="15" height="15" aria-hidden
           fill={on ? "currentColor" : "none"} stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round">
        <path d="M12 3.6l2.6 5.3 5.8.8-4.2 4.1 1 5.8-5.2-2.7-5.2 2.7 1-5.8L3.6 9.7l5.8-.8z" />
      </svg>
    </button>
  );
}

/** One source's answer: headword, IPA, chip, `via_form`, senses (two unless `open`), and —
 *  expanded — examples, cross-reference words, related words, translations and the licence. */
export function SourcePane({ hit, word, open, onToggle, onWord, hint = true, star, tag }: {
  hit: SourceHit; word: string; open: boolean;
  onToggle?: () => void; onWord?: (word: string) => void;
  /** The popup's "Space expands" hint; the full-window stack has nothing to toggle. */
  hint?: boolean;
  /** Star state + action for the header (the word is saved by headword). */
  star?: { on: boolean; toggle: () => void };
  /** Where the Look Up hotkey took the word from ("From your selection"). */
  tag?: string;
}) {
  const entries = hit.entries;
  const first = entries[0];
  const all = entries.flatMap((e) => e.senses.map((s) => ({ pos: e.pos, gloss: s.gloss, examples: s.examples })));
  const senses = open ? all : all.slice(0, 2);
  const linked = new Set(hit.linked ?? []);
  const related = [...new Set(entries.flatMap((e) => e.related.map((r) => r.lemma)))];
  const translations = [...new Map(entries.flatMap((e) => e.translations).map((t) => [t.target_lang + "\u0000" + t.lemma, t])).values()];
  return (
    <>
      <div className="dhead">
        <span className="dword">{first?.headword ?? word}</span>
        {first?.ipa && <span className="dipa">/{first.ipa}/</span>}
        <span className="dfrom">{sourceChip(hit)}</span>
        {tag && <span className="dfrom dtag">{tag}</span>}
        {hit.via_form && <span className="dfrom">{hit.via_form} → <b>{first?.headword}</b></span>}
        {hint ? (
          <span className="dhint" onClick={onToggle ? (e) => { e.stopPropagation(); onToggle(); } : undefined}>
            {open ? "Space collapses" : `${all.length} sense${all.length === 1 ? "" : "s"} · Space expands`}
          </span>
        ) : <span className="dhint" />}
        {star && <StarButton on={star.on} toggle={star.toggle} word={first?.headword ?? word} />}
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
    </>
  );
}

/** A miss: the word, then the pack's suggestions as chips (click = look that word up). */
export function MissBody({ word, suggestions, onWord, tag }: {
  word: string; suggestions: DictSuggestion[]; onWord?: (word: string) => void;
  /** Where the Look Up hotkey took the word from. */
  tag?: string;
}) {
  const chips = suggestions.slice(0, 8);
  return (
    <>
      <div className="dhead">
        <span className="dword">{word}</span>
        <span className="dfrom">No entry</span>
        {tag && <span className="dfrom dtag">{tag}</span>}
      </div>
      <p className="dgloss">No entry for <b>{word}</b>{chips.length ? " — did you mean:" : "."}</p>
      {chips.length > 0 && (
        <p className="dsug">{chips.map((s) => (
          <button key={s.lang + "\u0000" + s.word} type="button" tabIndex={-1} title={`Look up “${s.word}”`}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={(e) => { e.stopPropagation(); onWord?.(s.word); }}>{s.word}</button>
        ))}</p>
      )}
    </>
  );
}

/** The popup card's body: the first source with a hit, otherwise the miss card. */
export function DefinitionBody({ result, open, onToggle, onWord, star, tag }: {
  result: DictResult; open: boolean; onToggle?: () => void; onWord?: (word: string) => void;
  star?: { on: boolean; toggle: () => void };
  /** Where the Look Up hotkey took the word from (popup card only). */
  tag?: string;
}) {
  const hit = result.sources[0];
  if (!hit) return <MissBody word={result.word} suggestions={result.suggestions} onWord={onWord} tag={tag} />;
  return <SourcePane hit={hit} word={result.word} open={open} onToggle={onToggle} onWord={onWord} star={star} tag={tag} />;
}
