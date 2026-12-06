import { test } from "node:test";
import assert from "node:assert/strict";
import { dictPhrase, definitionText } from "./dictLogic.ts";
import type { Parsed } from "./filters.ts";

const p = (text: string, over: Partial<Parsed> = {}): Parsed => ({
  kind: null, ext: null, date: null, size: null, text, chips: [], ...over,
});

test("a bare word is a dictionary lookup, in any script", () => {
  assert.equal(dictPhrase(p("bank")), "bank");
  assert.equal(dictPhrase(p("  Running ")), "Running");
  assert.equal(dictPhrase(p("café")), "café");
  assert.equal(dictPhrase(p("مرحبا")), "مرحبا");
  assert.equal(dictPhrase(p("o'clock")), "o'clock");
});

test("two words are a file search, not a definition", () => {
  assert.equal(dictPhrase(p("new york")), null);
  assert.equal(dictPhrase(p("bank account")), null);
  assert.equal(dictPhrase(p("a")), null); // one letter is not worth a card
  assert.equal(dictPhrase(p("bank.png")), null);
});

test("filters turn the lookup off (the text is not a word on its own)", () => {
  assert.equal(dictPhrase(p("invoice", { kind: "docs" })), null);
  assert.equal(dictPhrase(p("bank", { chips: [{ key: "kind:images", type: "kind", label: "Pictures" }] })), null);
  assert.equal(dictPhrase(p("bank", { ext: "pdf" })), null);
  assert.equal(dictPhrase(p("bank", { size: { min: 1024, max: null } })), null);
});

test("define / def asks for a phrase explicitly", () => {
  assert.equal(dictPhrase(p("define ice cream")), "ice cream");
  assert.equal(dictPhrase(p("DEF Serendipity")), "Serendipity");
  assert.equal(dictPhrase(p("define")), "define"); // the word itself, once the prefix has no phrase
  assert.equal(dictPhrase(p("define 123")), null);
  assert.equal(dictPhrase(p("define one two three four five")), null);
});

test("the clipboard text carries word, IPA, senses and translations", () => {
  const d = {
    word: "bank", ipa: "bæŋk",
    senses: [
      { pos: "n", gloss: "a financial institution", examples: ["he cashed a check"], synonyms: [], translations: [{ name: "Spanish", lemma: "banco" }] },
      { pos: "v", gloss: "tip laterally", examples: [], synonyms: [], translations: [{ name: "Spanish", lemma: "banco" }] },
    ],
  };
  const t = definitionText(d);
  assert.match(t, /^bank \/bæŋk\//);
  assert.match(t, /1\. n\. a financial institution \(e\.g\. he cashed a check\)/);
  assert.match(t, /2\. v\. tip laterally/);
  assert.equal(t.match(/Spanish: banco/g)?.length, 1); // translations deduped
});

test("a foreign headword says which pack reached the English senses", () => {
  const t = definitionText({
    word: "كتاب", matched: "book", ipa: null, via: { lang: "ar", name: "Arabic" },
    senses: [{ pos: "n", gloss: "a written work", examples: [], synonyms: ["book"], translations: [] }],
  });
  assert.match(t, /^كتاب \(from Arabic: book\)/);
  assert.match(t, /1\. n\. a written work/);
});
