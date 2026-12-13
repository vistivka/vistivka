import { useEffect, useRef, useState } from "react";
import {
  Ban,
  BellRing,
  Bot,
  CalendarClock,
  ListFilter,
  Database,
  Download,
  FileText,
  FolderLock,
  KeyRound,
  Mail,
  MonitorCog,
  Palette,
  Plug,
  Plus,
  RadioTower,
  Shield,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import { LabelsSection } from "./Labels";
import { LANGUAGES, type Key } from "../i18n";
import { api } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { Autostart, Settings, Template } from "../lib/types";
import { SITE, SOURCE } from "../lib/links";
import { TEMPLATE_FIELDS } from "../lib/templates";
import { Logo } from "./common";
import { AiAccessSection, AiConnectionsSection } from "./AiConnections";
import { DataSection } from "./DataSettings";
import { RulesSection } from "./AiRules";
import { DigestSection } from "./Digest";
import { McpSection } from "./McpSection";
import { ChannelsSection, NotifySendSection } from "./Notifications";
import { PgpSection } from "./Pgp";
import { UpdatesSection } from "./Updates";
import { setBlocked } from "./MessageMenu";

type Section =
  | "appearance"
  | "mail"
  | "templates"
  | "labels"
  | "notify"
  | "notifySend"
  | "ai"
  | "aiAccess"
  | "rules"
  | "digest"
  | "mcp"
  | "privacy"
  | "pgp"
  | "blocked"
  | "behavior"
  | "data"
  | "updates";

const SECTIONS: { key: Section; label: Key; icon: React.ReactNode }[] = [
  { key: "appearance", label: "set.appearance", icon: <Palette size={16} /> },
  { key: "mail", label: "set.mail", icon: <Mail size={16} /> },
  { key: "templates", label: "set.templates", icon: <FileText size={16} /> },
  { key: "labels", label: "set.labels", icon: <Tag size={16} /> },
  { key: "notify", label: "set.notifySection", icon: <RadioTower size={16} /> },
  { key: "notifySend", label: "set.notifySend", icon: <BellRing size={16} /> },
  { key: "ai", label: "set.ai", icon: <Bot size={16} /> },
  { key: "aiAccess", label: "set.aiAccess", icon: <FolderLock size={16} /> },
  { key: "rules", label: "rule.section", icon: <ListFilter size={16} /> },
  { key: "digest", label: "digest.section", icon: <CalendarClock size={16} /> },
  { key: "mcp", label: "set.mcp", icon: <Plug size={16} /> },
  { key: "privacy", label: "set.privacy", icon: <Shield size={16} /> },
  { key: "pgp", label: "set.pgp", icon: <KeyRound size={16} /> },
  { key: "blocked", label: "set.blocked", icon: <Ban size={16} /> },
  { key: "behavior", label: "set.behavior", icon: <MonitorCog size={16} /> },
  { key: "data", label: "set.data", icon: <Database size={16} /> },
  { key: "updates", label: "set.updates", icon: <Download size={16} /> },
];

/** The section open last time, while the app runs. */
let lastSection: Section = "appearance";

/** Senders whose mail goes to Spam; any entry can be taken off again. */
function BlockedSection() {
  const t = useT();
  const list = useStore((st) => st.settings.blockedSenders);
  const [entry, setEntry] = useState("");
  const add = () => {
    const e = entry.trim();
    if (!e) return;
    void setBlocked(e, true).then(() => setEntry(""));
  };
  return (
    <div className="grid">
      <span />
      <div className="chips">
        {list.length === 0 && <span className="dim">{t("set.blockedNone")}</span>}
        {list.map((e) => (
          <span key={e} className="chip-x">
            {e}
            <button title={t("set.blockedRemove")} onClick={() => void setBlocked(e, false)}>
              <X size={12} />
            </button>
          </span>
        ))}
      </div>
      <span />
      <div className="data-btns" style={{ marginTop: 0 }}>
        <input
          className="input"
          style={{ flex: 1 }}
          placeholder={t("set.blockedPlaceholder")}
          value={entry}
          onChange={(e) => setEntry(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && add()}
        />
        <button className="btn outline" disabled={!entry.trim()} onClick={add}>
          {t("set.blockedAdd")}
        </button>
      </div>
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("set.blockedHint")}
      </div>
    </div>
  );
}

/** Letter templates: the compose window inserts them, here they are written and tidied. */
function TemplatesSection() {
  const t = useT();
  const list = useStore((st) => st.settings.templates);
  const [selId, setSelId] = useState<string | null>(list[0]?.id ?? null);
  const [draft, setDraft] = useState<Template | null>(list[0] ?? null);
  const [confirm, setConfirm] = useState(false);
  const body = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const pending = useRef<Template | null>(null);

  const flush = () => {
    clearTimeout(timer.current);
    const tpl = pending.current;
    pending.current = null;
    if (tpl && tpl.name.trim())
      void api.templateSave(tpl).catch((e) => useStore.getState().showToast(e.message, "error"));
  };
  useEffect(() => flush, []);

  const pick = (tpl: Template | null) => {
    flush();
    setSelId(tpl?.id ?? null);
    setDraft(tpl);
    setConfirm(false);
  };
  useEffect(() => {
    if (body.current) body.current.innerHTML = draft?.html ?? "";
    // Only when another template is picked: typing keeps the cursor.
  }, [selId]);

  const change = (patch: Partial<Template>) => {
    if (!draft) return;
    const next = { ...draft, ...patch };
    setDraft(next);
    pending.current = next;
    clearTimeout(timer.current);
    timer.current = setTimeout(flush, 600);
  };

  const add = async () => {
    flush();
    const s = await api.templateSave({ id: "", name: t("tpl.newName"), subject: "", html: "" });
    const tpl = s.templates[s.templates.length - 1];
    setSelId(tpl.id);
    setDraft(tpl);
  };

  const remove = async () => {
    if (!draft) return;
    if (!confirm) {
      setConfirm(true);
      return;
    }
    clearTimeout(timer.current);
    pending.current = null;
    const s = await api.templateDelete(draft.id);
    pick(s.templates[0] ?? null);
  };

  const insertField = (f: string) => {
    const el = body.current;
    if (!el) return;
    el.focus();
    document.execCommand("insertText", false, f);
  };

  return (
    <div className="tpl-layout">
      <div className="tpl-list">
        {list.map((x) => (
          <div key={x.id} className={`item ${x.id === selId ? "on" : ""}`} onClick={() => pick(x)}>
            {x.id === selId && draft ? draft.name || "…" : x.name}
          </div>
        ))}
        <button className="btn outline" style={{ marginTop: 6 }} onClick={() => void add()}>
          <Plus size={15} />
          {t("tpl.add")}
        </button>
      </div>
      {draft ? (
        <div className="tpl-edit">
          <input
            className="input"
            placeholder={t("tpl.namePlaceholder")}
            value={draft.name}
            onChange={(e) => change({ name: e.target.value })}
          />
          <input
            className="input"
            placeholder={t("tpl.subjectPlaceholder")}
            value={draft.subject}
            onChange={(e) => change({ subject: e.target.value })}
          />
          <div
            ref={body}
            className="tpl-body"
            contentEditable
            suppressContentEditableWarning
            spellCheck
            onInput={(e) => change({ html: (e.target as HTMLDivElement).innerHTML })}
          />
          <div className="field-chips">
            <span className="dim">{t("tpl.fields")}</span>
            {TEMPLATE_FIELDS.map((f) => (
              <code
                key={f}
                title={t(`tpl.field.${f.slice(1, -1)}` as Key)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => insertField(f)}
              >
                {f}
              </code>
            ))}
          </div>
          <div className="hint" style={{ margin: 0 }}>
            {t("tpl.hint")}
          </div>
          <div>
            <button
              className={`btn ${confirm ? "danger" : "outline"}`}
              onClick={() => void remove()}
              onBlur={() => setConfirm(false)}
            >
              <Trash2 size={15} />
              {confirm ? t("tpl.deleteConfirm") : t("tpl.delete")}
            </button>
          </div>
        </div>
      ) : (
        <div className="dim" style={{ alignSelf: "center", justifySelf: "center", textAlign: "center", maxWidth: 360 }}>
          {t("tpl.empty")}
        </div>
      )}
    </div>
  );
}

/** Closing, minimizing, starting with the system; the tray icon; the GPU. */
function BehaviorSection() {
  const t = useT();
  const s = useStore((st) => st.settings);
  const platform = useStore((st) => st.platform);
  const set = (patch: Partial<Settings>) => void useStore.getState().updateSettings(patch);
  const [auto, setAuto] = useState<Autostart | null>(null);
  useEffect(() => {
    void api.autostartGet().then(setAuto);
  }, []);
  const setAutostart = async (on: boolean, hidden: boolean) => {
    try {
      setAuto(await api.autostartSet(on, hidden));
    } catch (e) {
      useStore.getState().showToast(e instanceof Error ? e.message : String(e), "error");
    }
  };
  return (
    <div className="grid">
      <label className="k">{t("set.onClose")}</label>
      <select
        className="select"
        value={s.closeToTray ? "tray" : "quit"}
        onChange={(e) => set({ closeToTray: e.target.value === "tray" })}
      >
        <option value="tray">{t("set.toTray")}</option>
        <option value="quit">{t("set.quit")}</option>
      </select>
      <label className="k">{t("set.onMinimize")}</label>
      <select
        className="select"
        value={s.minimizeToTray ? "tray" : "taskbar"}
        onChange={(e) => set({ minimizeToTray: e.target.value === "tray" })}
      >
        <option value="taskbar">{t(platform === "macos" ? "set.toDock" : "set.toTaskbar")}</option>
        <option value="tray">{t("set.toTray")}</option>
      </select>
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("set.trayHint")}
      </div>
      <span />
      <label className="check">
        <input
          type="checkbox"
          disabled={!auto}
          checked={!!auto?.on}
          onChange={(e) => void setAutostart(e.target.checked, true)}
        />
        {t("set.autostart")}
      </label>
      <span />
      <label className="check" style={{ paddingLeft: 23, opacity: auto?.on ? 1 : 0.5 }}>
        <input
          type="checkbox"
          disabled={!auto?.on}
          checked={!!auto?.on && auto.hidden}
          onChange={(e) => void setAutostart(true, e.target.checked)}
        />
        {t("set.autostartHidden")}
      </label>
      {platform === "windows" && (
        <>
          <span />
          <label className="check">
            <input
              type="checkbox"
              checked={s.trayAnimation}
              onChange={(e) => set({ trayAnimation: e.target.checked })}
            />
            {t("set.trayAnimation")}
          </label>
          <span />
          <div className="hint" style={{ margin: 0 }}>
            {t("set.trayAnimationHint")}
          </div>
          <span />
          <label className="check">
            <input
              type="checkbox"
              checked={s.hardwareAcceleration}
              onChange={(e) => set({ hardwareAcceleration: e.target.checked })}
            />
            {t("set.hwAccel")}
          </label>
          <span />
          <div className="hint" style={{ margin: 0 }}>
            {t("set.hwAccelHint")}
          </div>
        </>
      )}
    </div>
  );
}

const SIZE_KEY = "vistivka.settingsSize";
/** The window's usual size, also the smallest it can be made (unless the screen is smaller). */
const LEAST = { w: 980, h: 660 };

/**
 * The settings window grows with the mouse from its right edge, bottom or corner, and is remembered. Centred, it
 * grows both ways, so by twice the mouse's move: the edge stays under the mouse.
 */
function useResizable() {
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<{ w: number; h: number } | null>(() => {
    try {
      return JSON.parse(localStorage.getItem(SIZE_KEY) ?? "null");
    } catch {
      return null;
    }
  });
  const grow = (e: React.PointerEvent, x: boolean, y: boolean) => {
    if (e.button !== 0 || !box.current) return;
    e.preventDefault();
    const r = box.current.getBoundingClientRect();
    const [x0, y0] = [e.clientX, e.clientY];
    let last = { w: r.width, h: r.height };
    const fit = (v: number, least: number, room: number) => Math.min(room, Math.max(Math.min(least, room), v));
    const move = (ev: PointerEvent) => {
      last = {
        w: x ? fit(r.width + 2 * (ev.clientX - x0), LEAST.w, innerWidth - 40) : r.width,
        h: y ? fit(r.height + 2 * (ev.clientY - y0), LEAST.h, innerHeight - 40) : r.height,
      };
      setSize(last);
    };
    const up = () => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", up);
      document.body.classList.remove("resizing");
      document.body.style.cursor = "";
      localStorage.setItem(SIZE_KEY, JSON.stringify(last));
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", up);
    document.body.classList.add("resizing");
    document.body.style.cursor = x && y ? "nwse-resize" : x ? "ew-resize" : "ns-resize";
  };
  const resetSize = () => {
    setSize(null);
    localStorage.removeItem(SIZE_KEY);
  };
  const sizeStyle = size
    ? {
        width: `min(${Math.max(size.w, LEAST.w)}px, calc(100vw - 40px))`,
        height: `min(${Math.max(size.h, LEAST.h)}px, calc(100vh - 40px))`,
      }
    : undefined;
  return { box, sizeStyle, grow, resetSize };
}

export function SettingsDialog() {
  const t = useT();
  const s = useStore((st) => st.settings);
  const focus = useStore((st) => st.accountsFocus);
  const { updateSettings, openDialog } = useStore.getState();
  const [section, setSection] = useState<Section>(() => {
    if (focus && SECTIONS.some((x) => x.key === focus)) lastSection = focus as Section;
    return lastSection;
  });
  const close = () => openDialog(null);
  const set = (patch: Partial<Settings>) => void updateSettings(patch);
  const go = (key: Section) => {
    lastSection = key;
    setSection(key);
  };

  const segment = <T extends string>(value: T, options: [T, string][], onChange: (v: T) => void) => (
    <div style={{ display: "flex", gap: 4 }}>
      {options.map(([v, label]) => (
        <button key={v} className={`btn outline ${value === v ? "active" : ""}`} onClick={() => onChange(v)}>
          {label}
        </button>
      ))}
    </div>
  );

  const appearance = (
    <div className="grid">
      <label className="k">{t("set.theme")}</label>
      {segment(
        s.theme,
        [
          ["system", t("set.themeSystem")],
          ["light", t("set.themeLight")],
          ["dark", t("set.themeDark")],
        ],
        (theme) => set({ theme }),
      )}
      <label className="k">{t("set.language")}</label>
      <select
        className="select"
        value={s.language}
        onChange={(e) => set({ language: e.target.value as Settings["language"] })}
      >
        <option value="auto">{t("set.langAuto")}</option>
        {LANGUAGES.map((l) => (
          <option key={l.code} value={l.code}>
            {l.name}
          </option>
        ))}
      </select>
      <span />
      <label className="check">
        <input type="checkbox" checked={s.darkMailBody} onChange={(e) => set({ darkMailBody: e.target.checked })} />
        {t("set.darkBody")}
      </label>
    </div>
  );

  const mail = (
    <div className="grid">
      <label className="k">{t("set.syncInterval")}</label>
      <div>
        <select
          className="select"
          value={s.syncIntervalMin}
          onChange={(e) => set({ syncIntervalMin: Number(e.target.value) })}
        >
          {[1, 2, 3, 5, 10, 15, 30, 60].map((n) => (
            <option key={n} value={n}>
              {n} {t("set.minutes")}
            </option>
          ))}
        </select>
      </div>
      <label className="k">{t("set.initialCount")}</label>
      <div>
        <select
          className="select"
          value={s.initialSyncCount}
          onChange={(e) => set({ initialSyncCount: Number(e.target.value) })}
        >
          {[100, 200, 300, 500, 1000, 2000].map((n) => (
            <option key={n} value={n}>
              {n}
            </option>
          ))}
        </select>
      </div>
      <label className="k">{t("set.offlineDays")}</label>
      <div>
        <select className="select" value={s.offlineDays} onChange={(e) => set({ offlineDays: Number(e.target.value) })}>
          <option value={0}>{t("set.offlineOff")}</option>
          {[7, 30, 90, 365].map((n) => (
            <option key={n} value={n}>
              {t("set.offlineLast", { n })}
            </option>
          ))}
        </select>
      </div>
      <span />
      <div className="hint" style={{ marginTop: -4 }}>
        {t("set.offlineHint")}
      </div>
      <span />
      <label className="check">
        <input type="checkbox" checked={s.pushMail} onChange={(e) => set({ pushMail: e.target.checked })} />
        {t("set.pushMail")}
      </label>
      <span />
      <div className="hint" style={{ marginTop: -4 }}>
        {t("set.pushMailHint")}
      </div>
    </div>
  );

  const privacy = (
    <div className="grid">
      <span />
      <label className="check">
        <input
          type="checkbox"
          checked={s.loadRemoteImages}
          onChange={(e) => set({ loadRemoteImages: e.target.checked })}
        />
        {t("set.remoteImages")}
      </label>
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("set.privacyHint")}
      </div>
    </div>
  );

  const current = SECTIONS.find((x) => x.key === section)!;
  const { box, sizeStyle, grow, resetSize } = useResizable();

  return (
    <div className="overlay">
      <div className="dialog settings-dialog" ref={box} style={sizeStyle}>
        <div className="dialog-head">
          <h3>{t("set.title")}</h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <div className="dialog-body">
          <nav className="set-nav">
            {SECTIONS.map((x) => (
              <button key={x.key} className={`set-nav-item ${x.key === section ? "on" : ""}`} onClick={() => go(x.key)}>
                {x.icon}
                {t(x.label)}
              </button>
            ))}
          </nav>
          <div className="form">
            <h4 className="set-title">{t(current.label)}</h4>
            {section === "appearance" && appearance}
            {section === "mail" && mail}
            {section === "templates" && <TemplatesSection />}
            {section === "labels" && <LabelsSection />}
            {section === "notify" && <ChannelsSection go={go} />}
            {section === "notifySend" && <NotifySendSection go={go} />}
            {section === "ai" && <AiConnectionsSection go={go} />}
            {section === "rules" && <RulesSection />}
            {section === "digest" && <DigestSection />}
            {section === "aiAccess" && <AiAccessSection go={go} />}
            {section === "mcp" && <McpSection />}
            {section === "privacy" && privacy}
            {section === "pgp" && <PgpSection />}
            {section === "blocked" && <BlockedSection />}
            {section === "behavior" && <BehaviorSection />}
            {section === "data" && <DataSection />}
            {section === "updates" && <UpdatesSection />}
          </div>
        </div>
        <div className="set-grip x" onPointerDown={(e) => grow(e, true, false)} />
        <div className="set-grip y" onPointerDown={(e) => grow(e, false, true)} />
        <div
          className="set-grip xy"
          title={t("set.resizeHint")}
          onPointerDown={(e) => grow(e, true, true)}
          onDoubleClick={resetSize}
        />
      </div>
    </div>
  );
}

export function AboutDialog() {
  const t = useT();
  const close = () => useStore.getState().openDialog(null);
  const [version, setVersion] = useState("");
  useEffect(() => {
    void api
      .updateSource()
      .then((s) => setVersion(s.current))
      .catch(() => {});
  }, []);
  const link = (url: string) => (
    <span className="link" onClick={() => void api.openExternal(url)}>
      {url.replace(/^https:\/\//, "").replace(/\/$/, "")}
    </span>
  );
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="dialog small" style={{ width: 380 }}>
        <div className="dialog-head">
          <h3>{t("menu.about")}</h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <div className="empty" style={{ padding: "26px 24px 30px" }}>
          <Logo size={84} />
          <h2>Vistivka</h2>
          <div>
            {t("about.version")} {version || "…"}
          </div>
          <p>{t("about.text")}</p>
          <div className="about-links">
            {link(SITE)}
            {link(SOURCE)}
          </div>
          <small>{t("about.stack")}</small>
        </div>
      </div>
    </div>
  );
}
