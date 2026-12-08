import { test } from "node:test";
import assert from "node:assert/strict";
import { dictPhrase, definitionText, dictHasHit, originTag } from "./dictLogic.ts";
import type { Parsed } from "./filters.ts";
import type { DictEntry, DictResult, SourceHit } from "./types.ts";

const p = (text: string, over: Partial<Parsed> = {}): Parsed => ({
  kind: null, ext: null, date: null, size: null, text, chips: [], ...over,
});

const sense = (gloss: string, over: Partial<DictEntry["senses"][number]> = {}) => ({
  ord: 0, gloss, gloss_lang: "en", tags: "", examples: [] as string[], synset: null, ...over,
});

const entry = (headword: string, pos: string, over: Partial<DictEntry> = {}): DictEntry => ({
  headword, pos, ipa: null, senses: [], related: [], translations: [], ...over,
});

const hit = (over: Partial<SourceHit> = {}): SourceHit => ({
  id: "en", lang: "en", name: "English", kind: "builtin", source: "WordNet 3.0",
  license: "WordNet 3.0 licence", via_form: null, entries: [], ...over,
});

const result = (sources: SourceHit[], word = "bank"): DictResult => ({
  word, norm: word.toLowerCase(), sources, suggestions: [],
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
  assert.equal(dictPhrase(p("a")), null); // one Latin letter is not worth a card
  assert.equal(dictPhrase(p("bank.png")), null);
});

test("one character is a word in a dense script, two are not", () => {
  assert.equal(dictPhrase(p("猫")), "猫"); // Han: one character is a word
  assert.equal(dictPhrase(p("東京")), "東京");
  assert.equal(dictPhrase(p("日本語")), "日本語");
  assert.equal(dictPhrase(p("ひらがな")), "ひらがな"); // kana
  assert.equal(dictPhrase(p("한국")), "한국"); // Hangul
  assert.equal(dictPhrase(p("ш")), null); // Cyrillic still needs two
  assert.equal(dictPhrase(p("шум")), "шум");
});

test("accented and inflected Latin words are looked up, a URL and a file name are not", () => {
  assert.equal(dictPhrase(p("chevaux")), "chevaux");
  assert.equal(dictPhrase(p("Straße")), "Straße");
  assert.equal(dictPhrase(p("naïve")), "naïve");
  assert.equal(dictPhrase(p("https://example.com/bank")), null);
  assert.equal(dictPhrase(p("report.pdf")), null);
  assert.equal(dictPhrase(p("C:\\words\\bank")), null);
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

test("a miss is not a card, a hit is", () => {
  assert.equal(dictHasHit(result([])), false);
  assert.equal(dictHasHit(result([hit()])), true);
  assert.equal(definitionText(result([], "zzzz")), "zzzz");
});

test("the clipboard text carries the first source: word, IPA, senses, translations", () => {
  const noun = entry("bank", "n", {
    ipa: "bæŋk",
    senses: [
      sense("a financial institution", { examples: ["he cashed a check"] }),
      sense("sloping land"),
    ],
    translations: [{ target_lang: "es", lemma: "banco" }],
  });
  const verb = entry("bank", "v", {
    senses: [sense("tip laterally")],
    translations: [{ target_lang: "es", lemma: "banco" }],
  });
  const t = definitionText(result([hit({ entries: [noun, verb] })]));
  assert.match(t, /^bank \/bæŋk\//);
  assert.match(t, /1\. n\. a financial institution \(e\.g\. he cashed a check\)/);
  assert.match(t, /2\. n\. sloping land/);
  assert.match(t, /3\. v\. tip laterally/);
  assert.equal(t.match(/es: banco/g)?.length, 1); // translations deduped
});

test("an inflected form says which headword answered", () => {
  const t = definitionText(result([hit({
    lang: "fr", name: "French", kind: "language", via_form: "chevaux",
    entries: [entry("cheval", "n", { ipa: "ʃəval", senses: [sense("grand mammifère")] })],
  })], "chevaux"));
  assert.match(t, /^cheval \/ʃəval\/ \(chevaux → cheval\)/);
  assert.match(t, /1\. n\. grand mammifère/);
});

test("only the first source is copied, in the user's order", () => {
  const t = definitionText(result([
    hit({ lang: "fr", name: "French", kind: "language", entries: [entry("banque", "n", { senses: [sense("établissement financier")] })] }),
    hit({ entries: [entry("bank", "n", { senses: [sense("a financial institution")] })] }),
  ]));
  assert.match(t, /^banque\n1\. n\. établissement financier/);
  assert.doesNotMatch(t, /financial institution/);
});

test("the Look Up chip names where the word came from", () => {
  assert.equal(originTag("selection"), "From your selection");
  assert.equal(originTag("clipboard"), "From the clipboard");
  assert.equal(originTag(undefined), undefined); // an ordinary typed lookup has no chip
});
