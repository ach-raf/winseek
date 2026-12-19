/**
 * The one picture grid every surface draws (search Pictures, Timeline, Collections): uniform tiles of one exact
 * size, so the layout is arithmetic (row = floor(i / cols)) and never depends on what a picture contains.
 * The numbers mirror `picgrid.css` (`--pic-w`, `--pic-h`, `--pic-gap`); keep the two in step.
 */

/** Tile width / height in css px (4:3) and the gap between tiles. */
export const PIC_W = 176;
export const PIC_H = 132;
export const PIC_GAP = 8;
/** Fewest columns any grid shows: below this the tiles shrink (same aspect) instead of dropping a column. */
export const MIN_COLS = 3;

export interface GridMetrics {
  cols: number;
  tileW: number;
  tileH: number;
  gap: number;
  /** Distance from one row's top to the next row's top. */
  rowStride: number;
  /** Width the tiles take (cols * tileW + gaps). */
  width: number;
}

/**
 * Columns for `innerWidth` css px: as many exact-size tiles as fit (at least MIN_COLS, at most `maxCols`).
 * Tile size never changes with the width unless even MIN_COLS do not fit, so every surface shows the same tile.
 */
export function gridMetrics(innerWidth: number, maxCols = Infinity, fill = false): GridMetrics {
  const w = Math.max(0, innerWidth);
  const fit = Math.floor((w + PIC_GAP) / (PIC_W + PIC_GAP));
  const cols = Math.max(MIN_COLS, Math.min(maxCols, fit));
  let tileW = PIC_W;
  if (cols * PIC_W + (cols - 1) * PIC_GAP > w && w > 0) tileW = Math.max(24, Math.floor((w - (cols - 1) * PIC_GAP) / cols));
  // `fill`: spread the leftover width over the tiles so the grid's right edge meets the right gutter exactly
  // (the left edge already sits on the left gutter) instead of leaving a dead strip beside the rail.
  else if (fill && w > 0) tileW = Math.floor((w - (cols - 1) * PIC_GAP) / cols);
  const tileH = Math.round((tileW * 3) / 4);
  return { cols, tileW, tileH, gap: PIC_GAP, rowStride: tileH + PIC_GAP, width: cols * tileW + (cols - 1) * PIC_GAP };
}

/* ---- most-used app grid ---- */
/** Tile metrics of the home's app grid. Icons and labels stay ONE fixed size (compact 46 px, full 50 px):
 *  more room never enlarges a tile; it only buys more columns/rows (and therefore more apps). */
export interface AppsGridLayout {
  cols: number;
  rows: number;
  /** The top `shown` apps fit: min(count, capacity of the measured box). */
  shown: number;
  /** Column / row pitch in css px. Columns fill the width; rows keep the fixed capacity pitch. */
  cellW: number;
  cellH: number;
  /** App icon plate in css px (46 compact, 50 full — never scaled by screen size). */
  icon: number;
  /** Label font in css px. */
  font: number;
  /** Hover / selection halo padding around the icon. */
  halo: number;
  /** Gap between icon and label. */
  labelGap: number;
  /** Grid gap between cells. */
  gap: number;
}

/** Fixed icon sizes: the compact popup and the full layout keep the launcher's original plate size. */
export const APP_ICON_COMPACT = 46;
export const APP_ICON_FULL = 50;
/** Fixed label + tile chrome: never derived from available space. */
export const APP_FONT = 12;
export const APP_LABEL_LINE = 1.25;
export const APP_HALO = 6;
export const APP_LABEL_GAP = 6;
export const APP_GAP = 6;
/** Narrowest cell that still lets a 12 px two-line label wrap cleanly; below this a column is dropped. */
export const APP_MIN_CELL_W = 80;

/** Height one fixed tile needs: top halo + icon + gap to the label + two label lines. */
export function appTileHeight(icon: number): number {
  return APP_HALO + icon + Math.max(APP_LABEL_GAP, APP_HALO) + 2 * APP_FONT * APP_LABEL_LINE;
}

function makeAppsLayout(cols: number, rows: number, shown: number, cellW: number, cellH: number, icon: number): AppsGridLayout {
  return { cols, rows, shown, cellW, cellH, icon, font: APP_FONT, halo: APP_HALO, labelGap: APP_LABEL_GAP, gap: APP_GAP };
}

/**
 * Layout for the home's app grid inside the measured content box `width` x `height`.
 * - Columns and rows are capacity: as many fixed-size tiles fit side by side and top to bottom.
 * - `shown` = min(count, capacity): more real estate shows more of the stored apps; it never scales a tile up.
 * - Columns fill the available width; rows keep the fixed cell pitch, so a short list leaves clean space
 *   below instead of spreading icons apart. The grid never overflows its box and has no scroll of its own.
 * - `cols` is balanced so the visible apps make even rows (`ceil(shown / rows)`) where possible.
 */
export function appsGridLayout(width: number, height: number, count: number, icon: number = APP_ICON_COMPACT): AppsGridLayout {
  const n = Math.max(0, Math.floor(count));
  const fixedIcon = Math.max(1, icon);
  if (n === 0) return makeAppsLayout(1, 1, 0, Math.max(0, width), Math.max(0, height), fixedIcon);
  // Before the first measurement: six-column fallback, but never hide apps yet.
  if (!(width > 0) || !(height > 0)) {
    const cols = 6;
    return makeAppsLayout(cols, Math.ceil(n / cols), n, 0, 0, fixedIcon);
  }
  const tileH = appTileHeight(fixedIcon);
  const maxCols = Math.floor((width + APP_GAP) / (APP_MIN_CELL_W + APP_GAP));
  const maxRows = Math.floor((height + APP_GAP) / (tileH + APP_GAP));
  if (maxCols < 1 || maxRows < 1) {
    // A viewport below one fixed tile: still draw one tile centred/clipped inside the box rather than overflow.
    return makeAppsLayout(1, 1, 1, Math.max(1, width), Math.max(1, height), fixedIcon);
  }
  const capacity = maxCols * maxRows;
  const shown = Math.min(n, capacity);
  // Fewer apps than columns: one row. Otherwise keep the row count the capacity allows and balance the
  // columns (e.g. 30 apps in 7 columns -> 6x5 complete rows instead of 7+7+7+7+2).
  let cols = shown;
  let rows = 1;
  if (shown > maxCols) {
    rows = Math.ceil(shown / maxCols);
    cols = Math.ceil(shown / rows);
  }
  const cellW = (width - (cols - 1) * APP_GAP) / cols;
  // Row pitch is the capacity pitch: filled rows look identical whether the list has 3 rows or 10, and the
  // last possible row still ends inside the box (rows <= maxRows).
  const cellH = (height - (maxRows - 1) * APP_GAP) / maxRows;
  return makeAppsLayout(cols, rows, shown, cellW, cellH, fixedIcon);
}

export const rowOf = (i: number, cols: number): number => Math.floor(i / Math.max(1, cols));

/** Rows a grid of `count` tiles spans. */
export const rowsFor = (count: number, cols: number): number => (count <= 0 ? 0 : Math.ceil(count / Math.max(1, cols)));

/**
 * Tile index range [from, to) of a grid of `count` tiles whose first row starts at `top` (document px) that can be
 * seen from a viewport at `scrollTop` with height `vh`, plus `overscanRows` rows either way.
 */
export function rangeForViewport(scrollTop: number, vh: number, g: Pick<GridMetrics, "cols" | "rowStride">, count: number, top = 0, overscanRows = 2): [number, number] {
  if (count <= 0 || g.rowStride <= 0) return [0, 0];
  const rows = rowsFor(count, g.cols);
  const r0 = Math.max(0, Math.floor((scrollTop - top) / g.rowStride) - overscanRows);
  const r1 = Math.min(rows, Math.ceil((scrollTop + vh - top) / g.rowStride) + overscanRows);
  if (r1 <= r0) return [0, 0];
  return [r0 * g.cols, Math.min(count, r1 * g.cols)];
}

export interface SectionLayout { top: number[]; h: number[]; total: number }

/**
 * Stacked sections (months) of one grid: each is its heading (`heads[s]` px) then its rows. A section with no
 * tiles (folded) is just its heading plus `emptyH`. Everything is arithmetic from the counts.
 */
export function sectionLayout(counts: readonly number[], heads: readonly number[], g: Pick<GridMetrics, "cols" | "rowStride" | "gap">, bottom: number, emptyH = 6): SectionLayout {
  const top: number[] = [], h: number[] = [];
  let y = 0;
  counts.forEach((n, s) => {
    top.push(y);
    const hh = (heads[s] ?? 0) + (n > 0 ? rowsFor(n, g.cols) * g.rowStride - g.gap + bottom : emptyH);
    h.push(hh);
    y += hh;
  });
  return { top, h, total: y };
}

export type GridDir = "up" | "down" | "left" | "right";

/**
 * One step inside a grid of `count` tiles in `cols` columns from position `pos`. Left / right stay in the row; up /
 * down move a whole row; from the last full row down goes to the last tile of a shorter row below. Leaving the grid
 * answers -1 (above) or `count` (below), so the owner decides where the next section starts.
 */
export function gridStep(pos: number, count: number, cols: number, dir: GridDir): number {
  const n = Math.max(1, cols);
  const last = count - 1;
  switch (dir) {
    case "left": return pos % n === 0 ? pos : pos - 1;
    case "right": return pos === last || pos % n === n - 1 ? pos : pos + 1;
    case "down": {
      if (pos + n <= last) return pos + n;
      const lastRowStart = Math.floor(last / n) * n;
      return pos < lastRowStart ? last : count;
    }
    case "up": return pos >= n ? pos - n : -1;
  }
}

/** The arrow / paging key a grid answers, or null. */
export function gridKey(key: string): GridDir | "home" | "end" | "pageup" | "pagedown" | null {
  switch (key) {
    case "ArrowUp": return "up";
    case "ArrowDown": return "down";
    case "ArrowLeft": return "left";
    case "ArrowRight": return "right";
    case "Home": return "home";
    case "End": return "end";
    case "PageUp": return "pageup";
    case "PageDown": return "pagedown";
    default: return null;
  }
}

/**
 * Keyboard movement through a grid made of sections (months), each `counts[s]` tiles in the same `cols` columns.
 * `i` is the flat index over all sections. Up / down past a section's edge continue in the neighbouring section in
 * the same column (clamped to its tiles); PageUp / PageDown move `pageRows` rows the same way; Home / End jump to
 * the first / last tile.
 */
export function gridMove(i: number, key: string, counts: readonly number[], cols: number, pageRows = 1): number {
  const total = counts.reduce((a, n) => a + n, 0);
  if (total <= 0) return 0;
  const k = gridKey(key);
  const cur = Math.max(0, Math.min(total - 1, i));
  if (k === null) return cur;
  if (k === "home") return 0;
  if (k === "end") return total - 1;
  const n = Math.max(1, cols);
  if (k === "pageup" || k === "pagedown") {
    let at = cur;
    for (let r = 0; r < Math.max(1, pageRows); r++) {
      const next = gridMove(at, k === "pagedown" ? "ArrowDown" : "ArrowUp", counts, n);
      if (next === at) break;
      at = next;
    }
    return at;
  }
  // section of `cur`
  let s = 0, start = 0;
  while (s < counts.length && cur >= start + (counts[s] ?? 0)) { start += counts[s] ?? 0; s++; }
  const count = counts[s] ?? 0;
  const pos = cur - start;
  const step = gridStep(pos, count, n, k);
  if (step >= 0 && step < count) return start + step;
  const col = pos % n;
  if (step < 0) {
    // the previous non-empty section's last row, same column
    let ps = s - 1, pStart = start;
    while (ps >= 0 && (counts[ps] ?? 0) === 0) ps--;
    if (ps < 0) return cur;
    for (let x = s - 1; x >= ps; x--) pStart -= counts[x] ?? 0;
    const pc = counts[ps]!;
    const lastRow = Math.floor((pc - 1) / n);
    return pStart + Math.min(pc - 1, lastRow * n + col);
  }
  let ns = s + 1, nStart = start + count;
  while (ns < counts.length && (counts[ns] ?? 0) === 0) ns++;
  if (ns >= counts.length) return cur;
  for (let x = s + 1; x < ns; x++) nStart += counts[x] ?? 0;
  return nStart + Math.min((counts[ns] ?? 1) - 1, col);
}

/** Quick Look keys of a gallery: Space toggles, Escape closes (only while open, so it still reaches the window otherwise). */
export function quickLookKey(key: string, open: boolean): "toggle" | "close" | null {
  if (key === " " || key === "Spacebar") return "toggle";
  if (key === "Escape" && open) return "close";
  return null;
}
