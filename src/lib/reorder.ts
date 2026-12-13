import { useState } from "react";

/** What a dragged row and the rows it can land on need. */
export interface Draggable {
  onPointerDown?: (e: React.PointerEvent) => void;
  /** "group:id": a row it can be dropped on. */
  drop?: string;
  className?: string;
}

/**
 * Rows change places by dragging: mailboxes in the sidebar, AI connections
 * in Settings. Pointer events, not HTML drag and drop: the webview hands that
 * to Tauri for files dropped from outside.
 */
export function useReorder(
  ids: string[],
  onDrop: (ids: string[]) => void,
  scroller: React.RefObject<HTMLDivElement | null>,
) {
  const [drag, setDrag] = useState<{ group: string; id: string; over: string | null; after: boolean } | null>(null);
  const start = (group: string, id: string) => (e: React.PointerEvent) => {
    if (e.button !== 0 || ids.length < 2) return;
    const y0 = e.clientY;
    let moving = false;
    let target: { over: string | null; after: boolean } = { over: null, after: false };
    const move = (ev: PointerEvent) => {
      if (!moving) {
        if (Math.abs(ev.clientY - y0) < 6) return;
        moving = true;
        document.body.classList.add("reordering");
      }
      const box = scroller.current;
      if (box) {
        // Near an edge the list scrolls on its own, so far rows can be reached.
        const r = box.getBoundingClientRect();
        if (ev.clientY < r.top + 28) box.scrollTop -= 14;
        else if (ev.clientY > r.bottom - 28) box.scrollTop += 14;
      }
      const rows = [...document.querySelectorAll<HTMLElement>(`[data-drop^="${group}:"]`)];
      let best: { el: HTMLElement; d: number } | null = null;
      for (const el of rows) {
        const r = el.getBoundingClientRect();
        const d = ev.clientY < r.top ? r.top - ev.clientY : ev.clientY > r.bottom ? ev.clientY - r.bottom : 0;
        if (!best || d < best.d) best = { el, d };
      }
      if (best) {
        const r = best.el.getBoundingClientRect();
        target = { over: best.el.dataset.drop!.slice(group.length + 1), after: ev.clientY > r.top + r.height / 2 };
      }
      setDrag({ group, id, ...target });
    };
    const stop = (drop: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("keydown", key, true);
      document.body.classList.remove("reordering");
      setDrag(null);
      if (!moving) return;
      // The release would also count as a click on the row: swallow it.
      const swallow = (ev: MouseEvent) => {
        ev.stopPropagation();
        ev.preventDefault();
      };
      window.addEventListener("click", swallow, true);
      window.setTimeout(() => window.removeEventListener("click", swallow, true), 0);
      if (!drop || !target.over || target.over === id) return;
      const rest = ids.filter((x) => x !== id);
      const at = rest.indexOf(target.over) + (target.after ? 1 : 0);
      const next = [...rest.slice(0, at), id, ...rest.slice(at)];
      if (next.join() !== ids.join()) onDrop(next);
    };
    const up = () => stop(true);
    const key = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      ev.stopPropagation();
      stop(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("keydown", key, true);
  };
  /** Props for a row: it starts a drag and takes a drop. */
  return (group: string, id: string): Draggable => {
    const on = drag?.group === group;
    const mark = on && drag.over === id && drag.over !== drag.id ? (drag.after ? "drop-after" : "drop-before") : "";
    return {
      onPointerDown: start(group, id),
      drop: `${group}:${id}`,
      className: `${on && drag.id === id ? "dragging" : ""} ${mark}`,
    };
  };
}
