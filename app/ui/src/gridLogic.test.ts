import assert from "node:assert/strict";
import { test } from "node:test";
import { APP_IDEAL_ASPECT, APP_MAX_ICON, APP_MIN_CELL_W, APP_MIN_ICON, MIN_COLS, PIC_GAP, PIC_H, PIC_W, appTileHeight, appsGridLayout, gridMetrics, gridMove, gridStep, quickLookKey, rangeForViewport, rowOf, rowsFor, sectionLayout } from "./gridLogic.ts";

test("gridMetrics: the tile size is the same at every width; only the column count changes", () => {
  for (const w of [560, 600, 748, 900, 1200]) {
    const g = gridMetrics(w);
    assert.equal(g.tileW, PIC_W, `width ${w}`);
    assert.equal(g.tileH, PIC_H);
    assert.equal(g.rowStride, PIC_H + PIC_GAP);
    assert.ok(g.width <= w, `fits ${w}`);
    assert.ok(g.width + PIC_W + PIC_GAP > w, `no room for one more at ${w}`);
  }
  assert.equal(gridMetrics(748).cols, 4); // the compact popup
  assert.equal(gridMetrics(602).cols, 3); // the library next to its preview dock
  assert.equal(gridMetrics(748, 4).cols, 4);
  assert.equal(gridMetrics(2000, 5).cols, 5);
});

test("gridMetrics: below three columns the tiles shrink, same aspect", () => {
  const g = gridMetrics(300);
  assert.equal(g.cols, MIN_COLS);
  assert.ok(g.tileW < PIC_W);
  assert.ok(g.width <= 300);
  assert.equal(g.tileH, Math.round((g.tileW * 3) / 4));
});

test("rowOf / rowsFor / rangeForViewport are arithmetic", () => {
  assert.equal(rowOf(0, 4), 0);
  assert.equal(rowOf(7, 4), 1);
  assert.equal(rowsFor(0, 4), 0);
  assert.equal(rowsFor(9, 4), 3);
  const g = { cols: 4, rowStride: 140 };
  assert.deepEqual(rangeForViewport(0, 280, g, 100, 0, 0), [0, 8]);
  assert.deepEqual(rangeForViewport(1400, 280, g, 100, 0, 1), [36, 52]);
  assert.deepEqual(rangeForViewport(99999, 280, g, 100, 0, 1), [0, 0]);
  // never more than the window: a 1,700 item grid draws a few rows
  const [a, b] = rangeForViewport(50_000, 720, { cols: 3, rowStride: 140 }, 1700, 44, 2);
  assert.ok(b - a <= 3 * 10, `bounded: ${b - a}`);
});

test("sectionLayout stacks headings and whole rows", () => {
  const g = { cols: 3, rowStride: 140, gap: 8 };
  const l = sectionLayout([4, 0, 3], [44, 44, 6], g, 14);
  assert.deepEqual(l.top, [0, 44 + 2 * 140 - 8 + 14, 44 + 2 * 140 - 8 + 14 + 44 + 6]);
  assert.equal(l.h[2], 6 + 140 - 8 + 14);
  assert.equal(l.total, l.top[2]! + l.h[2]!);
});

test("gridStep: rows stay rows, edges leave the grid", () => {
  // 10 tiles in 4 columns: rows 0-3, 4-7, 8-9
  assert.equal(gridStep(0, 10, 4, "left"), 0);
  assert.equal(gridStep(3, 10, 4, "right"), 3);
  assert.equal(gridStep(1, 10, 4, "down"), 5);
  assert.equal(gridStep(6, 10, 4, "down"), 9, "a shorter row below: its last tile");
  assert.equal(gridStep(9, 10, 4, "down"), 10, "leaves below");
  assert.equal(gridStep(2, 10, 4, "up"), -1, "leaves above");
  assert.equal(gridStep(9, 10, 4, "right"), 9);
});

test("gridMove crosses months in the same column", () => {
  const counts = [6, 0, 5]; // 3 columns: [0-2][3-5] | (empty) | [6-8][9-10]
  assert.equal(gridMove(4, "ArrowDown", counts, 3), 7);
  assert.equal(gridMove(5, "ArrowDown", counts, 3), 8);
  assert.equal(gridMove(7, "ArrowUp", counts, 3), 4);
  assert.equal(gridMove(10, "ArrowDown", counts, 3), 10, "bottom stays");
  assert.equal(gridMove(1, "ArrowUp", counts, 3), 1, "top stays");
  assert.equal(gridMove(9, "ArrowRight", counts, 3), 10);
  assert.equal(gridMove(10, "ArrowRight", counts, 3), 10);
  assert.equal(gridMove(3, "Home", counts, 3), 0);
  assert.equal(gridMove(3, "End", counts, 3), 10);
  assert.equal(gridMove(0, "PageDown", counts, 3, 3), 9);
  assert.equal(gridMove(9, "PageUp", counts, 3, 3), 0);
  assert.equal(gridMove(0, "x", counts, 3), 0);
  assert.equal(gridMove(5, "ArrowDown", [], 3), 0);
});

test("appsGridLayout: a tile fits inside its cell, halo included, at every screen size", () => {
  for (const [w, h] of [[748, 300], [640, 500], [1000, 500], [1450, 900], [2000, 1100], [3200, 1800], [300, 200], [120, 90], [20, 16]] as const) {
    for (const count of [1, 4, 8, 12, 21, 24, 64]) {
      const g = appsGridLayout(w, h, count);
      assert.ok(g.cols >= 1 && g.rows >= 1, `${w}x${h} n=${count}`);
      assert.ok(g.shown <= count, "never more tiles than apps");
      assert.equal(g.rows, Math.ceil(g.shown / g.cols), "no empty trailing row");
      if (g.icon >= APP_MIN_ICON) {
        assert.ok(g.icon + 2 * g.halo <= g.cellW + 1e-6, `width fits ${w}x${h} n=${count}`);
        assert.ok(appTileHeight(g.icon) <= g.cellH + 1e-6, `height fits ${w}x${h} n=${count}`);
        assert.ok(g.cols * g.cellW + (g.cols - 1) * g.gap <= w + 1e-6, "columns stay in the box");
        assert.ok(g.rows * g.cellH + (g.rows - 1) * g.gap <= h + 1e-6, "rows stay in the box");
        assert.ok(g.cellW >= APP_MIN_CELL_W - 1e-6, "cells keep their readable width");
      }
    }
  }
});

test("appsGridLayout: all apps show when they fit, and the grid fills the box without scrolling", () => {
  const compact = appsGridLayout(700, 300, 21);
  assert.equal(compact.shown, 21);
  assert.equal(compact.cols * compact.rows, 21, "21 apps land in a complete 7x3 block in the popup");
  assert.ok(compact.cellH >= 90, "popup tiles stay usable");

  const full = appsGridLayout(636, 500, 24);
  assert.equal(full.shown, 24);
  assert.ok(full.cols >= 5 && full.cols <= 8);
  assert.ok(full.cellW * full.cols + full.gap * (full.cols - 1) <= 636 + 1e-6);
  assert.ok(full.cellH * full.rows + full.gap * (full.rows - 1) <= 500 + 1e-6);

  const screen = appsGridLayout(1450, 950, 21);
  assert.equal(screen.shown, 21);
  assert.equal(screen.cols * screen.rows, 21, "the full-screen block is complete, with no ragged row");
  assert.ok(screen.cellW * screen.cols + screen.gap * (screen.cols - 1) > 1450 - 80, "fills the screen width");
  assert.ok(screen.cellH * screen.rows + screen.gap * (screen.rows - 1) > 950 - 60, "fills the screen height");
  assert.ok(screen.icon <= APP_MAX_ICON + 1e-6);

  const square = appsGridLayout(1450, 950, 24);
  assert.equal(square.cols, 6);
  assert.equal(square.rows, 4);
  assert.ok(Math.abs(square.cellW / square.cellH - APP_IDEAL_ASPECT) < 0.1, "24 tiles pick a balanced 6x4 block");
});

test("appsGridLayout: the tile count adapts to the area, and tiny boxes still fit one tile", () => {
  const compact = appsGridLayout(700, 300, 64);
  const full = appsGridLayout(636, 500, 64);
  const screen = appsGridLayout(1450, 950, 64);
  assert.ok(compact.shown < full.shown, `compact ${compact.shown} < full ${full.shown}`);
  assert.ok(full.shown < screen.shown, `full ${full.shown} < screen ${screen.shown}`);
  assert.equal(compact.cols * compact.rows, compact.shown, "capacity-limited grid shows exactly the cells that fit");
  assert.equal(screen.shown, 64, "a large screen shows every stored app");

  const tiny = appsGridLayout(80, 60, 9);
  assert.equal(tiny.cols, 1);
  assert.equal(tiny.rows, 1);
  assert.equal(tiny.shown, 1);
  assert.ok(tiny.icon > 0 && tiny.icon <= APP_MIN_ICON);

  const unmeasured = appsGridLayout(0, 0, 24);
  assert.equal(unmeasured.shown, 24, "before measuring, no app is hidden");
  assert.equal(appsGridLayout(700, 300, 0).shown, 0);
});

test("appsGridLayout: count alone drives the split — more apps do not shrink existing tiles below the floor", () => {
  const a = appsGridLayout(1450, 950, 12);
  assert.equal(a.shown, 12);
  assert.ok(a.icon >= APP_MIN_ICON);
  assert.ok(a.cols * a.rows >= 12);
  for (const [w, h, n] of [[748, 300, 24], [636, 500, 64], [1450, 950, 64]] as const) {
    const g = appsGridLayout(w, h, n);
    assert.ok(g.icon >= APP_MIN_ICON - 1e-6 && g.icon <= APP_MAX_ICON + 1e-6, `${w}x${h} n=${n}: icon ${g.icon}`);
  }
});

test("quickLookKey: Space toggles, Escape closes only while open", () => {
  assert.equal(quickLookKey(" ", false), "toggle");
  assert.equal(quickLookKey(" ", true), "toggle");
  assert.equal(quickLookKey("Escape", true), "close");
  assert.equal(quickLookKey("Escape", false), null);
  assert.equal(quickLookKey("Enter", true), null);
});
