import test from "node:test";
import assert from "node:assert/strict";
import { presetOf, withField, type Behavior, type BehaviorState } from "./windowBehavior.ts";

const popup: Behavior = {
  hide_on_blur: true,
  always_on_top: true,
  taskbar: false,
  resizable: true,
  remember_bounds: false,
  close_to_tray: true,
  stay_open: false,
};
const normal: Behavior = {
  hide_on_blur: false,
  always_on_top: false,
  taskbar: true,
  resizable: true,
  remember_bounds: true,
  close_to_tray: false,
  stay_open: true,
};
const presets: BehaviorState["presets"] = { popup, normal };

test("withField changes one switch without mutating the original", () => {
  const next = withField(popup, "taskbar", true);
  assert.equal(next.taskbar, true);
  assert.equal(popup.taskbar, false);
  assert.equal(presetOf(next, presets), null); // a hybrid is not a preset
});

test("presetOf recognises both presets and custom mixes", () => {
  assert.equal(presetOf({ ...popup }, presets), "popup");
  assert.equal(presetOf({ ...normal }, presets), "normal");
  assert.equal(presetOf(withField(normal, "always_on_top", true), presets), null);
});
