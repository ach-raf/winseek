import type { FolderEstimate } from "./types.ts";
import { formatDuration, formatRate, formatSize } from "./format.ts";

const fmt = (n: number) => n.toLocaleString("en-US");

/** One honest sentence for the add-folder confirmation: what was counted, what was measured, and what was not. */
export function estimateText(e: FolderEstimate): string {
  if (e.files === 0 && !e.capped) return "Nothing to index in this folder (no pictures, documents or PDFs).";
  const what = `${e.capped ? "At least " : ""}${fmt(e.files)} file${e.files === 1 ? "" : "s"} (${formatSize(e.bytes)})`;
  const partial = e.capped ? " The count stopped after a few seconds, so the real total is higher." : "";
  if (e.secs == null) return `${what}. No time estimate yet: this PC has not indexed anything, so its speed is unknown.${partial}`;
  if (e.basis === "observed") {
    return `${what}: about ${formatDuration(e.secs)}${e.rate ? ` at the ${formatRate(e.rate)} this PC managed before` : ""}.${partial}`;
  }
  return `${what}: at least ${formatDuration(e.secs)}. That is the measured reading time here; the meaning step adds more, and its speed is unknown until it has run once.${partial}`;
}

/** Combine several folder estimates into one (sums counts and bytes). The time is only given when
 *  every folder has one; any partial count marks the result as a lower bound. */
export function mergeEstimates(ests: FolderEstimate[]): FolderEstimate | null {
  if (ests.length === 0) return null;
  const sum = (pick: (e: FolderEstimate) => number) => ests.reduce((a, e) => a + pick(e), 0);
  const secs = ests.every((e) => e.secs != null) ? sum((e) => e.secs as number) : null;
  const capped = ests.some((e) => e.capped);
  const basis = secs == null ? "none" : ests.every((e) => e.basis === "observed") ? "observed" : "sampled";
  return {
    path: ests[0]!.path,
    files: sum((e) => e.files),
    images: sum((e) => e.images),
    pdfs: sum((e) => e.pdfs),
    docs: sum((e) => e.docs),
    code: sum((e) => e.code),
    bytes: sum((e) => e.bytes),
    secs,
    lower_bound: capped || ests.some((e) => e.lower_bound),
    capped,
    basis,
    rate: null,
  };
}

/** State of checking the folders already listed when Setup opens. */
export type RootsCheck =
  | { state: "checking" }
  | { state: "done"; estimates: FolderEstimate[]; failed: number; error: string | null };

/** Copy for the existing-folders check: "Checking folders…" while walking, then one summed
 *  estimate (with any folders that could not be measured named as failures). */
export function rootsCheckText(c: RootsCheck): string | null {
  if (c.state === "checking") return "Checking folders…";
  const merged = mergeEstimates(c.estimates);
  const why = c.error ? `: ${c.error}` : "";
  if (!merged) {
    if (c.failed === 0) return null;
    return `Could not measure the listed folders${why}.`;
  }
  const base = estimateText(merged);
  if (c.failed === 0) return base;
  const missed = `${c.failed} folder${c.failed === 1 ? "" : "s"} could not be measured${why}.`;
  return base.endsWith(".") ? `${base} ${missed}` : `${base}. ${missed}`;
}

/** Measure the folders already listed, one after another so the disk is not hammered; a folder
 *  that fails to measure is counted and its error kept, and the rest still run. `cancelled()`
 *  stops the loop between folders (the setup was closed) without reporting a final state. */
export async function checkFolders(
  paths: string[],
  estimate: (path: string) => Promise<FolderEstimate>,
  onState: (s: RootsCheck) => void,
  cancelled: () => boolean = () => false,
): Promise<void> {
  onState({ state: "checking" });
  const estimates: FolderEstimate[] = [];
  let failed = 0;
  let error: string | null = null;
  for (const p of paths) {
    if (cancelled()) return;
    try {
      const est = await estimate(p);
      if (cancelled()) return;
      estimates.push(est);
    } catch (e) {
      if (cancelled()) return;
      failed++;
      error ??= e instanceof Error ? e.message : String(e);
    }
  }
  if (cancelled()) return;
  onState({ state: "done", estimates, failed, error });
}
