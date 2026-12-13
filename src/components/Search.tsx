import { useEffect, useState } from "react";
import { CalendarDays, Mail, ScrollText, Sparkles, User } from "lucide-react";
import { api } from "../lib/api";
import { shortTime } from "../lib/format";
import { SEARCH_KINDS, useStore, useT, type Module, type SearchKind } from "../lib/store";
import type { LogEntry, MessageSummary, Note, Occurrence, Person } from "../lib/types";
import { LOCALES } from "../i18n";

const SHOWN = 5;

/** Whether a person has the text searched for: name, company, address, or 3+ digits of a phone. */
export function personMatches(p: Person, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const digits = q.replace(/\D/g, "");
  return (
    p.name.toLowerCase().includes(q) ||
    p.org.toLowerCase().includes(q) ||
    p.emails.some((e) => e.value.toLowerCase().includes(q)) ||
    (digits.length >= 3 && p.phones.some((x) => x.value.replace(/\D/g, "").includes(digits)))
  );
}

/** Whether an issue of a summary has all the words. */
export function noteMatches(n: Note, q: string): boolean {
  const text = `${n.title} ${n.text}`.toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((w) => text.includes(w));
}

/** What the open view filters by the search itself; the panel shows the rest. */
function inPlace(module: Module, journal: boolean): SearchKind[] {
  switch (module) {
    case "mail":
      return ["mail"];
    case "contacts":
      return ["contacts"];
    case "digest":
      return journal ? ["digest", "journal"] : ["digest"];
    default:
      return [];
  }
}

interface Found {
  mail: MessageSummary[];
  calendar: Occurrence[];
  contacts: Person[];
  digest: Note[];
  journal: LogEntry[];
}

const ICONS = { mail: Mail, calendar: CalendarDays, contacts: User, digest: Sparkles, journal: ScrollText };

/**
 * Under the search field while it has the focus: where to search (ticked kinds, kept), and what turned up in the
 * other parts of the app. The open view filters itself in place.
 */
export function SearchPanel() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const search = useStore((s) => s.search.trim());
  const kinds = useStore((s) => s.searchIn);
  const module = useStore((s) => s.module);
  const journal = useStore((s) => s.journal);
  const people = useStore((s) => s.contacts?.people);
  const notes = useStore((s) => s.notes);
  const digests = useStore((s) => s.settings.digests);
  const here = inPlace(module, journal);
  const others = kinds.filter((k) => !here.includes(k));
  const [found, setFound] = useState<Partial<Found>>({});

  const wantPeople = others.includes("contacts");
  useEffect(() => {
    if (wantPeople && !useStore.getState().contacts) void useStore.getState().loadContacts();
  }, [wantPeople]);

  // What needs asking the backend; people and issues are here already.
  const ask = others.filter((k) => k === "mail" || k === "calendar" || k === "journal").join(",");
  useEffect(() => {
    if (!search) return setFound({});
    let alive = true;
    const got: Partial<Found> = {};
    const jobs: Promise<unknown>[] = [];
    if (ask.includes("mail"))
      jobs.push(api.messagesList({ view: { type: "allInbox" }, search, limit: SHOWN + 1 }).then((r) => (got.mail = r)));
    if (ask.includes("calendar")) jobs.push(api.calendarSearch(search, SHOWN + 1).then((r) => (got.calendar = r)));
    if (ask.includes("journal")) jobs.push(api.aiLogList({ search, limit: SHOWN + 1 }).then((r) => (got.journal = r)));
    void Promise.allSettled(jobs).then(() => alive && setFound(got));
    return () => {
      alive = false;
    };
  }, [search, ask]);

  const st = useStore.getState();
  const toggle = (k: SearchKind) =>
    st.setSearchIn(
      kinds.includes(k) ? kinds.filter((x) => x !== k) : SEARCH_KINDS.filter((x) => x === k || kinds.includes(x)),
    );
  const digestName = (n: Note) => digests.find((d) => d.id === n.digestId)?.name.trim() || t("digest.unnamed");
  const when = (ms: number) =>
    new Date(ms).toLocaleDateString(LOCALES[lang], { day: "numeric", month: "short", year: "numeric" });

  const groups: {
    kind: SearchKind;
    rows: { key: string; main: string; sub: string; go: () => void }[];
    all?: () => void;
  }[] = [];
  for (const k of others) {
    if (!search) break;
    if (k === "mail" && found.mail)
      groups.push({
        kind: k,
        rows: found.mail.map((m) => ({
          key: `m${m.id}`,
          main: m.subject || t("list.noSubject"),
          sub: `${m.from.name || m.from.address} · ${shortTime(m.date, lang)}`,
          go: () => {
            st.setModule("mail");
            st.showMessage(m.id);
          },
        })),
        all: () => st.setModule("mail"),
      });
    if (k === "calendar" && found.calendar)
      groups.push({
        kind: k,
        rows: found.calendar.map((o) => ({
          key: `c${o.id}${o.of}`,
          main: o.summary || t("cal.noTitle"),
          sub: [when(o.start), o.location].filter(Boolean).join(" · "),
          go: () => st.openEvent(o),
        })),
      });
    if (k === "contacts" && people) {
      const list = people.filter((p) => personMatches(p, search));
      groups.push({
        kind: k,
        rows: list.slice(0, SHOWN + 1).map((p) => ({
          key: `p${p.id}`,
          main: p.name || p.emails[0]?.value || "?",
          sub: [p.emails[0]?.value, p.org].filter(Boolean).join(" · "),
          go: () => st.setModule("contacts", p.id),
        })),
        all: () => st.setModule("contacts"),
      });
    }
    if (k === "digest") {
      const list = notes.filter((n) => noteMatches(n, search));
      groups.push({
        kind: k,
        rows: list.slice(0, SHOWN + 1).map((n) => ({
          key: `n${n.id}`,
          main: digestName(n),
          sub: when(n.created),
          go: () => st.showDigest(n.id),
        })),
      });
    }
    if (k === "journal" && found.journal)
      groups.push({
        kind: k,
        rows: found.journal.map((e) => ({
          key: `j${e.id}`,
          main: `${e.from} · ${e.subject || t("list.noSubject")}`,
          sub: `${e.whoName} · ${shortTime(e.at, lang)}`,
          go: () => st.showJournal(e.id),
        })),
        all: () => st.showJournal(),
      });
  }
  const shown = groups.filter((g) => g.rows.length);

  return (
    // Clicks inside keep the focus in the field, so the panel stays.
    <div className="search-panel" onMouseDown={(e) => e.preventDefault()}>
      <div className="search-kinds">
        <span className="dim">{t("search.in")}</span>
        {SEARCH_KINDS.map((k) => {
          const Icon = ICONS[k];
          return (
            <button key={k} className={`kind-chip ${kinds.includes(k) ? "on" : ""}`} onClick={() => toggle(k)}>
              <Icon size={13} />
              {t(`search.k.${k}`)}
            </button>
          );
        })}
      </div>
      {search && here.some((k) => kinds.includes(k)) && <div className="search-note dim">{t("search.here")}</div>}
      {shown.map((g) => {
        const Icon = ICONS[g.kind];
        return (
          <div key={g.kind} className="search-group">
            <div className="search-group-head">
              <Icon size={13} />
              {t(`search.k.${g.kind}`)}
              {g.all && g.rows.length > SHOWN && (
                <span className="link" onClick={g.all}>
                  {g.kind === "mail" ? t("search.allMail") : t("search.showAll")}
                </span>
              )}
            </div>
            {g.rows.slice(0, SHOWN).map((r) => (
              <div key={r.key} className="search-row" onClick={r.go}>
                <span className="main">{r.main}</span>
                <span className="sub">{r.sub}</span>
              </div>
            ))}
          </div>
        );
      })}
      {search && others.length > 0 && shown.length === 0 && <div className="search-note dim">{t("search.none")}</div>}
    </div>
  );
}
