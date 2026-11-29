import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { fitMenuRect, rowMenuActions } from "./popupLogic";
import type { Hit } from "./types";

/** The selection's actions menu (Ctrl+K, "More", Menu key): the app's verbs with their shortcut
 *  keycaps on the right — the native Windows menu cannot show those, which is why the shortcuts
 *  were cheat-sheet-only knowledge before. "Windows menu…" hands over to the shell menu for
 *  everything not listed here (Open with, Send to, …). Keyboard: ↑ ↓ Home End move, Enter/Space
 *  activate, Esc or a click away closes. */
export function RowMenu({ menu, canRename, onAction, onClose }: {
  menu: { hit: Hit; x: number; y: number };
  canRename: boolean;
  onAction: (id: string) => void;
  onClose: () => void;
}) {
  const acts = rowMenuActions({ isDir: menu.hit.is_dir, canRename });
  const buttons = acts.filter((a) => !a.sep);
  const buttonIndex = new Map(buttons.map((a, i) => [a.id, i]));
  const [idx, setIdx] = useState(0);
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const listRef = useRef<HTMLDivElement | null>(null);
  // Raw anchor first, replaced by the fitted position before the first paint (layout effect):
  // near the window edge the menu slides fully inside instead of clipping.
  const [pos, setPos] = useState({ left: menu.x, top: menu.y });
  useEffect(() => { refs.current[idx]?.focus(); }, [idx]);
  useLayoutEffect(() => {
    const el = listRef.current;
    if (!el) return;
    el.showPopover(); // light dismiss + Esc + top layer come from the popover
    const r = el.getBoundingClientRect();
    const fit = fitMenuRect(menu.x, menu.y, r.width, r.height, window.innerWidth, window.innerHeight);
    setPos((p) => (fit.left !== p.left || fit.top !== p.top ? fit : p));
  }, [menu.x, menu.y]);

  const move = (to: number) => setIdx((to + buttons.length) % buttons.length);
  const onKey = (e: React.KeyboardEvent) => {
    switch (e.key) {
      case "ArrowDown": e.preventDefault(); e.stopPropagation(); move(idx + 1); break;
      case "ArrowUp": e.preventDefault(); e.stopPropagation(); move(idx - 1); break;
      case "Home": e.preventDefault(); e.stopPropagation(); setIdx(0); break;
      case "End": e.preventDefault(); e.stopPropagation(); setIdx(buttons.length - 1); break;
      case "Enter": case " ":
        e.preventDefault(); e.stopPropagation();
        if (buttons[idx]) onAction(buttons[idx]!.id);
        break;
    }
  };

  return (
    <>
      {/* Shield only: the popover's own light dismiss closes the menu; this keeps the dismissing
          click from reaching the row underneath (a native context menu passes no click either). */}
      <div className="ctx-scrim" onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
           onContextMenu={(e) => { e.preventDefault(); e.stopPropagation(); onClose(); }} />
      <div className="ctx-menu row-menu" popover="auto" style={pos} role="menu" aria-label="Actions for the selection" ref={listRef}
           onKeyDown={onKey} onToggle={(e) => { if (e.newState === "closed") onClose(); }}>
        {acts.map((a) => a.sep ? (
          <div key={a.id} role="separator" className="ctx-sep" />
        ) : (
          <button key={a.id} role="menuitem" tabIndex={buttonIndex.get(a.id) === idx ? 0 : -1}
                  ref={(el) => { refs.current[buttonIndex.get(a.id)!] = el; }}
                  onClick={() => onAction(a.id)} onMouseEnter={() => setIdx(buttonIndex.get(a.id)!)}>
            {a.label}
            {a.keys.length > 0 && <span className="ctx-keys">{a.keys.map((k, i) => <kbd key={k + i}>{k}</kbd>)}</span>}
          </button>
        ))}
      </div>
    </>
  );
}
