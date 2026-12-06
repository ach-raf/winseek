// When a typed search should also ask the dictionary, and what exactly to ask for.
// Pure (no imports) so node --test can load it.
//
// Spotlight's rule, adapted to a file search box: a bare single word is looked up in every
// installed dictionary, and "define <phrase>" asks for a phrase WordNet may carry
// ("ice cream"). Everything else stays a pure file search — a project name with two words
// must not turn into a dictionary lookup.

import type { Parsed } from "./filters.ts";

/** A dictionary trigger carries no filters and no path punctuation. */
function cleanParse(p: Pick<Parsed, "chips" | "kind" | "ext" | "date" | "size">): boolean {
  return p.chips.length === 0 && !p.kind && !p.ext && !p.date && !p.size;
}

export function dictPhrase(p: Parsed): string | null {
  if (!cleanParse(p)) return null;
  const text = p.text.trim();
  if (!text || text.length > 60) return null;

  const explicit = /^(?:define|def)\s+(.+)$/i.exec(text);
  if (explicit) {
    const phrase = (explicit[1] ?? "").trim();
    if (!phrase || phrase.length > 60) return null;
    if (!/^[\p{L}\p{M}][\p{L}\p{M}'’\- ]*$/u.test(phrase)) return null;
    if (phrase.split(/\s+/).length > 4) return null;
    return phrase;
  }

  // One word only: letters (any script), plus the apostrophes/hyphens dictionaries use.
  if (/^[\p{L}\p{M}][\p{L}\p{M}'’-]*$/u.test(text) && text.replace(/[^\p{L}\p{M}]/gu, "").length >= 2) {
    return text;
  }
  return null;
}

/** The text of a definition as one clipboard-friendly block. */
export function definitionText(d: {
  word: string;
  matched?: string;
  ipa: string | null;
  via?: { lang: string; name: string } | null;
  senses: { pos: string; gloss: string; examples: string[]; synonyms: string[]; translations: { name: string; lemma: string }[] }[];
}): string {
  // A foreign headword says where the English senses came from, so a pasted card is not
  // mistaken for an English entry.
  const via = d.via ? ` (from ${d.via.name}${d.matched ? `: ${d.matched}` : ""})` : "";
  const head = (d.ipa ? `${d.word} /${d.ipa}/` : d.word) + via;
  const senses = d.senses.map((s, i) => {
    const ex = s.examples.length ? ` (e.g. ${s.examples[0]})` : "";
    return `${i + 1}. ${s.pos}. ${s.gloss}${ex}`;
  });
  const translations = d.senses.flatMap((s) => s.translations.map((t) => `${t.name}: ${t.lemma}`));
  return [head, ...senses, ...(translations.length ? ["", [...new Set(translations)].join(" · ")] : [])].join("\n");
}
