import { Fragment, useEffect, useReducer, useRef, useState } from "react";
import { History, Loader2, Mail, Mails, Send, Sparkles, SquarePen, Trash2, X } from "lucide-react";
import type { Key } from "../i18n";
import { api } from "../lib/api";
import { useStore, useT } from "../lib/store";
import { shortTime } from "../lib/format";
import type { AiConnection, ChatInfo, ChatPlace, MessageSummary } from "../lib/types";

type T = (k: Key, v?: Record<string, string | number>) => string;

/** An AI error in the user's language where we know it. */
export function aiErrorText(e: unknown, t: T): string {
  const msg = e instanceof Error ? e.message : String(e);
  if (msg === "ai:none") return t("ai.err.none");
  if (msg === "ai:no-scope") return t("ai.err.noScope");
  if (msg === "ai:no-scope-box") return t("ai.err.noScopeBox");
  return msg;
}

/** The connections, in the order they are tried. */
export function useAiConnections(): AiConnection[] {
  return useStore((s) => s.settings.ai);
}

/** Picks the connection to ask first when there is more than one. "" = the list's order. */
export function AiPicker({ value, onChange }: { value: string; onChange: (id: string) => void }) {
  const t = useT();
  const conns = useAiConnections();
  if (conns.length < 2) return null;
  return (
    <select
      className="select ai-picker"
      value={value}
      onChange={(e) => onChange(e.target.value)}
      title={t("ai.connection")}
    >
      <option value="">{t("ai.inOrder", { name: conns[0].name })}</option>
      {conns.map((c) => (
        <option key={c.id} value={c.id}>
          {c.name}
        </option>
      ))}
    </select>
  );
}

/** No AI connection yet: where to add one. */
function NoAi() {
  const t = useT();
  return (
    <div className="notice">
      <span style={{ flex: 1 }}>{t("ai.err.none")}</span>
      <span className="link" onClick={() => useStore.getState().openDialog("settings", "ai")}>
        {t("ai.addConnection")}
      </span>
    </div>
  );
}

/** An AI's text: [#id] become links to the messages, "- " lines a list, **x** bold. */
export function AiText({ text, messages = [] }: { text: string; messages?: MessageSummary[] }) {
  const t = useT();
  const show = useStore.getState().showMessage;
  const inline = (line: string, key: number) => {
    const parts = line.split(/(\[#\d+\]|\*\*[^*]+\*\*)/g);
    return (
      <Fragment key={key}>
        {parts.map((p, i) => {
          const ref = p.match(/^\[#(\d+)\]$/);
          if (ref) {
            const id = Number(ref[1]);
            const m = messages.find((x) => x.id === id);
            return (
              <span
                key={i}
                className="ai-ref"
                title={m ? `${m.subject} — ${m.from.name || m.from.address}` : t("ai.openMessage")}
                onClick={() => show(id)}
              >
                ✉
              </span>
            );
          }
          if (/^\*\*[^*]+\*\*$/.test(p)) return <b key={i}>{p.slice(2, -2)}</b>;
          return <Fragment key={i}>{p}</Fragment>;
        })}
      </Fragment>
    );
  };
  return (
    <div className="ai-text">
      {text.split("\n").map((line, i) => {
        const l = line.trimEnd();
        if (!l.trim()) return <div key={i} className="gap" />;
        if (/^\s*[-•*]\s+/.test(l))
          return (
            <div key={i} className="li">
              {inline(l.replace(/^\s*[-•*]\s+/, ""), i)}
            </div>
          );
        if (/^#{1,4}\s+/.test(l))
          return (
            <div key={i} className="h">
              {inline(l.replace(/^#{1,4}\s+/, ""), i)}
            </div>
          );
        return <div key={i}>{inline(l, i)}</div>;
      })}
    </div>
  );
}

// ---- a reply drafted by an AI -----------------------------------------------------

const REPLY_HINTS: Key[] = ["ai.hint.agree", "ai.hint.decline", "ai.hint.details", "ai.hint.thanks", "ai.hint.short"];

export function AiReplyDialog() {
  const t = useT();
  const id = useStore((s) => s.aiTarget);
  const msg = useStore((s) => s.messages.find((m) => m.id === id) ?? (s.current?.id === id ? s.current : null));
  const conns = useAiConnections();
  const [ai, setAi] = useState("");
  const [wish, setWish] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const close = () => useStore.getState().openDialog(null);
  const run = async () => {
    if (id == null || busy) return;
    setBusy(true);
    setError(null);
    try {
      const html = await api.aiReply(id, wish, ai);
      await useStore.getState().compose("reply", { messageId: id, prefill: html });
      close();
    } catch (e) {
      setError(aiErrorText(e, t));
      setBusy(false);
    }
  };
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && !busy && close()}>
      <div className="dialog small ai-dialog">
        <div className="dialog-head">
          <h3>
            <Sparkles size={17} /> {t("ai.replyWith")}
          </h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <div className="form">
          {msg && (
            <div className="dim ai-about">
              {msg.subject || t("list.noSubject")} — {msg.from.name || msg.from.address}
            </div>
          )}
          {conns.length === 0 ? (
            <NoAi />
          ) : (
            <>
              <div className="ai-hints">
                {REPLY_HINTS.map((k) => (
                  <button key={k} className="btn outline sm" onClick={() => setWish(t(k))}>
                    {t(k)}
                  </button>
                ))}
              </div>
              <textarea
                className="textarea"
                rows={3}
                autoFocus
                placeholder={t("ai.replyWish")}
                value={wish}
                onChange={(e) => setWish(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) void run();
                }}
              />
              <div className="hint" style={{ margin: 0 }}>
                {t("ai.replyHint")}
              </div>
              {error && <div className="notice error">{error}</div>}
              <div className="ai-actions">
                <AiPicker value={ai} onChange={setAi} />
                <span style={{ flex: 1 }} />
                <button className="btn brand" disabled={busy} onClick={() => void run()}>
                  {busy ? <Loader2 size={15} className="spin" /> : <Sparkles size={15} />}
                  {busy ? t("ai.writing") : t("ai.writeReply")}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

// ---- questions about the mail -----------------------------------------------------------

interface AskTurn {
  question: string;
  answer: string | null;
  messages: MessageSummary[];
  searched: string;
  error: string | null;
}

/*
 * Chats as shown. The backend keeps them (a letter's go when the letter is deleted); here each place's list and
 * each chat are loaded once and then kept up to date, a question still waiting included.
 */
const turnsOf = new Map<string, AskTurn[]>();
const listOf = new Map<string, ChatInfo[]>();
/** The chat each place shows: its newest at first, until another is picked or a new one started. */
const openIn = new Map<string, string>();
const newChatId = () => `c${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;

/**
 * The AI chat in the information panel, about what is chosen: beside an open letter that letter (its text, files,
 * conversation and earlier mail with the same person), with a mailbox's folder shown that mailbox's mail, else all
 * mail. Each of these keeps its chats, one per topic.
 */
export function MailChat({ message }: { message: MessageSummary | null }) {
  const t = useT();
  const conns = useAiConnections();
  const box = useStore((s) =>
    !message && s.view.type === "folder"
      ? (s.accounts.find((a) => a.id === (s.view as { accountId: string }).accountId) ?? null)
      : null,
  );
  const place: ChatPlace = { messageId: message?.id ?? null, accountId: box?.id ?? null };
  const key = message ? `m:${message.id}` : box ? `a:${box.id}` : "all";
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const [ai, setAi] = useState("");
  const [q, setQ] = useState("");

  const load = (k: string, p: ChatPlace, id: string) => {
    if (turnsOf.has(id)) return;
    api
      .aiChat(p, id)
      .then((kept) => {
        // A question asked while it loaded comes after what was kept.
        turnsOf.set(id, [...kept.map((x) => ({ ...x, error: null })), ...(turnsOf.get(id) ?? [])]);
        if (openIn.get(k) === id) redraw();
      })
      .catch(() => {});
  };
  useEffect(() => {
    if (listOf.has(key)) return;
    const k = key;
    const p = place;
    listOf.set(k, []);
    api
      .aiChats(p)
      .then((kept) => {
        // A chat started here while the list loaded stays on top.
        const mine = listOf.get(k) ?? [];
        listOf.set(k, [...mine, ...kept.filter((c) => !mine.some((m) => m.id === c.id))]);
        if (!openIn.has(k) && kept[0]) openIn.set(k, kept[0].id);
        const id = openIn.get(k);
        if (id && kept.some((c) => c.id === id)) load(k, p, id);
        redraw();
      })
      .catch(() => listOf.delete(k));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  const chat = openIn.get(key) ?? null;
  const turns = (chat && turnsOf.get(chat)) || NO_TURNS;
  const list = listOf.get(key) ?? [];
  const waiting = (id: string) => (turnsOf.get(id) ?? []).some((x) => x.answer == null && x.error == null);
  const busy = !!chat && waiting(chat);
  // The chat's own scroll only: scrollIntoView would also move the window's columns sideways.
  const body = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (body.current) body.current.scrollTop = body.current.scrollHeight;
  }, [turns]);

  const pick = (id: string) => {
    openIn.set(key, id);
    load(key, place, id);
    redraw();
  };
  const startNew = () => {
    openIn.set(key, newChatId());
    redraw();
  };
  const drop = (id: string) => {
    const left = list.filter((c) => c.id !== id);
    listOf.set(key, left);
    turnsOf.delete(id);
    if (openIn.get(key) === id) {
      if (left[0]) pick(left[0].id);
      else openIn.set(key, newChatId());
    }
    redraw();
    void api.aiChatDrop(id).catch(() => {});
  };

  const ask = async (text = q) => {
    const question = text.trim();
    if (!question || busy) return;
    setQ("");
    const k = key;
    const p = place;
    let id = openIn.get(k);
    if (!id) openIn.set(k, (id = newChatId()));
    const chatId = id;
    const before = turnsOf.get(chatId) ?? [];
    const history = before.filter((x) => x.answer).map((x) => ({ question: x.question, answer: x.answer! }));
    // The list is newest first: a chat asked in goes on top, a new one titled by its first question.
    const was = (listOf.get(k) ?? []).find((c) => c.id === chatId);
    listOf.set(k, [
      { id: chatId, title: was?.title || question, updated: Date.now() },
      ...(listOf.get(k) ?? []).filter((c) => c.id !== chatId),
    ]);
    // An answer goes to the chat it was asked in, even if another is shown by then.
    const update = (f: (all: AskTurn[]) => AskTurn[]) => {
      turnsOf.set(chatId, f(turnsOf.get(chatId) ?? []));
      redraw();
    };
    update((all) => [...all, { question, answer: null, messages: [], searched: "", error: null }]);
    const done = (patch: Partial<AskTurn>) =>
      update((all) => all.map((x, i) => (i === all.length - 1 ? { ...x, ...patch } : x)));
    try {
      const r = await api.aiAsk(question, history, ai, p, chatId);
      done({ answer: r.text, messages: r.messages, searched: r.searched });
    } catch (e) {
      done({ error: aiErrorText(e, t) });
    }
  };

  const who = message ? message.from.name || message.from.address : "";
  const boxName = box ? box.name || box.email : "";
  const examples: Key[] = message ? ["chat.ex1", "chat.ex2", "chat.ex3"] : ["askm.ex1", "askm.ex2", "askm.ex3"];
  return (
    <div className="chat">
      <div className="chat-about">
        {message ? (
          <Mail size={14} />
        ) : box ? (
          <span className="acc-avatar sm" style={{ background: box.color }}>
            {boxName.charAt(0).toUpperCase()}
          </span>
        ) : (
          <Mails size={14} />
        )}
        <span className="subj" title={message ? message.subject : box ? box.email : undefined}>
          {message ? message.subject || t("list.noSubject") : box ? boxName : t("chat.allMail")}
        </span>
        <AiPicker value={ai} onChange={setAi} />
        <ChatList list={list} current={chat} waiting={waiting} onPick={pick} onDrop={drop} />
        <button className="btn icon" title={t("chat.new")} disabled={!turns.length} onClick={startNew}>
          <SquarePen size={14} />
        </button>
      </div>
      <div className="ask-body" ref={body}>
        {conns.length === 0 && <NoAi />}
        {turns.length === 0 && conns.length > 0 && (
          <div className="ask-empty">
            <p>
              {message ? t("chat.intro", { name: who }) : box ? t("askb.intro", { name: box.email }) : t("askm.intro")}
            </p>
            {examples.map((k) => (
              <button key={k} className="btn outline sm" onClick={() => void ask(t(k))}>
                {t(k)}
              </button>
            ))}
            <p className="hint">{message ? t("chat.privacy") : t("askm.privacy")}</p>
          </div>
        )}
        {turns.map((x, i) => (
          <div key={i} className="ask-turn">
            <div className="ask-q">{x.question}</div>
            {x.answer == null && x.error == null && (
              <div className="dim ask-wait">
                <Loader2 size={15} className="spin" />{" "}
                {message ? t("chat.thinking") : box ? t("askb.thinking") : t("askm.thinking")}
              </div>
            )}
            {x.error && <div className="notice error">{x.error}</div>}
            {x.answer != null && (
              <div className="ask-a">
                <AiText text={x.answer} messages={x.messages} />
                {x.messages.length > 0 && !message && (
                  <details className="ask-sources">
                    <summary>
                      {t("askm.sources", { n: x.messages.length })}
                      {x.searched && <span className="dim"> · {t("askm.searched", { words: x.searched })}</span>}
                    </summary>
                    {x.messages.map((m) => (
                      <div key={m.id} className="ask-src" onClick={() => useStore.getState().showMessage(m.id)}>
                        <span className="subj">{m.subject || t("list.noSubject")}</span>
                        <span className="dim">
                          {m.from.name || m.from.address} · {new Date(m.date).toLocaleDateString()}
                        </span>
                      </div>
                    ))}
                  </details>
                )}
              </div>
            )}
          </div>
        ))}
      </div>
      <div className="ask-input">
        <textarea
          className="textarea"
          rows={2}
          placeholder={message ? t("chat.placeholder") : t("askm.placeholder")}
          value={q}
          disabled={conns.length === 0}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void ask();
            }
          }}
        />
        <button className="btn brand" disabled={busy || !q.trim()} onClick={() => void ask()}>
          {busy ? <Loader2 size={15} className="spin" /> : <Send size={15} />}
        </button>
      </div>
    </div>
  );
}

const NO_TURNS: AskTurn[] = [];

/** The place's earlier chats, newest first: one opens, the bin beside it deletes it. */
function ChatList({
  list,
  current,
  waiting,
  onPick,
  onDrop,
}: {
  list: ChatInfo[];
  current: string | null;
  waiting: (id: string) => boolean;
  onPick: (id: string) => void;
  onDrop: (id: string) => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const [at, setAt] = useState<DOMRect | null>(null);
  useEffect(() => {
    if (!at) return;
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setAt(null);
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [at]);
  if (!list.length) return null;
  return (
    <>
      <button
        className="btn icon"
        title={t("chat.list")}
        onClick={(e) => setAt(e.currentTarget.getBoundingClientRect())}
      >
        <History size={14} />
      </button>
      {at && (
        <>
          <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={() => setAt(null)} />
          <div
            className="menu chat-list"
            style={{ top: at.bottom + 4, right: Math.max(4, window.innerWidth - at.right) }}
          >
            <div className="menu-title">{t("chat.list")}</div>
            {list.map((c) => (
              <div
                key={c.id}
                className={`menu-item chat-item ${c.id === current ? "active" : ""}`}
                onClick={() => {
                  onPick(c.id);
                  setAt(null);
                }}
              >
                <span className="chat-item-title" title={c.title}>
                  {c.title}
                </span>
                <span className="chat-item-when">{shortTime(c.updated, lang)}</span>
                <button
                  className="btn icon chat-item-drop"
                  title={t("chat.delete")}
                  disabled={waiting(c.id)}
                  onClick={(e) => {
                    e.stopPropagation();
                    onDrop(c.id);
                    if (list.length === 1) setAt(null);
                  }}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            ))}
          </div>
        </>
      )}
    </>
  );
}

// ---- writing help in the compose window ------------------------------------------------------

const WRITE_HINTS: Key[] = ["ai.w.improve", "ai.w.shorter", "ai.w.polite", "ai.w.english", "ai.w.toLocal"];

/** "AI" in the compose window: rewrites the selected text, or writes new text at the cursor. */
export function ComposeAi(props: {
  t: T;
  conns: AiConnection[];
  editor: HTMLDivElement | null;
  /** Where the cursor or the selection was when the menu was opened. */
  range: Range | null;
  sourceId: number | null;
  onDone: () => void;
  onClose: () => void;
}) {
  const { t, editor } = props;
  const [wish, setWish] = useState("");
  const [ai, setAi] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const range = useRef<Range | null>(props.range);
  const [selected] = useState(() => props.range?.toString() ?? "");
  const run = async (instruction: string) => {
    if (!editor || busy) return;
    setBusy(true);
    setError(null);
    try {
      const html = await api.aiWrite(instruction, editor.innerText, selected, props.sourceId, ai);
      editor.focus();
      const sel = window.getSelection();
      if (sel) {
        sel.removeAllRanges();
        if (range.current) sel.addRange(range.current);
        else {
          const r = document.createRange();
          r.setStart(editor, 0);
          r.collapse(true);
          sel.addRange(r);
        }
      }
      // Text written at the cursor starts a paragraph of its own instead of
      // running on in the one the cursor is in.
      const at = sel?.rangeCount ? sel.getRangeAt(0) : null;
      if (at?.collapsed) {
        let node: Node | null = at.startContainer;
        while (
          node &&
          node !== editor &&
          !(node instanceof HTMLElement && /^(P|DIV|LI|BLOCKQUOTE)$/.test(node.tagName))
        )
          node = node.parentNode;
        if (node && node !== editor && node.textContent?.trim()) document.execCommand("insertParagraph");
      }
      document.execCommand("insertHTML", false, html);
      props.onDone();
      props.onClose();
    } catch (e) {
      setError(aiErrorText(e, t));
      setBusy(false);
    }
  };
  return (
    <>
      <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={() => !busy && props.onClose()} />
      <div className="menu ai-menu">
        {props.conns.length === 0 ? (
          <div className="menu-note">{t("ai.err.none")}</div>
        ) : (
          <>
            <div className="menu-note">{selected ? t("ai.w.forSelection") : t("ai.w.forCursor")}</div>
            {selected && (
              <div className="ai-hints">
                {WRITE_HINTS.map((k) => (
                  <button key={k} className="btn outline sm" disabled={busy} onClick={() => void run(t(k))}>
                    {t(k)}
                  </button>
                ))}
              </div>
            )}
            <div className="menu-form">
              <textarea
                className="textarea"
                rows={2}
                autoFocus
                placeholder={selected ? t("ai.w.howPlaceholder") : t("ai.w.whatPlaceholder")}
                value={wish}
                onChange={(e) => setWish(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    if (wish.trim()) void run(wish);
                  }
                  if (e.key === "Escape") props.onClose();
                }}
              />
              {props.conns.length > 1 && (
                <select className="select" value={ai} onChange={(e) => setAi(e.target.value)}>
                  <option value="">{t("ai.inOrder", { name: props.conns[0].name })}</option>
                  {props.conns.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name}
                    </option>
                  ))}
                </select>
              )}
              <button className="btn brand" disabled={busy || !wish.trim()} onClick={() => void run(wish)}>
                {busy ? <Loader2 size={15} className="spin" /> : <Sparkles size={15} />}
                {busy ? t("ai.writing") : t("ai.w.go")}
              </button>
              {error && <div className="err">{error}</div>}
            </div>
          </>
        )}
      </div>
    </>
  );
}
