// The browser demo's calendar: a few calendars and events, repeats worked
// out simply (enough for the demo; the app itself uses the backend).
import type { CalEvent, CalendarInfo, EventView, Invite, Occurrence } from "./types";
import { addDays, dateStr, dayStart, parseDate, wallStr } from "./caltime";

type Emit = (event: string, payload: unknown) => void;

const calendars: CalendarInfo[] = [
  cal("local", "", "#3b82f6"),
  // Signed in with the second mailbox's password, so the demo shows a calendar under its mailbox.
  {
    ...cal("work", "Робота", "#22c55e"),
    url: "https://dav.example.org/calendars/work/",
    user: "work@example.org",
    account: "a2",
    synced: Date.now(),
  },
  {
    ...cal("holidays", "Свята України", "#f97316"),
    url: "https://dav.example.com/calendars/me/holidays/",
    readOnly: true,
    synced: Date.now(),
  },
];

function cal(id: string, name: string, color: string): CalendarInfo {
  return {
    id,
    name,
    color,
    hidden: false,
    url: "",
    user: "",
    account: null,
    synced: null,
    error: null,
    readOnly: false,
  };
}

function ev(p: Partial<CalEvent> & Pick<CalEvent, "summary" | "start" | "end">): CalEvent {
  return {
    id: crypto.randomUUID(),
    cal: "local",
    uid: "",
    location: "",
    description: "",
    url: "",
    allDay: p.start.length === 10,
    tz: "",
    rrule: "",
    exdates: [],
    moved: [],
    alarms: [],
    status: "",
    organizer: null,
    attendees: [],
    sequence: 0,
    updated: Date.now(),
    href: "",
    etag: "",
    ics: "",
    dirty: false,
    ...p,
  };
}

const monday = (() => {
  const d = dayStart(Date.now());
  return addDays(d, -((d.getDay() + 6) % 7));
})();
const at = (day: number, h: number, m = 0) => {
  const d = addDays(monday, day);
  d.setHours(h, m);
  return wallStr(d);
};
const on = (day: number) => dateStr(addDays(monday, day));
const year = monday.getFullYear();

const events: CalEvent[] = [
  ev({
    summary: "Стендап",
    cal: "work",
    start: at(0, 10),
    end: at(0, 10, 15),
    rrule: "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
    alarms: [5],
  }),
  ev({
    summary: "Планування спринту",
    cal: "work",
    start: at(0, 11),
    end: at(0, 12, 30),
    rrule: "FREQ=WEEKLY;INTERVAL=2",
    location: "Переговорна «Дніпро»",
  }),
  ev({ summary: "Обід з Іриною", start: at(2, 13), end: at(2, 14), location: "Кафе «Липа»", alarms: [30] }),
  ev({ summary: "Спортзал", start: at(0, 19), end: at(0, 20, 30), rrule: "FREQ=WEEKLY;BYDAY=MO,TH" }),
  ev({
    summary: "Огляд дизайну",
    cal: "work",
    start: at(3, 14),
    end: at(3, 15, 30),
    organizer: { email: "maksym@example.com", name: "Максим Коваль", status: "" },
    attendees: [
      { email: "olena@example.com", name: "Олена", status: "accepted" },
      { email: "iryna.bondar@example.org", name: "Ірина Бондар", status: "tentative" },
    ],
  }),
  ev({ summary: "Дзвінок з клієнтом", cal: "work", start: at(3, 14, 30), end: at(3, 15) }),
  ev({ summary: "День народження Андрія", start: on(4), end: on(5), rrule: "FREQ=YEARLY" }),
  ev({ summary: "Концерт", start: at(5, 19), end: at(5, 22), location: "Палац «Україна»" }),
  ev({ summary: "Відпустка в Карпатах", start: on(16), end: on(21) }),
  ev({ summary: "Новий рік", cal: "holidays", start: `${year}-01-01`, end: `${year}-01-02`, rrule: "FREQ=YEARLY" }),
  ev({ summary: "Різдво", cal: "holidays", start: `${year}-12-25`, end: `${year}-12-26`, rrule: "FREQ=YEARLY" }),
  ev({
    summary: "День Незалежності",
    cal: "holidays",
    start: `${year}-08-24`,
    end: `${year}-08-25`,
    rrule: "FREQ=YEARLY",
  }),
];

/** "2026-12-11T10:00:00" or "2026-12-11" as a moment here. */
function ms(t: string): number {
  if (t.endsWith("Z")) return Date.parse(t);
  if (t.length === 10) return parseDate(t).getTime();
  const [d, time] = t.split("T");
  const [h, m] = time.split(":").map(Number);
  const x = parseDate(d);
  x.setHours(h, m);
  return x.getTime();
}

const CODES = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

function expand(e: CalEvent, from: number, to: number): Occurrence[] {
  const s0 = ms(e.start);
  const len = ms(e.end) - s0;
  const occ = (start: number, of: string): Occurrence => ({
    id: e.id,
    of,
    cal: e.cal,
    summary: e.summary,
    location: e.location,
    allDay: e.allDay,
    start,
    end: start + len,
    repeats: !!e.rrule,
    alarms: e.alarms,
  });
  const hits = (s: number) => s < to && (s + len > from || (len === 0 && s >= from));
  if (!e.rrule) return hits(s0) ? [occ(s0, "")] : [];
  const p = new Map(e.rrule.split(";").map((x) => x.split("=") as [string, string]));
  const freq = p.get("FREQ");
  const every = Number(p.get("INTERVAL") ?? 1);
  const byday = (p.get("BYDAY") ?? "").split(",").filter(Boolean);
  const count = Number(p.get("COUNT") ?? 0);
  const until = p.get("UNTIL");
  const end = until ? ms(`${until.slice(0, 4)}-${until.slice(4, 6)}-${until.slice(6, 8)}`) + 86_400_000 : Infinity;
  const first = new Date(s0);
  const out: Occurrence[] = [];
  let n = 0;
  for (let i = 0; i < 4000; i++) {
    const d = addDays(first, i);
    const s = d.getTime();
    if (s >= to || s >= end) break;
    const weeks = Math.floor(i / 7);
    const ok =
      freq === "DAILY"
        ? i % every === 0
        : freq === "WEEKLY"
          ? weeks % every === 0 && (byday.length ? byday.includes(CODES[d.getDay()]) : d.getDay() === first.getDay())
          : freq === "MONTHLY"
            ? d.getDate() === first.getDate()
            : freq === "YEARLY"
              ? d.getDate() === first.getDate() && d.getMonth() === first.getMonth()
              : i === 0;
    if (!ok) continue;
    n++;
    if (count && n > count) break;
    const key = e.allDay ? dateStr(d) : wallStr(d);
    if (e.exdates.includes(key)) continue;
    if (hits(s)) out.push(occ(s, key));
  }
  return out;
}

const view = (e: CalEvent): EventView => ({ ...e, startMs: ms(e.start), endMs: ms(e.end) });

function invite(): Invite {
  const e = ev({
    uid: "demo-invite-1",
    summary: "Зустріч щодо плану на місяць",
    start: at(10, 15),
    end: at(10, 16),
    location: "Офіс, 3 поверх",
    organizer: { email: "maksym@example.com", name: "Максим Коваль", status: "" },
    attendees: [
      { email: "olena@example.com", name: "Олена", status: "needs-action" },
      { email: "iryna.bondar@example.org", name: "Ірина Бондар", status: "accepted" },
    ],
  });
  const saved = events.find((x) => x.uid === e.uid) ?? null;
  const s = ms(e.start);
  return {
    method: "REQUEST",
    event: e,
    me: e.attendees[0],
    saved,
    clashes: events.flatMap((x) => expand(x, s, ms(e.end))).filter((o) => !o.allDay && o.id !== saved?.id),
    startMs: s,
    endMs: ms(e.end),
  };
}

/** The demo's calendar commands; undefined for any other. */
export function calendarCommand(cmd: string, args: Record<string, any>, emit: Emit): unknown {
  const changed = () => setTimeout(() => emit("calendar-changed", null), 30);
  switch (cmd) {
    case "calendar_list":
      return calendars.map((c) => ({ ...c }));
    case "calendar_range": {
      const shown = new Set(calendars.filter((c) => !c.hidden).map((c) => c.id));
      return events
        .filter((e) => shown.has(e.cal))
        .flatMap((e) => expand(e, args.from, args.to))
        .sort((a, b) => a.start - b.start || Number(b.allDay) - Number(a.allDay));
    }
    case "calendar_search": {
      const words = String(args.q).toLowerCase().split(/\s+/).filter(Boolean);
      const now = Date.now();
      const year = 366 * 86_400_000;
      const shown = new Set(calendars.filter((c) => !c.hidden).map((c) => c.id));
      const found = events.filter((e) => {
        const text = `${e.summary} ${e.location} ${e.description}`.toLowerCase();
        return shown.has(e.cal) && words.length > 0 && words.every((w) => text.includes(w));
      });
      const coming = found.map((e) => expand(e, now, now + 5 * year)[0]).filter(Boolean);
      const past = found
        .filter((e) => !expand(e, now, now + 5 * year).length)
        .map((e) => expand(e, now - 5 * year, now).pop())
        .filter(Boolean);
      return [...coming.sort((a, b) => a!.start - b!.start), ...past.sort((a, b) => b!.start - a!.start)].slice(
        0,
        args.limit,
      );
    }
    case "event_get": {
      const e = events.find((x) => x.id === args.id);
      if (!e) throw new Error("not found");
      return view(e);
    }
    case "event_save": {
      const e = { ...(args.event as CalEvent), updated: Date.now() };
      if (ms(e.end) < ms(e.start)) throw new Error("bad-time");
      const i = events.findIndex((x) => x.id === e.id && e.id);
      if (i >= 0) events[i] = { ...e, sequence: e.sequence + 1 };
      else events.push({ ...e, id: crypto.randomUUID(), uid: `${crypto.randomUUID()}@vistivka` });
      changed();
      return e;
    }
    case "event_delete": {
      const i = events.findIndex((x) => x.id === args.id);
      if (i >= 0) {
        if (args.of && events[i].rrule) events[i].exdates.push(args.of);
        else events.splice(i, 1);
      }
      changed();
      return null;
    }
    case "calendar_set": {
      const c = calendars.find((x) => x.id === args.calendar.id);
      if (c) Object.assign(c, { name: args.calendar.name, color: args.calendar.color, hidden: args.calendar.hidden });
      changed();
      return calendars.map((x) => ({ ...x }));
    }
    case "calendar_import":
      events.push(ev({ summary: "Вебінар з Rust", start: at(8, 18), end: at(8, 19, 30), cal: args.cal || "local" }));
      changed();
      return { added: 1, updated: 0 };
    case "calendar_export":
      return null;
    case "invite_get":
      return invite();
    case "invite_answer": {
      const inv = invite();
      if (args.status === "declined" || args.status === "remove") {
        const i = events.findIndex((x) => x.uid === inv.event.uid);
        if (i >= 0) events.splice(i, 1);
      } else {
        const e = { ...inv.event, cal: args.cal || "local" };
        e.attendees = e.attendees.map((a) => (a.email === inv.me!.email ? { ...a, status: args.status } : a));
        const i = events.findIndex((x) => x.uid === e.uid);
        if (i >= 0) events[i] = { ...e, id: events[i].id };
        else events.push(e);
      }
      changed();
      return null;
    }
    case "caldav_discover":
      if (!args.user) throw new Error("the server did not accept the user name or password");
      return [
        { url: "https://dav.example.com/calendars/me/personal/", name: "Особистий", readOnly: false, color: "#a855f7" },
        { url: "https://dav.example.com/calendars/me/team/", name: "Команда", readOnly: true, color: "#14b8a6" },
      ];
    case "caldav_add": {
      const c = { ...(args.calendar as CalendarInfo), id: crypto.randomUUID(), synced: Date.now() };
      if (!c.color) c.color = "#a855f7";
      calendars.push(c);
      changed();
      return c;
    }
    case "caldav_remove": {
      const i = calendars.findIndex((c) => c.id === args.id);
      if (i >= 0) calendars.splice(i, 1);
      for (let k = events.length - 1; k >= 0; k--) if (events[k].cal === args.id) events.splice(k, 1);
      changed();
      return null;
    }
    case "calendar_sync":
      for (const c of calendars) if (c.url) c.synced = Date.now();
      return calendars.map((x) => ({ ...x }));
    default:
      return undefined;
  }
}
