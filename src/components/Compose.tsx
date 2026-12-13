import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Bold,
  FileText,
  Italic,
  Link,
  List,
  Lock,
  LockOpen,
  ListOrdered,
  Loader2,
  Moon,
  Paperclip,
  RemoveFormatting,
  Search,
  Send,
  Signature,
  Sparkles,
  Strikethrough,
  Sun,
  Trash2,
  Underline,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { localeOf, LOCALES, resolveLang, translate, type Key, type Lang } from "../i18n";
import { api, isTauri, on } from "../lib/api";
import { fileSize } from "../lib/format";
import type {
  Account,
  ComposeInit,
  ComposeKeys,
  Contact,
  DraftPushed,
  LocalAttachment,
  OutgoingMessage,
  Settings,
  Template,
} from "../lib/types";
import { fillTemplate } from "../lib/templates";
import { ComposeAi } from "./AiTools";
import type { AiConnection } from "../lib/types";

/** Saved this long after the last change, and at least this often while typing goes on. */
const DRAFT_QUIET = 3000;
const DRAFT_MAX = 20000;

type DraftState =
  | { kind: "none" }
  | { kind: "saving" }
  /** Kept on this computer, on its way to the server. */
  | { kind: "pushing" }
  | { kind: "server"; at: number }
  /** Kept on this computer: the server was not reached (yet). */
  | { kind: "local"; offline: boolean; error: string | null }
  /** Not even saved here. */
  | { kind: "failed"; error: string }
  /** Encrypted: kept on this computer only (on the server it would be readable). */
  | { kind: "sealed" };

function resolveTheme(s: Settings) {
  if (s.theme === "dark" || s.theme === "light") return s.theme;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function RecipientInput(props: { value: string; onChange: (v: string) => void; label: string; autoFocus?: boolean }) {
  const [items, setItems] = useState<Contact[]>([]);
  const [idx, setIdx] = useState(0);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const lastToken = (v: string) => v.split(/[,;]/).pop()!.trim();
  const change = (v: string) => {
    props.onChange(v);
    clearTimeout(timer.current);
    const token = lastToken(v);
    if (token.length < 2) {
      setItems([]);
      return;
    }
    timer.current = setTimeout(async () => {
      try {
        setItems(await api.contactsSearch(token));
        setIdx(0);
      } catch {
        setItems([]);
      }
    }, 150);
  };
  const pick = (c: Contact) => {
    const parts = props.value.split(/[,;]/);
    parts.pop();
    const formatted = c.name ? `${c.name.replace(/[",]/g, "")} <${c.address}>` : c.address;
    props.onChange([...parts.map((p) => p.trim()).filter(Boolean), formatted].join(", ") + ", ");
    setItems([]);
  };

  return (
    <div className="field">
      <label>{props.label}</label>
      <input
        value={props.value}
        autoFocus={props.autoFocus}
        spellCheck={false}
        onChange={(e) => change(e.target.value)}
        onBlur={() => setTimeout(() => setItems([]), 150)}
        onKeyDown={(e) => {
          if (!items.length) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setIdx((idx + 1) % items.length);
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setIdx((idx - 1 + items.length) % items.length);
          } else if (e.key === "Enter" || e.key === "Tab") {
            e.preventDefault();
            pick(items[idx]);
          } else if (e.key === "Escape") setItems([]);
        }}
      />
      {items.length > 0 && (
        <div className="suggest">
          {items.map((c, i) => (
            <div key={c.address} className={i === idx ? "on" : ""} onMouseDown={() => pick(c)}>
              {c.name || c.address}
              {c.name && <small>{c.address}</small>}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** The letter as a template would keep it: no signature, no quoted message. */
function templateHtml(editor: HTMLElement): string {
  const copy = editor.cloneNode(true) as HTMLElement;
  copy.querySelectorAll(".vistivka-signature, .vistivka-quote").forEach((n) => n.remove());
  let html = copy.innerHTML.trim();
  // Empty lines at the end were left for the signature or the quote.
  for (;;) {
    const cut = html.replace(/(<p>(<br>)?<\/p>|<div>(<br>)?<\/div>|<br>)\s*$/i, "").trim();
    if (cut === html) break;
    html = cut;
  }
  return html;
}

function TemplatesMenu(props: {
  templates: Template[];
  t: (k: Key, v?: Record<string, string | number>) => string;
  onInsert: (tpl: Template) => void;
  onSave: (name: string) => Promise<void>;
  onClose: () => void;
}) {
  const { t } = props;
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keep = (e: React.MouseEvent) => e.preventDefault();
  const save = async () => {
    const n = name.trim();
    if (!n || busy) return;
    setBusy(true);
    try {
      await props.onSave(n);
      props.onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  };
  return (
    <>
      <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={props.onClose} />
      <div className="menu tpl-menu">
        {props.templates.length === 0 && <div className="menu-note">{t("tpl.none")}</div>}
        {props.templates.map((tpl) => (
          <div
            key={tpl.id}
            className="menu-item"
            onMouseDown={keep}
            onClick={() => {
              props.onInsert(tpl);
              props.onClose();
            }}
          >
            <FileText size={15} />
            <span className="tpl-name">{tpl.name}</span>
            {tpl.subject && <small className="dim tpl-subject">{tpl.subject}</small>}
          </div>
        ))}
        <div className="menu-sep" />
        {naming ? (
          <div className="menu-form">
            <input
              className="input"
              autoFocus
              placeholder={t("tpl.namePlaceholder")}
              value={name}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void save();
                if (e.key === "Escape") props.onClose();
              }}
            />
            <button className="btn brand" disabled={!name.trim() || busy} onClick={() => void save()}>
              {t("tpl.save")}
            </button>
            {error && <div className="err">{error}</div>}
          </div>
        ) : (
          <div className="menu-item" onClick={() => setNaming(true)}>
            {t("tpl.saveAs")}
          </div>
        )}
        <div
          className="menu-item"
          onClick={() => {
            props.onClose();
            void api.openSettings("templates");
          }}
        >
          {t("tpl.manage")}
        </div>
      </div>
    </>
  );
}

export function ComposeWindow() {
  const [lang, setLang] = useState<Lang>(resolveLang("auto"));
  const t = (k: Key, v?: Record<string, string | number>) => translate(lang, k, v);
  const [init, setInit] = useState<ComposeInit | null>(null);
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [accountId, setAccountId] = useState("");
  const [to, setTo] = useState("");
  const [cc, setCc] = useState("");
  const [bcc, setBcc] = useState("");
  const [showCc, setShowCc] = useState(false);
  const [subject, setSubject] = useState("");
  const [files, setFiles] = useState<LocalAttachment[]>([]);
  const [fwd, setFwd] = useState<number[]>([]);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [linkOpen, setLinkOpen] = useState(false);
  const [linkUrl, setLinkUrl] = useState("");
  const editor = useRef<HTMLDivElement>(null);
  const savedRange = useRef<Range | null>(null);
  /** The letter shown dark (only on screen; what is sent keeps its colours). */
  const [darkBody, setDarkBody] = useState(false);
  const [draft, setDraft] = useState<DraftState>({ kind: "none" });
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [templates, setTemplates] = useState<Template[]>([]);
  const [aiConns, setAiConns] = useState<AiConnection[]>([]);
  const [aiOpen, setAiOpen] = useState(false);
  const aiRange = useRef<Range | null>(null);
  const [tplOpen, setTplOpen] = useState(false);
  const [sign, setSign] = useState(false);
  const [encrypt, setEncrypt] = useState(false);
  const [keys, setKeys] = useState<ComposeKeys | null>(null);
  const [keysTick, setKeysTick] = useState(0);
  const [finding, setFinding] = useState<string | null>(null);
  const [notFound, setNotFound] = useState<string[]>([]);
  /** A secret key whose password sending needs. */
  const [unlock, setUnlock] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(true);
  const [wrongPassword, setWrongPassword] = useState(false);
  /** Mailboxes where an unencrypted version of this draft may be. */
  const plainOn = useRef(new Set<string>());
  /** Changed since the last saved version. */
  const dirty = useRef(false);
  /** Sent or thrown away: nothing more to save. */
  const done = useRef(false);
  /** Mailboxes this draft was saved in (another sender may have been picked since). */
  const savedIn = useRef(new Set<string>());
  const timers = useRef<{ quiet?: ReturnType<typeof setTimeout>; max?: ReturnType<typeof setTimeout> }>({});

  const applySettings = (s: Settings) => {
    document.documentElement.dataset.theme = resolveTheme(s);
    setDarkBody(resolveTheme(s) === "dark" && s.darkMailBody);
    setLang(resolveLang(s.language));
    setTemplates(s.templates ?? []);
    setAiConns(s.ai ?? []);
    if (isTauri)
      void getCurrentWindow()
        .setTheme(s.theme === "system" ? null : s.theme)
        .catch(() => {});
  };

  useEffect(() => {
    void (async () => {
      const [settings, accs, i] = await Promise.all([api.settingsGet(), api.accountsList(), api.composeInit()]);
      applySettings(settings);
      setAccounts(accs.filter((a) => a.enabled));
      setInit(i);
      setAccountId(i.accountId);
      setTo(i.to);
      setCc(i.cc);
      setBcc(i.bcc);
      setShowCc(!!i.cc || !!i.bcc);
      setSubject(i.subject);
      setFiles(i.attachments);
      setFwd(i.forwardSelected);
      setSign(!!i.sign);
      setEncrypt(!!i.encrypt);
      if (i.onServer) {
        plainOn.current.add(i.accountId);
        savedIn.current.add(i.accountId);
        setDraft({ kind: "server", at: 0 });
      }
    })();
    const un = on<Settings>("settings-changed", applySettings);
    const unKeys = on("pgp-changed", () => setKeysTick((n) => n + 1));
    return () => {
      void un.then((f) => f());
      void unKeys.then((f) => f());
    };
  }, []);

  // Whose keys are there: asked again as the addresses change.
  useEffect(() => {
    if (!accountId) return;
    const timer = setTimeout(() => void api.pgpCompose(accountId, to, cc, bcc).then(setKeys, () => setKeys(null)), 250);
    return () => clearTimeout(timer);
  }, [accountId, to, cc, bcc, keysTick]);

  useLayoutEffect(() => {
    if (init && editor.current) {
      editor.current.innerHTML = init.html;
      if (init.mode !== "new" && init.to) {
        editor.current.focus();
        const r = document.createRange();
        r.setStart(editor.current, 0);
        r.collapse(true);
        const sel = window.getSelection();
        sel?.removeAllRanges();
        sel?.addRange(r);
      }
      // The window opens hidden (no white flash): show it once drawn.
      if (isTauri)
        requestAnimationFrame(() => {
          const w = getCurrentWindow();
          void w.show().then(() => w.setFocus());
        });
    }
  }, [init]);

  useEffect(() => {
    const title = subject || t("cmp.new");
    document.title = title;
    if (isTauri)
      void getCurrentWindow()
        .setTitle(title)
        .catch(() => {});
  }, [subject, lang]);

  const close = () => (isTauri ? void getCurrentWindow().close() : window.close());

  const message = (): OutgoingMessage => ({
    accountId,
    to,
    cc,
    bcc,
    subject,
    html: editor.current?.innerHTML ?? "",
    attachments: files,
    inReplyTo: init?.inReplyTo ?? null,
    references: init?.references ?? null,
    sourceMessageId: init?.sourceMessageId ?? null,
    forwardAttachments: init?.forwardAttachments.length ? fwd : [],
    replied: init?.replied ?? false,
    draftId: init?.draftId ?? null,
    sign,
    encrypt,
  });
  // Timers and the close handler read the fields as they are now.
  const current = useRef(message);
  current.current = message;

  const stopTimers = () => {
    clearTimeout(timers.current.quiet);
    clearTimeout(timers.current.max);
    timers.current = {};
  };

  /** Keep the draft: on this computer at once, on the server in the background. */
  const saveDraft = async () => {
    stopTimers();
    if (!dirty.current || done.current) return;
    dirty.current = false;
    const msg = current.current();
    const elsewhere = [...savedIn.current].filter((a) => a !== msg.accountId);
    setDraft({ kind: "saving" });
    try {
      await api.draftSave(msg, elsewhere);
      savedIn.current.add(msg.accountId);
      if (msg.encrypt) {
        // Stays here; the plain versions saved before come off the servers.
        if (plainOn.current.size && msg.draftId)
          void api.draftUnshare(msg.draftId, [...plainOn.current]).catch(() => {});
        plainOn.current.clear();
        setDraft({ kind: "sealed" });
      } else {
        plainOn.current = new Set([msg.accountId]);
        // The server's answer may have come already.
        setDraft((d) => (d.kind === "saving" ? { kind: "pushing" } : d));
      }
    } catch (e) {
      dirty.current = true;
      setDraft({ kind: "failed", error: (e as Error).message });
    }
  };

  /** Something changed: saved once typing pauses (and every so often while it goes on). */
  const touch = () => {
    if (done.current) return;
    dirty.current = true;
    setConfirmDiscard(false);
    clearTimeout(timers.current.quiet);
    timers.current.quiet = setTimeout(() => void saveDraft(), DRAFT_QUIET);
    timers.current.max ??= setTimeout(() => void saveDraft(), DRAFT_MAX);
  };
  const edited =
    <T,>(set: (v: T) => void) =>
    (v: T) => {
      set(v);
      touch();
    };

  /** The draft is done with: removed here and from the server's Drafts. */
  const dropDraft = () => {
    stopTimers();
    done.current = true;
    if (init && (savedIn.current.size || init.mode === "draft"))
      void api.draftDiscard(init.draftId, [...savedIn.current, accountId]).catch(() => {});
  };

  useEffect(() => {
    if (!init) return;
    const un = on<DraftPushed>("draft-pushed", (p) => {
      if (p.draftId !== init.draftId || done.current) return;
      setDraft((d) => {
        if (p.ok) return { kind: "server", at: Date.now() };
        // A newer version is on its way: its own answer will come.
        if ((d.kind === "saving" || d.kind === "pushing") && dirty.current) return d;
        return { kind: "local", offline: p.offline, error: p.error };
      });
    });
    // Closing keeps what was written (the server copy follows in the background).
    const unClose = isTauri
      ? getCurrentWindow().onCloseRequested(async () => {
          if (dirty.current && !done.current) await saveDraft();
        })
      : null;
    return () => {
      void un.then((f) => f());
      void unClose?.then((f) => f());
    };
  }, [init]);

  const send = async () => {
    if (sending) return;
    if (![to, cc, bcc].some((v) => v.replace(/[,;\s]/g, ""))) {
      setError(t("cmp.noRecipients"));
      return;
    }
    setSending(true);
    setError(null);
    stopTimers();
    try {
      await api.composeSend(message());
      // Sent, or waiting in the outbox: either way the draft is done with.
      dropDraft();
      close();
    } catch (e) {
      const text = (e as Error).message;
      setSending(false);
      const locked = /pgp-locked:([0-9A-Fa-f]+)/.exec(text);
      const missing = /pgp-missing:(\S+)/.exec(text);
      if (locked) {
        setUnlock(locked[1]);
        setWrongPassword(false);
      } else if (missing) setError(t("pgp.cmp.missing", { list: missing[1].split(",").join(", ") }));
      else if (text.includes("pgp-no-own-key")) setError(t("pgp.cmp.noOwnKey"));
      else setError(`${t("cmp.sendFailed")}: ${text}`);
      if (dirty.current) void saveDraft();
    }
  };

  /** The password of one's key, then the letter goes. */
  const unlockAndSend = async () => {
    if (!unlock || !password) return;
    try {
      if (!(await api.pgpUnlock(unlock, password, remember))) {
        setWrongPassword(true);
        return;
      }
    } catch (e) {
      setError((e as Error).message);
      return;
    }
    setUnlock(null);
    setPassword("");
    void send();
  };

  const findKey = async (email: string) => {
    setFinding(email);
    try {
      if (!(await api.pgpLookup(email))) setNotFound((l) => [...l, email]);
    } catch {
      setNotFound((l) => [...l, email]);
    }
    setFinding(null);
    setKeysTick((n) => n + 1);
  };
  const toggle = (set: (v: boolean) => void, v: boolean) => {
    set(v);
    setError(null);
    touch();
  };

  const discard = () => {
    if (!confirmDiscard) {
      setConfirmDiscard(true);
      return;
    }
    dropDraft();
    close();
  };

  const time = (at: number) => new Date(at).toLocaleTimeString(localeOf(lang), { hour: "2-digit", minute: "2-digit" });
  const draftLine = (() => {
    switch (draft.kind) {
      case "saving":
        return { text: t("cmp.draftSaving"), title: t("cmp.draftHint"), warn: false };
      case "pushing":
        return { text: t("cmp.draftPushing"), title: t("cmp.draftHint"), warn: false };
      case "server":
        return {
          text: draft.at ? t("cmp.draftSaved", { time: time(draft.at) }) : t("cmp.draftOnServer"),
          title: t("cmp.draftHint"),
          warn: false,
        };
      case "local":
        return {
          text: draft.offline ? t("cmp.draftOffline") : t("cmp.draftLocal"),
          title: `${t("cmp.draftLater")}${draft.error ? `\n\n${draft.error}` : ""}`,
          warn: true,
        };
      case "failed":
        return { text: t("cmp.draftFailed"), title: draft.error, warn: true };
      case "sealed":
        return { text: t("pgp.cmp.draftLocal"), title: t("pgp.cmp.draftLocalHint"), warn: false };
      default:
        return null;
    }
  })();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
        e.preventDefault();
        void send();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const exec = (cmd: string, value?: string) => {
    editor.current?.focus();
    document.execCommand(cmd, false, value);
  };
  const fmtBtn = (icon: React.ReactNode, title: string, cmd: string) => (
    <button className="btn icon" title={title} onMouseDown={(e) => e.preventDefault()} onClick={() => exec(cmd)}>
      {icon}
    </button>
  );
  const insertLink = () => {
    const url = linkUrl.trim();
    setLinkOpen(false);
    setLinkUrl("");
    if (!url) return;
    editor.current?.focus();
    const sel = window.getSelection();
    if (savedRange.current && sel) {
      sel.removeAllRanges();
      sel.addRange(savedRange.current);
    }
    const href = /^[a-z]+:/i.test(url) ? url : `https://${url}`;
    if (sel && sel.isCollapsed)
      document.execCommand("insertHTML", false, `<a href="${href.replace(/"/g, "&quot;")}">${href}</a>`);
    else document.execCommand("createLink", false, href);
  };

  /** Put a template in at the cursor (at the top if the cursor is elsewhere); its subject if there is none yet. */
  const insertTemplate = (tpl: Template) => {
    const ed = editor.current;
    if (!ed) return;
    const acc = accounts.find((a) => a.id === accountId);
    const ctx = { to, me: acc?.displayName || acc?.email || "", locale: LOCALES[lang] };
    const sel = window.getSelection();
    const range = savedRange.current;
    ed.focus();
    if (sel) {
      sel.removeAllRanges();
      if (range && ed.contains(range.startContainer)) sel.addRange(range);
      else {
        const r = document.createRange();
        r.setStart(ed, 0);
        r.collapse(true);
        sel.addRange(r);
      }
    }
    document.execCommand("insertHTML", false, fillTemplate(tpl.html, ctx, true));
    if (!subject.trim() && tpl.subject.trim()) setSubject(fillTemplate(tpl.subject, ctx, false));
    touch();
  };

  const saveTemplate = async (name: string) => {
    const ed = editor.current;
    if (!ed) return;
    const same = templates.find((x) => x.name.toLowerCase() === name.toLowerCase());
    await api.templateSave({ id: same?.id ?? "", name, subject, html: templateHtml(ed) });
  };

  if (!init) return null;
  return (
    <div className="compose">
      <div className="bar">
        <button className="btn brand" disabled={sending} onClick={() => void send()} title="Ctrl+Enter">
          {sending ? <Loader2 size={15} className="spin" /> : <Send size={15} />}
          {sending ? t("cmp.sending") : t("cmp.send")}
        </button>
        <button
          className="btn"
          onClick={async () => {
            const picked = await api.composePickFiles();
            if (!picked.length) return;
            setFiles((f) => [...f, ...picked]);
            touch();
          }}
        >
          <Paperclip size={15} />
          {t("cmp.attach")}
        </button>
        <div className="tpl-anchor">
          <button
            className="btn"
            onMouseDown={(e) => {
              e.preventDefault();
              const sel = window.getSelection();
              savedRange.current = sel && sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
            }}
            onClick={() => setTplOpen(!tplOpen)}
          >
            <FileText size={15} />
            {t("tpl.button")}
          </button>
          {tplOpen && (
            <TemplatesMenu
              templates={templates}
              t={t}
              onInsert={insertTemplate}
              onSave={saveTemplate}
              onClose={() => setTplOpen(false)}
            />
          )}
        </div>
        <button
          className={`btn${sign ? " active" : ""}`}
          title={t("pgp.cmp.signHint")}
          aria-pressed={sign}
          onClick={() => toggle(setSign, !sign)}
        >
          <Signature size={15} />
          {t("pgp.cmp.sign")}
        </button>
        <button
          className={`btn${encrypt ? " active" : ""}`}
          title={t("pgp.cmp.encryptHint")}
          aria-pressed={encrypt}
          onClick={() => toggle(setEncrypt, !encrypt)}
        >
          {encrypt ? <Lock size={15} /> : <LockOpen size={15} />}
          {t("pgp.cmp.encrypt")}
        </button>
        <div className={`draft-state${draftLine?.warn ? " warn" : ""}`} title={draftLine?.title}>
          {draftLine?.text}
        </div>
        {!showCc && (
          <button className="btn" onClick={() => setShowCc(true)}>
            {t("cmp.showCcBcc")}
          </button>
        )}
        <button
          className={`btn${confirmDiscard ? " danger" : " icon"}`}
          title={t("cmp.discard")}
          onClick={discard}
          onBlur={() => setConfirmDiscard(false)}
        >
          <Trash2 size={15} />
          {confirmDiscard && t("cmp.discardConfirm")}
        </button>
      </div>
      {error && (
        <div className="notice" style={{ margin: "8px 14px 0" }}>
          <span style={{ flex: 1, whiteSpace: "pre-wrap" }}>{error}</span>
          <span className="link" onClick={() => setError(null)}>
            ✕
          </span>
        </div>
      )}
      {unlock && (
        <form
          className="notice pgp-compose"
          onSubmit={(e) => {
            e.preventDefault();
            void unlockAndSend();
          }}
        >
          <Lock size={15} style={{ flexShrink: 0 }} />
          <span>{t("pgp.cmp.needPassword")}</span>
          <input
            className="input"
            type="password"
            autoFocus
            autoComplete="off"
            placeholder={t("pgp.password")}
            value={password}
            onChange={(e) => {
              setPassword(e.target.value);
              setWrongPassword(false);
            }}
          />
          <label className="check">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            {t("pgp.remember")}
          </label>
          <button className="btn brand sm" type="submit" disabled={!password}>
            {t("pgp.cmp.unlockSend")}
          </button>
          {wrongPassword && <span className="err">{t("pgp.wrongPassword")}</span>}
          <span className="link" onClick={() => setUnlock(null)}>
            ✕
          </span>
        </form>
      )}
      <div className="fields">
        <div className="field">
          <label>{t("cmp.from")}</label>
          <select value={accountId} onChange={(e) => edited(setAccountId)(e.target.value)}>
            {accounts.map((a) => (
              <option key={a.id} value={a.id}>
                {a.displayName ? `${a.displayName} <${a.email}>` : a.email}
              </option>
            ))}
          </select>
        </div>
        <RecipientInput label={t("cmp.to")} value={to} onChange={edited(setTo)} autoFocus={!init.to} />
        {showCc && <RecipientInput label={t("cmp.cc")} value={cc} onChange={edited(setCc)} />}
        {showCc && <RecipientInput label={t("cmp.bcc")} value={bcc} onChange={edited(setBcc)} />}
        <div className="field">
          <label>{t("cmp.subject")}</label>
          <input value={subject} onChange={(e) => edited(setSubject)(e.target.value)} />
        </div>
      </div>
      {(sign || encrypt) && keys && (
        <div className="pgp-compose-state">
          {sign && !keys.own && (
            <div className="warn">
              {t("pgp.cmp.noOwnKey")}{" "}
              <span className="link" onClick={() => void api.openSettings("pgp")}>
                {t("pgp.toSettings")}
              </span>
            </div>
          )}
          {encrypt && keys.missing.length > 0 && (
            <div className="warn">
              {t("pgp.cmp.noKeysFor")}
              {keys.missing.map((a) => (
                <span key={a} className="pgp-missing">
                  {a}
                  {notFound.includes(a) ? (
                    <small>{t("pgp.cmp.notFound")}</small>
                  ) : (
                    <button className="btn outline sm" disabled={finding !== null} onClick={() => void findKey(a)}>
                      {finding === a ? <Loader2 size={12} className="spin" /> : <Search size={12} />}
                      {t("pgp.find")}
                    </button>
                  )}
                </span>
              ))}
              <span
                className="link"
                onClick={() =>
                  void api.pgpImport().then(
                    () => setKeysTick((n) => n + 1),
                    (e) => setError((e as Error).message === "no-keys" ? t("pgp.noKeysIn") : (e as Error).message),
                  )
                }
              >
                {t("pgp.importFile")}
              </span>
            </div>
          )}
          {encrypt && keys.missing.length === 0 && (
            <div className="ok">
              <Lock size={13} /> {t("pgp.cmp.willEncrypt")}
            </div>
          )}
          {encrypt && !keys.own && <div className="dim">{t("pgp.cmp.noSelfCopy")}</div>}
        </div>
      )}
      <div className="fmt">
        {fmtBtn(<Bold size={15} />, t("cmp.bold"), "bold")}
        {fmtBtn(<Italic size={15} />, t("cmp.italic"), "italic")}
        {fmtBtn(<Underline size={15} />, t("cmp.underline"), "underline")}
        {fmtBtn(<Strikethrough size={15} />, t("cmp.strike"), "strikeThrough")}
        {fmtBtn(<List size={15} />, t("cmp.ul"), "insertUnorderedList")}
        {fmtBtn(<ListOrdered size={15} />, t("cmp.ol"), "insertOrderedList")}
        <button
          className="btn icon"
          title={t("cmp.link")}
          onMouseDown={(e) => {
            e.preventDefault();
            const sel = window.getSelection();
            savedRange.current = sel && sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
          }}
          onClick={() => setLinkOpen(!linkOpen)}
        >
          <Link size={15} />
        </button>
        {linkOpen && (
          <input
            className="input"
            autoFocus
            style={{ width: 260 }}
            placeholder={t("cmp.linkPlaceholder")}
            value={linkUrl}
            onChange={(e) => setLinkUrl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") insertLink();
              if (e.key === "Escape") setLinkOpen(false);
            }}
          />
        )}
        {fmtBtn(<RemoveFormatting size={15} />, t("cmp.clear"), "removeFormat")}
        {aiConns.length > 0 && (
          <div className="tpl-anchor">
            <button
              className="btn ai-btn"
              title={t("ai.w.title")}
              onMouseDown={(e) => {
                e.preventDefault();
                // Taken now: the AI menu's own field gets the focus when it opens.
                const sel = window.getSelection();
                aiRange.current =
                  sel && sel.rangeCount && editor.current?.contains(sel.getRangeAt(0).commonAncestorContainer)
                    ? sel.getRangeAt(0).cloneRange()
                    : null;
              }}
              onClick={() => setAiOpen(!aiOpen)}
            >
              <Sparkles size={15} />
              {t("ai.w.button")}
            </button>
            {aiOpen && (
              <ComposeAi
                t={t}
                conns={aiConns}
                editor={editor.current}
                range={aiRange.current}
                sourceId={init.sourceMessageId}
                onDone={touch}
                onClose={() => setAiOpen(false)}
              />
            )}
          </div>
        )}
        <span style={{ flex: 1 }} />
        <button
          className="btn icon"
          title={darkBody ? t("reader.lightBody") : t("reader.darkBody")}
          onClick={() => setDarkBody(!darkBody)}
        >
          {darkBody ? <Sun size={15} /> : <Moon size={15} />}
        </button>
      </div>
      <div className="editor-wrap">
        <div
          ref={editor}
          className={`editor ${darkBody ? "dark" : ""}`}
          contentEditable
          suppressContentEditableWarning
          spellCheck
          onInput={touch}
        />
      </div>
      {(files.length > 0 || init.forwardAttachments.length > 0) && (
        <div className="atts">
          {init.forwardAttachments.length > 0 &&
            init.forwardAttachments.map((a) => (
              <label key={`f${a.index}`} className="att" title={t("cmp.forwardAttachments")}>
                <input
                  type="checkbox"
                  checked={fwd.includes(a.index)}
                  onChange={(e) =>
                    edited(setFwd)(e.target.checked ? [...fwd, a.index] : fwd.filter((i) => i !== a.index))
                  }
                />
                <div className="meta">
                  <div className="fname">{a.filename}</div>
                  <div className="fsize">{fileSize(a.size)}</div>
                </div>
              </label>
            ))}
          {files.map((f, i) => (
            <div key={f.path + i} className="att">
              <Paperclip size={15} />
              <div className="meta">
                <div className="fname">{f.name}</div>
                <div className="fsize">{fileSize(f.size)}</div>
              </div>
              <button className="btn icon" onClick={() => edited(setFiles)(files.filter((_, j) => j !== i))}>
                <X size={14} />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
