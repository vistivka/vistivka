import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  CalendarCheck,
  CalendarDays,
  CalendarRange,
  CalendarX,
  ChevronLeft,
  ChevronRight,
  Clock,
  Cloud,
  FileInput,
  FileOutput,
  Loader2,
  MapPin,
  Monitor,
  Plus,
  RefreshCw,
  Repeat,
  Settings2,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { api, isTauri } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type {
  Account,
  CalEvent,
  CalendarInfo,
  EventView,
  FoundBook,
  Invite,
  MessageFull,
  Occurrence,
} from "../lib/types";
import { shortTime } from "../lib/format";
import {
  addDays,
  addMonths,
  combine,
  dateStr,
  dayStart,
  firstWeekday,
  layoutDay,
  localZone,
  parseDate,
  readRule,
  sameDay,
  timeStr,
  wallStr,
  weekNumber,
  weekStart,
  writeRule,
  type Ends,
  type Repeat as RepeatKind,
} from "../lib/caltime";
import { ContextMenu, nextMenuKey, type MenuItem } from "./ContextMenu";
import { GroupHead, SourceChip, groupByMailbox, sourceNames } from "./SourceGroups";
import { DavProblem } from "./GoogleDav";
import { Node } from "./Sidebar";
import { localeOf } from "../i18n";

type ViewKind = "day" | "week" | "month" | "agenda";
const HOUR = 44;
const COLORS = ["#3b82f6", "#22c55e", "#f97316", "#a855f7", "#ef4444", "#14b8a6", "#eab308", "#ec4899"];
const REMINDERS = [-1, 0, 5, 10, 15, 30, 60, 120, 1440, 2880];
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const AGENDA_DAYS = 30;

function useCalName() {
  const t = useT();
  return (c: CalendarInfo | undefined) => (!c ? "" : c.id === "local" && !c.name ? t("cal.local") : c.name);
}

/**
 * Where a calendar is, the way its events name it: its mailbox's address with the calendar's own name beside it,
 * or this computer. Servers often call their calendars alike, so the name alone does not tell.
 */
function useCalSource() {
  const t = useT();
  const name = useCalName();
  const calendars = useStore((s) => s.calendars);
  const accounts = useStore((s) => s.accounts);
  const remote = useMemo(
    () =>
      new Map(
        sourceNames(
          calendars.filter((c) => c.url),
          accounts,
        ).map(([c, n]) => [c.id, n]),
      ),
    [calendars, accounts],
  );
  const locals = calendars.filter((c) => !c.url).length;
  return (c: CalendarInfo | undefined): string => {
    if (!c) return "";
    if (!c.url) return locals > 1 ? `${t("ct.local")} · ${name(c)}` : t("ct.local");
    const who = remote.get(c.id) ?? c.user;
    return c.name && !who.endsWith(c.name) ? `${who} · ${c.name}` : who;
  };
}

/** What the left column shows: every calendar, this computer's, or one mailbox's ("g:" and its group's key). */
type CalScope = string;
const SCOPE_KEY = "vistivka.cal.scope";

/** The calendars a scope stands for; null for all of them (also when its mailbox is gone). */
function scopeCalendars(scope: CalScope, calendars: CalendarInfo[], accounts: Account[]): Set<string> | null {
  if (scope === "local") return new Set(calendars.filter((c) => !c.url).map((c) => c.id));
  const g = scope.startsWith("g:") ? groupByMailbox(calendars, accounts).find((x) => `g:${x.key}` === scope) : null;
  return g ? new Set(g.items.map((c) => c.id)) : null;
}

const tint = (color: string) => ({
  background: `color-mix(in srgb, ${color} 22%, var(--bg-list))`,
  borderLeft: `3px solid ${color}`,
});

/** A new event's blank. */
function blank(start: Date, allDay: boolean, cal: string): EventView {
  const end = allDay ? addDays(start, 1) : new Date(start.getTime() + 3_600_000);
  return {
    id: "",
    cal,
    uid: "",
    summary: "",
    location: "",
    description: "",
    url: "",
    allDay,
    start: allDay ? dateStr(start) : wallStr(start),
    end: allDay ? dateStr(end) : wallStr(end),
    tz: allDay ? "" : localZone(),
    rrule: "",
    exdates: [],
    moved: [],
    alarms: allDay ? [] : [15],
    status: "",
    organizer: null,
    attendees: [],
    sequence: 0,
    updated: 0,
    href: "",
    etag: "",
    ics: "",
    dirty: false,
    startMs: start.getTime(),
    endMs: end.getTime(),
  };
}

/** The calendar: calendars and a small month on the left, the chosen view on the right. */
export function CalendarPane({ side }: { side: HTMLDivElement | null }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const calendars = useStore((s) => s.calendars);
  const tick = useStore((s) => s.calTick);
  const focusDate = useStore((s) => s.calDate);
  const openAsked = useStore((s) => s.calOpen);
  const request = useStore((s) => s.createRequest);
  const [view, setView] = useState<ViewKind>(
    () => (localStorage.getItem("vistivka.cal.view") as ViewKind | null) ?? "week",
  );
  const [anchor, setAnchor] = useState(() => dayStart(focusDate ?? Date.now()));
  const [occ, setOcc] = useState<Occurrence[]>([]);
  const [editing, setEditing] = useState<{ event: EventView; of: string } | null>(null);
  /** The add dialog, with the mailbox it is for ("" for none chosen); null while closed. */
  const [addCal, setAddCal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const first = useMemo(firstWeekday, []);
  const accounts = useStore((s) => s.accounts);
  const [scope, setScope] = useState<CalScope>(() => localStorage.getItem(SCOPE_KEY) ?? "all");
  useEffect(() => localStorage.setItem(SCOPE_KEY, scope), [scope]);
  const inScope = useMemo(() => scopeCalendars(scope, calendars, accounts), [scope, calendars, accounts]);

  useEffect(() => {
    if (focusDate != null) setAnchor(dayStart(focusDate));
  }, [focusDate]);
  useEffect(() => localStorage.setItem("vistivka.cal.view", view), [view]);

  const [from, to] = useMemo(() => {
    switch (view) {
      case "day":
        return [anchor, addDays(anchor, 1)];
      case "week": {
        const s = weekStart(anchor, first);
        return [s, addDays(s, 7)];
      }
      case "month": {
        const s = weekStart(new Date(anchor.getFullYear(), anchor.getMonth(), 1), first);
        return [s, addDays(s, 42)];
      }
      default:
        return [anchor, addDays(anchor, AGENDA_DAYS)];
    }
  }, [view, anchor, first]);

  useEffect(() => {
    let live = true;
    api
      .calendarRange(from.getTime(), to.getTime())
      .then((o) => live && setOcc(o))
      .catch((e) => useStore.getState().showToast(message(e), "error"));
    return () => {
      live = false;
    };
  }, [from, to, tick]);

  const colorOf = (cal: string) => calendars.find((c) => c.id === cal)?.color || COLORS[0];
  const shown = inScope ? occ.filter((o) => inScope.has(o.cal)) : occ;
  const writable = calendars.filter((c) => !c.readOnly && !c.hidden);
  // A new event goes to the calendar being looked at.
  const defaultCal = (writable.find((c) => !inScope || inScope.has(c.id)) ?? writable[0])?.id ?? "local";

  const step = (n: number) =>
    setAnchor(
      view === "day"
        ? addDays(anchor, n)
        : view === "week"
          ? addDays(anchor, 7 * n)
          : view === "month"
            ? addMonths(anchor, n)
            : addDays(anchor, AGENDA_DAYS * n),
    );

  const title = useMemo(() => {
    if (view === "month")
      return cap(new Intl.DateTimeFormat(localeOf(lang), { month: "long", year: "numeric" }).format(anchor));
    if (view === "day")
      return cap(
        new Intl.DateTimeFormat(localeOf(lang), {
          weekday: "long",
          day: "numeric",
          month: "long",
          year: "numeric",
        }).format(anchor),
      );
    const f = new Intl.DateTimeFormat(localeOf(lang), { day: "numeric", month: "long", year: "numeric" });
    return f.formatRange(from, addDays(to, -1));
  }, [view, anchor, from, to, lang]);

  const openOcc = async (o: Occurrence) => {
    try {
      setEditing({ event: await api.eventGet(o.id), of: o.of });
    } catch (e) {
      useStore.getState().showToast(message(e), "error");
    }
  };
  // An event the search found: opened once the pane is there.
  useEffect(() => {
    if (!openAsked) return;
    useStore.setState({ calOpen: null });
    void openOcc({ id: openAsked.id, of: openAsked.of } as Occurrence);
  }, [openAsked]);
  const newAt = (start: Date, allDay = false) => setEditing({ event: blank(start, allDay, defaultCal), of: "" });

  // "New event" in the title bar; the pane may have just opened for it.
  useEffect(() => {
    if (request !== "event") return;
    useStore.setState({ createRequest: null });
    setEditing({ event: blank(nextSlot(anchor), false, defaultCal), of: "" });
  }, [request, anchor, defaultCal]);

  const st = useStore.getState();
  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      const m = message(e);
      st.showToast(m === "no-events" ? t("cal.noEvents") : m, "error");
    } finally {
      setBusy(false);
    }
  };
  const importIcs = () =>
    run(async () => {
      const r = await api.calendarImport(defaultCal);
      if (r) st.showToast(t("cal.imported", { added: r.added, updated: r.updated }));
    });
  const exportIcs = () =>
    run(async () => {
      const n = await api.calendarExport(null);
      if (n != null) st.showToast(t("cal.exported", { n }));
    });
  const syncAll = () =>
    run(async () => {
      useStore.setState({ calendars: await api.calendarSync(null) });
    });

  return (
    <div className="cal-pane">
      {/* The small month and the calendars go in the left column, under the sections. */}
      {side &&
        createPortal(
          <>
            <MiniMonth anchor={anchor} first={first} from={from} to={to} onPick={(d) => setAnchor(d)} />
            <CalList
              busy={busy}
              scope={inScope ? scope : "all"}
              onScope={setScope}
              onSync={() => void syncAll()}
              onAdd={(account = "") => setAddCal(account)}
            />
          </>,
          side,
        )}
      <div className="cal-main">
        <div className="cal-head">
          <button className="btn outline" onClick={() => setAnchor(dayStart(Date.now()))}>
            {t("cal.today")}
          </button>
          <button className="btn icon" title={t("cal.prev")} onClick={() => step(-1)}>
            <ChevronLeft size={17} />
          </button>
          <button className="btn icon" title={t("cal.next")} onClick={() => step(1)}>
            <ChevronRight size={17} />
          </button>
          <span className="cal-title">{title}</span>
          <div className="seg">
            {(
              [
                ["day", "cal.day"],
                ["week", "cal.week"],
                ["month", "cal.month"],
                ["agenda", "cal.agenda"],
              ] as const
            ).map(([v, k]) => (
              <button key={v} className={`btn ${view === v ? "active" : ""}`} onClick={() => setView(v)}>
                {t(k)}
              </button>
            ))}
          </div>
          <button className="btn icon" title={t("cal.import")} disabled={busy} onClick={() => void importIcs()}>
            <FileInput size={16} />
          </button>
          <button className="btn icon" title={t("cal.export")} disabled={busy} onClick={() => void exportIcs()}>
            <FileOutput size={16} />
          </button>
        </div>
        {view === "month" ? (
          <MonthView
            anchor={anchor}
            from={from}
            occ={shown}
            colorOf={colorOf}
            onOpen={(o) => void openOcc(o)}
            onDay={(d) => {
              setAnchor(d);
              setView("day");
            }}
            onNew={(d) => newAt(nextSlot(d))}
          />
        ) : view === "agenda" ? (
          <AgendaView from={from} days={AGENDA_DAYS} occ={shown} colorOf={colorOf} onOpen={(o) => void openOcc(o)} />
        ) : (
          <TimeGrid
            days={view === "day" ? [anchor] : Array.from({ length: 7 }, (_, i) => addDays(from, i))}
            occ={shown}
            colorOf={colorOf}
            onOpen={(o) => void openOcc(o)}
            onNew={newAt}
            onDay={(d) => {
              setAnchor(d);
              setView("day");
            }}
          />
        )}
      </div>
      {editing && (
        <EventDialog
          key={editing.event.id || "new"}
          event={editing.event}
          of={editing.of}
          onClose={() => setEditing(null)}
        />
      )}
      {addCal != null && <AddCalendarDialog initial={addCal} onClose={() => setAddCal(null)} />}
    </div>
  );
}

/** 9:00 on another day; on today, the next whole hour. */
function nextSlot(day: Date): Date {
  const now = new Date();
  if (sameDay(day, now)) {
    const d = new Date(now);
    d.setMinutes(0, 0, 0);
    d.setHours(d.getHours() + 1);
    return d;
  }
  return new Date(day.getFullYear(), day.getMonth(), day.getDate(), 9);
}

function MiniMonth({
  anchor,
  first,
  from,
  to,
  onPick,
}: {
  anchor: Date;
  first: number;
  from: Date;
  to: Date;
  onPick: (d: Date) => void;
}) {
  const lang = useStore((s) => s.lang);
  const [month, setMonth] = useState(() => new Date(anchor.getFullYear(), anchor.getMonth(), 1));
  useEffect(() => setMonth(new Date(anchor.getFullYear(), anchor.getMonth(), 1)), [anchor]);
  const start = weekStart(month, first);
  const today = new Date();
  const days = Array.from({ length: 42 }, (_, i) => addDays(start, i));
  const names = Array.from({ length: 7 }, (_, i) =>
    new Intl.DateTimeFormat(localeOf(lang), { weekday: "narrow" }).format(addDays(start, i)),
  );
  return (
    <div className="mini-month">
      <div className="mini-head">
        <span>{cap(new Intl.DateTimeFormat(localeOf(lang), { month: "long", year: "numeric" }).format(month))}</span>
        <button className="btn icon" onClick={() => setMonth(addMonths(month, -1))}>
          <ChevronLeft size={14} />
        </button>
        <button className="btn icon" onClick={() => setMonth(addMonths(month, 1))}>
          <ChevronRight size={14} />
        </button>
      </div>
      <div className="mini-grid">
        {names.map((n, i) => (
          <span key={i} className="mini-dow">
            {n}
          </span>
        ))}
        {days.map((d) => (
          <button
            key={d.getTime()}
            className={[
              "mini-day",
              d.getMonth() !== month.getMonth() ? "other" : "",
              sameDay(d, today) ? "today" : "",
              d >= from && d < to ? "inview" : "",
            ].join(" ")}
            onClick={() => onPick(d)}
          >
            {d.getDate()}
          </button>
        ))}
      </div>
    </div>
  );
}

function CalList({
  busy,
  scope,
  onScope,
  onSync,
  onAdd,
}: {
  busy: boolean;
  scope: CalScope;
  onScope: (s: CalScope) => void;
  onSync: () => void;
  onAdd: (account?: string) => void;
}) {
  const t = useT();
  const name = useCalName();
  const calendars = useStore((s) => s.calendars);
  const accounts = useStore((s) => s.accounts);
  // Lists start closed: a click shows a mailbox's calendars, the arrow opens their list.
  const opened = useStore((s) => s.collapsed);
  const toggle = (key: string) => useStore.getState().toggleCollapsed(key);
  const [open, setOpen] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; items: MenuItem[]; key: number } | null>(null);
  const connectMenu = (e: React.MouseEvent, label: string, account: string) => {
    e.preventDefault();
    setMenu({
      x: e.clientX,
      y: e.clientY,
      key: nextMenuKey(),
      items: [{ icon: <Cloud size={15} />, label, action: () => onAdd(account) }],
    });
  };
  const save = async (c: CalendarInfo) => {
    try {
      useStore.setState({ calendars: await api.calendarSet(c) });
    } catch (e) {
      useStore.getState().showToast(message(e), "error");
    }
  };
  const remote = calendars.some((c) => c.url);
  const local = calendars.filter((c) => !c.url);
  // A calendar's line under its mailbox: the tick shows or hides it everywhere.
  const row = (c: CalendarInfo) => (
    <div key={c.id}>
      <div className="cal-item" style={{ paddingLeft: 30 }}>
        <label className="check" title={c.url || undefined}>
          <input
            type="checkbox"
            checked={!c.hidden}
            style={{ accentColor: c.color }}
            onChange={(e) => void save({ ...c, hidden: !e.target.checked })}
          />
          <span className="cal-name">{name(c)}</span>
        </label>
        {c.error && (
          <span title={c.error}>
            <AlertTriangle size={13} className="err-text" />
          </span>
        )}
        <button className="btn icon" title={t("ct.edit")} onClick={() => setOpen(open === c.id ? null : c.id)}>
          <Settings2 size={13} />
        </button>
      </div>
      {open === c.id && <CalSettings cal={c} onSave={save} onClose={() => setOpen(null)} />}
    </div>
  );
  return (
    <div className="cal-list">
      <div className="cal-list-head">
        <span>{t("cal.calendars")}</span>
        {remote && (
          <button className="btn icon" title={t("cal.syncNow")} disabled={busy} onClick={onSync}>
            <RefreshCw size={14} className={busy ? "spin" : ""} />
          </button>
        )}
      </div>
      <Node
        icon={CalendarRange}
        label={t("cal.all")}
        active={scope === "all"}
        onClick={() => onScope("all")}
        onContextMenu={(e) => connectMenu(e, t("cal.addAny"), "")}
      />
      <Node
        icon={Monitor}
        label={t("ct.local")}
        active={scope === "local"}
        chevron={{ open: !!opened["calOpen:local"], toggle: () => toggle("calOpen:local") }}
        onClick={() => onScope("local")}
      />
      {opened["calOpen:local"] && local.map(row)}
      {groupByMailbox(calendars, accounts).map((g) => {
        const key = `calOpen:${g.key}`;
        return (
          <div key={g.key}>
            <GroupHead
              group={g}
              open={!!opened[key]}
              onToggle={() => toggle(key)}
              active={scope === `g:${g.key}`}
              onPick={() => onScope(`g:${g.key}`)}
              emptyHint={t("cal.noneHere")}
              onAdd={() => onAdd(g.account?.id)}
              addTitle={t("cal.addCal")}
              onContextMenu={(e) => connectMenu(e, g.account ? t("cal.addFor") : t("cal.addAny"), g.account?.id ?? "")}
            />
            {opened[key] && g.items.map(row)}
          </div>
        );
      })}
      {menu && <ContextMenu key={menu.key} x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />}
    </div>
  );
}

function CalSettings({
  cal,
  onSave,
  onClose,
}: {
  cal: CalendarInfo;
  onSave: (c: CalendarInfo) => Promise<void>;
  onClose: () => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const [name, setName] = useState(cal.name);
  const [confirm, setConfirm] = useState(false);
  return (
    <div className="cal-settings">
      {cal.id !== "local" && (
        <input
          className="input"
          value={name}
          placeholder={t("cal.rename")}
          onChange={(e) => setName(e.target.value)}
          onBlur={() => name !== cal.name && void onSave({ ...cal, name })}
        />
      )}
      <div className="cal-swatches">
        {COLORS.map((c) => (
          <button
            key={c}
            className={`swatch ${c === cal.color ? "on" : ""}`}
            style={{ background: c }}
            title={t("cal.color")}
            onClick={() => void onSave({ ...cal, name, color: c })}
          />
        ))}
      </div>
      {cal.url && (
        <div className="hint" title={cal.error ?? cal.url}>
          {cal.error ? (
            <span className="err-text">{cal.error}</span>
          ) : cal.synced ? (
            t("ct.synced", { when: shortTime(cal.synced, lang) })
          ) : (
            t("ct.syncing")
          )}
          {cal.readOnly && ` · ${t("cal.readOnly")}`}
        </div>
      )}
      {cal.url &&
        (confirm ? (
          <>
            <div className="hint">{t("cal.removeSure")}</div>
            <button
              className="btn danger small"
              onClick={() =>
                void api.caldavRemove(cal.id).then(async () => {
                  await useStore.getState().loadCalendars();
                  onClose();
                })
              }
            >
              <Trash2 size={13} />
              {t("cal.remove")}
            </button>
          </>
        ) : (
          <button className="btn outline small" onClick={() => setConfirm(true)}>
            <Trash2 size={13} />
            {t("cal.remove")}
          </button>
        ))}
    </div>
  );
}

function fmtTime(ms: number, lang: string) {
  return new Intl.DateTimeFormat(localeOf(lang), { hour: "2-digit", minute: "2-digit" }).format(ms);
}

function Chip({
  o,
  color,
  onOpen,
  showTime,
}: {
  o: Occurrence;
  color: string;
  onOpen: (o: Occurrence) => void;
  showTime?: boolean;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const source = useCalSource();
  const cal = useStore((s) => s.calendars.find((c) => c.id === o.cal));
  return (
    <div
      className={`cal-chip ${o.allDay ? "all" : ""}`}
      style={o.allDay ? tint(color) : undefined}
      title={`${o.summary || t("cal.noTitle")}\n${source(cal)}`}
      onClick={(e) => {
        e.stopPropagation();
        onOpen(o);
      }}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      {!o.allDay && <span className="dot" style={{ background: color }} />}
      {showTime && !o.allDay && <span className="time">{fmtTime(o.start, lang)}</span>}
      <span className="sum">{o.summary || t("cal.noTitle")}</span>
    </div>
  );
}

function MonthView({
  anchor,
  from,
  occ,
  colorOf,
  onOpen,
  onDay,
  onNew,
}: {
  anchor: Date;
  from: Date;
  occ: Occurrence[];
  colorOf: (cal: string) => string;
  onOpen: (o: Occurrence) => void;
  onDay: (d: Date) => void;
  onNew: (d: Date) => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const today = new Date();
  const days = Array.from({ length: 42 }, (_, i) => addDays(from, i));
  const names = Array.from({ length: 7 }, (_, i) =>
    cap(new Intl.DateTimeFormat(localeOf(lang), { weekday: "short" }).format(addDays(from, i))),
  );
  const ref = useRef<HTMLDivElement>(null);
  const [fit, setFit] = useState(3);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const cell = el.querySelector(".month-cell") as HTMLElement | null;
      if (cell) setFit(Math.max(1, Math.floor((cell.clientHeight - 24) / 20)));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return (
    <div className="month-view" ref={ref}>
      <div className="month-dows">
        {names.map((n) => (
          <span key={n}>{n}</span>
        ))}
      </div>
      <div className="month-grid">
        {days.map((d) => {
          const d1 = addDays(d, 1).getTime();
          const here = occ.filter((o) => o.start < d1 && (o.end > d.getTime() || o.start >= d.getTime()));
          const shown = here.length > fit ? here.slice(0, fit - 1) : here;
          return (
            <div
              key={d.getTime()}
              className={`month-cell ${d.getMonth() !== anchor.getMonth() ? "other" : ""} ${sameDay(d, today) ? "today" : ""}`}
              onDoubleClick={() => onNew(d)}
            >
              <button className="month-day" onClick={() => onDay(d)}>
                {d.getDate() === 1
                  ? new Intl.DateTimeFormat(localeOf(lang), { day: "numeric", month: "short" }).format(d)
                  : d.getDate()}
              </button>
              {shown.map((o) => (
                <Chip key={o.id + o.of} o={o} color={colorOf(o.cal)} onOpen={onOpen} showTime />
              ))}
              {here.length > shown.length && (
                <button className="month-more" onClick={() => onDay(d)}>
                  {t("cal.more", { n: here.length - shown.length })}
                </button>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function TimeGrid({
  days,
  occ,
  colorOf,
  onOpen,
  onNew,
  onDay,
}: {
  days: Date[];
  occ: Occurrence[];
  colorOf: (cal: string) => string;
  onOpen: (o: Occurrence) => void;
  onNew: (start: Date, allDay?: boolean) => void;
  onDay: (d: Date) => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const source = useCalSource();
  const calendars = useStore((s) => s.calendars);
  const scroller = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(id);
  }, []);
  useEffect(() => {
    // The working day in sight: from an hour before now, or from 7:30.
    const h = new Date().getHours();
    if (scroller.current) scroller.current.scrollTop = Math.max(0, Math.min(h - 1, 7.5) * HOUR);
  }, []);
  const hours = Array.from({ length: 24 }, (_, h) => h);
  const allDay = (d: Date) => {
    const d0 = d.getTime();
    const d1 = addDays(d, 1).getTime();
    return occ.filter((o) => (o.allDay || o.end - o.start >= 86_400_000) && o.start < d1 && o.end > d0);
  };
  const timed = (d: Date) => {
    const d0 = d.getTime();
    const d1 = addDays(d, 1).getTime();
    return occ.filter(
      (o) => !o.allDay && o.end - o.start < 86_400_000 && o.start < d1 && (o.end > d0 || o.start >= d0),
    );
  };
  const anyAllDay = days.some((d) => allDay(d).length > 0);
  const today = new Date(now);
  return (
    <div className="time-grid">
      <div className="tg-head">
        <div className="tg-gutter">
          {days.length > 1 && (
            <span className="dim">
              {t("cal.weekNo")} {weekNumber(days[0])}
            </span>
          )}
        </div>
        {days.map((d) => (
          <button key={d.getTime()} className={`tg-day ${sameDay(d, today) ? "today" : ""}`} onClick={() => onDay(d)}>
            <span className="dow">{cap(new Intl.DateTimeFormat(localeOf(lang), { weekday: "short" }).format(d))}</span>
            <span className="num">{d.getDate()}</span>
          </button>
        ))}
      </div>
      <div className={`tg-allday ${anyAllDay ? "" : "bare"}`}>
        <div className="tg-gutter">{anyAllDay && <span className="dim">{t("cal.allDay")}</span>}</div>
        {days.map((d) => (
          <div key={d.getTime()} className="tg-allcell" onDoubleClick={() => onNew(d, true)}>
            {allDay(d).map((o) => (
              <Chip key={o.id + o.of} o={{ ...o, allDay: true }} color={colorOf(o.cal)} onOpen={onOpen} />
            ))}
          </div>
        ))}
      </div>
      <div className="tg-scroll" ref={scroller}>
        <div className="tg-body" style={{ height: 24 * HOUR }}>
          <div className="tg-gutter">
            {hours.map((h) => (
              <span key={h} className="tg-hour" style={{ top: h * HOUR }}>
                {h > 0 && fmtTime(new Date(2000, 0, 1, h).getTime(), lang)}
              </span>
            ))}
          </div>
          {days.map((d) => (
            <div
              key={d.getTime()}
              className="tg-col"
              onClick={(e) => {
                const r = e.currentTarget.getBoundingClientRect();
                const minutes = Math.floor(((e.clientY - r.top) / HOUR) * 2) * 30;
                onNew(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 0, minutes));
              }}
            >
              {hours.map((h) => (
                <div key={h} className="tg-line" style={{ top: h * HOUR }} />
              ))}
              {layoutDay(timed(d), d).map((p) => {
                const o = p.item;
                const color = colorOf(o.cal);
                const height = ((p.to - p.from) / 60) * HOUR;
                return (
                  <div
                    key={o.id + o.of}
                    className={`tg-event ${height < 36 ? "short" : ""}`}
                    style={{
                      top: (p.from / 60) * HOUR,
                      height: height - 2,
                      left: `calc(${(p.col / p.cols) * 100}% + 1px)`,
                      width: `calc(${100 / p.cols}% - 3px)`,
                      ...tint(color),
                    }}
                    title={`${fmtTime(o.start, lang)}–${fmtTime(o.end, lang)} ${o.summary}${o.location ? `\n${o.location}` : ""}\n${source(calendars.find((c) => c.id === o.cal))}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpen(o);
                    }}
                  >
                    <div className="sum">
                      {o.repeats && <Repeat size={10} />} {o.summary || t("cal.noTitle")}
                    </div>
                    {height > 30 && (
                      <div className="when">
                        {fmtTime(o.start, lang)}–{fmtTime(o.end, lang)}
                        {o.location && ` · ${o.location}`}
                      </div>
                    )}
                  </div>
                );
              })}
              {sameDay(d, today) && (
                <div className="tg-now" style={{ top: ((today.getHours() * 60 + today.getMinutes()) / 60) * HOUR }} />
              )}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

function AgendaView({
  from,
  days,
  occ,
  colorOf,
  onOpen,
}: {
  from: Date;
  days: number;
  occ: Occurrence[];
  colorOf: (cal: string) => string;
  onOpen: (o: Occurrence) => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const source = useCalSource();
  const calendars = useStore((s) => s.calendars);
  const groups: [Date, Occurrence[]][] = [];
  for (let i = 0; i < days; i++) {
    const d = addDays(from, i);
    const d1 = addDays(d, 1).getTime();
    const here = occ.filter((o) => o.start < d1 && (o.end > d.getTime() || o.start >= d.getTime()));
    if (here.length) groups.push([d, here]);
  }
  const today = new Date();
  return (
    <div className="agenda scroll">
      {groups.length === 0 && <div className="empty">{t("cal.empty")}</div>}
      {groups.map(([d, list]) => (
        <div key={d.getTime()} className="agenda-day">
          <div className={`agenda-date ${sameDay(d, today) ? "today" : ""}`}>
            {cap(new Intl.DateTimeFormat(localeOf(lang), { weekday: "long", day: "numeric", month: "long" }).format(d))}
          </div>
          <div className="agenda-list">
            {list.map((o) => (
              <div key={o.id + o.of} className="agenda-item" onClick={() => onOpen(o)}>
                <span className="dot" style={{ background: colorOf(o.cal) }} />
                <span className="time">
                  {o.allDay || o.end - o.start >= 86_400_000
                    ? t("cal.allDay")
                    : `${fmtTime(o.start, lang)} – ${fmtTime(o.end, lang)}`}
                </span>
                <span className="sum">
                  {o.summary || t("cal.noTitle")}
                  {o.repeats && <Repeat size={11} className="dim" />}
                </span>
                {o.location && (
                  <span className="loc">
                    <MapPin size={12} /> {o.location}
                  </span>
                )}
                <span className="agenda-src">{source(calendars.find((c) => c.id === o.cal))}</span>
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

function reminderLabel(m: number, t: ReturnType<typeof useT>) {
  if (m < 0) return t("cal.remNone");
  if (m === 0) return t("cal.remAt");
  if (m % 1440 === 0) return t("cal.remDay", { n: m / 1440 });
  if (m % 60 === 0) return t("cal.remHour", { n: m / 60 });
  return t("cal.remMin", { n: m });
}

function EventDialog({ event: orig, of, onClose }: { event: EventView; of: string; onClose: () => void }) {
  const t = useT();
  const source = useCalSource();
  const calendars = useStore((s) => s.calendars);
  const isNew = !orig.id;
  const cal0 = calendars.find((c) => c.id === orig.cal);
  const readOnly = !!cal0?.readOnly;
  const startD = orig.allDay ? parseDate(orig.start) : new Date(orig.startMs ?? Date.now());
  const endD = orig.allDay ? addDays(parseDate(orig.end), -1) : new Date(orig.endMs ?? startD.getTime() + 3_600_000);
  const rule0 = readRule(orig.rrule, startD);
  const [summary, setSummary] = useState(orig.summary);
  const [cal, setCal] = useState(orig.cal);
  const [allDay, setAllDay] = useState(orig.allDay);
  const [sDate, setSDate] = useState(dateStr(startD));
  const [sTime, setSTime] = useState(orig.allDay ? "09:00" : timeStr(startD));
  const [eDate, setEDate] = useState(dateStr(endD < startD ? startD : endD));
  const [eTime, setETime] = useState(orig.allDay ? "10:00" : timeStr(endD));
  const [repeat, setRepeat] = useState<RepeatKind>(rule0.repeat);
  const [ends, setEnds] = useState<Ends>(rule0.ends);
  const [reminder, setReminder] = useState(orig.alarms[0] ?? -1);
  const [location, setLocation] = useState(orig.location);
  const [description, setDescription] = useState(orig.description);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const zone = localZone();
  const otherZone = !orig.allDay && orig.tz && orig.tz !== zone && !isNew;

  // Moving the start moves the end with it.
  const moveStart = (date: string, time: string) => {
    if (allDay) {
      const len = parseDate(eDate).getTime() - parseDate(sDate).getTime();
      setEDate(dateStr(new Date(parseDate(date).getTime() + Math.max(0, len))));
    } else {
      const len = combine(eDate, eTime).getTime() - combine(sDate, sTime).getTime();
      const e = new Date(combine(date, time).getTime() + Math.max(0, len));
      setEDate(dateStr(e));
      setETime(timeStr(e));
    }
    setSDate(date);
    setSTime(time);
  };

  const save = async () => {
    setError("");
    let start: string, end: string, tz: string;
    if (allDay) {
      if (eDate < sDate) return setError(t("cal.badTime"));
      start = sDate;
      end = dateStr(addDays(parseDate(eDate), 1));
      tz = "";
    } else {
      const s = combine(sDate, sTime);
      const e = combine(eDate, eTime);
      if (e < s) return setError(t("cal.badTime"));
      if (!isNew && !orig.allDay && s.getTime() === orig.startMs && e.getTime() === orig.endMs) {
        [start, end, tz] = [orig.start, orig.end, orig.tz];
      } else {
        [start, end, tz] = [wallStr(s), wallStr(e), zone];
      }
    }
    const sameRule =
      repeat === rule0.repeat && JSON.stringify(ends) === JSON.stringify(rule0.ends) && allDay === orig.allDay;
    const rrule = repeat === "custom" || sameRule ? orig.rrule : writeRule(repeat, ends, allDay);
    const alarms = reminder === (orig.alarms[0] ?? -1) ? orig.alarms : reminder < 0 ? [] : [reminder];
    const { startMs: _s, endMs: _e, ...rest } = orig;
    const event: CalEvent = {
      ...rest,
      summary,
      cal,
      allDay,
      start,
      end,
      tz,
      rrule,
      alarms,
      location,
      description,
    };
    setBusy(true);
    try {
      await api.eventSave(event);
      onClose();
    } catch (e) {
      const m = message(e);
      setError(m === "bad-time" ? t("cal.badTime") : m === "read-only" ? t("cal.readOnly") : m);
    } finally {
      setBusy(false);
    }
  };
  const remove = async (only: boolean) => {
    setBusy(true);
    try {
      await api.eventDelete(orig.id, only ? of : null);
      onClose();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const choices = calendars.filter((c) => !c.readOnly || c.id === orig.cal);
  const calNow = calendars.find((c) => c.id === cal);
  const repeats: RepeatKind[] = ["none", "daily", "weekdays", "weekly", "monthly", "yearly"];
  if (rule0.repeat === "custom") repeats.push("custom");
  const reminders = REMINDERS.includes(reminder) ? REMINDERS : [...REMINDERS, reminder].sort((a, b) => a - b);
  const rKey: Record<RepeatKind, Parameters<typeof t>[0]> = {
    none: "cal.rNone",
    daily: "cal.rDaily",
    weekdays: "cal.rWeekdays",
    weekly: "cal.rWeekly",
    monthly: "cal.rMonthly",
    yearly: "cal.rYearly",
    custom: "cal.rCustom",
  };

  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        className="dialog small cal-dialog"
        style={{ width: 560 }}
        onKeyDown={(e) => e.key === "Escape" && onClose()}
      >
        <div className="dialog-head">
          <h3 style={{ display: "flex", alignItems: "center", gap: 8, flex: 1, minWidth: 0 }}>
            <CalendarDays size={16} />
            {t("cal.editTitle")}
            {calNow && (
              <SourceChip label={source(calNow)} color={calNow.color} local={!calNow.url} title={calNow.url} />
            )}
          </h3>
          <button className="btn icon" onClick={onClose}>
            <X size={17} />
          </button>
        </div>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            if (!readOnly) void save();
          }}
        >
          <fieldset disabled={readOnly || busy} className="cal-fields">
            <input
              className="input cal-summary"
              autoFocus
              placeholder={t("cal.title")}
              value={summary}
              onChange={(e) => setSummary(e.target.value)}
            />
            <div className="grid">
              <label className="k">{t("cal.starts")}</label>
              <div className="cal-when">
                <input
                  type="date"
                  className="input"
                  value={sDate}
                  required
                  onChange={(e) => e.target.value && moveStart(e.target.value, sTime)}
                />
                {!allDay && (
                  <input
                    type="time"
                    className="input"
                    value={sTime}
                    required
                    onChange={(e) => e.target.value && moveStart(sDate, e.target.value)}
                  />
                )}
                <label className="check">
                  <input type="checkbox" checked={allDay} onChange={(e) => setAllDay(e.target.checked)} />
                  {t("cal.allDay")}
                </label>
              </div>
              <label className="k">{t("cal.ends")}</label>
              <div className="cal-when">
                <input
                  type="date"
                  className="input"
                  value={eDate}
                  required
                  onChange={(e) => e.target.value && setEDate(e.target.value)}
                />
                {!allDay && (
                  <input
                    type="time"
                    className="input"
                    value={eTime}
                    required
                    onChange={(e) => e.target.value && setETime(e.target.value)}
                  />
                )}
              </div>
              {otherZone && (
                <>
                  <span />
                  <div className="hint">{t("cal.zone", { zone: orig.tz })}</div>
                </>
              )}
              <label className="k">{t("cal.repeat")}</label>
              <div className="cal-when">
                <select className="select" value={repeat} onChange={(e) => setRepeat(e.target.value as RepeatKind)}>
                  {repeats.map((r) => (
                    <option key={r} value={r}>
                      {t(rKey[r])}
                    </option>
                  ))}
                </select>
                {repeat !== "none" && repeat !== "custom" && (
                  <>
                    <select
                      className="select"
                      value={ends.kind}
                      onChange={(e) => {
                        const k = e.target.value;
                        setEnds(
                          k === "until"
                            ? { kind: "until", date: dateStr(addMonths(parseDate(sDate), 3)) }
                            : k === "count"
                              ? { kind: "count", n: 10 }
                              : { kind: "never" },
                        );
                      }}
                    >
                      <option value="never">{t("cal.uNever")}</option>
                      <option value="until">{t("cal.uOn")}</option>
                      <option value="count">{t("cal.uCount")}</option>
                    </select>
                    {ends.kind === "until" && (
                      <input
                        type="date"
                        className="input"
                        value={ends.date}
                        min={sDate}
                        onChange={(e) => e.target.value && setEnds({ kind: "until", date: e.target.value })}
                      />
                    )}
                    {ends.kind === "count" && (
                      <input
                        type="number"
                        className="input"
                        style={{ width: 80 }}
                        min={1}
                        max={999}
                        value={ends.n}
                        onChange={(e) => setEnds({ kind: "count", n: Number(e.target.value) || 1 })}
                      />
                    )}
                  </>
                )}
              </div>
              <label className="k">{t("cal.reminder")}</label>
              <select className="select" value={reminder} onChange={(e) => setReminder(Number(e.target.value))}>
                {reminders.map((m) => (
                  <option key={m} value={m}>
                    {reminderLabel(m, t)}
                  </option>
                ))}
              </select>
              <label className="k">{t("cal.calendar")}</label>
              <select className="select" value={cal} onChange={(e) => setCal(e.target.value)}>
                {choices.map((c) => (
                  <option key={c.id} value={c.id}>
                    {source(c)}
                    {c.readOnly ? ` (${t("cal.readOnly")})` : ""}
                  </option>
                ))}
              </select>
              <label className="k">{t("cal.location")}</label>
              <input className="input" value={location} onChange={(e) => setLocation(e.target.value)} />
            </div>
            <textarea
              className="input cal-notes"
              placeholder={t("cal.description")}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </fieldset>
          {(orig.organizer || orig.attendees.length > 0) && (
            <div className="cal-people">
              <Users size={14} />
              <div>
                {orig.organizer && (
                  <div>
                    {t("cal.organizer")}: <b>{orig.organizer.name || orig.organizer.email}</b>
                  </div>
                )}
                {orig.attendees.length > 0 && (
                  <div className="dim">
                    {orig.attendees
                      .map((a) => `${a.name || a.email}${a.status ? ` (${t(statusKey(a.status))})` : ""}`)
                      .join(", ")}
                  </div>
                )}
              </div>
            </div>
          )}
          {!isNew && orig.rrule && !readOnly && <div className="hint">{t("cal.editSeries")}</div>}
          {readOnly && <div className="hint">{t("cal.readOnly")}</div>}
          {error && <div className="hint err">{error}</div>}
          <div className="data-btns" style={{ justifyContent: "flex-end" }}>
            {!isNew &&
              !readOnly &&
              (confirm ? (
                orig.rrule && of ? (
                  <>
                    <span className="dim">{t("cal.delete")}:</span>
                    <button type="button" className="btn danger" onClick={() => void remove(true)}>
                      {t("cal.deleteOne")}
                    </button>
                    <button type="button" className="btn danger" onClick={() => void remove(false)}>
                      {t("cal.deleteAll")}
                    </button>
                  </>
                ) : (
                  <button type="button" className="btn danger" onClick={() => void remove(false)}>
                    {t("cal.deleteSure")}
                  </button>
                )
              ) : (
                <button type="button" className="btn outline" onClick={() => setConfirm(true)}>
                  <Trash2 size={14} />
                  {t("cal.delete")}
                </button>
              ))}
            <span style={{ flex: 1 }} />
            <button className="btn outline" type="button" onClick={onClose}>
              {t("cal.cancel")}
            </button>
            {!readOnly && (
              <button className="btn brand" type="submit" disabled={busy}>
                {busy && <Loader2 size={14} className="spin" />}
                {t("cal.save")}
              </button>
            )}
          </div>
        </form>
      </div>
    </div>
  );
}

const statusKey = (s: string) =>
  (["accepted", "declined", "tentative"].includes(s) ? `cal.st.${s}` : "cal.st.needs-action") as
    "cal.st.accepted" | "cal.st.declined" | "cal.st.tentative" | "cal.st.needs-action";

function AddCalendarDialog({ onClose, initial }: { onClose: () => void; initial: string }) {
  const t = useT();
  const accounts = useStore((s) => s.accounts);
  const [account, setAccount] = useState<string>(initial || accounts[0]?.id || "");
  const acc = accounts.find((a) => a.id === account);
  // A Google mailbox: its calendars come with its Google sign-in, no server or password to give.
  const google = acc?.oauth === "google";
  const [url, setUrl] = useState("");
  const [user, setUser] = useState(acc?.email ?? "");
  const [password, setPassword] = useState("");
  const [samePassword, setSamePassword] = useState(!!acc);
  const [found, setFound] = useState<FoundBook[] | null>(null);
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const usesAccount = !!acc && samePassword;

  const pickAccount = (id: string) => {
    setAccount(id);
    const a = accounts.find((x) => x.id === id);
    setUser(a?.email ?? "");
    setSamePassword(!!a);
    setFound(null);
  };
  const find = async () => {
    setBusy(true);
    setError("");
    try {
      const list = await api.caldavDiscover(url, user, usesAccount ? "" : password, usesAccount ? account : null);
      setFound(list);
      setChosen(list.filter((c) => !c.readOnly).map((c) => c.url));
      if (!list.length) setError(t("cal.noneFound"));
    } catch (e) {
      const m = message(e);
      setError(m === "no-url" ? t("ct.needUrl") : m);
    } finally {
      setBusy(false);
    }
  };
  const add = async () => {
    setBusy(true);
    setError("");
    try {
      for (const c of found!.filter((c) => chosen.includes(c.url))) {
        await api.caldavAdd(
          {
            id: "",
            name: c.name,
            color: c.color ?? "",
            hidden: false,
            url: c.url,
            user,
            account: usesAccount ? account : null,
            synced: null,
            error: null,
            readOnly: c.readOnly,
          },
          usesAccount ? "" : password,
        );
      }
      await useStore.getState().loadCalendars();
      onClose();
    } catch (e) {
      const m = message(e);
      setError(m === "already-added" ? t("ct.already") : m);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="overlay">
      <div className="dialog small" style={{ width: 520 }}>
        <div className="dialog-head">
          <h3 style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <Cloud size={16} />
            {t("cal.addCal")}
          </h3>
          <button className="btn icon" onClick={onClose}>
            <X size={17} />
          </button>
        </div>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            void (found ? add() : find());
          }}
        >
          <p className="dim" style={{ margin: 0 }}>
            {t("cal.addCalText")}
          </p>
          {!isTauri && <div className="hint">{t("cal.demoNote")}</div>}
          <div className="grid">
            <label className="k">{t("ct.account")}</label>
            <select className="select" value={account} onChange={(e) => pickAccount(e.target.value)}>
              {accounts.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.email}
                </option>
              ))}
              <option value="">{t("ct.otherServer")}</option>
            </select>
            {!google && (
              <>
                <label className="k">{t("ct.server")}</label>
                <input
                  className="input mono"
                  placeholder={acc ? t("ct.serverAuto") : "https://dav.example.com/"}
                  value={url}
                  onChange={(e) => {
                    setUrl(e.target.value);
                    setFound(null);
                  }}
                />
                <label className="k">{t("ct.user")}</label>
                <input
                  className="input"
                  value={user}
                  onChange={(e) => {
                    setUser(e.target.value);
                    setFound(null);
                  }}
                />
              </>
            )}
            {acc && !google && (
              <>
                <span />
                <label className="check">
                  <input type="checkbox" checked={samePassword} onChange={(e) => setSamePassword(e.target.checked)} />
                  {t("ct.samePassword")}
                </label>
              </>
            )}
            {!usesAccount && (
              <>
                <label className="k">{t("ct.password")}</label>
                <input
                  className="input"
                  type="password"
                  autoComplete="off"
                  value={password}
                  onChange={(e) => {
                    setPassword(e.target.value);
                    setFound(null);
                  }}
                />
              </>
            )}
          </div>
          {acc && <div className="hint">{google ? t("dav.googleCal") : t("ct.appPasswordHint")}</div>}
          {found && found.length > 0 && (
            <div className="ct-found">
              {found.map((c) => (
                <label className="check" key={c.url}>
                  <input
                    type="checkbox"
                    checked={chosen.includes(c.url)}
                    onChange={(e) =>
                      setChosen(e.target.checked ? [...chosen, c.url] : chosen.filter((u) => u !== c.url))
                    }
                  />
                  <span className="dot" style={{ background: c.color || COLORS[0] }} />
                  <b>{c.name}</b>
                  {c.readOnly && <span className="dim"> · {t("cal.readOnly")}</span>}
                  <span className="dim mono ct-url">{c.url}</span>
                </label>
              ))}
            </div>
          )}
          {error && (
            <DavProblem
              error={error}
              account={acc}
              kind="cal"
              onRetry={() => {
                setError("");
                void find();
              }}
            />
          )}
          <div className="data-btns" style={{ justifyContent: "flex-end" }}>
            <button className="btn outline" type="button" onClick={onClose}>
              {t("ct.cancel")}
            </button>
            {found && found.length > 0 ? (
              <button className="btn brand" type="submit" disabled={busy || !chosen.length}>
                {busy && <Loader2 size={14} className="spin" />}
                {t("ct.addChosen", { n: chosen.length })}
              </button>
            ) : (
              <button className="btn brand" type="submit" disabled={busy || !user.trim()}>
                {busy && <Loader2 size={14} className="spin" />}
                {t("cal.find")}
              </button>
            )}
          </div>
        </form>
      </div>
    </div>
  );
}

// ---- an invitation in a letter --------------------------------------------------------------

function whenText(inv: Invite, lang: string, t: ReturnType<typeof useT>): string {
  const e = inv.event;
  if (e.allDay) {
    const s = parseDate(e.start);
    const last = addDays(parseDate(e.end), -1);
    const f = new Intl.DateTimeFormat(localeOf(lang), {
      weekday: "short",
      day: "numeric",
      month: "long",
      year: "numeric",
    });
    return `${last > s ? f.formatRange(s, last) : f.format(s)} · ${t("cal.allDay")}`;
  }
  if (inv.startMs == null) return "";
  const f = new Intl.DateTimeFormat(localeOf(lang), {
    weekday: "short",
    day: "numeric",
    month: "long",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
  return inv.endMs != null && inv.endMs > inv.startMs ? f.formatRange(inv.startMs, inv.endMs) : f.format(inv.startMs);
}

/** The card above a letter with an invitation: when, where, who, and the answers. */
export function InviteCard({ m }: { m: MessageFull }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const calendars = useStore((s) => s.calendars);
  const tick = useStore((s) => s.calTick);
  const source = useCalSource();
  const [inv, setInv] = useState<Invite | null>(null);
  const [cal, setCal] = useState("");
  const [reply, setReply] = useState(true);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    api
      .inviteGet(m.id)
      .then((i) => live && setInv(i))
      .catch(() => live && setInv(null));
    return () => {
      live = false;
    };
  }, [m.id, tick]);

  const writable = calendars.filter((c) => !c.readOnly);
  const target = cal || inv?.saved?.cal || writable.find((c) => !c.hidden)?.id || "local";
  if (!inv) return null;
  const e = inv.event;
  const method = inv.method || "PUBLISH";
  const canAnswer = method === "REQUEST" && !!e.organizer && !!inv.me;
  const answer = async (status: string) => {
    setBusy(true);
    const st = useStore.getState();
    try {
      await api.inviteAnswer(m.id, status, target, canAnswer && reply && status !== "remove");
      st.showToast(
        status === "remove" || (status === "declined" && !canAnswer)
          ? t("cal.removed")
          : canAnswer && reply
            ? t("cal.answered")
            : t("cal.added"),
        "info",
        inv.startMs != null && status !== "remove" && status !== "declined"
          ? { label: t("cal.open"), run: () => st.openCalendar(inv.startMs) }
          : undefined,
      );
      setInv(await api.inviteGet(m.id));
    } catch (err) {
      st.showToast(message(err), "error");
    } finally {
      setBusy(false);
    }
  };
  const Icon = method === "CANCEL" ? CalendarX : method === "REPLY" ? CalendarCheck : CalendarDays;
  const heading =
    method === "CANCEL"
      ? t("cal.inviteCancel")
      : method === "REPLY"
        ? t("cal.inviteReply")
        : method === "REQUEST"
          ? t("cal.invite")
          : t("cal.inviteFile");
  const replier = method === "REPLY" ? e.attendees[0] : null;
  // My answer so far: in the copy in the calendar (the letter has the question only).
  const meNow = inv.me
    ? inv.saved?.attendees.find((a) => a.email.toLowerCase() === inv.me!.email.toLowerCase())
    : undefined;
  const mine = meNow?.status && meNow.status !== "needs-action" ? meNow.status : "";
  return (
    <div className={`invite-card ${method === "CANCEL" ? "cancel" : ""}`}>
      <div className="invite-icon">
        <Icon size={22} />
      </div>
      <div className="invite-body">
        <div className="invite-kind">{heading}</div>
        <div className="invite-title">{e.summary || t("cal.noTitle")}</div>
        <div className="invite-line">
          <Clock size={13} />
          {whenText(inv, lang, t)}
          {e.rrule && (
            <span className="dim">
              {" "}
              · <Repeat size={11} /> {t("cal.repeats")}
            </span>
          )}
        </div>
        {e.location && (
          <div className="invite-line">
            <MapPin size={13} />
            {e.location}
          </div>
        )}
        {e.organizer && method !== "REPLY" && (
          <div className="invite-line">
            <Users size={13} />
            {t("cal.organizer")}: {e.organizer.name || e.organizer.email}
            {e.attendees.length > 0 && <span className="dim"> · {t("cal.invited", { n: e.attendees.length })}</span>}
          </div>
        )}
        {replier && (
          <div className="invite-line">
            <Users size={13} />
            {replier.name || replier.email}: <b>{t(statusKey(replier.status))}</b>
          </div>
        )}
        {inv.clashes.length > 0 && method !== "CANCEL" && (
          <div className="invite-line warn">
            <AlertTriangle size={13} />
            {t("cal.clash", { list: inv.clashes.map((c) => c.summary || t("cal.noTitle")).join(", ") })}
          </div>
        )}
        {inv.saved && inv.saved.sequence > e.sequence && <div className="hint">{t("cal.outdated")}</div>}
        {method !== "REPLY" && (
          <div className="invite-actions">
            {method === "CANCEL" ? (
              inv.saved && (
                <button className="btn outline" disabled={busy} onClick={() => void answer("remove")}>
                  <Trash2 size={14} />
                  {t("cal.removeFromCal")}
                </button>
              )
            ) : method === "REQUEST" && inv.me ? (
              <>
                {(["accepted", "tentative", "declined"] as const).map((s) => (
                  <button
                    key={s}
                    className={`btn ${mine === s ? "brand" : "outline"}`}
                    disabled={busy}
                    onClick={() => void answer(s)}
                  >
                    {t(s === "accepted" ? "cal.accept" : s === "tentative" ? "cal.maybe" : "cal.decline")}
                  </button>
                ))}
              </>
            ) : (
              !inv.saved && (
                <button className="btn brand" disabled={busy} onClick={() => void answer("accepted")}>
                  <Plus size={14} />
                  {t("cal.addToCal")}
                </button>
              )
            )}
            {method !== "CANCEL" && !inv.saved && writable.length > 1 && (
              <select className="select" value={target} onChange={(ev) => setCal(ev.target.value)}>
                {writable.map((c) => (
                  <option key={c.id} value={c.id}>
                    {source(c)}
                  </option>
                ))}
              </select>
            )}
            {inv.saved && (
              <button
                className="btn outline"
                onClick={() => inv.startMs != null && useStore.getState().openCalendar(inv.startMs)}
              >
                <CalendarCheck size={14} />
                {t("cal.open")}
              </button>
            )}
          </div>
        )}
        {canAnswer && (
          <label className="check invite-reply">
            <input type="checkbox" checked={reply} onChange={(ev) => setReply(ev.target.checked)} />
            {t("cal.sendReply")}
          </label>
        )}
        {mine && <div className="hint">{t("cal.yourAnswer", { answer: t(statusKey(mine)) })}</div>}
      </div>
    </div>
  );
}
