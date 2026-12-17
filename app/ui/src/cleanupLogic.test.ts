import { test } from "node:test";
import assert from "node:assert/strict";
import { actionLabel, deleteConfirmLabel, groupRules, resultLine, selectionTotals, TIER_META, TIER_ORDER, visibleRules } from "./cleanupLogic.ts";
import type { CleanupRule } from "./types.ts";

const rule = (over: Partial<CleanupRule>): CleanupRule => ({
  id: "r", title: "Rule", tier: "safe", kind: "cache", summary: "", impact: "", why: "", docs: "",
  roots: [], size: 0, count: 0, available: true, commands: [], needs_admin: false, action: null,
  ...over,
});

test("visibleRules hides absent/empty cache rules but keeps system tools", () => {
  const rules = [
    rule({ id: "a", size: 100 }),
    rule({ id: "empty", size: 0 }),
    rule({ id: "absent", available: false }),
    rule({ id: "sys", tier: "system", kind: "dism", available: true }),
  ];
  assert.deepEqual(visibleRules(rules).map((r) => r.id), ["a", "sys"]);
});

test("groupRules splits into the three tiers in catalog order", () => {
  const rules = [
    rule({ id: "s1", tier: "safe" }),
    rule({ id: "r1", tier: "rebuildable" }),
    rule({ id: "s2", tier: "safe" }),
    rule({ id: "w1", tier: "system", kind: "cleanmgr" }),
  ];
  const g = groupRules(rules);
  assert.deepEqual(g.safe.map((r) => r.id), ["s1", "s2"]);
  assert.deepEqual(g.rebuildable.map((r) => r.id), ["r1"]);
  assert.deepEqual(g.system.map((r) => r.id), ["w1"]);
  assert.deepEqual(TIER_ORDER, ["safe", "rebuildable", "system"]);
  assert.ok(TIER_META.safe.hint.includes("Rebuilds"));
});

test("selectionTotals sums only picked cache rules and keeps list order", () => {
  const rules = [
    rule({ id: "a", size: 1000, count: 3 }),
    rule({ id: "sys", kind: "dism", tier: "system", size: 9999, count: 1 }),
    rule({ id: "b", size: 500, count: 2 }),
    rule({ id: "c", size: 700, count: 1 }),
  ];
  const picked = new Set(["c", "sys", "a"]);
  const t = selectionTotals(rules, picked);
  assert.deepEqual(t.ids, ["a", "c"]);
  assert.equal(t.count, 2);
  assert.equal(t.bytes, 1700);
  assert.equal(t.files, 4);
  // Empty selection is always zero, never stale.
  assert.deepEqual(selectionTotals(rules, new Set()), { ids: [], count: 0, files: 0, bytes: 0 });
});

test("action labels match the rule kind", () => {
  assert.match(actionLabel({ kind: "cache" }), /Delete this cache permanently/);
  assert.match(actionLabel({ kind: "cleanmgr" }), /Open Windows Disk Cleanup/);
  assert.match(actionLabel({ kind: "dism" }), /Run DISM cleanup/);
});

test("confirmation button and result lines read clearly", () => {
  assert.equal(deleteConfirmLabel(1, "22.6 GB"), "Delete permanently · 22.6 GB");
  assert.equal(deleteConfirmLabel(3, "60 GB"), "Delete 3 caches permanently · 60 GB");
  assert.equal(resultLine({ deleted: 12, skipped: 0, errors: 0 }), "12 removed");
  assert.equal(resultLine({ deleted: 12, skipped: 2, errors: 1 }), "12 removed · 2 skipped (in use) · 1 failed");
});
