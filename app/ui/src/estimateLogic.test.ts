import { test } from "node:test";
import assert from "node:assert/strict";
import { checkFolders, estimateText, mergeEstimates, rootsCheckText } from "./estimateLogic.ts";
import type { FolderEstimate } from "./types.ts";

const base: FolderEstimate = { path: "D:\\Photos", files: 1200, images: 1000, pdfs: 0, docs: 200, code: 0, bytes: 5 * 1024 * 1024 * 1024,
  secs: 600, lower_bound: false, capped: false, basis: "observed", rate: 2 };

test("observed speed gives a plain estimate", () => {
  const t = estimateText(base);
  assert.match(t, /1,200 files/);
  assert.match(t, /about 10 min/);
  assert.match(t, /2\.0 files\/s/);
});

test("sampled reading time is a floor and says the meaning step is extra", () => {
  const t = estimateText({ ...base, basis: "sampled", rate: null, lower_bound: true });
  assert.match(t, /at least 10 min/);
  assert.match(t, /unknown until it has run once/);
});

test("no measurement says so instead of guessing", () => {
  const t = estimateText({ ...base, secs: null, basis: "none", rate: null, lower_bound: true });
  assert.match(t, /No time estimate yet/);
  assert.doesNotMatch(t, /min/);
});

test("empty and partial folders", () => {
  assert.match(estimateText({ ...base, files: 0, secs: 0, basis: "none", rate: null }), /Nothing to index/);
  const t = estimateText({ ...base, capped: true, lower_bound: true });
  assert.match(t, /At least 1,200 files/);
  assert.match(t, /real total is higher/);
  assert.match(estimateText({ ...base, files: 1, bytes: 10 }), /1 file \(/);
});

test("merged estimate sums the listed folders", () => {
  const b = { ...base, files: 100, bytes: 1000, secs: 60 };
  const m = mergeEstimates([base, b])!;
  assert.equal(m.files, 1300);
  assert.equal(m.bytes, 5 * 1024 * 1024 * 1024 + 1000);
  assert.equal(m.secs, 660);
  assert.match(estimateText(m), /1,300 files/);
  assert.match(estimateText(m), /about 11 min/);
  // A partial count (no time measured) keeps the merged answer honest.
  const partial = mergeEstimates([base, { ...b, capped: true, secs: null }])!;
  assert.equal(partial.capped, true);
  assert.equal(partial.secs, null);
  assert.match(estimateText(partial), /At least 1,300 files/);
  assert.equal(mergeEstimates([]), null);
});

test("checking folders shows the progress copy and a summed result", () => {
  assert.equal(rootsCheckText({ state: "checking" }), "Checking folders…");
  assert.match(rootsCheckText({ state: "done", estimates: [base], failed: 0, error: null })!, /1,200 files/);
  assert.match(
    rootsCheckText({ state: "done", estimates: [base], failed: 1, error: "not a folder" })!,
    /1 folder could not be measured: not a folder/,
  );
  assert.equal(
    rootsCheckText({ state: "done", estimates: [], failed: 1, error: "denied" }),
    "Could not measure the listed folders: denied.",
  );
});

test("checkFolders measures each listed root in turn and keeps going past a failure", async () => {
  const seen: string[] = [];
  const states: string[] = [];
  const est = async (p: string): Promise<FolderEstimate> => {
    seen.push(p);
    if (p === "B") throw new Error("not a folder");
    return { ...base, path: p };
  };
  let done: { estimates: FolderEstimate[]; failed: number; error: string | null } | null = null;
  await checkFolders(["A", "B", "C"], est, (s) => {
    states.push(s.state);
    if (s.state === "done") done = s;
  });
  assert.deepEqual(seen, ["A", "B", "C"]);
  assert.deepEqual(states, ["checking", "done"]);
  assert.deepEqual(done!.estimates.map((e) => e.path), ["A", "C"]);
  assert.equal(done!.failed, 1);
  assert.equal(done!.error, "not a folder");
});

test("checking folders stops when the setup closes", async () => {
  const seen: string[] = [];
  let alive = true;
  await checkFolders(
    ["A", "B"],
    async (p) => {
      seen.push(p);
      alive = false;
      return { ...base, path: p };
    },
    () => {},
    () => !alive,
  );
  assert.deepEqual(seen, ["A"]);
});
