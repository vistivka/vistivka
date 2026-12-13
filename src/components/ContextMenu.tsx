import { useEffect, useLayoutEffect, useRef, useState } from "react";

export interface MenuItem {
  icon: React.ReactNode;
  label: string;
  action: () => void;
  disabled?: boolean;
  /** Shown in red; with `confirm` it asks first, inside the menu. */
  danger?: boolean;
  confirm?: { text: string; button: string; cancel: string };
  /** A line above the item. */
  separated?: boolean;
}

let menuSeq = 0;
/** A fresh key for each menu opened, so none starts in the last one's state. */
export const nextMenuKey = () => ++menuSeq;

/** A right-click menu at the pointer, kept inside the window. */
export function ContextMenu({
  x,
  y,
  items,
  onClose,
}: {
  x: number;
  y: number;
  items: MenuItem[];
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });
  const [asking, setAsking] = useState<MenuItem | null>(null);

  useLayoutEffect(() => {
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    setPos({
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)),
    });
  }, [x, y, asking]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  return (
    <>
      <div
        style={{ position: "fixed", inset: 0, zIndex: 49 }}
        onMouseDown={onClose}
        onContextMenu={(e) => {
          e.preventDefault();
          onClose();
        }}
        onWheel={onClose}
      />
      <div ref={ref} className="menu" style={pos}>
        {asking?.confirm ? (
          <div className="menu-confirm">
            <div>{asking.confirm.text}</div>
            <div className="data-btns">
              <button
                className="btn danger-fill sm"
                autoFocus
                onClick={() => {
                  onClose();
                  asking.action();
                }}
              >
                {asking.confirm.button}
              </button>
              <button className="btn outline sm" onClick={() => setAsking(null)}>
                {asking.confirm.cancel}
              </button>
            </div>
          </div>
        ) : (
          items.map((it) => (
            <div key={it.label}>
              {it.separated && <div className="menu-sep" />}
              <div
                className={`menu-item ${it.disabled ? "disabled" : ""} ${it.danger ? "danger" : ""}`}
                onClick={() => {
                  if (it.disabled) return;
                  if (it.confirm) return setAsking(it);
                  onClose();
                  it.action();
                }}
              >
                {it.icon}
                {it.label}
              </div>
            </div>
          ))
        )}
      </div>
    </>
  );
}

/** Whether the browser's own menu is useful here: text fields (paste,
 * spelling) and selected text (copy). Elsewhere it only offers Back, Reload
 * and Print, which would break the app. */
export function nativeMenuWanted(e: MouseEvent): boolean {
  const el = e.target as HTMLElement | null;
  if (el?.closest?.("input, textarea, [contenteditable='true'], [contenteditable='']")) return true;
  const doc = el?.ownerDocument ?? document;
  return !!doc.getSelection()?.toString();
}
