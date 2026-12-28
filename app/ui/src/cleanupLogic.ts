/** Pure grouping / wording helpers for Clean up → Caches & system. The component and the
 *  `node --test` suite share them so the tier labels and selection totals can never drift. */
import type { CleanupRule, CleanupTier } from "./types";

export interface TierMeta {
  id: CleanupTier;
  title: string;
  hint: string;
  pill: string;
}

export const TIER_ORDER: CleanupTier[] = ["safe", "rebuildable", "system"];

export const TIER_META: Record<CleanupTier, TierMeta> = {
  safe: {
    id: "safe",
    title: "Safe to clean",
    hint: "Rebuilds automatically — nothing important is lost.",
    pill: "Safe cache",
  },
  rebuildable: {
    id: "rebuildable",
    title: "Re-downloadable",
    hint: "Frees space now; comes back the next time you use it.",
    pill: "Re-downloads",
  },
  system: {
    id: "system",
    title: "Windows system cleanup",
    hint: "Runs Microsoft's own tools as administrator. Permanent.",
    pill: "Admin · Windows tool",
  },
};

export type CleanupRowState = "pending" | "failed" | "ready";

export interface CleanupRow {
  rule: CleanupRule;
  state: CleanupRowState;
}

/** Rows for the progressive Caches & system list. The catalog renders at once: cache rules whose
 *  measurement has not landed stay visible as `pending` placeholders, a failed measurement stays
 *  visible as `failed` (never silently dropped), and a measured cache rule only shows when it is
 *  available with something to remove. System tools need no measurement and are always `ready`. */
export function progressRows(
  catalog: CleanupRule[],
  measured: ReadonlyMap<string, CleanupRule>,
  failed: ReadonlySet<string>,
): CleanupRow[] {
  const out: CleanupRow[] = [];
  for (const rule of catalog) {
    if (rule.kind !== "cache") {
      if (rule.available) out.push({ rule, state: "ready" });
      continue;
    }
    const m = measured.get(rule.id);
    if (m) {
      if (m.available && m.size > 0) out.push({ rule: m, state: "ready" });
    } else if (failed.has(rule.id)) {
      out.push({ rule, state: "failed" });
    } else {
      out.push({ rule, state: "pending" });
    }
  }
  return out;
}

/** Partial totals from whichever cache rules have reported so far; they grow as rows arrive. */
export function cleanupTotals(
  catalog: CleanupRule[],
  measured: ReadonlyMap<string, CleanupRule>,
): { safe: number; rebuildable: number } {
  let safe = 0;
  let rebuildable = 0;
  for (const rule of catalog) {
    if (rule.kind !== "cache") continue;
    const m = measured.get(rule.id);
    if (!m) continue;
    if (rule.tier === "safe") safe += m.size;
    else if (rule.tier === "rebuildable") rebuildable += m.size;
  }
  return { safe, rebuildable };
}

/** Split the rows into the three tier sections, preserving catalog order inside each. */
export function groupRows(rows: CleanupRow[]): Record<CleanupTier, CleanupRow[]> {
  const out: Record<CleanupTier, CleanupRow[]> = { safe: [], rebuildable: [], system: [] };
  for (const row of rows) out[row.rule.tier].push(row);
  return out;
}

export interface SelectionTotals {
  ids: string[];
  count: number;
  files: number;
  bytes: number;
}

/** What the selected cache rules mean: ids in list order, rule count, file count and bytes. System
 *  rules are never part of the batch delete selection. */
export function selectionTotals(rules: CleanupRule[], picked: ReadonlySet<string>): SelectionTotals {
  const ids: string[] = [];
  let files = 0;
  let bytes = 0;
  for (const r of rules) {
    if (r.kind !== "cache" || !picked.has(r.id)) continue;
    ids.push(r.id);
    files += r.count;
    bytes += r.size;
  }
  return { ids, count: ids.length, files, bytes };
}

/** Label for the rule's own action button (detail view and system confirm). */
export function actionLabel(rule: Pick<CleanupRule, "kind">): string {
  if (rule.kind === "cache") return "Delete this cache permanently…";
  if (rule.kind === "cleanmgr") return "Open Windows Disk Cleanup as administrator…";
  return "Run DISM cleanup as administrator…";
}

/** The final red button in the cache-delete confirmation. */
export function deleteConfirmLabel(count: number, sizeText: string): string {
  return count === 1 ? `Delete permanently · ${sizeText}` : `Delete ${count} caches permanently · ${sizeText}`;
}

/** Human count of what was actually removed + what was skipped / failed. */
export function resultLine(r: { deleted: number; skipped: number; errors: number }): string {
  const parts: string[] = [];
  parts.push(`${r.deleted.toLocaleString("en-US")} removed`);
  if (r.skipped > 0) parts.push(`${r.skipped.toLocaleString("en-US")} skipped (in use)`);
  if (r.errors > 0) parts.push(`${r.errors.toLocaleString("en-US")} failed`);
  return parts.join(" · ");
}
