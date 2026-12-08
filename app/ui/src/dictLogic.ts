// When a typed search should also ask the dictionary, and what exactly to ask for.
// Pure (no imports besides types) so node --test can load it.
//
// Spotlight's rule, adapted to a file search box: a bare single word is looked up in every
// enabled dictionary, and "define <phrase>" asks for a phrase the English pack may carry
// ("ice cream"). Everything else stays a pure file search — a project name with two words
// must not turn into a dictionary lookup.

import type { Parsed } from "./filters.ts";
import type { DictResult } from "./types.ts";

/** A dictionary trigger carries no filters and no path punctuation. */
function cleanParse(p: Pick<Parsed, "chips" | "kind" | "ext" | "date" | "size">): boolean {
  return p.chips.length === 0 && !p.kind && !p.ext && !p.date && !p.size;
}

/** Scripts that write a word in one or two characters: a single character is already worth a
 *  lookup (Spotlight does the same for 東京). Latin/Cyrillic/Greek still need two letters. */
const DENSE_SCRIPT = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Thai}]/u;

export function dictPhrase(p: Parsed): string | null {
  if (!cleanParse(p)) return null;
  const text = p.text.trim();
  if (!text || text.length > 60) return null;

  const explicit = /^(?:define|def)\s+(.+)$/i.exec(text);
  if (explicit) {
    const phrase = (explicit[1] ?? "").trim();
    if (!phrase || phrase.length > 60) return null;
    if (!/^[\p{L}\p{M}][\p{L}\p{M}''\- ]*$/u.test(phrase)) return null;
    if (phrase.split(/\s+/).length > 4) return null;
    return phrase;
  }

  // One word only: letters (any script), plus the apostrophes/hyphens dictionaries use. A
  // dense script needs one character; everything else needs two ("a" is a file-search letter).
  if (/^[\p{L}\p{M}][\p{L}\p{M}''-]*$/u.test(text)) {
    const letters = text.replace(/[^\p{L}\p{M}]/gu, "");
    const min = DENSE_SCRIPT.test(letters) ? 1 : 2;
    if (letters.length >= min) return text;
  }
  return null;
}

/** Whether a lookup found anything. An empty `DictResult` is a miss, not a card. */
export function dictHasHit(r: DictResult): boolean {
  return r.sources.length > 0;
}

/** The chip the card shows when the word came from the Look Up hotkey (S8): the user must be
 *  able to tell a selection from a clipboard read, both from a keystroke they just pressed. */
export function originTag(origin: "selection" | "clipboard" | undefined): string | undefined {
  if (origin === "selection") return "From your selection";
  if (origin === "clipboard") return "From the clipboard";
  return undefined;
}

/** The text of the card as one clipboard-friendly block: the first source, in the user's
 *  order, exactly as the popup shows it. */
export function definitionText(r: DictResult): string {
  const hit = r.sources[0];
  if (!hit) return r.word;
  const first = hit.entries[0];
  const via = hit.via_form ? ` (${hit.via_form} → ${first?.headword ?? hit.via_form})` : "";
  const head = first
    ? (first.ipa ? `${first.headword} /${first.ipa}/` : first.headword) + via
    : `${r.word} — ${hit.name}${via}`;
  let n = 0;
  const senses = hit.entries.flatMap((e) =>
    e.senses.map((s) => {
      n += 1;
      const ex = s.examples.length ? ` (e.g. ${s.examples[0]})` : "";
      return `${n}. ${e.pos}. ${s.gloss}${ex}`;
    }),
  );
  const translations = hit.entries.flatMap((e) => e.translations.map((t) => `${t.target_lang}: ${t.lemma}`));
  return [head, ...senses, ...(translations.length ? ["", [...new Set(translations)].join(" · ")] : [])].join("\n");
}
