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

/** Rules worth showing: cache rules only when they exist on disk with something to remove; system
 *  rules always (they open Windows' own tools). */
export function visibleRules(rules: CleanupRule[]): CleanupRule[] {
  return rules.filter((r) => (r.kind === "cache" ? r.available && r.size > 0 : r.available));
}

/** Split the report into the three tier sections, preserving catalog order inside each. */
export function groupRules(rules: CleanupRule[]): Record<CleanupTier, CleanupRule[]> {
  const out: Record<CleanupTier, CleanupRule[]> = { safe: [], rebuildable: [], system: [] };
  for (const r of rules) out[r.tier].push(r);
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
