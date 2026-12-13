// Dates and repeat rules for the calendar views (local time of this computer).

export const DAY = 86_400_000;

export const pad = (n: number) => String(n).padStart(2, "0");

export function dayStart(d: Date | number): Date {
  const x = new Date(d);
  return new Date(x.getFullYear(), x.getMonth(), x.getDate());
}

/** n days later, at the same wall time (days around a clock change stay whole). */
export function addDays(d: Date, n: number): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + n, d.getHours(), d.getMinutes());
}

export function addMonths(d: Date, n: number): Date {
  return new Date(d.getFullYear(), d.getMonth() + n, 1);
}

export const sameDay = (a: Date, b: Date) =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

/** The first day of the week where the user is: 0 Sunday … 6 Saturday. */
export function firstWeekday(): number {
  try {
    const loc = new Intl.Locale(navigator.language) as Intl.Locale & {
      getWeekInfo?: () => { firstDay: number };
      weekInfo?: { firstDay: number };
    };
    const first = loc.getWeekInfo?.().firstDay ?? loc.weekInfo?.firstDay;
    if (first) return first % 7;
  } catch {
    // An old engine: Monday, as most of the world.
  }
  return 1;
}

export function weekStart(d: Date, first: number): Date {
  const s = dayStart(d);
  return addDays(s, -((s.getDay() - first + 7) % 7));
}

/** ISO week number. */
export function weekNumber(d: Date): number {
  const t = new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));
  const day = t.getUTCDay() || 7;
  t.setUTCDate(t.getUTCDate() + 4 - day);
  const year = new Date(Date.UTC(t.getUTCFullYear(), 0, 1));
  return Math.ceil(((t.getTime() - year.getTime()) / DAY + 1) / 7);
}

export const dateStr = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
export const timeStr = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
/** "2026-12-11T10:00:00": a wall time, for an event in this computer's zone. */
export const wallStr = (d: Date) => `${dateStr(d)}T${timeStr(d)}:00`;

/** "2026-12-11" as this computer's midnight. */
export function parseDate(s: string): Date {
  const [y, m, d] = s.slice(0, 10).split("-").map(Number);
  return new Date(y, (m || 1) - 1, d || 1);
}

/** A date and an "HH:MM" as a moment here. */
export function combine(date: string, time: string): Date {
  const d = parseDate(date);
  const [h, m] = time.split(":").map(Number);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate(), h || 0, m || 0);
}

export const localZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || "";

// ---- repeat rules --------------------------------------------------------------------

export type Repeat = "none" | "daily" | "weekdays" | "weekly" | "monthly" | "yearly" | "custom";
export type Ends = { kind: "never" } | { kind: "until"; date: string } | { kind: "count"; n: number };

const DAYS = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
const WEEKDAYS = "FR,MO,TH,TU,WE";

function parts(rule: string): Map<string, string> {
  const m = new Map<string, string>();
  for (const p of rule.replace(/^RRULE:/i, "").split(";")) {
    const i = p.indexOf("=");
    if (i > 0)
      m.set(
        p.slice(0, i).trim().toUpperCase(),
        p
          .slice(i + 1)
          .trim()
          .toUpperCase(),
      );
  }
  return m;
}

/** What the editor shows for a rule; "custom" for one it cannot show (kept as it is). */
export function readRule(rule: string, start: Date): { repeat: Repeat; ends: Ends } {
  if (!rule.trim()) return { repeat: "none", ends: { kind: "never" } };
  const p = parts(rule);
  let ends: Ends = { kind: "never" };
  const until = p.get("UNTIL");
  if (until) {
    const m = /^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})(Z?))?$/.exec(until);
    if (m) {
      const [, y, mo, d, h, mi, s, z] = m;
      const at = z ? new Date(Date.UTC(+y, +mo - 1, +d, +h, +mi, +s)) : new Date(+y, +mo - 1, +d);
      ends = { kind: "until", date: dateStr(at) };
    }
  } else if (p.get("COUNT")) {
    ends = { kind: "count", n: Number(p.get("COUNT")) || 1 };
  }
  const known = new Set(["FREQ", "INTERVAL", "BYDAY", "UNTIL", "COUNT", "WKST"]);
  const odd = [...p.keys()].some((k) => !known.has(k)) || (p.get("INTERVAL") ?? "1") !== "1";
  const byday = p.get("BYDAY");
  const custom = { repeat: "custom" as Repeat, ends };
  if (odd) return custom;
  switch (p.get("FREQ")) {
    case "DAILY":
      return byday ? custom : { repeat: "daily", ends };
    case "WEEKLY":
      if (byday && byday.split(",").sort().join(",") === WEEKDAYS) return { repeat: "weekdays", ends };
      return !byday || byday === DAYS[start.getDay()] ? { repeat: "weekly", ends } : custom;
    case "MONTHLY":
      return byday ? custom : { repeat: "monthly", ends };
    case "YEARLY":
      return byday ? custom : { repeat: "yearly", ends };
    default:
      return custom;
  }
}

/** The rule for what the editor shows ("" for none). */
export function writeRule(repeat: Repeat, ends: Ends, allDay: boolean): string {
  const base: Record<string, string> = {
    daily: "FREQ=DAILY",
    weekdays: "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
    weekly: "FREQ=WEEKLY",
    monthly: "FREQ=MONTHLY",
    yearly: "FREQ=YEARLY",
  };
  const rule = base[repeat];
  if (!rule) return "";
  if (ends.kind === "count") return `${rule};COUNT=${Math.max(1, Math.round(ends.n))}`;
  if (ends.kind === "until") {
    if (allDay) return `${rule};UNTIL=${ends.date.replace(/-/g, "")}`;
    // To the end of that day here, as UTC (as the standard wants with a time zone).
    const end = combine(ends.date, "23:59");
    end.setSeconds(59);
    const u = end
      .toISOString()
      .replace(/[-:]/g, "")
      .replace(/\.\d+Z$/, "Z");
    return `${rule};UNTIL=${u}`;
  }
  return rule;
}

// ---- laying out a day ------------------------------------------------------------------

export interface Placed<T> {
  item: T;
  /** Minutes from the day's midnight. */
  from: number;
  to: number;
  col: number;
  cols: number;
}

/** Side by side where they overlap: each gets a column within its group. */
export function layoutDay<T extends { start: number; end: number }>(items: T[], day: Date): Placed<T>[] {
  const d0 = day.getTime();
  const d1 = addDays(day, 1).getTime();
  const sorted = items
    .map((item) => ({
      item,
      from: Math.max(0, (Math.max(item.start, d0) - d0) / 60_000),
      // At least 27 minutes tall (one line of text), so a short one can be read and clicked.
      to: Math.max((Math.min(item.end, d1) - d0) / 60_000, (Math.max(item.start, d0) - d0) / 60_000 + 27),
      col: 0,
      cols: 1,
    }))
    .sort((a, b) => a.from - b.from || b.to - a.to);
  const out: Placed<T>[] = [];
  let group: Placed<T>[] = [];
  let groupEnd = -1;
  const close = () => {
    const cols = Math.max(1, ...group.map((g) => g.col + 1));
    for (const g of group) g.cols = cols;
    out.push(...group);
    group = [];
  };
  for (const p of sorted) {
    if (group.length && p.from >= groupEnd) close();
    const taken = new Set(group.filter((g) => g.to > p.from).map((g) => g.col));
    let c = 0;
    while (taken.has(c)) c++;
    p.col = c;
    group.push(p);
    groupEnd = Math.max(groupEnd, p.to);
  }
  if (group.length) close();
  return out;
}
