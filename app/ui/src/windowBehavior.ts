/** Window behavior settings: the Spotlight popup vs a normal Windows window, plus the
 *  individual switches underneath. The preset definitions live in Rust (`behavior.rs`) —
 *  the backend sends both in `BehaviorState` so the UI never duplicates the defaults. */
export type BehaviorPreset = "popup" | "normal";

export interface Behavior {
  /** Hide when the window loses focus (Spotlight behaviour). */
  hide_on_blur: boolean;
  /** Keep the window above other apps. */
  always_on_top: boolean;
  /** Show a taskbar button (false = skip taskbar). */
  taskbar: boolean;
  /** Let Windows resize / snap / maximize / minimize the window (Win+Arrow, edge drag). */
  resizable: boolean;
  /** Reopen the window where it was last placed. */
  remember_bounds: boolean;
  /** Close button hides to the tray (true) or quits winseek (false). */
  close_to_tray: boolean;
  /** Stay open after opening / copying a result and after a top-level Escape. */
  stay_open: boolean;
}

export type BehaviorField = keyof Behavior;

export interface BehaviorState {
  behavior: Behavior;
  /** null = a custom mix that matches neither preset exactly. */
  preset: BehaviorPreset | null;
  presets: { popup: Behavior; normal: Behavior };
}

/** Returns a copy of the behavior with one switch changed (immutable; pure, tested). */
export function withField(b: Behavior, field: BehaviorField, value: boolean): Behavior {
  return { ...b, [field]: value };
}

/** Which preset (if any) a behavior matches exactly. */
export function presetOf(b: Behavior, presets: BehaviorState["presets"]): BehaviorPreset | null {
  const same = (p: Behavior) => (Object.keys(p) as BehaviorField[]).every((k) => p[k] === b[k]);
  if (same(presets.popup)) return "popup";
  if (same(presets.normal)) return "normal";
  return null;
}
