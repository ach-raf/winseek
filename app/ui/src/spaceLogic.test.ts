import { test } from "node:test";
import assert from "node:assert/strict";
import { chainTo, crumbs, driveTitle, flattenContents, flattenTree, formatPct, isHidden, parentPath, selectionBytes, squarify, tileItems, within, withoutHidden } from "./spaceLogic.ts";
import type { DiskUsage, UsageEntry } from "./types.ts";

const ent = (name: string, size: number, dir = false, base = "C:\\x"): UsageEntry =>
  ({ name, path: `${base}\\${name}`, is_dir: dir, kind: 1, size, files: dir ? 3 : 1, folders: 0, mtime: null });
const usage = (entries: UsageEntry[], more = 0, more_size = 0, path = "C:\\x"): DiskUsage =>
  ({ path, size: entries.reduce((a, e) => a + e.size, 0) + more_size, files: 9, folders: 2, entries, more, more_size, cats: [], drives: [] });

test("squarify tiles the box exactly and keeps areas proportional", () => {
  const box = { x: 0, y: 0, w: 400, h: 300 };
  const t = squarify([6, 6, 4, 3, 2, 2, 1].map((v, i) => ({ item: i, value: v })), box);
  assert.equal(t.length, 7);
  const area = t.reduce((a, r) => a + r.w * r.h, 0);
  assert.ok(Math.abs(area - 120000) < 0.01);
  for (const r of t) {
    assert.ok(r.x >= -1e-6 && r.y >= -1e-6 && r.x + r.w <= 400 + 1e-6 && r.y + r.h <= 300 + 1e-6);
    assert.ok(Math.abs(r.w * r.h - (r.value / 24) * 120000) < 0.01);
  }
});

test("squarify handles empty input and one item", () => {
  assert.deepEqual(squarify([], { x: 0, y: 0, w: 10, h: 10 }), []);
  const [only] = squarify([{ item: "a", value: 5 }], { x: 0, y: 0, w: 10, h: 20 });
  assert.ok(only);
  assert.deepEqual([only.x, only.y, only.w, only.h], [0, 0, 10, 20]);
});

test("crumbs and parentPath walk drive -> folder", () => {
  assert.deepEqual(crumbs("").map((c) => c.path), [""]);
  assert.deepEqual(crumbs("C:\\Users\\Me").map((c) => c.path), ["", "C:\\", "C:\\Users", "C:\\Users\\Me"]);
  assert.equal(parentPath("C:\\Users\\Me"), "C:\\Users");
  assert.equal(parentPath("C:\\Users"), "C:\\");
  assert.equal(parentPath("C:\\"), "");
  assert.equal(parentPath(""), "");
});

test("withoutHidden removes recycled entries and their bytes, also folders' contents", () => {
  const d = usage([ent("a.mp4", 700), ent("Pics", 200, true), ent("b.txt", 100)]);
  const hidden = new Set(["c:\\X\\Pics", "C:\\x\\a.mp4"]);
  assert.ok(isHidden("C:\\x\\Pics\\deep\\f.jpg", hidden));
  assert.ok(!isHidden("C:\\x\\Pics2", hidden));
  const r = withoutHidden(d, hidden);
  assert.deepEqual(r.entries.map((e) => e.name), ["b.txt"]);
  assert.equal(r.size, 100);
  assert.equal(withoutHidden(d, new Set()), d);
});

test("tileItems folds tiny entries and the service's leftovers into one rest tile", () => {
  const d = usage([ent("big", 9000), ent("tiny1", 1), ent("tiny2", 1), ent("zero", 0)], 5, 10);
  const t = tileItems(d, { x: 0, y: 0, w: 300, h: 200 });
  assert.equal(t.length, 2);
  const rest = t[1]!.item as { rest: true; count: number; size: number };
  assert.equal(rest.rest, true);
  assert.deepEqual([rest.count, rest.size], [7, 12]);
  assert.deepEqual(tileItems(usage([]), { x: 0, y: 0, w: 10, h: 10 }), []);
});

test("formatPct", () => {
  assert.equal(formatPct(42.4), "42%");
  assert.equal(formatPct(3.14), "3.1%");
  assert.equal(formatPct(0.04), "<0.1%");
  assert.equal(formatPct(0), "0%");
});

test("driveTitle names a drive like Explorer", () => {
  assert.equal(driveTitle("c", "Windows"), "Windows (C:)");
  assert.equal(driveTitle("D", ""), "Local Disk (D:)");
  assert.equal(driveTitle("E"), "Local Disk (E:)");
});

test("within / chainTo list the folders that must be open to show a path", () => {
  assert.ok(within("C:\\", "C:\\Users\\Me"));
  assert.ok(within("c:\\users", "C:\\Users"));
  assert.ok(!within("C:\\Users", "C:\\Users2\\x"));
  assert.deepEqual(chainTo("C:\\", "C:\\Users\\Me\\a.txt"), ["C:\\", "C:\\Users", "C:\\Users\\Me"]);
  assert.deepEqual(chainTo("C:\\Users", "C:\\Users\\Me\\a.txt"), ["C:\\Users", "C:\\Users\\Me"]);
  assert.deepEqual(chainTo("C:\\Users", "D:\\x"), []);
});

test("flattenTree shows the root, open folders' children, loading rows and the more-row", () => {
  const root = usage([ent("Users", 800, true, "C:"), ent("pagefile.sys", 200, false, "C:")], 4, 40, "C:\\");
  const users = usage([ent("Me", 600, true, "C:\\Users"), ent("Pub", 200, true, "C:\\Users")], 0, 0, "C:\\Users");
  const data: Record<string, DiskUsage> = { "C:\\": root, "C:\\Users": users };
  const get = (p: string) => data[p];

  const closed = flattenTree("C:\\", get, new Set(["C:\\"]));
  assert.deepEqual(closed.map((r) => `${r.depth}:${r.type}:${r.entry?.name ?? ""}`), ["0:node:C:", "1:node:Users", "1:node:pagefile.sys", "1:more:"]);
  assert.equal(closed[3]?.more?.count, 4);

  const loading = flattenTree("C:\\", get, new Set(["C:\\", "C:\\Users", "C:\\Users\\Me"]));
  assert.deepEqual(loading.map((r) => `${r.depth}:${r.type}:${r.entry?.name ?? ""}`).slice(0, 5), ["0:node:C:", "1:node:Users", "2:node:Me", "3:busy:", "2:node:Pub"]);
  assert.equal(loading[2]?.base, users.size);
  assert.equal(flattenTree("D:\\", get, new Set())[0]?.type, "busy");
});

test("flattenContents lists what is inside a folder without repeating the folder row", () => {
  const root = usage([ent("Pics", 700, true, "C:\\x"), ent("notes.txt", 300, false, "C:\\x")], 2, 20, "C:\\x");
  const pics = usage([ent("cat.jpg", 500, false, "C:\\x\\Pics"), ent("dog.jpg", 200, false, "C:\\x\\Pics")], 0, 0, "C:\\x\\Pics");
  const data: Record<string, DiskUsage> = { "C:\\x": root, "C:\\x\\Pics": pics };
  const get = (p: string) => data[p];

  const closed = flattenContents("C:\\x", get, new Set());
  assert.deepEqual(closed.map((r) => `${r.depth}:${r.type}:${r.entry?.name ?? ""}`), ["0:node:Pics", "0:node:notes.txt", "0:more:"]);
  assert.equal(closed[0]?.base, root.size);
  assert.equal(closed[2]?.more?.count, 2);

  const open = flattenContents("C:\\x", get, new Set(["C:\\x\\Pics"]));
  assert.deepEqual(open.map((r) => `${r.depth}:${r.type}:${r.entry?.name ?? ""}`), ["0:node:Pics", "1:node:cat.jpg", "1:node:dog.jpg", "0:node:notes.txt", "0:more:"]);

  const busy = flattenContents("C:\\x", (p) => (p === "C:\\x" ? root : undefined), new Set(["C:\\x\\Pics"]));
  assert.equal(busy.find((r) => r.key === "busy:C:\\x\\Pics")?.depth, 1);
  assert.equal(busy.filter((r) => r.type === "node").length, 2);
  assert.deepEqual(flattenContents("D:\\", get, new Set()), []);
});

test("selectionBytes sums the batch from the picked-sizes map", () => {
  const sizes = new Map([["C:\\a", 28], ["C:\\b", 3], ["C:\\c", 1]]);
  assert.equal(selectionBytes(["C:\\a", "C:\\b", "C:\\c"], sizes), 32);
  assert.equal(selectionBytes(["C:\\b"], sizes), 3);
  assert.equal(selectionBytes([], sizes), 0);
});

test("selectionBytes counts never-picked items as 0, not undefined", () => {
  const sizes = new Map([["C:\\a", 28]]);
  assert.equal(selectionBytes(["C:\\a", "C:\\never-picked"], sizes), 28);
  assert.equal(selectionBytes(["C:\\never-picked"], sizes), 0);
});
