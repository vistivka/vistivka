import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  GripVertical,
  Loader2,
  Plus,
  RefreshCw,
  ScrollText,
  Settings2,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { LOCALES, type Lang } from "../i18n";
import { api } from "../lib/api";
import { useReorder } from "../lib/reorder";
import { searchFor, useStore, useT } from "../lib/store";
import type { Digest, MessageSummary, Note, Scope } from "../lib/types";
import { ConnSelect } from "./AiRules";
import { AiText } from "./AiTools";
import { ContextMenu, nextMenuKey, type MenuItem } from "./ContextMenu";
import { ScopeTree } from "./Notifications";
import { noteMatches } from "./Search";
import { Node } from "./Sidebar";

type T = ReturnType<typeof useT>;

export const digestName = (d: Digest | undefined, t: T) => d?.name.trim() || t("digest.unnamed");

/** How many issues of the summaries on the list the user has not opened. */
export function newNotes(notes: Note[], seen: number[], digests: Digest[]): number {
  const ids = new Set(digests.map((d) => d.id));
  return notes.filter((n) => ids.has(n.digestId) && !seen.includes(n.id)).length;
}

/** An issue taken off by hand. */
async function dropIssue(id: number) {
  await api.aiNoteDelete(id);
  const st = useStore.getState();
  const next = st.notes.find((n) => n.id !== id && n.digestId === st.notes.find((x) => x.id === id)?.digestId);
  await st.loadNotes();
  if (st.noteSel !== id) return;
  if (next) st.pickNote(next.id);
  else useStore.setState({ noteSel: null });
}

/** "Sat, 13 Dec, 09:00": an issue in the list. */
function issueLabel(ms: number, lang: Lang): string {
  return new Date(ms).toLocaleString(LOCALES[lang], {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** The days of the week, Monday first, as the interface's language writes them short. */
function dayNames(lang: Lang): string[] {
  // 5 Jan 2026 was a Monday.
  return [5, 6, 7, 8, 9, 10, 11].map((d) =>
    new Date(2026, 0, d).toLocaleDateString(LOCALES[lang], { weekday: "short" }).replace(".", ""),
  );
}

/** "Every day", "Mon–Fri", "Mon, Wed, Fri". */
function daysText(days: number[], lang: Lang, t: T): string {
  const sorted = [...days].sort();
  if (sorted.length === 7) return t("digest.everyDay");
  if (sorted.length === 0) return t("digest.noDays");
  const names = dayNames(lang);
  const run = sorted.every((d, i) => i === 0 || d === sorted[i - 1] + 1);
  if (run && sorted.length > 2) return `${names[sorted[0] - 1]}–${names[sorted[sorted.length - 1] - 1]}`;
  return sorted.map((d) => names[d - 1]).join(", ");
}

/** "HH:MM" in minutes from midnight. */
function minutes(hm: string): number | null {
  const m = hm.trim().match(/^(\d{1,2}):(\d{2})$/);
  if (!m || +m[1] > 23 || +m[2] > 59) return null;
  return +m[1] * 60 + +m[2];
}

/** When in the day a summary is made, in minutes from midnight (as the backend counts them). */
function slots(d: Digest): number[] {
  const start = minutes(d.time);
  if (start == null) return [];
  const end = minutes(d.until) ?? start;
  if (d.every < 5 || end <= start) return [start];
  const out = [];
  for (let m = start; m <= end; m += d.every) out.push(m);
  return out;
}

/** How often a repeating summary is made, the choices offered. */
const EVERY = [15, 30, 60, 120, 180, 240] as const;
const everyText = (m: number, t: T) =>
  (EVERY as readonly number[]).includes(m)
    ? t(`digest.e${m as (typeof EVERY)[number]}` as const)
    : t("digest.eMin", { n: m });

/** "08:00–15:00, every 15 minutes · Mon–Fri": a summary's schedule in a line. */
function scheduleText(d: Digest, lang: Lang, t: T): string {
  const when = d.every > 0 ? `${d.time}–${d.until}, ${everyText(d.every, t)}` : d.time;
  return `${when} · ${daysText(d.days, lang, t)}`;
}

/** The summary a settings link should show first, set just before Settings opens. */
let focusId: string | null = null;
const openSettings = (id?: string) => {
  focusId = id ?? null;
  useStore.getState().openDialog("settings", "digest");
};

/** The left column in Summaries: the AI journal, then each summary by name with its new issues counted. */
export function DigestTree() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const digests = useStore((s) => s.settings.digests);
  const notes = useStore((s) => s.notes);
  const sel = useStore((s) => s.digestSel);
  const journal = useStore((s) => s.journal);
  const seen = useStore((s) => s.notesSeen);
  const busy = useStore((s) => s.digestBusy);
  const rulesOff = useStore((s) => !s.settings.aiRules.some((r) => r.enabled));
  const { pickDigest, makeDigest, showJournal, openDialog } = useStore.getState();
  // Each item's settings are a right click away, so the column holds nothing else.
  const [menu, setMenu] = useState<{ x: number; y: number; items: MenuItem[]; key: number } | null>(null);
  const settingsMenu = (e: React.MouseEvent, label: string, open: () => void) => {
    e.preventDefault();
    setMenu({
      x: e.clientX,
      y: e.clientY,
      key: nextMenuKey(),
      items: [{ icon: <Settings2 size={15} />, label, action: open }],
    });
  };
  return (
    <div className="scroll">
      <div className="side-title">{t("nav.digest")}</div>
      <Node
        icon={ScrollText}
        label={
          <span>
            {t("log.title")}
            {/* Programs through MCP still write to it, so only the rules are said to be off. */}
            {rulesOff && <span className="node-tag">{t("log.rulesOff")}</span>}
          </span>
        }
        active={journal}
        onClick={() => showJournal()}
        onContextMenu={(e) => settingsMenu(e, t("log.settings"), () => openDialog("settings", "rules"))}
      />
      {digests.map((d) => {
        const making = busy.includes(d.id);
        return (
          <Node
            key={d.id}
            icon={Sparkles}
            label={
              <span title={scheduleText(d, lang, t)}>
                {digestName(d, t)}
                {/* Off: made only by hand, never on its schedule. */}
                {!d.enabled && <span className="node-tag">{t("digest.isOff")}</span>}
              </span>
            }
            active={!journal && d.id === sel}
            count={{ n: notes.filter((n) => n.digestId === d.id && !seen.includes(n.id)).length, unread: true }}
            onClick={() => pickDigest(d.id)}
            onContextMenu={(e) => settingsMenu(e, t("digest.configureOne"), () => openSettings(d.id))}
            extra={
              <button
                className={`btn icon node-btn ${making ? "busy" : ""}`}
                title={t("digest.now")}
                disabled={making}
                onClick={(e) => {
                  e.stopPropagation();
                  void makeDigest(d.id);
                }}
              >
                {making ? <Loader2 size={14} className="spin" /> : <RefreshCw size={14} />}
              </button>
            }
          />
        );
      })}
      {digests.length === 0 && (
        <div className="side-note">
          {t("digest.noneYet")}{" "}
          <span className="link" onClick={() => openSettings()}>
            {t("digest.create")}
          </span>
        </div>
      )}
      {menu && <ContextMenu key={menu.key} x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />}
    </div>
  );
}

/** The day an issue belongs to, as the list heads it. */
function dayOf(ms: number, lang: Lang, t: T): string {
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

/** The start of an issue's text, plain: no headings, marks or letter links. */
function preview(text: string): string {
  return text
    .replace(/\[#\d+\]/g, "")
    .replace(/[#*_`>|-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 160);
}

/** The middle column in Summaries: the chosen summary's issues by day, newest first, like the AI journal. */
export function IssueList({ width }: { width: number }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const digestId = useStore((s) => s.digestSel);
  const digest = useStore((s) => s.settings.digests.find((d) => d.id === s.digestSel));
  const count = useStore((s) => s.settings.digests.length);
  const all = useStore((s) => s.notes);
  const sel = useStore((s) => s.noteSel);
  const seen = useStore((s) => s.notesSeen);
  const search = useStore((s) => searchFor(s, "digest"));
  const making = useStore((s) => !!digest && s.digestBusy.includes(digest.id));
  const digests = useStore((s) => s.settings.digests);
  // A search looks through every summary, so each line then names its own.
  const notes = all.filter((n) => (search ? noteMatches(n, search) : n.digestId === digestId));
  const time = (ms: number) => new Date(ms).toLocaleTimeString(LOCALES[lang], { hour: "2-digit", minute: "2-digit" });
  return (
    <section className="list digest-pane" style={{ width }}>
      <div className="list-head">
        <div className="title">{digest ? digestName(digest, t) : t("nav.digest")}</div>
        {digest && (
          <button
            className="btn icon"
            title={t("digest.now")}
            disabled={making}
            onClick={() => void useStore.getState().makeDigest(digest.id)}
          >
            {making ? <Loader2 size={16} className="spin" /> : <RefreshCw size={16} />}
          </button>
        )}
        <button className="btn icon" title={t("digest.settings")} onClick={() => openSettings(digest?.id)}>
          <Settings2 size={16} />
        </button>
      </div>
      {notes.length ? (
        <div className="scroll">
          {notes.map((n, i) => (
            <Fragment key={n.id}>
              {(i === 0 || dayOf(notes[i - 1].created, lang, t) !== dayOf(n.created, lang, t)) && (
                <div className="group">{dayOf(n.created, lang, t)}</div>
              )}
              <div
                className={`issue-line ${n.id === sel ? "active" : ""} ${seen.includes(n.id) ? "" : "fresh"}`}
                onClick={() => useStore.getState().pickNote(n.id)}
              >
                <div className="issue-top">
                  <span className="log-time">{time(n.created)}</span>
                  {search && (
                    <span className="log-who">
                      {digestName(
                        digests.find((d) => d.id === n.digestId),
                        t,
                      )}
                    </span>
                  )}
                  <span className="issue-refs">{n.refs.length ? t("digest.letters", { n: n.refs.length }) : ""}</span>
                  <span className="log-btns">
                    <button
                      className="btn icon"
                      title={t("digest.deleteIssue")}
                      onClick={(e) => {
                        e.stopPropagation();
                        void dropIssue(n.id);
                      }}
                    >
                      <X size={14} />
                    </button>
                  </span>
                </div>
                <div className="issue-text">{preview(n.text)}</div>
              </div>
            </Fragment>
          ))}
        </div>
      ) : (
        <div className="empty">
          <Sparkles size={22} />
          <div>{search ? t("digest.noneFound") : count ? t("digest.none") : t("digest.noneYet")}</div>
          {!count && (
            <button className="btn outline" onClick={() => openSettings()}>
              {t("digest.create")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}

/** Where a letter is read, in Summaries: the chosen issue; the letters it links to open in its place. */
export function IssueText() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const note = useStore((s) => s.notes.find((n) => n.id === s.noteSel) ?? null);
  const digest = useStore((s) => s.settings.digests.find((d) => d.id === note?.digestId));
  const [refs, setRefs] = useState<MessageSummary[]>([]);
  const refIds = note?.refs.join(",") ?? "";
  useEffect(() => {
    if (!note?.refs.length) return setRefs([]);
    let alive = true;
    void api.messagesByIds(note.refs).then((r) => alive && setRefs(r));
    return () => {
      alive = false;
    };
  }, [refIds]);
  if (!note)
    return (
      <section className="reader">
        <div className="empty">
          <Sparkles size={22} />
          <div>{t("digest.pick")}</div>
        </div>
      </section>
    );
  return (
    <section className="reader issue-reader">
      <div className="toolbar issue-head">
        <div className="title">{digestName(digest, t)}</div>
        <span className="sub">{issueLabel(note.created, lang)}</span>
        <button className="btn icon" title={t("digest.deleteIssue")} onClick={() => void dropIssue(note.id)}>
          <Trash2 size={16} />
        </button>
      </div>
      <div className="scroll digest-text">
        <AiText text={note.text} messages={refs} />
      </div>
    </section>
  );
}

/** Above a letter opened from an issue's link: the way back to the issue. */
export function BackToIssue() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const note = useStore((s) => (s.module === "digest" && !s.journal ? s.notes.find((n) => n.id === s.noteSel) : null));
  const digest = useStore((s) => s.settings.digests.find((d) => d.id === note?.digestId));
  if (!note) return null;
  return (
    <div className="back-bar" onClick={() => useStore.setState({ current: null, selected: [], anchor: null })}>
      <ArrowLeft size={14} />
      {t("digest.back", { name: digestName(digest, t), when: issueLabel(note.created, lang) })}
    </div>
  );
}

/** The (account, folder) pairs a summary reads: its own, or with none chosen those allowed in AI access. */
function pairs(scope: Scope, aiScope: Scope): Set<string> {
  const own = Object.values(scope).some((f) => f.length) ? scope : aiScope;
  return new Set(Object.entries(own).flatMap(([a, fs]) => fs.map((f) => `${a}\n${f}`)));
}

/** Summaries above `d` made at some same time, on a common day, from some of the same folders. */
function sameTimeAbove(d: Digest, all: Digest[], aiScope: Scope): Digest[] {
  const mine = pairs(d.scope, aiScope);
  const times = new Set(slots(d));
  return all
    .slice(
      0,
      all.findIndex((x) => x.id === d.id),
    )
    .filter(
      (x) =>
        x.enabled &&
        slots(x).some((m) => times.has(m)) &&
        x.days.some((day) => d.days.includes(day)) &&
        [...pairs(x.scope, aiScope)].some((p) => mine.has(p)),
    );
}

/** A time of day; an emptied box keeps the time it had. */
function TimeBox({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <input
      type="time"
      className="input"
      style={{ width: 104 }}
      value={value}
      onChange={(e) => e.target.value && onChange(e.target.value)}
    />
  );
}

/** "Mon–Fri from 08:00 to 15:00, every 15 minutes: 29 issues a day…" under the schedule. */
function scheduleSummary(d: Digest, lang: Lang, t: T): string {
  const all = daysText(d.days, lang, t);
  const days = all.charAt(0).toUpperCase() + all.slice(1);
  if (!d.days.length) return t("digest.sumNoDays");
  if (d.every === 0) return t("digest.sumOnce", { days, time: d.time });
  const n = slots(d).length;
  if (n < 2) return t("digest.sumOnce", { days, time: d.time });
  return t("digest.sumRepeat", { days, from: d.time, to: d.until, every: everyText(d.every, t), n });
}

/** Settings → Summaries: the list in the order they are made in, and the chosen one's settings. */
export function DigestSection() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const digests = useStore((s) => s.settings.digests);
  const aiScope = useStore((s) => s.settings.aiScope);
  const channels = useStore((s) => s.settings.channels);
  const making = useStore((s) => s.digestBusy);
  const { updateSettings } = useStore.getState();
  const [sel, setSel] = useState<string | null>(() => {
    const want = focusId;
    focusId = null;
    return digests.find((d) => d.id === want)?.id ?? digests[0]?.id ?? null;
  });
  const [confirm, setConfirm] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const reorder = useReorder(
    digests.map((d) => d.id),
    (ids) => {
      const byId = new Map(useStore.getState().settings.digests.map((d) => [d.id, d]));
      void updateSettings({ digests: ids.flatMap((id) => byId.get(id) ?? []) });
    },
    list,
  );
  const d = digests.find((x) => x.id === sel) ?? null;
  const names = useMemo(() => dayNames(lang), [lang]);
  const set = (patch: Partial<Digest>) =>
    void updateSettings({
      digests: useStore.getState().settings.digests.map((x) => (x.id === sel ? { ...x, ...patch } : x)),
    });
  const add = () => {
    const n: Digest = {
      id: `d${Date.now()}`,
      name: digests.length ? t("digest.newName") : "",
      enabled: true,
      time: "08:00",
      every: 0,
      until: "18:00",
      days: [1, 2, 3, 4, 5, 6, 7],
      ai: "",
      scope: {},
      desktop: true,
      channels: [],
      prompt: "",
    };
    void updateSettings({ digests: [...useStore.getState().settings.digests, n] });
    setSel(n.id);
    setConfirm(false);
  };
  const remove = async () => {
    if (!d) return;
    if (!confirm) return setConfirm(true);
    const left = useStore.getState().settings.digests.filter((x) => x.id !== d.id);
    await updateSettings({ digests: left });
    await api.aiNotesDrop(d.id).catch(() => {});
    await useStore.getState().loadNotes();
    setSel(left[0]?.id ?? null);
    setConfirm(false);
  };
  const above = d ? sameTimeAbove(d, digests, aiScope) : [];

  const form = (d: Digest) => (
    <div className="grid">
      <label className="k">{t("digest.name")}</label>
      <input
        className="input"
        value={d.name}
        placeholder={t("digest.unnamed")}
        onChange={(e) => set({ name: e.target.value })}
      />
      <span />
      <label className="check">
        <input type="checkbox" checked={d.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        {t("digest.enabledBox")}
      </label>
      <label className="k">{t("digest.schedule")}</label>
      <div className="seg">
        <button className={`btn outline sm ${d.every === 0 ? "active" : ""}`} onClick={() => set({ every: 0 })}>
          {t("digest.once")}
        </button>
        <button
          className={`btn outline sm ${d.every > 0 ? "active" : ""}`}
          onClick={() => d.every === 0 && set({ every: 60, until: minutes(d.until) ? d.until : "18:00" })}
        >
          {t("digest.repeat")}
        </button>
      </div>
      <span />
      <div className="sched-row">
        {d.every === 0 ? (
          <>
            <span>{t("digest.at")}</span>
            <TimeBox value={d.time} onChange={(time) => set({ time })} />
          </>
        ) : (
          <>
            <span>{t("digest.from")}</span>
            <TimeBox value={d.time} onChange={(time) => set({ time })} />
            <span>{t("digest.to")}</span>
            <TimeBox value={d.until} onChange={(until) => set({ until })} />
            <select
              className="select"
              value={d.every}
              onChange={(e) => set({ every: +e.target.value })}
              style={{ width: "auto" }}
            >
              {[...new Set([...EVERY, d.every])].map((m) => (
                <option key={m} value={m}>
                  {everyText(m, t)}
                </option>
              ))}
            </select>
          </>
        )}
      </div>
      <label className="k" style={{ alignSelf: "start", paddingTop: 5 }}>
        {t("digest.days")}
      </label>
      <div>
        <div className="day-picks">
          {names.map((name, i) => {
            const day = i + 1;
            const on = d.days.includes(day);
            return (
              <button
                key={day}
                className={`btn outline sm ${on ? "active" : ""}`}
                onClick={() => set({ days: on ? d.days.filter((x) => x !== day) : [...d.days, day].sort() })}
              >
                {name}
              </button>
            );
          })}
        </div>
        <div className="day-presets">
          {(
            [
              ["digest.allDays", [1, 2, 3, 4, 5, 6, 7]],
              ["digest.weekdays", [1, 2, 3, 4, 5]],
              ["digest.weekend", [6, 7]],
            ] as const
          ).map(([k, days]) => (
            <span
              key={k}
              className={`link ${d.days.length === days.length && days.every((x) => d.days.includes(x)) ? "on" : ""}`}
              onClick={() => set({ days: [...days] })}
            >
              {t(k)}
            </span>
          ))}
        </div>
      </div>
      <span />
      <div className="dim sched-sum">{scheduleSummary(d, lang, t)}</div>
      {above.length > 0 && (
        <>
          <span />
          <div className="notice" style={{ margin: 0 }}>
            {t("digest.sameTime", { names: above.map((x) => `«${digestName(x, t)}»`).join(", ") })}
          </div>
        </>
      )}
      <label className="k">{t("rule.connection")}</label>
      <ConnSelect value={d.ai} onChange={(ai) => set({ ai })} />
      <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
        {t("digest.folders")}
      </label>
      <ScopeTree scope={d.scope} onChange={(scope) => set({ scope })} emptyText={t("digest.scopeConn")} />
      <span />
      <label className="check">
        <input type="checkbox" checked={d.desktop} onChange={(e) => set({ desktop: e.target.checked })} />
        {t("digest.desktop")}
      </label>
      {channels.length > 0 && (
        <>
          <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
            {t("digest.channels")}
          </label>
          <div>
            {channels.map((c) => (
              <label key={c.id} className="check">
                <input
                  type="checkbox"
                  checked={d.channels.includes(c.id)}
                  onChange={(e) =>
                    set({ channels: e.target.checked ? [...d.channels, c.id] : d.channels.filter((x) => x !== c.id) })
                  }
                />
                {c.name}
              </label>
            ))}
          </div>
        </>
      )}
      <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
        {t("digest.wishes")}
      </label>
      <textarea
        className="textarea"
        rows={3}
        placeholder={t("digest.wishesPlaceholder")}
        value={d.prompt}
        onChange={(e) => set({ prompt: e.target.value })}
      />
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("digest.hint")}
      </div>
      <span />
      <div className="row-btns">
        <button className={`btn ${confirm ? "danger" : "outline"}`} onClick={() => void remove()}>
          <Trash2 size={15} />
          {confirm ? t("digest.deleteSure") : t("int.delete")}
        </button>
        <span style={{ flex: 1 }} />
        <button
          className="btn outline"
          disabled={making.includes(d.id)}
          onClick={() => {
            useStore.getState().openDialog(null);
            useStore.getState().showDigest();
            void useStore.getState().makeDigest(d.id);
          }}
        >
          {making.includes(d.id) ? <Loader2 size={15} className="spin" /> : <RefreshCw size={15} />}
          {t("digest.now")}
        </button>
      </div>
    </div>
  );

  return (
    <div className="tpl-layout">
      <div className="tpl-list" ref={list}>
        {digests.map((x, i) => {
          const row = reorder("dg", x.id);
          return (
            <div
              key={x.id}
              className={`item ai-item ${x.id === sel ? "on" : ""} ${x.enabled ? "" : "dim"} ${row.className}`}
              data-drop={row.drop}
              onPointerDown={row.onPointerDown}
              onClick={() => {
                setSel(x.id);
                setConfirm(false);
              }}
              title={digests.length > 1 ? t("digest.dragHint") : undefined}
            >
              {digests.length > 1 && <GripVertical size={14} className="grip" />}
              <span className="ai-item-name">
                {digests.length > 1 && <span className="dim">{i + 1}. </span>}
                {digestName(x, t)}
                <span className="item-sub">{scheduleText(x, lang, t)}</span>
              </span>
              {sameTimeAbove(x, digests, aiScope).length > 0 && <span className="warn-dot" />}
            </div>
          );
        })}
        <button className="btn outline" style={{ marginTop: 6 }} onClick={add}>
          <Plus size={15} />
          {t("digest.add")}
        </button>
        {digests.length > 1 && <div className="dim small-note">{t("digest.orderHint")}</div>}
      </div>
      {d ? (
        form(d)
      ) : (
        <div className="dim" style={{ alignSelf: "center", justifySelf: "center", textAlign: "center", maxWidth: 360 }}>
          {t("digest.noneYet")}
        </div>
      )}
    </div>
  );
}
