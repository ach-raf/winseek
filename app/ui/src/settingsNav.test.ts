import test from "node:test";
import assert from "node:assert/strict";
import { filterSections, parseSection, searchSettings, SECTION_IDS, SETTING_INDEX } from "./settingsNav.ts";

const items = SECTION_IDS.map((id) => ({ id, label: id.charAt(0).toUpperCase() + id.slice(1) }));

test("parseSection falls back to general", () => {
  assert.equal(parseSection("meaning"), "meaning");
  assert.equal(parseSection("nope"), "general");
  assert.equal(parseSection(null), "general");
  assert.equal(parseSection("performance"), "meaning"); // the old Performance section lives in Search by meaning now
});

test("sections follow the known order: General first, Status last", () => {
  assert.deepEqual(SECTION_IDS, ["general", "appearance", "shortcuts", "indexing", "meaning", "launcher", "dictionary", "agents", "status"]);
});

test("empty query keeps everything", () => {
  assert.equal(filterSections(items, "  ").length, items.length);
});

test("keywords find the right section", () => {
  assert.deepEqual(filterSections(items, "hotkey").map((s) => s.id), ["shortcuts"]);
  assert.deepEqual(filterSections(items, "hotkeys").map((s) => s.id), ["shortcuts"]);
  assert.deepEqual(filterSections(items, "gpu").map((s) => s.id), ["meaning"]);
  assert.deepEqual(filterSections(items, "full screen").map((s) => s.id), ["general"]);
  assert.deepEqual(filterSections(items, "accent").map((s) => s.id), ["appearance"]);
  assert.deepEqual(filterSections(items, "rebuild").map((s) => s.id), ["meaning"]);
  assert.deepEqual(filterSections(items, "zzz"), []);
});

test("section labels are searchable", () => {
  const named = [
    { id: "launcher" as const, label: "Apps and commands" },
    { id: "agents" as const, label: "AI agents" },
    { id: "meaning" as const, label: "Search by meaning" },
  ];
  assert.deepEqual(filterSections(named, "apps commands").map((s) => s.id), ["launcher"]);
  assert.deepEqual(filterSections(named, "ai").map((s) => s.id), ["agents"]);
  assert.deepEqual(filterSections(named, "by meaning").map((s) => s.id), ["meaning"]);
});

test("searchSettings: empty finds nothing, ranks, jumps to rows", () => {
  assert.deepEqual(searchSettings(""), []);
  assert.equal(searchSettings("rebuild")[0]?.id, "rebuild");
  assert.equal(searchSettings("look up")[0]?.id, "hotkey-lookup");
  assert.ok(searchSettings("download model").some((s) => s.id === "model-embedder"));
  const accent = searchSettings("accent")[0];
  assert.equal(accent?.id, "accent");
  assert.equal(accent?.section, "appearance");
  assert.ok(searchSettings("gpu").some((s) => s.id === "profile"));
  assert.deepEqual(searchSettings("zzzz"), []);
  assert.ok(searchSettings("model", 2).length <= 2);
});

test("setting index: unique ids, known sections", () => {
  const ids = new Set(SETTING_INDEX.map((e) => e.id));
  assert.equal(ids.size, SETTING_INDEX.length);
  for (const e of SETTING_INDEX) assert.ok((SECTION_IDS as readonly string[]).includes(e.section), e.id);
});
