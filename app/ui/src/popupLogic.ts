import { hint } from "./keymap.ts";

/** The one viewport clamp shared by every HTML-drawn floating menu (launcher ctx menu, the
 *  filter row's chip dropdowns) so none of them can clip at the window edge or drift apart.
 *  Windows-menu behavior: keep the anchor point while the whole rect fits, otherwise slide the
 *  rect fully inside with `margin` breathing room (a menu taller/wider than the window pins to
 *  the margin and relies on its own max-height + scroll). */
export function fitMenuRect(x: number, y: number, w: number, h: number, vw: number, vh: number, margin = 8): { left: number; top: number } {
  const left = x + w > vw - margin ? Math.max(margin, vw - margin - w) : x;
  const top = y + h > vh - margin ? Math.max(margin, vh - margin - h) : y;
  return { left, top };
}

/** One row of the selection's actions menu. `sep` rows are dividers, not actions. */
export interface RowMenuAction {
  id: string;
  label: string;
  /** Keycaps for the right edge, pretty ("Ctrl", "⇧", "C"); empty = none. */
  keys: string[];
  sep?: true;
}

/** KEYMAP's combo for `id`, split into pretty keycaps ("Ctrl+Shift+C" → Ctrl ⇧ C). Reads the
 *  keymap so the menu's labels cannot drift from the cheat sheet and the real handlers. */
export function prettyKeys(id: string): string[] {
  const name = (k: string): string =>
    k === "Shift" ? "⇧" : k === "Enter" ? "↵" : k === "Delete" ? "Del" : k;
  return hint(id).split("+").filter(Boolean).map(name);
}

/** The actions menu for a file/selection row (Ctrl+K, "More"): Open/Reveal, the three copies,
 *  Rename/Recycle/Properties, "Never index" for folders (the native menu gates it the same way),
 *  and the hand-over to the shell menu for everything winseek doesn't list. `canRename` mirrors
 *  the F2 gate (list rows only). */
export function rowMenuActions(o: { isDir: boolean; canRename: boolean }): RowMenuAction[] {
  // `key` is the KEYMAP entry whose shortcut the row shows; `id` is what onAction dispatches.
  const act = (key: string, id: string, label: string): RowMenuAction => ({ id, label, keys: prettyKeys(key) });
  const sep = (id: string): RowMenuAction => ({ id, label: "", keys: [], sep: true });
  return [
    act("popup.open", "open", "Open"),
    act("popup.reveal", "reveal", "Show in folder"),
    sep("sep1"),
    act("popup.copyPath", "copyPath", "Copy path"),
    act("popup.copyName", "copyName", "Copy name"),
    act("popup.copyFile", "copyFile", "Copy file"),
    sep("sep2"),
    ...(o.canRename ? [act("popup.rename", "rename", "Rename")] : []),
    act("popup.recycle", "recycle", "Move to Recycle Bin"),
    act("popup.properties", "properties", "Properties"),
    ...(o.isDir ? [{ id: "neverIndex", label: "Never index this folder", keys: [] as string[] }] : []),
    sep("sep3"),
    { id: "windowsMenu", label: "Windows menu…", keys: [] },
  ];
}
