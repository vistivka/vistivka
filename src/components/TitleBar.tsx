import { useEffect, useRef, useState } from "react";
import {
  CalendarPlus,
  ChevronDown,
  Copy,
  Download,
  Info,
  LogOut,
  Mail,
  Menu,
  Minus,
  Moon,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Square,
  Sun,
  ArrowLeftRight,
  UserCog,
  UserPlus,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, isTauri } from "../lib/api";
import { useStore, useT, type NewKind } from "../lib/store";
import { Logo } from "./common";
import { SearchPanel } from "./Search";

/** A menu dropping from the right edge of the button that opened it. */
function dropFrom(button: HTMLElement | null): React.CSSProperties {
  const r = button?.getBoundingClientRect();
  return { top: (r?.bottom ?? 36) + 4, right: Math.max(6, r ? window.innerWidth - r.right : 6) };
}

function AppMenu({ anchor, onClose }: { anchor: HTMLElement | null; onClose: () => void }) {
  const t = useT();
  const { openDialog } = useStore.getState();
  const update = useStore((s) => s.update);
  const item = (icon: React.ReactNode, label: string, action: () => void, kbd?: string) => (
    <div
      className="menu-item"
      onClick={() => {
        onClose();
        action();
      }}
    >
      {icon}
      {label}
      {kbd && <span className="kbd">{kbd}</span>}
    </div>
  );
  return (
    <>
      <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={onClose} />
      <div className="menu" style={dropFrom(anchor)}>
        {item(<UserCog size={16} />, t("menu.accounts"), () => openDialog("accounts"))}
        {item(<Settings size={16} />, t("menu.settings"), () => openDialog("settings"))}
        <div className="menu-sep" />
        {item(<ArrowLeftRight size={16} />, t("menu.transfer"), () => openDialog("transfer"))}
        <div className="menu-sep" />
        {update &&
          item(<Download size={16} />, t("upd.menu", { version: update.version }), () =>
            openDialog("settings", "updates"),
          )}
        {item(<Info size={16} />, t("menu.about"), () => openDialog("about"))}
        {item(<LogOut size={16} />, t("menu.quit"), () => (isTauri ? api.appQuit() : window.close()))}
      </div>
    </>
  );
}

/** "New": the main part makes what the open section holds, the arrow offers all three. */
function NewButton() {
  const t = useT();
  const module = useStore((s) => s.module);
  const [open, setOpen] = useState(false);
  const arrow = useRef<HTMLButtonElement>(null);
  const { create } = useStore.getState();
  const kinds: [NewKind, React.ReactNode, string, string?][] = [
    ["letter", <Mail size={16} key="i" />, t("cmp.new"), "Ctrl+N"],
    ["event", <CalendarPlus size={16} key="i" />, t("cal.new")],
    ["contact", <UserPlus size={16} key="i" />, t("ct.new")],
  ];
  const main = kinds[module === "calendar" ? 1 : module === "contacts" ? 2 : 0];
  return (
    <div className="split">
      <button className="btn brand" onClick={() => create(main[0])}>
        <Plus size={16} />
        {main[2]}
      </button>
      <button ref={arrow} className="btn brand more" title={t("tb.newMore")} onClick={() => setOpen(true)}>
        <ChevronDown size={15} />
      </button>
      {open && (
        <>
          <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={() => setOpen(false)} />
          <div className="menu" style={dropFrom(arrow.current)}>
            {kinds.map(([kind, icon, label, kbd]) => (
              <div
                key={kind}
                className="menu-item"
                onClick={() => {
                  setOpen(false);
                  create(kind);
                }}
              >
                {icon}
                {label}
                {kbd && <span className="kbd">{kbd}</span>}
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

function WindowControls() {
  const t = useT();
  const [max, setMax] = useState(false);
  useEffect(() => {
    if (!isTauri) return;
    const w = getCurrentWindow();
    void w.isMaximized().then(setMax);
    const un = w.onResized(() => void w.isMaximized().then(setMax));
    return () => void un.then((f) => f());
  }, []);
  if (!isTauri) return null;
  const w = getCurrentWindow();
  return (
    <div className="winctl">
      <button title={t("win.minimize")} onClick={() => void w.minimize()}>
        <Minus size={16} />
      </button>
      <button title={t("win.maximize")} onClick={() => void w.toggleMaximize()}>
        {max ? <Copy size={13} style={{ transform: "scaleX(-1)" }} /> : <Square size={13} />}
      </button>
      <button className="close" title={t("win.close")} onClick={() => void w.close()}>
        <X size={17} />
      </button>
    </div>
  );
}

export function TitleBar() {
  const t = useT();
  const platform = useStore((s) => s.platform);
  const theme = useStore((s) => s.theme);
  const search = useStore((s) => s.search);
  const syncing = useStore((s) => Object.values(s.status).some((x) => x.state === "syncing"));
  const [menu, setMenu] = useState(false);
  const menuButton = useRef<HTMLButtonElement>(null);
  const [q, setQ] = useState(search);
  const [focused, setFocused] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  useEffect(() => setQ(search), [search]);

  const change = (v: string) => {
    setQ(v);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => useStore.getState().setSearch(v), 250);
  };

  return (
    <div className={`titlebar ${platform}`}>
      {/* On Linux the system title bar above already shows the icon and the name. */}
      {platform !== "linux" && (
        <div className="logo" data-tauri-drag-region>
          <Logo size={18} />
          Vistivka
        </div>
      )}
      <div className="drag" data-tauri-drag-region />
      <div className="search">
        <Search size={14} />
        <input
          id="search"
          value={q}
          placeholder={t("search.placeholder")}
          onChange={(e) => change(e.target.value)}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              change("");
              (e.target as HTMLInputElement).blur();
            }
            // Enter: done typing, the view shows what it found.
            if (e.key === "Enter") (e.target as HTMLInputElement).blur();
          }}
          spellCheck={false}
        />
        {q && (
          <button className="btn icon clear" onClick={() => change("")}>
            <X size={14} />
          </button>
        )}
        {focused && <SearchPanel />}
      </div>
      <div className="drag" data-tauri-drag-region />
      <NewButton />
      <button className="btn icon" title={`${t("tb.refresh")} (F5)`} onClick={() => useStore.getState().refresh()}>
        <RefreshCw size={16} className={syncing ? "spin" : ""} />
      </button>
      <button
        className="btn icon"
        title={theme === "dark" ? t("theme.toLight") : t("theme.toDark")}
        onClick={() => useStore.getState().toggleTheme()}
      >
        {theme === "dark" ? <Sun size={17} /> : <Moon size={17} />}
      </button>
      <button ref={menuButton} className="btn icon" onClick={() => setMenu(true)} title={t("tb.menu")}>
        <Menu size={18} />
      </button>
      {menu && <AppMenu anchor={menuButton.current} onClose={() => setMenu(false)} />}
      {platform === "windows" ? <WindowControls /> : <div style={{ width: 6 }} />}
    </div>
  );
}
