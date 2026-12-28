import { test } from "node:test";
import assert from "node:assert/strict";
import { actionLabel, cleanupTotals, deleteConfirmLabel, groupRows, progressRows, resultLine, selectionTotals, TIER_META, TIER_ORDER } from "./cleanupLogic.ts";
import type { CleanupRule } from "./types.ts";

const rule = (over: Partial<CleanupRule>): CleanupRule => ({
  id: "r", title: "Rule", tier: "safe", kind: "cache", summary: "", impact: "", why: "", docs: "",
  roots: [], size: 0, count: 0, available: true, commands: [], needs_admin: false, action: null,
  ...over,
});

test("progressRows shows pending placeholders, measured rules, failures and system tools", () => {
  const catalog = [
    rule({ id: "pending" }),
    rule({ id: "ready", size: 0 }),
    rule({ id: "empty", size: 0 }),
    rule({ id: "absent", available: false }),
    rule({ id: "failed", size: 0 }),
    rule({ id: "sys", tier: "system", kind: "dism", available: true }),
  ];
  const measured = new Map<string, CleanupRule>([
    ["ready", rule({ id: "ready", size: 100, count: 2 })],
    ["empty", rule({ id: "empty", size: 0, available: false })],
    ["absent", rule({ id: "absent", size: 0, available: false })],
  ]);
  const failed = new Set(["failed"]);
  const rows = progressRows(catalog, measured, failed);
  assert.deepEqual(rows.map((r) => [r.rule.id, r.state]), [
    ["pending", "pending"],
    ["ready", "ready"],
    ["failed", "failed"],
    ["sys", "ready"],
  ]);
  assert.equal(rows[1]!.rule.size, 100);
  // Once every rule is measured, empty/absent caches drop out and only useful rows remain.
  const all = new Map(measured);
  all.set("pending", rule({ id: "pending", size: 50 }));
  all.set("failed", rule({ id: "failed", size: 0, available: false }));
  assert.deepEqual(progressRows(catalog, all, new Set()).map((r) => r.rule.id), ["pending", "ready", "sys"]);
});

test("cleanupTotals sums arrived cache measurements by tier and updates as rows land", () => {
  const catalog = [
    rule({ id: "a", tier: "safe" }),
    rule({ id: "b", tier: "rebuildable" }),
    rule({ id: "c", tier: "safe" }),
    rule({ id: "sys", tier: "system", kind: "dism" }),
  ];
  const one = new Map<string, CleanupRule>([["a", rule({ id: "a", tier: "safe", size: 300 })]]);
  assert.deepEqual(cleanupTotals(catalog, one), { safe: 300, rebuildable: 0 });
  const all = new Map<string, CleanupRule>([
    ["a", rule({ id: "a", tier: "safe", size: 300 })],
    ["b", rule({ id: "b", tier: "rebuildable", size: 500 })],
    ["c", rule({ id: "c", tier: "safe", size: 200 })],
  ]);
  assert.deepEqual(cleanupTotals(catalog, all), { safe: 500, rebuildable: 500 });
});

test("groupRows splits into the three tiers in catalog order", () => {
  const rows = [
    rule({ id: "s1", tier: "safe" }),
    rule({ id: "r1", tier: "rebuildable" }),
    rule({ id: "s2", tier: "safe" }),
    rule({ id: "w1", tier: "system", kind: "cleanmgr" }),
  ].map((r) => ({ rule: r, state: "ready" as const }));
  const g = groupRows(rows);
  assert.deepEqual(g.safe.map((r) => r.rule.id), ["s1", "s2"]);
  assert.deepEqual(g.rebuildable.map((r) => r.rule.id), ["r1"]);
  assert.deepEqual(g.system.map((r) => r.rule.id), ["w1"]);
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
