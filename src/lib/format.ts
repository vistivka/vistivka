import { LOCALES, translate, type Lang } from "../i18n";
import type { Addr, Folder } from "./types";

const DAY = 86_400_000;

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** Monday 00:00 of the current week. */
function startOfWeek(now: Date): number {
  const day = (now.getDay() + 6) % 7; // 0 = Monday
  return startOfDay(now) - day * DAY;
}

const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** Group header for the message list: Today / Yesterday / weekday / Last week / month / year. */
export function groupLabel(ts: number, lang: Lang, now = new Date()): string {
  const today = startOfDay(now);
  const locale = LOCALES[lang];
  if (ts >= today) return translate(lang, "list.today");
  if (ts >= today - DAY) return translate(lang, "list.yesterday");
  const week = startOfWeek(now);
  if (ts >= week) return cap(new Date(ts).toLocaleDateString(locale, { weekday: "long" }));
  if (ts >= week - 7 * DAY) return translate(lang, "list.lastWeek");
  const d = new Date(ts);
  if (d.getFullYear() === now.getFullYear())
    return cap(d.toLocaleDateString(locale, { month: "long" }).replace(/\s*г\.?$/, ""));
  return String(d.getFullYear());
}

/** Short time for list rows. */
export function shortTime(ts: number, lang: Lang, now = new Date()): string {
  const locale = LOCALES[lang];
  const d = new Date(ts);
  if (ts >= startOfDay(now)) return d.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
  if (ts >= startOfWeek(now) - 7 * DAY)
    return (
      d.toLocaleDateString(locale, { weekday: "short" }).replace(".", "") +
      " " +
      d.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" })
    );
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString(locale, { day: "numeric", month: "short" });
  return d.toLocaleDateString(locale, { day: "2-digit", month: "2-digit", year: "numeric" });
}

export function fullDate(ts: number, lang: Lang): string {
  return new Date(ts).toLocaleString(LOCALES[lang], {
    weekday: "short",
    day: "numeric",
    month: "long",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

const AVATAR_COLORS = [
  "#e5484d",
  "#f76b15",
  "#e2a336",
  "#30a46c",
  "#12a594",
  "#0090ff",
  "#3e63dd",
  "#6e56cf",
  "#ab4aba",
  "#d6409f",
  "#8d6e63",
  "#5b8a72",
];

function hash(s: string): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (Math.imul(31, h) + s.charCodeAt(i)) | 0;
  return Math.abs(h);
}

export function avatarColor(key: string): string {
  return AVATAR_COLORS[hash(key.toLowerCase()) % AVATAR_COLORS.length];
}

export function initials(name: string, address: string): string {
  const src = (name || address.split("@")[0] || "?").replace(/["'«»]/g, "").trim();
  const words = src.split(/[\s._-]+/).filter((w) => /\p{L}|\p{N}/u.test(w));
  if (words.length >= 2) return (firstLetter(words[0]) + firstLetter(words[1])).toUpperCase();
  return firstLetter(words[0] ?? "?").toUpperCase();
}

function firstLetter(w: string): string {
  const m = w.match(/[\p{L}\p{N}]/u);
  return m ? m[0] : "?";
}

export function displayName(a: Addr): string {
  return a.name || a.address;
}

export function folderName(f: Folder, lang: Lang): string {
  if (f.role) return translate(lang, `role.${f.role}` as never);
  return f.name;
}

export const ACCOUNT_COLORS = [
  "#3b82f6",
  "#f97316",
  "#22c55e",
  "#a855f7",
  "#ef4444",
  "#14b8a6",
  "#eab308",
  "#ec4899",
  "#64748b",
  "#0ea5e9",
];
