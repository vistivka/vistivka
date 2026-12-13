import { useEffect, useRef, useState } from "react";
import { avatarColor, initials } from "../lib/format";
import logoUrl from "../assets/logo.svg";

export function Avatar({ name, address, size = 32 }: { name: string; address: string; size?: number }) {
  return (
    <div
      className="avatar"
      style={{ width: size, height: size, background: avatarColor(address || name), fontSize: size * 0.38 }}
    >
      {initials(name, address)}
    </div>
  );
}

export function Logo({ size = 20 }: { size?: number }) {
  return <img src={logoUrl} width={size} height={size} alt="" draggable={false} />;
}

/** Width persisted in localStorage, adjusted by a Splitter. */
export function useWidth(key: string, initial: number, min: number, max: number) {
  const [w, setW] = useState(() => {
    const saved = Number(localStorage.getItem(key));
    return saved ? Math.min(max, Math.max(min, saved)) : initial;
  });
  useEffect(() => {
    const id = setTimeout(() => localStorage.setItem(key, String(Math.round(w))), 300);
    return () => clearTimeout(id);
  }, [key, w]);
  const drag = (dx: number) => setW((v) => Math.min(max, Math.max(min, v + dx)));
  return [w, drag] as const;
}

export function Splitter({ onDrag }: { onDrag: (dx: number) => void }) {
  const [dragging, setDragging] = useState(false);
  const cb = useRef(onDrag);
  cb.current = onDrag;
  const down = (e: React.PointerEvent) => {
    e.preventDefault();
    let last = e.clientX;
    setDragging(true);
    document.body.classList.add("resizing");
    const move = (ev: PointerEvent) => {
      cb.current(ev.clientX - last);
      last = ev.clientX;
    };
    const up = () => {
      setDragging(false);
      document.body.classList.remove("resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  return <div className={`splitter ${dragging ? "dragging" : ""}`} onPointerDown={down} />;
}

/** Linkified plain-text body. */
export function PlainText({ text, onLink }: { text: string; onLink: (url: string) => void }) {
  const parts = text.split(/(https?:\/\/[^\s<>"')\]]+)/g);
  return (
    <div className="plain-body">
      {parts.map((p, i) =>
        i % 2 === 1 ? (
          <a
            key={i}
            href={p}
            onClick={(e) => {
              e.preventDefault();
              onLink(p);
            }}
          >
            {p}
          </a>
        ) : (
          <span key={i}>{p}</span>
        ),
      )}
    </div>
  );
}
