import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Bot, Loader2, ScrollText, Sparkles, Trash2, Undo2, X } from "lucide-react";
import { api, on } from "../lib/api";
import { folderName } from "../lib/format";
import { searchFor, useStore, useT } from "../lib/store";
import type { LogEntry } from "../lib/types";
import { LOCALES, type Key, type Lang } from "../i18n";

type T = ReturnType<typeof useT>;
const PAGE = 200;

/** What was done, in words: labels, folders and channels by their names. */
export function actionText(a: string, accountId: string, t: T): string {
  const s = useStore.getState();
  const [kind, arg] = a.includes(":") ? [a.slice(0, a.indexOf(":")), a.slice(a.indexOf(":") + 1)] : [a, ""];
  const label = () => s.settings.labels.find((l) => l.id === arg)?.name ?? arg;
  const folder = () => {
    const f = s.folders.find((x) => x.accountId === accountId && x.path === arg);
    return f ? folderName(f, s.lang) : arg;
  };
  switch (kind) {
    case "label":
      return t("log.act.label", { name: label() });
    case "unlabel":
      return t("log.act.unlabel", { name: label() });
    case "move":
      return `→ ${folder()}`;
    case "trash":
      return t("log.act.trash");
    case "channel":
      return `→ ${s.settings.channels.find((c) => c.id === arg)?.name ?? "?"}`;
    // Lines of the in-memory log before the journal said "folder:<role or name:x>".
    case "folder":
      return `→ ${arg.startsWith("name:") ? arg.slice(5) : t(`rule.to.${arg}` as Key)}`;
    default:
      return t(`log.act.${kind}` as Key);
  }
}

const UNDOABLE = /^(read|unread|flag|unflag|label:|unlabel:|move:|trash:)/;
const canUndo = (e: LogEntry) => !e.undone && e.actions.some((a) => UNDOABLE.test(a));

/** Why an undo failed, in words. */
function undoError(e: unknown, t: T): string {
  const m = e instanceof Error ? e.message : String(e);
  if (m.includes("LOG_NOT_THERE")) return t("log.err.notThere", { folder: m.replace(/^.*LOG_NOT_THERE:\s*/, "") });
  if (m.includes("LOG_NO_ID")) return t("log.err.noId");
  if (m.includes("LOG_GONE")) return t("log.err.gone");
  return m;
}

/** Who did it: the rule (and the AI that answered) or the AI program. */
function whoText(e: LogEntry, t: T): string {
  if (e.by === "mcp") return e.whoName;
  return e.ai ? t("log.ruleVia", { name: e.whoName, ai: e.ai }) : t("log.rule", { name: e.whoName });
}

/** What happened, after the answer: actions, or that nothing was. */
function doneText(e: LogEntry, t: T): string {
  const parts: string[] = [];
  if (e.answer) parts.push(t("log.answer", { answer: e.answer.slice(0, 60) }));
  if (e.actions.length) parts.push(e.actions.map((a) => actionText(a, e.accountId, t)).join(", "));
  else if (!e.error) parts.push(t("log.nothingDone"));
  return parts.join(" → ");
}

function time(ms: number, lang: Lang): string {
  return new Date(ms).toLocaleTimeString(LOCALES[lang], { hour: "2-digit", minute: "2-digit" });
}

function dayHead(ms: number, lang: Lang, t: T): string {
  const d = new Date(ms);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const day = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  if (day === today.getTime()) return t("list.today");
  if (day === today.getTime() - 86_400_000) return t("list.yesterday");
  const s = d.toLocaleDateString(LOCALES[lang], {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: d.getFullYear() === today.getFullYear() ? undefined : "numeric",
  });
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** Open the letter a line is about, wherever it is now; say so when it is not to be had. */
async function openLetter(e: LogEntry, t: T) {
  const st = useStore.getState();
  if (!e.folder) return; // A letter an AI program wrote: it is in Drafts or Sent, not in the line.
  try {
    const id = await api.aiLogLetter(e.id);
    if (id != null) st.showMessage(id);
    else st.showToast(t("log.noLetter"));
  } catch (err) {
    st.showToast(err instanceof Error ? err.message : String(err), "error");
  }
}

/** Take a line back; the caller gets the line as it is now. */
async function undo(e: LogEntry, t: T): Promise<LogEntry | null> {
  try {
    const done = await api.aiLogUndo(e.id);
    useStore.getState().showToast(t("log.undoneToast"));
    return done;
  } catch (err) {
    useStore.getState().showToast(undoError(err, t), "error");
    return null;
  }
}

function Line({
  e,
  active,
  onOpen,
  onUndo,
  onDelete,
}: {
  e: LogEntry;
  active: boolean;
  onOpen: () => void;
  onUndo: () => void;
  onDelete: () => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const Icon = e.by === "mcp" ? Bot : Sparkles;
  return (
    <div className={`log-line ${active ? "active" : ""} ${e.undone ? "undone" : ""}`} onClick={onOpen}>
      <div className="log-top">
        <span className="log-time">{time(e.at, lang)}</span>
        <span className="log-who" title={e.by === "mcp" ? t("log.program") : t("log.byRule")}>
          <Icon size={12} />
          {whoText(e, t)}
        </span>
        <span className="log-btns">
          {canUndo(e) && (
            <button
              className="btn icon"
              title={t("log.undo")}
              onClick={(ev) => {
                ev.stopPropagation();
                onUndo();
              }}
            >
              <Undo2 size={14} />
            </button>
          )}
          <button
            className="btn icon"
            title={t("log.delete")}
            onClick={(ev) => {
              ev.stopPropagation();
              onDelete();
            }}
          >
            <X size={14} />
          </button>
        </span>
      </div>
      <div className="log-letter">
        <b>{e.from}</b> {e.subject || t("list.noSubject")}
      </div>
      <div className="log-done">
        {doneText(e, t)}
        {e.undone && <span className="log-tag">{t("log.undone")}</span>}
        {e.error && <div className="warn-text">{e.error}</div>}
      </div>
    </div>
  );
}

/** The middle column in Summaries when the journal is chosen: every line, newest first, by day. */
export function JournalList({ width }: { width: number }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const search = useStore((s) => searchFor(s, "journal"));
  const pick = useStore((s) => s.journalPick);
  const rules = useStore((s) => s.settings.aiRules);
  const [who, setWho] = useState("");
  const [errors, setErrors] = useState(false);
  const [lines, setLines] = useState<LogEntry[] | null>(null);
  const [more, setMore] = useState(false);
  const [sel, setSel] = useState<number | null>(pick);
  const [clearing, setClearing] = useState(false);
  const seq = useRef(0);

  const load = async (before: number | null = null) => {
    const n = ++seq.current;
    const got = await api.aiLogList({ search, who, errors, before, limit: PAGE });
    if (n !== seq.current) return;
    setLines((l) => (before == null ? got : [...(l ?? []), ...got]));
    setMore(got.length === PAGE);
  };
  useEffect(() => {
    void load();
  }, [search, who, errors]);
  useEffect(() => {
    const un = on<LogEntry>("ai-log", () => void load());
    return () => void un.then((f) => f());
  }, [search, who, errors]);
  const loaded = lines != null;
  useEffect(() => {
    if (pick == null) return;
    setSel(pick);
    const e = lines?.find((x) => x.id === pick);
    if (e) void openLetter(e, t);
  }, [pick, loaded]);

  // Programs that did something, for the filter: from what is loaded.
  const programs = useMemo(
    () => [...new Set((lines ?? []).filter((e) => e.by === "mcp").map((e) => e.who))].sort(),
    [lines],
  );
  const replace = (e: LogEntry) => setLines((l) => l?.map((x) => (x.id === e.id ? e : x)) ?? null);
  const remove = async (ids: number[] | null) => {
    await api.aiLogDelete(ids);
    setLines((l) => (ids ? (l ?? []).filter((x) => !ids.includes(x.id)) : []));
  };

  return (
    <section className="list journal-pane" style={{ width }}>
      <div className="list-head">
        <div className="title">{t("log.title")}</div>
        <select className="select log-filter" value={who} onChange={(e) => setWho(e.target.value)}>
          <option value="">{t("log.everyone")}</option>
          {rules.length > 0 && (
            <optgroup label={t("log.rules")}>
              {rules.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </optgroup>
          )}
          {programs.length > 0 && (
            <optgroup label={t("log.programs")}>
              {programs.map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </optgroup>
          )}
        </select>
        <button
          className={`btn icon ${errors ? "active" : ""}`}
          title={t("log.errorsOnly")}
          onClick={() => setErrors(!errors)}
        >
          <AlertTriangle size={15} />
        </button>
        <button
          className={`btn icon ${clearing ? "danger" : ""}`}
          title={clearing ? t("log.clearSure") : t("log.clear")}
          disabled={!lines?.length}
          onClick={() => {
            if (!clearing) return setClearing(true);
            setClearing(false);
            void remove(null);
          }}
          onBlur={() => setClearing(false)}
        >
          <Trash2 size={15} />
        </button>
      </div>
      {clearing && <div className="hint log-sure">{t("log.clearSure")}</div>}
      {lines == null ? (
        <div className="empty">
          <Loader2 size={20} className="spin" />
        </div>
      ) : lines.length === 0 ? (
        <div className="empty">
          <ScrollText size={22} />
          <div>{search || who || errors ? t("log.nothing") : t("log.empty")}</div>
        </div>
      ) : (
        <div className="scroll">
          {lines.map((e, i) => (
            <Fragment key={e.id}>
              {(i === 0 || dayHead(lines[i - 1].at, lang, t) !== dayHead(e.at, lang, t)) && (
                <div className="group">{dayHead(e.at, lang, t)}</div>
              )}
              <Line
                e={e}
                active={e.id === sel}
                onOpen={() => {
                  setSel(e.id);
                  void openLetter(e, t);
                }}
                onUndo={() => void undo(e, t).then((d) => d && replace(d))}
                onDelete={() => void remove([e.id])}
              />
            </Fragment>
          ))}
          {more && (
            <div className="side-note">
              <span className="link" onClick={() => void load(lines[lines.length - 1].at)}>
                {t("log.more")}
              </span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/** What AI did with the open letter, for the information panel; nothing when it did nothing. */
export function LetterJournal({ id }: { id: number }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const [lines, setLines] = useState<LogEntry[]>([]);
  useEffect(() => {
    let alive = true;
    const load = () =>
      void api.aiLogFor(id).then(
        (l) => alive && setLines(l),
        () => {},
      );
    load();
    const un = on<LogEntry>("ai-log", load);
    return () => {
      alive = false;
      void un.then((f) => f());
    };
  }, [id]);
  if (!lines.length) return null;
  return (
    <div className="letter-log">
      {lines.slice(0, 5).map((e) => (
        <div key={e.id} className={`letter-log-line ${e.undone ? "undone" : ""}`}>
          {e.by === "mcp" ? <Bot size={13} /> : <Sparkles size={13} />}
          <span>
            <span className="dim">
              {new Date(e.at).toLocaleString(LOCALES[lang], {
                day: "numeric",
                month: "short",
                hour: "2-digit",
                minute: "2-digit",
              })}{" "}
              · {whoText(e, t)}:
            </span>{" "}
            {doneText(e, t)}
            {e.undone && <span className="log-tag">{t("log.undone")}</span>}
            {e.error && <span className="warn-text"> {e.error}</span>}
          </span>
          {canUndo(e) && (
            <button
              className="btn icon"
              title={t("log.undo")}
              onClick={() => void undo(e, t).then((d) => d && setLines((l) => l.map((x) => (x.id === d.id ? d : x))))}
            >
              <Undo2 size={13} />
            </button>
          )}
        </div>
      ))}
      <span className="link" onClick={() => useStore.getState().showJournal(lines[0].id)}>
        {t("log.openJournal")}
      </span>
    </div>
  );
}
