import { useEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Hash,
  Loader2,
  MessageCircle,
  Monitor,
  Plus,
  Save,
  Send,
  Smartphone,
  Trash2,
  Webhook,
} from "lucide-react";
import type { Key } from "../i18n";
import { localeOf } from "../i18n";
import { api } from "../lib/api";
import { folderName } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { Channel, ChannelKind, RelayStatus, Scope, TelegramChat } from "../lib/types";

/** The same text the backend sends when a channel's own is empty. */
export const DEFAULT_TEMPLATE = "✉ {from}: {subject}\n{preview}\n\n{ai}\n{account} · {folder}";
const PLACEHOLDERS = ["from", "fromAddress", "subject", "preview", "account", "email", "folder", "date", "ai"];

const KINDS: ChannelKind[] = ["telegram", "discord", "slack", "ntfy", "pushover", "gotify", "webhook"];
const KIND_NAME: Record<ChannelKind, string> = {
  telegram: "Telegram",
  discord: "Discord",
  slack: "Slack",
  ntfy: "ntfy",
  pushover: "Pushover",
  gotify: "Gotify",
  webhook: "",
};
const KIND_COLOR: Record<ChannelKind, string> = {
  telegram: "#229ed9",
  discord: "#5865f2",
  slack: "#611f69",
  ntfy: "#338574",
  pushover: "#249df1",
  gotify: "#3f51b5",
  webhook: "#64748b",
};
/** Services whose notifications have a title line apart from the text. */
const HAS_TITLE: ChannelKind[] = ["ntfy", "pushover", "gotify"];

function newId(): string {
  return typeof crypto.randomUUID === "function" ? crypto.randomUUID() : Math.random().toString(36).slice(2);
}

function randomTopic(): string {
  const abc = "abcdefghijklmnopqrstuvwxyz0123456789";
  const bytes = crypto.getRandomValues(new Uint8Array(12));
  return "vistivka-" + Array.from(bytes, (b) => abc[b % abc.length]).join("");
}

const channelKey = (id: string) => `channel:${id}`;
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
/** The backend's "… is not set" names a field of the form: say which, in the user's language. */
const NOT_SET: Record<string, Key> = {
  "bot token": "int.botToken",
  "chat id": "int.chatId",
  "user key": "int.userKey",
  topic: "int.topic",
  "application token": "int.appToken",
  "webhook address": "int.webhookUrl",
  address: "int.server",
};
const channelError = (e: unknown, t: ReturnType<typeof useT>) => {
  const m = message(e);
  const field = NOT_SET[m.match(/^(.+) is not set$/)?.[1] ?? ""];
  return field ? t("nt.notSet", { what: t(field) }) : m;
};
/** The last attempt failed (and nothing worked since). */
export const failed = (s?: RelayStatus) => !!(s?.lastError && s.errorAt && (!s.lastOk || s.errorAt >= s.lastOk));

/** The template with its fields filled in, as the backend does it. */
export function fillTemplate(template: string, values: Record<string, string>): string {
  const out = template.replace(/\{([A-Za-z]+)\}/g, (m, k: string) => (k in values ? values[k] : m));
  const lines: string[] = [];
  for (const raw of out.split("\n")) {
    const line = raw.trimEnd();
    if (!line.trim() && (lines.length === 0 || !lines[lines.length - 1].trim())) continue;
    lines.push(line);
  }
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  return lines.join("\n");
}

function useSample(withAi: boolean): Record<string, string> {
  const t = useT();
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return {
    from: t("int.sample.from"),
    fromAddress: "olena@example.com",
    subject: t("int.sample.subject"),
    preview: t("int.sample.preview"),
    account: t("int.sample.account"),
    email: "me@example.com",
    folder: t("role.inbox"),
    date: `${p(d.getDate())}.${p(d.getMonth() + 1)}.${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}`,
    ai: withAi ? t("int.sample.ai") : "",
  };
}

/** Inbox of every mailbox. */
export function inboxes(): Scope {
  const { accounts, folders } = useStore.getState();
  const scope: Scope = {};
  for (const a of accounts) {
    const inbox = folders.find((f) => f.accountId === a.id && f.role === "inbox");
    scope[a.id] = [inbox?.path ?? "INBOX"];
  }
  return scope;
}

function KindBadge({ kind }: { kind: ChannelKind | "desktop" }) {
  const color = kind === "desktop" ? "var(--accent)" : KIND_COLOR[kind];
  const icon =
    kind === "desktop" ? (
      <Monitor size={16} />
    ) : kind === "telegram" ? (
      <Send size={15} />
    ) : kind === "discord" ? (
      <MessageCircle size={16} />
    ) : kind === "slack" ? (
      <Hash size={16} />
    ) : kind === "webhook" ? (
      <Webhook size={16} />
    ) : (
      <Smartphone size={16} />
    );
  return (
    <span className="acc-avatar kind-badge" style={{ background: color }}>
      {icon}
    </span>
  );
}

/** Mailboxes with their folders, each with a checkbox. */
export function ScopeTree({
  scope,
  onChange,
  emptyText,
}: {
  scope: Scope;
  onChange: (s: Scope) => void;
  /** What no folder at all means here; default: a warning that nothing is covered. */
  emptyText?: string;
}) {
  const t = useT();
  const accounts = useStore((st) => st.accounts);
  const folders = useStore((st) => st.folders);
  const lang = useStore((st) => st.lang);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const setPaths = (accountId: string, paths: string[]) => {
    const next = { ...scope };
    if (paths.length) next[accountId] = paths;
    else delete next[accountId];
    onChange(next);
  };
  const any = Object.values(scope).some((p) => p.length > 0);
  return (
    <div>
      <div className="scope">
        {accounts.map((a) => {
          const fs = folders.filter((f) => f.accountId === a.id && f.selectable);
          const chosen = new Set(scope[a.id] ?? []);
          const on = fs.filter((f) => chosen.has(f.path));
          const isOpen = open[a.id] ?? false;
          return (
            <div key={a.id}>
              <div className="scope-acc">
                <button className="btn icon sm" onClick={() => setOpen({ ...open, [a.id]: !isOpen })}>
                  {isOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                </button>
                <label className="check" style={{ minWidth: 0 }}>
                  <input
                    type="checkbox"
                    checked={fs.length > 0 && on.length === fs.length}
                    ref={(el) => {
                      if (el) el.indeterminate = on.length > 0 && on.length < fs.length;
                    }}
                    onChange={(e) => setPaths(a.id, e.target.checked ? fs.map((f) => f.path) : [])}
                  />
                  <span className="scope-dot" style={{ background: a.color }} />
                  <span className="scope-name">{a.name || a.email}</span>
                </label>
                {!isOpen && on.length > 0 && (
                  <span className="dim scope-sum" onClick={() => setOpen({ ...open, [a.id]: true })}>
                    {on.length <= 3
                      ? on.map((f) => folderName(f, lang)).join(", ")
                      : t("int.folders", { n: on.length })}
                  </span>
                )}
              </div>
              {isOpen &&
                fs.map((f) => (
                  <label key={f.path} className="check scope-folder" style={{ paddingLeft: 36 + f.depth * 16 }}>
                    <input
                      type="checkbox"
                      checked={chosen.has(f.path)}
                      onChange={(e) =>
                        setPaths(a.id, e.target.checked ? [...chosen, f.path] : [...chosen].filter((p) => p !== f.path))
                      }
                    />
                    {folderName(f, lang)}
                  </label>
                ))}
            </div>
          );
        })}
      </div>
      <div className="scope-tools">
        <span className="link" onClick={() => onChange(inboxes())}>
          {t("int.scopeInboxes")}
        </span>
        <span className="link" onClick={() => onChange({})}>
          {t("int.scopeClear")}
        </span>
        {!any &&
          (emptyText ? (
            <span className="dim">{emptyText}</span>
          ) : (
            <span className="warn-text">{t("int.scopeEmpty")}</span>
          ))}
      </div>
    </div>
  );
}

function TemplateEditor({
  value,
  onChange,
  kind,
  withAi,
}: {
  value: string;
  onChange: (v: string) => void;
  kind: ChannelKind;
  withAi: boolean;
}) {
  const t = useT();
  const ref = useRef<HTMLTextAreaElement>(null);
  const sample = useSample(withAi);
  // Where the caret was last; until the text is clicked, the end.
  const caret = useRef<[number, number] | null>(null);
  const insert = (ph: string) => {
    const el = ref.current;
    const [start, end] = caret.current ?? [value.length, value.length];
    const text = `{${ph}}`;
    onChange(value.slice(0, start) + text + value.slice(end));
    caret.current = [start + text.length, start + text.length];
    requestAnimationFrame(() => {
      el?.focus();
      el?.setSelectionRange(start + text.length, start + text.length);
    });
  };
  const filled = fillTemplate(value.trim() ? value : DEFAULT_TEMPLATE, sample);
  const [title, ...rest] = filled.split("\n");
  const hasTitle = HAS_TITLE.includes(kind);
  return (
    <div className="tpl">
      <div className="ph-chips">
        {PLACEHOLDERS.map((p) => (
          <button key={p} className="ph-chip" title={t(`int.ph.${p}` as Key)} onClick={() => insert(p)}>
            {`{${p}}`}
            <span>{t(`int.ph.${p}` as Key)}</span>
          </button>
        ))}
      </div>
      <textarea
        ref={ref}
        className="textarea mono"
        rows={5}
        spellCheck={false}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onSelect={(e) => (caret.current = [e.currentTarget.selectionStart, e.currentTarget.selectionEnd])}
      />
      <div className="tpl-tools">
        <span className="dim">{t("int.templateHint")}</span>
        <span className="link" onClick={() => onChange(DEFAULT_TEMPLATE)}>
          {t("int.templateDefault")}
        </span>
      </div>
      <div className="tpl-label">{t("int.preview")}</div>
      <div className="tpl-preview">
        {hasTitle ? (
          <>
            <b>{title}</b>
            {rest.join("\n").trim() && <div>{rest.join("\n").trim()}</div>}
          </>
        ) : (
          filled
        )}
      </div>
    </div>
  );
}

export function StatusLine({ status, ai }: { status?: RelayStatus; ai?: boolean }) {
  const t = useT();
  const lang = useStore((st) => st.lang);
  if (!status) return null;
  const when = (s: number) =>
    new Date(s * 1000).toLocaleString(localeOf(lang), {
      day: "2-digit",
      month: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  if (status.lastError && status.errorAt && (!status.lastOk || status.errorAt >= status.lastOk)) {
    return (
      <div className="hint err">{t("int.lastError", { time: when(status.errorAt), error: status.lastError })}</div>
    );
  }
  if (status.lastOk) {
    return <div className="dim status-ok">{t(ai ? "int.lastAsk" : "int.lastOk", { time: when(status.lastOk) })}</div>;
  }
  return null;
}

const kindLabel = (k: ChannelKind, t: ReturnType<typeof useT>) =>
  k === "webhook" ? t("int.kind.webhook") : KIND_NAME[k];

type Note = { kind: "ok" | "err" | "busy"; text: string } | null;

/** A channel edited in a settings section: the draft, a newly typed token, saving. */
function useChannelEditor() {
  const channels = useStore((st) => st.settings.channels);
  const { updateSettings } = useStore.getState();
  const [sel, setSel] = useState<string>("desktop");
  const [draft, setDraft] = useState<Channel | null>(null);
  const [secret, setSecret] = useState("");
  const [known, setKnown] = useState<Set<string>>(new Set());
  const [status, setStatus] = useState<Record<string, RelayStatus>>({});
  const [note, setNote] = useState<Note>(null);
  const saved = draft ? channels.find((c) => c.id === draft.id) : undefined;
  const dirty = draft != null && (secret.trim() !== "" || JSON.stringify(draft) !== JSON.stringify(saved));

  const refreshKnown = () => {
    const s = useStore.getState().settings;
    void api.secretsKnown(s.channels.map((c) => channelKey(c.id))).then((k) => setKnown(new Set(k)));
  };
  const refreshStatus = () => void api.relayStatus().then(setStatus);
  useEffect(() => {
    refreshKnown();
    refreshStatus();
    const iv = window.setInterval(refreshStatus, 5000);
    return () => window.clearInterval(iv);
  }, []);

  /** Write the draft (and a newly typed token) to the settings. */
  const saveDraft = async (d: Channel, typed: string) => {
    const s = useStore.getState().settings;
    await updateSettings({ channels: s.channels.map((c) => (c.id === d.id ? d : c)) });
    if (typed.trim()) {
      try {
        await api.secretSet(channelKey(d.id), typed.trim());
      } catch (e) {
        useStore.getState().showToast(message(e), "error");
      }
    }
  };
  // Another section or closing the window keeps what was typed.
  const latest = useRef({ draft, secret, dirty });
  latest.current = { draft, secret, dirty };
  useEffect(
    () => () => {
      const l = latest.current;
      if (l.dirty && l.draft) void saveDraft(l.draft, l.secret);
    },
    [],
  );

  const save = async () => {
    if (!draft) return;
    await saveDraft(draft, secret);
    setSecret("");
    refreshKnown();
  };

  const pick = async (id: string) => {
    if (dirty) await save();
    const item = useStore.getState().settings.channels.find((c) => c.id === id);
    setSel(item ? id : "desktop");
    setDraft(item ? structuredClone(item) : null);
    setSecret("");
    setNote(null);
  };

  return { sel, draft, setDraft, secret, setSecret, known, status, note, setNote, dirty, save, pick, refreshStatus };
}

/** "On this computer" first, then the channels. */
function ChannelList(props: {
  sel: string;
  draft: Channel | null;
  status: Record<string, RelayStatus>;
  onPick: (id: string) => void;
  children?: React.ReactNode;
}) {
  const t = useT();
  const channels = useStore((st) => st.settings.channels);
  const desktopOn = useStore((st) => st.settings.notifications);
  return (
    <div className="tpl-list">
      <div
        className={`item ch-item ${props.sel === "desktop" ? "on" : ""} ${desktopOn ? "" : "off"}`}
        onClick={() => props.onPick("desktop")}
      >
        <KindBadge kind="desktop" />
        <span className="ch-name">{t("int.desktop")}</span>
      </div>
      {channels.map((c) => {
        const shown = props.sel === c.id && props.draft ? props.draft : c;
        return (
          <div
            key={c.id}
            className={`item ch-item ${props.sel === c.id ? "on" : ""} ${shown.enabled ? "" : "off"}`}
            onClick={() => props.onPick(c.id)}
          >
            <KindBadge kind={c.kind} />
            <span className="ch-name">{shown.name || kindLabel(c.kind, t)}</span>
            {failed(props.status[c.id]) && <span className="err-dot" />}
          </div>
        );
      })}
      {props.children}
    </div>
  );
}

function PaneHead({ kind, name }: { kind: ChannelKind | "desktop"; name: string }) {
  return (
    <div className="ch-head">
      <KindBadge kind={kind} />
      <b>{name}</b>
    </div>
  );
}

/** Settings → Notification channels: where notifications can go, each turned on or off, with its address and token. */
export function ChannelsSection({ go }: { go: (section: "notifySend") => void }) {
  const t = useT();
  const desktopOn = useStore((st) => st.settings.notifications);
  const channels = useStore((st) => st.settings.channels);
  const { updateSettings } = useStore.getState();
  const ed = useChannelEditor();
  const [adding, setAdding] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [chats, setChats] = useState<TelegramChat[] | null>(null);

  const pick = async (id: string) => {
    await ed.pick(id);
    setAdding(false);
    setConfirmDelete(false);
    setChats(null);
  };

  const add = async (kind: ChannelKind) => {
    if (ed.dirty) await ed.save();
    const ch: Channel = {
      id: newId(),
      kind,
      name: kindLabel(kind, t),
      enabled: true,
      target: "",
      server: kind === "ntfy" ? "https://ntfy.sh" : "",
      topic: kind === "ntfy" ? randomTopic() : "",
      template: DEFAULT_TEMPLATE,
      scope: inboxes(),
      ai: "",
      aiPrompt: "",
    };
    await updateSettings({ channels: [...useStore.getState().settings.channels, ch] });
    await pick(ch.id);
  };

  const remove = async () => {
    const d = ed.draft;
    if (!d) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    const s = useStore.getState().settings;
    // Rules and the summary stop sending to it.
    await updateSettings({
      channels: s.channels.filter((c) => c.id !== d.id),
      aiRules: s.aiRules.map((r) => ({
        ...r,
        outcomes: r.outcomes.map((o) => (o.channel === d.id ? { ...o, channel: "", notify: false } : o)),
      })),
      digests: s.digests.map((x) => ({ ...x, channels: x.channels.filter((c) => c !== d.id) })),
    });
    ed.setDraft(null);
    await pick("desktop");
  };

  const test = async () => {
    if (!ed.draft) return;
    ed.setNote({ kind: "busy", text: "" });
    try {
      await api.channelTest(ed.draft, ed.secret.trim() || null, true);
      ed.setNote({ kind: "ok", text: t("int.testSent") });
    } catch (e) {
      ed.setNote({ kind: "err", text: channelError(e, t) });
    }
    ed.refreshStatus();
  };

  const findChat = async () => {
    const d = ed.draft;
    if (!d) return;
    ed.setNote({ kind: "busy", text: "" });
    try {
      const list = await api.telegramChats(d.id, ed.secret.trim() || null);
      ed.setNote(list.length ? null : { kind: "err", text: t("int.findChatNone") });
      if (list.length === 1) ed.setDraft({ ...d, target: list[0].id });
      setChats(list.length > 1 ? list : null);
    } catch (e) {
      ed.setNote({ kind: "err", text: channelError(e, t) });
    }
  };

  const whatLink = (
    <div className="dim small-note">
      {t("nt.whatHint")}{" "}
      <span className="link" onClick={() => go("notifySend")}>
        {t("set.notifySend")}
      </span>
    </div>
  );

  const desktop = (
    <div className="tpl-edit rule-edit">
      <PaneHead kind="desktop" name={t("int.desktop")} />
      <label className="check">
        <input
          type="checkbox"
          checked={desktopOn}
          onChange={(e) => void updateSettings({ notifications: e.target.checked })}
        />
        {t("int.desktopShow")}
      </label>
      <div className="dim small-note">{t("int.desktopSub")}</div>
      {whatLink}
      {channels.length === 0 && (
        <div className="hint" style={{ margin: 0 }}>
          {t("int.empty")}
        </div>
      )}
      <div className="data-btns">
        <span style={{ flex: 1 }} />
        <button className="btn outline" onClick={() => void api.notifyTest()}>
          {t("set.notifyTest")}
        </button>
      </div>
    </div>
  );

  const form = (c: Channel) => {
    const set = (patch: Partial<Channel>) => ed.setDraft({ ...c, ...patch });
    const has = ed.known.has(channelKey(c.id));
    const secretField = (label: Key, placeholder = "") => (
      <>
        <label className="k">{t(label)}</label>
        <input
          className="input"
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={ed.secret}
          placeholder={has ? t("int.secretKept") : placeholder}
          onChange={(e) => ed.setSecret(e.target.value)}
        />
      </>
    );
    const field = (label: Key, key: "target" | "server" | "topic", placeholder = "") => (
      <>
        <label className="k">{t(label)}</label>
        <input
          className="input"
          spellCheck={false}
          value={c[key]}
          placeholder={placeholder}
          onChange={(e) => set({ [key]: e.target.value })}
        />
      </>
    );
    return (
      <div className="tpl-edit rule-edit">
        <PaneHead kind={c.kind} name={kindLabel(c.kind, t)} />
        <input
          className="input"
          placeholder={t("int.name")}
          value={c.name}
          onChange={(e) => set({ name: e.target.value })}
        />
        <label className="check">
          <input type="checkbox" checked={c.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
          {t("nt.enabled")}
        </label>
        {c.kind === "telegram" && (
          <>
            {secretField("int.botToken", "123456789:AA…")}
            <label className="k">{t("int.chatId")}</label>
            <div className="data-btns" style={{ marginTop: 0 }}>
              <input
                className="input"
                style={{ flex: 1 }}
                spellCheck={false}
                value={c.target}
                onChange={(e) => set({ target: e.target.value })}
              />
              <button className="btn outline" onClick={() => void findChat()}>
                {t("int.findChat")}
              </button>
            </div>
            {chats && (
              <div className="chips">
                {chats.map((ch) => (
                  <button
                    key={ch.id}
                    className={`btn sm outline ${c.target === ch.id ? "active" : ""}`}
                    onClick={() => {
                      set({ target: ch.id });
                      setChats(null);
                    }}
                  >
                    {ch.title} · {ch.id}
                  </button>
                ))}
              </div>
            )}
          </>
        )}
        {(c.kind === "discord" || c.kind === "slack" || c.kind === "webhook") &&
          secretField("int.webhookUrl", "https://…")}
        {c.kind === "ntfy" && (
          <>
            {field("int.server", "server", "https://ntfy.sh")}
            {field("int.topic", "topic")}
            {secretField("int.accessToken", t("int.optional"))}
          </>
        )}
        {c.kind === "pushover" && (
          <>
            {secretField("int.appToken")}
            {field("int.userKey", "target")}
          </>
        )}
        {c.kind === "gotify" && (
          <>
            {field("int.server", "server", "https://gotify.example.com")}
            {secretField("int.appToken")}
          </>
        )}
        <div className="hint" style={{ margin: 0 }}>
          {t(`int.help.${c.kind}` as Key)}
        </div>
        {whatLink}
        <StatusLine status={ed.status[c.id]} />
        {ed.note && ed.note.kind !== "busy" && <div className={`hint ${ed.note.kind}`}>{ed.note.text}</div>}
        {confirmDelete && (
          <div className="notice">
            <span style={{ flex: 1 }}>{t("int.deleteConfirm", { name: c.name })}</span>
            <span className="link" style={{ color: "var(--danger)" }} onClick={() => void remove()}>
              {t("int.delete")}
            </span>
            <span className="link" onClick={() => setConfirmDelete(false)}>
              ✕
            </span>
          </div>
        )}
        <div className="data-btns">
          <button className="btn outline" onClick={() => void remove()}>
            <Trash2 size={15} />
            {t("int.delete")}
          </button>
          <span style={{ flex: 1 }} />
          <button className="btn outline" disabled={ed.note?.kind === "busy"} onClick={() => void test()}>
            {ed.note?.kind === "busy" && <Loader2 size={14} className="spin" />}
            {t("nt.check")}
          </button>
          <button className="btn primary" disabled={!ed.dirty} onClick={() => void ed.save()}>
            <Save size={15} />
            {t("int.save")}
          </button>
        </div>
      </div>
    );
  };

  return (
    <div className="tpl-layout">
      <ChannelList sel={ed.sel} draft={ed.draft} status={ed.status} onPick={(id) => void pick(id)}>
        <div className="int-add">
          <button className="btn outline" style={{ marginTop: 6 }} onClick={() => setAdding(!adding)}>
            <Plus size={15} />
            {t("int.add")}
          </button>
          {adding && (
            <>
              <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={() => setAdding(false)} />
              <div className="menu int-add-menu">
                {KINDS.map((k) => (
                  <div key={k} className="menu-item" onClick={() => void add(k)}>
                    <KindBadge kind={k} />
                    {kindLabel(k, t)}
                  </div>
                ))}
              </div>
            </>
          )}
        </div>
      </ChannelList>
      {ed.sel === "desktop" ? desktop : ed.draft ? form(ed.draft) : null}
    </div>
  );
}

/** Where else a channel gets something from: rules and the summary. */
function useAlsoSent(id: string): string[] {
  const t = useT();
  const s = useStore((st) => st.settings);
  return [
    ...s.aiRules.filter((r) => r.enabled && r.outcomes.some((o) => o.channel === id)).map((r) => `«${r.name}»`),
    ...s.digests.filter((x) => x.enabled && x.channels.includes(id)).map((x) => `«${x.name || t("digest.unnamed")}»`),
  ];
}

/** Settings → Sending notifications: for each channel, which mail, in what words, with what from the AI. */
export function NotifySendSection({ go }: { go: (section: "notify" | "ai") => void }) {
  const t = useT();
  const s = useStore((st) => st.settings);
  const { updateSettings } = useStore.getState();
  const ed = useChannelEditor();
  const also = useAlsoSent(ed.draft?.id ?? "");
  const ais = s.ai;

  const test = async () => {
    if (!ed.draft) return;
    ed.setNote({ kind: "busy", text: "" });
    try {
      await api.channelTest(ed.draft, null);
      ed.setNote({ kind: "ok", text: t("int.testSent") });
    } catch (e) {
      ed.setNote({ kind: "err", text: channelError(e, t) });
    }
    ed.refreshStatus();
  };

  const offNote = (text: string) => (
    <div className="notice">
      <span style={{ flex: 1 }}>
        {text}{" "}
        <span className="link" onClick={() => go("notify")}>
          {t("set.notifySection")}
        </span>
      </span>
    </div>
  );

  const desktop = (
    <div className="tpl-edit rule-edit">
      <PaneHead kind="desktop" name={t("int.desktop")} />
      {!s.notifications && offNote(t("nt.desktopOff"))}
      <label className="k">{t("nt.which")}</label>
      <label className="check">
        <input
          type="radio"
          name="desktop-scope"
          checked={s.desktopScope == null}
          onChange={() => void updateSettings({ desktopScope: null })}
        />
        {t("int.desktopAll")}
      </label>
      <label className="check">
        <input
          type="radio"
          name="desktop-scope"
          checked={s.desktopScope != null}
          onChange={() => void updateSettings({ desktopScope: inboxes() })}
        />
        {t("int.desktopPick")}
      </label>
      {s.desktopScope != null && (
        <>
          <ScopeTree scope={s.desktopScope} onChange={(desktopScope) => void updateSettings({ desktopScope })} />
          <div className="dim small-note">{t("int.scopeHint")}</div>
        </>
      )}
      <div className="data-btns">
        <span style={{ flex: 1 }} />
        <button className="btn outline" onClick={() => void api.notifyTest()}>
          {t("set.notifyTest")}
        </button>
      </div>
    </div>
  );

  const form = (c: Channel) => {
    const set = (patch: Partial<Channel>) => ed.setDraft({ ...c, ...patch });
    return (
      <div className="tpl-edit rule-edit">
        <PaneHead kind={c.kind} name={c.name || kindLabel(c.kind, t)} />
        {!c.enabled && offNote(t("nt.channelOff"))}
        <label className="k">{t("nt.which")}</label>
        <ScopeTree scope={c.scope} onChange={(scope) => set({ scope })} />
        <div className="dim small-note">{t("int.scopeHint")}</div>
        <label className="k">{t("int.template")}</label>
        <TemplateEditor value={c.template} onChange={(template) => set({ template })} kind={c.kind} withAi={!!c.ai} />
        <label className="k">{t("int.aiUse")}</label>
        {ais.length ? (
          <select
            className="select"
            // A connection that is gone, or the only one, reads as "in order": it is what happens.
            value={c.ai && (ais.length < 2 || !ais.some((x) => x.id === c.ai)) ? "*" : c.ai}
            onChange={(e) => set({ ai: e.target.value })}
          >
            <option value="">{t("int.aiNone")}</option>
            <option value="*">{t("ai.inOrder", { name: ais[0].name || ais[0].model })}</option>
            {ais.length > 1 &&
              ais.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name || a.model}
                </option>
              ))}
          </select>
        ) : (
          <span className="link" onClick={() => go("ai")}>
            {t("int.aiNoneYet")}
          </span>
        )}
        {!!c.ai && ais.length > 0 && (
          <>
            <label className="k">{t("int.prompt")}</label>
            <textarea
              className="textarea"
              rows={3}
              value={c.aiPrompt}
              placeholder={t("int.promptDefault")}
              onChange={(e) => set({ aiPrompt: e.target.value })}
            />
            <div className="dim small-note">{t("int.aiPromptHint")}</div>
          </>
        )}
        {also.length > 0 && <div className="dim small-note">{t("nt.alsoBy", { names: also.join(", ") })}</div>}
        <StatusLine status={ed.status[c.id]} />
        {ed.note && ed.note.kind !== "busy" && <div className={`hint ${ed.note.kind}`}>{ed.note.text}</div>}
        <div className="data-btns">
          <span style={{ flex: 1 }} />
          <button className="btn outline" disabled={ed.note?.kind === "busy"} onClick={() => void test()}>
            {ed.note?.kind === "busy" && <Loader2 size={14} className="spin" />}
            {t("int.test")}
          </button>
          <button className="btn primary" disabled={!ed.dirty} onClick={() => void ed.save()}>
            <Save size={15} />
            {t("int.save")}
          </button>
        </div>
      </div>
    );
  };

  return (
    <div className="tpl-layout">
      <ChannelList sel={ed.sel} draft={ed.draft} status={ed.status} onPick={(id) => void ed.pick(id)}>
        {s.channels.length === 0 && (
          <div className="dim small-note">
            {t("nt.noChannels")}{" "}
            <span className="link" onClick={() => go("notify")}>
              {t("set.notifySection")}
            </span>
          </div>
        )}
      </ChannelList>
      {ed.sel === "desktop" ? desktop : ed.draft ? form(ed.draft) : null}
    </div>
  );
}
