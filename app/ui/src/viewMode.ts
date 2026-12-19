/** Window view mode: the compact Spotlight popup, the larger full window, or true full screen
 *  (borderless on the whole monitor). Pure helpers (tested). */
export type ViewMode = "compact" | "full" | "fullscreen";

export interface ViewState { default_view: ViewMode; current: ViewMode }

export const VIEW_CHOICES: { id: ViewMode; label: string; blurb: string }[] = [
  { id: "compact", label: "Popup", blurb: "A small search box, always centred on the screen." },
  { id: "full", label: "Full window", blurb: "A bigger 1280x800 window: wide results, a preview pane, and a filter rail." },
  { id: "fullscreen", label: "Full screen", blurb: "The full layout edge to edge, covering the taskbar." },
];

/** Anything unexpected (old config, missing value) means the compact popup. */
export function parseMode(v: unknown): ViewMode {
  return v === "full" ? "full" : v === "fullscreen" ? "fullscreen" : "compact";
}

/** F11 cycles: Popup → Full window → Full screen → Popup. */
export const toggleMode = (m: ViewMode): ViewMode => (m === "compact" ? "full" : m === "full" ? "fullscreen" : "compact");

/** F11 (no modifiers) cycles the three views. */
export function isToggleKey(e: { key: string; ctrlKey?: boolean; altKey?: boolean; shiftKey?: boolean; metaKey?: boolean }): boolean {
  return e.key === "F11" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
}

/** Both the full window and full screen use the full layout; class on the root shell. */
export const shellClass = (m: ViewMode): string => (m === "compact" ? "" : " full");

/** Preview pane in the full layout: always on when something is selected (wider than in compact). */
export const previewWidthVar = (m: ViewMode): string | undefined => (m === "compact" ? undefined : "minmax(380px, 38%)");
