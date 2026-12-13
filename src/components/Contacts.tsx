import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  Building2,
  Cake,
  Cloud,
  Download,
  FileInput,
  FileOutput,
  Globe,
  Loader2,
  Mail,
  MapPin,
  Monitor,
  Pencil,
  Phone,
  Plus,
  RefreshCw,
  SquarePen,
  StickyNote,
  Trash2,
  UserPlus,
  Users,
  X,
} from "lucide-react";
import { api, isTauri } from "../lib/api";
import { EMPTY_PERSON, searchFor, useStore, useT } from "../lib/store";
import { personMatches } from "./Search";
import type { Account, AddressBook, FoundBook, Labeled, Person } from "../lib/types";
import { avatarColor, initials, shortTime } from "../lib/format";
import { Splitter, useWidth } from "./common";
import { Node } from "./Sidebar";
import { ContextMenu, nextMenuKey, type MenuItem } from "./ContextMenu";
import { GroupHead, SourceChip, groupByMailbox, sourceNames, type SourceGroup } from "./SourceGroups";
import { DavProblem } from "./GoogleDav";

const LABELS = ["", "home", "work", "mobile", "other"];
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

function PersonAvatar({ p, size }: { p: Pick<Person, "name" | "photo" | "emails">; size: number }) {
  const address = p.emails[0]?.value ?? "";
  if (p.photo) return <img className="avatar" src={p.photo} width={size} height={size} alt="" />;
  return (
    <div
      className="avatar"
      style={{
        width: size,
        height: size,
        background: avatarColor(address || p.name),
        fontSize: size * 0.38,
      }}
    >
      {initials(p.name, address)}
    </div>
  );
}

/** The address book: people on the left, the chosen one on the right. */
/** Address books unticked in the left column: their contacts are listed nowhere. Kept on this computer. */
const HIDDEN_KEY = "vistivka.ct.hiddenBooks";
const loadHidden = (): string[] => {
  try {
    return JSON.parse(localStorage.getItem(HIDDEN_KEY) ?? "[]") as string[];
  } catch {
    return [];
  }
};

export function ContactsPane({ side }: { side: HTMLDivElement | null }) {
  const t = useT();
  const view = useStore((s) => s.contacts);
  const lang = useStore((s) => s.lang);
  const focus = useStore((s) => s.contactFocus);
  const request = useStore((s) => s.createRequest);
  const [listW, dragList] = useWidth("vistivka.w.contacts", 340, 260, 560);
  const query = useStore((s) => searchFor(s, "contacts"));
  /** What is listed: "all", "local", or one mailbox's books ("g:" and its group's key). */
  const [scope, setScope] = useState<string>("all");
  const [hidden, setHidden] = useState<string[]>(loadHidden);
  const toggleBook = (id: string) => {
    const next = hidden.includes(id) ? hidden.filter((x) => x !== id) : [...hidden, id];
    localStorage.setItem(HIDDEN_KEY, JSON.stringify(next));
    setHidden(next);
  };
  const [current, setCurrent] = useState<string | null>(focus);
  const [editing, setEditing] = useState<Person | null>(null);
  /** The add dialog, with the mailbox it is for ("" for none chosen); null while closed. */
  const [addBook, setAddBook] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (focus) {
      setCurrent(focus);
      setEditing(null);
      setScope("all");
    }
  }, [focus]);

  const books = view?.books ?? [];
  const accounts = useStore((s) => s.accounts);
  const bookGroups = useMemo(() => groupByMailbox(books, accounts), [books, accounts]);
  // The books listed: a mailbox's own, or all; the unticked never.
  const scopeBooks = useMemo(() => {
    const g = scope.startsWith("g:") ? bookGroups.find((x) => `g:${x.key}` === scope) : undefined;
    return g ? g.items : scope === "local" ? [] : books;
  }, [scope, bookGroups, books]);
  const listed = useMemo(() => {
    if (scope === "local") return new Set(["local"]);
    const ids = new Set(scopeBooks.filter((b) => !hidden.includes(b.id)).map((b) => b.id));
    if (scope === "all") ids.add("local");
    return ids;
  }, [scopeBooks, hidden, scope]);
  // Where a new or imported contact goes: the book being looked at, if it can be written to.
  const target = scopeBooks.find((b) => !b.readOnly && !hidden.includes(b.id))?.id ?? "local";
  const into = scope === "all" || scope === "local" ? "local" : target;

  // "New contact" in the title bar; the pane may have just opened for it.
  useEffect(() => {
    if (request !== "contact") return;
    useStore.setState({ createRequest: null });
    setEditing({ ...EMPTY_PERSON, book: into });
  }, [request, into]);

  const bookNames = useMemo(
    () => new Map(sourceNames(view?.books ?? [], accounts).map(([b, name]) => [b.id, name])),
    [view?.books, accounts],
  );
  const bookOf = (id: string) => books.find((b) => b.id === id);
  const shown = useMemo(() => {
    // Alphabetical for the interface language (І after И in Ukrainian).
    const order = new Intl.Collator(lang, { sensitivity: "base", numeric: true });
    return (view?.people ?? [])
      .filter((p) => listed.has(p.book) && personMatches(p, query))
      .sort((a, b) => order.compare(a.name, b.name));
  }, [view, query, listed, lang]);
  const person = view?.people.find((p) => p.id === current) ?? null;
  // Picking another place in the left column closes a card that is not in its list.
  const pickScope = (next: string) => {
    setScope(next);
    setEditing(null);
    if (person && next !== "all" && next !== scope) setCurrent(null);
  };
  // A mailbox's books, each with its state; elsewhere only a word when some failed.
  const barBooks = scope.startsWith("g:") ? scopeBooks : [];

  const st = useStore.getState();
  const toast = (text: string, kind: "info" | "error" = "info") => st.showToast(text, kind);
  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      toast(message(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const importCards = () =>
    run(async () => {
      const r = await api.contactsImport(into);
      if (!r) return;
      await st.loadContacts();
      toast(t("ct.imported", { added: r.added, updated: r.updated }));
    }).catch(() => {});
  const exportCards = () =>
    run(async () => {
      const ids = scope === "all" && !hidden.length && !query.trim() ? null : shown.map((p) => p.id);
      const n = await api.contactsExport(ids);
      if (n != null) toast(t("ct.exported", { n }));
    });
  const syncNow = (only?: string) =>
    run(async () => {
      useStore.setState({ contacts: await api.contactsSync(only ?? null) });
    });

  // Letters grouped under their first letter.
  const groups: [string, Person[]][] = [];
  for (const p of shown) {
    const letter = (p.name.trim()[0] ?? "#").toUpperCase();
    const last = groups[groups.length - 1];
    if (last && last[0] === letter) last[1].push(p);
    else groups.push([letter, [p]]);
  }

  return (
    <div className="contacts-pane">
      {/* The address books go in the left column, under the sections. */}
      {side &&
        createPortal(
          <BookTree
            people={view?.people ?? []}
            groups={bookGroups}
            scope={scope}
            onScope={pickScope}
            hidden={hidden}
            onToggleBook={toggleBook}
            onAdd={(account = "") => setAddBook(account)}
          />,
          side,
        )}
      <div className="list ct-list" style={{ width: listW }}>
        <div className="list-head">
          <span className="title">{t("nav.contacts")}</span>
          <span className="sub">{shown.length}</span>
          <button
            className="btn icon"
            title={t("ct.new")}
            onClick={() =>
              setEditing({
                ...EMPTY_PERSON,
                book: into,
              })
            }
          >
            <UserPlus size={16} />
          </button>
          <button className="btn icon" title={t("ct.import")} disabled={busy} onClick={() => void importCards()}>
            <FileInput size={16} />
          </button>
          <button
            className="btn icon"
            title={t("ct.export")}
            disabled={busy || !shown.length}
            onClick={() => void exportCards()}
          >
            <FileOutput size={16} />
          </button>
        </div>
        {barBooks.map((b) => (
          <BookBar
            key={b.id}
            book={b}
            busy={busy}
            onSync={() => void syncNow(b.id)}
            onRemoved={() => setScope(barBooks.length > 1 ? scope : "all")}
          />
        ))}
        {!barBooks.length && books.some((b) => b.error) && (
          <div className="ct-bookbar err">
            <AlertTriangle size={14} />
            <span>{t("ct.someFailed")}</span>
            <button className="btn outline small" disabled={busy} onClick={() => void syncNow()}>
              {busy ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />}
              {t("ct.syncNow")}
            </button>
          </div>
        )}
        <div className="scroll">
          {view && shown.length === 0 && (
            <div className="empty" style={{ height: "100%", padding: 20 }}>
              {/* Ways to fill the list where it is everyone's; a mailbox's or this computer's only says so. */}
              {query ? t("ct.nothingFound") : scope === "all" ? t("ct.empty") : t("ct.emptyHere")}
              {!query && scope === "all" && (
                <div className="data-btns" style={{ justifyContent: "center" }}>
                  <button className="btn outline" onClick={() => void importCards()}>
                    <FileInput size={14} />
                    {t("ct.import")}
                  </button>
                  <button className="btn outline" onClick={() => setAddBook("")}>
                    <Cloud size={14} />
                    {t("ct.addBook")}
                  </button>
                </div>
              )}
            </div>
          )}
          {groups.map(([letter, people]) => (
            <div key={letter}>
              <div className="ct-letter">{letter}</div>
              {people.map((p) => (
                <div
                  key={p.id}
                  className={`row ct-row ${p.id === current && !editing ? "selected" : ""}`}
                  onClick={() => {
                    setCurrent(p.id);
                    setEditing(null);
                  }}
                >
                  <PersonAvatar p={p} size={32} />
                  <div className="body">
                    <div className="ct-name">{p.name}</div>
                    <div className="ct-sub">{p.emails[0]?.value || p.phones[0]?.value || p.org}</div>
                  </div>
                  {p.dirty && <RefreshCw size={12} className="dim" />}
                </div>
              ))}
            </div>
          ))}
        </div>
      </div>
      <Splitter onDrag={dragList} />
      <div className="reader ct-card">
        {/* Without a person shown the bar stays, empty, so the row of bars along the top is unbroken. */}
        {!person || editing ? <div className="toolbar" /> : null}
        {editing ? (
          <PersonForm
            key={editing.id || "new"}
            person={editing}
            books={books}
            onCancel={() => setEditing(null)}
            onSaved={(p) => {
              setEditing(null);
              setCurrent(p.id);
            }}
          />
        ) : person ? (
          <PersonCard
            person={person}
            book={bookOf(person.book)}
            bookName={bookNames.get(person.book)}
            account={accounts.find((a) => a.id === bookOf(person.book)?.account)}
            onEdit={() => setEditing(person)}
            onDeleted={() => setCurrent(null)}
          />
        ) : (
          <div className="empty">{view?.people.length ? t("ct.pick") : null}</div>
        )}
      </div>
      {addBook != null && (
        <AddBookDialog
          initial={addBook}
          onClose={() => setAddBook(null)}
          onAdded={(id) => {
            // The mailbox the new book is under, once the list knows it.
            const after = useStore.getState().contacts?.books ?? [];
            const g = groupByMailbox(after, accounts).find((x) => x.items.some((b) => b.id === id));
            setScope(g ? `g:${g.key}` : "all");
          }}
        />
      )}
    </div>
  );
}

/** A CardDAV address book's state: when it was synced, what went wrong. */
function BookBar({
  book,
  busy,
  onSync,
  onRemoved,
}: {
  book: AddressBook;
  busy: boolean;
  onSync: () => void;
  onRemoved: () => void;
}) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const [confirm, setConfirm] = useState(false);
  return (
    <div className={`ct-bookbar ${book.error ? "err" : ""}`}>
      {book.error ? <AlertTriangle size={14} /> : <Cloud size={14} />}
      <span className="ct-bookstate" title={book.error ?? book.url}>
        {book.error
          ? book.error
          : book.synced
            ? t("ct.synced", { when: shortTime(book.synced, lang) })
            : t("ct.syncing")}
        {book.readOnly && ` · ${t("ct.readOnly")}`}
      </span>
      <button className="btn icon" title={t("ct.syncNow")} disabled={busy} onClick={onSync}>
        <RefreshCw size={14} className={busy ? "spin" : ""} />
      </button>
      {confirm ? (
        <button
          className="btn danger small"
          onClick={() =>
            void api.carddavRemove(book.id).then(async () => {
              await useStore.getState().loadContacts();
              onRemoved();
            })
          }
        >
          {t("ct.removeBookSure")}
        </button>
      ) : (
        <button className="btn icon" title={t("ct.removeBook")} onClick={() => setConfirm(true)}>
          <Trash2 size={14} />
        </button>
      )}
    </div>
  );
}

function PersonCard({
  person: p,
  book,
  bookName,
  account,
  onEdit,
  onDeleted,
}: {
  person: Person;
  book?: AddressBook;
  bookName?: string;
  account?: Account;
  onEdit: () => void;
  onDeleted: () => void;
}) {
  const t = useT();
  const [confirm, setConfirm] = useState(false);
  useEffect(() => setConfirm(false), [p.id]);
  const st = useStore.getState();
  const label = (l: string) => (l ? t(`ct.label.${l}` as "ct.label.home") : "");
  const birthday = p.birthday.startsWith("--")
    ? p.birthday.slice(2).split("-").reverse().join(".")
    : p.birthday.split("-").reverse().join(".");
  const readOnly = !!book?.readOnly;
  const url = /^https?:\/\//i.test(p.url) ? p.url : p.url ? `https://${p.url}` : "";
  // The person's actions sit in the bar on top of the card, as a letter's do on top of the letter.
  const act = (icon: React.ReactNode, label: string, onClick: () => void, cls = "") => (
    <button className={`btn act keep-label ${cls}`} title={label} onClick={onClick}>
      {icon}
      <span className="lbl">{label}</span>
    </button>
  );
  return (
    <>
      <div className="toolbar">
        {p.emails[0] &&
          act(<SquarePen size={16} />, t("info.write"), () => void st.compose("new", { to: p.emails[0].value }))}
        {!readOnly && act(<Pencil size={16} />, t("ct.edit"), onEdit)}
        {act(<Download size={16} />, t("ct.exportOne"), () => void api.contactsExport([p.id]))}
        {!readOnly && <div className="sep" />}
        {!readOnly &&
          (confirm
            ? act(
                <Trash2 size={16} />,
                t("ct.deleteSure"),
                () =>
                  void api.contactsDelete([p.id]).then(async () => {
                    await st.loadContacts();
                    onDeleted();
                  }),
                "danger",
              )
            : act(<Trash2 size={16} />, t("ct.delete"), () => setConfirm(true)))}
      </div>
      <div className="scroll ct-view">
        <div className="ct-top">
          <PersonAvatar p={p} size={64} />
          <div style={{ minWidth: 0, flex: 1 }}>
            <h2>{p.name}</h2>
            {(p.title || p.org) && <div className="dim">{[p.title, p.org].filter(Boolean).join(" · ")}</div>}
            <div className="ct-book">
              <SourceChip
                label={book ? (bookName ?? book.name) : t("ct.local")}
                color={account?.color}
                local={!book}
                title={book?.url}
              />
              {p.dirty && <span className="dim">{t("ct.notSynced")}</span>}
            </div>
          </div>
        </div>
        <div className="ct-fields">
          {p.emails.map((e, i) => (
            <div className="ct-field" key={`e${i}`}>
              <Mail size={15} />
              <span className="link" onClick={() => void st.compose("new", { to: e.value })}>
                {e.value}
              </span>
              <span className="dim">{label(e.label)}</span>
            </div>
          ))}
          {p.phones.map((x, i) => (
            <div className="ct-field" key={`p${i}`}>
              <Phone size={15} />
              <span className="sel">{x.value}</span>
              <span className="dim">{label(x.label)}</span>
            </div>
          ))}
          {p.birthday && (
            <div className="ct-field">
              <Cake size={15} />
              <span>{birthday}</span>
            </div>
          )}
          {p.address && (
            <div className="ct-field">
              <MapPin size={15} />
              <span className="sel pre">{p.address}</span>
            </div>
          )}
          {url && (
            <div className="ct-field">
              <Globe size={15} />
              <span className="link" onClick={() => void api.openExternal(url)}>
                {p.url}
              </span>
            </div>
          )}
          {p.org && !p.title && (
            <div className="ct-field">
              <Building2 size={15} />
              <span>{p.org}</span>
            </div>
          )}
          {p.note && (
            <div className="ct-field">
              <StickyNote size={15} />
              <span className="sel pre">{p.note}</span>
            </div>
          )}
        </div>
      </div>
    </>
  );
}

/** A small square picture from a chosen image file, as a data URL. */
async function shrink(file: File, size = 160): Promise<string> {
  const url = URL.createObjectURL(file);
  try {
    const img = new Image();
    await new Promise((ok, fail) => {
      img.onload = ok;
      img.onerror = fail;
      img.src = url;
    });
    const side = Math.min(img.width, img.height);
    const c = document.createElement("canvas");
    c.width = c.height = Math.min(size, side);
    c.getContext("2d")!.drawImage(
      img,
      (img.width - side) / 2,
      (img.height - side) / 2,
      side,
      side,
      0,
      0,
      c.width,
      c.height,
    );
    return c.toDataURL("image/jpeg", 0.85);
  } finally {
    URL.revokeObjectURL(url);
  }
}

function PersonForm({
  person,
  books,
  onCancel,
  onSaved,
}: {
  person: Person;
  books: AddressBook[];
  onCancel: () => void;
  onSaved: (p: Person) => void;
}) {
  const t = useT();
  const [p, setP] = useState<Person>(() => ({
    ...person,
    emails: person.emails.length ? person.emails : [{ value: "", label: "" }],
    phones: person.phones.length ? person.phones : [{ value: "", label: "" }],
  }));
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const photoInput = useRef<HTMLInputElement>(null);
  // The shown name follows first + last until it is typed in itself.
  const [ownName, setOwnName] = useState(
    !!person.name && person.name !== [person.first, person.last].filter(Boolean).join(" "),
  );
  const set = (patch: Partial<Person>) =>
    setP((x) => {
      const n = { ...x, ...patch };
      if (!ownName && ("first" in patch || "last" in patch))
        n.name = [n.first.trim(), n.last.trim()].filter(Boolean).join(" ");
      return n;
    });
  const accounts = useStore((s) => s.accounts);
  // Named among all the books, so a book reads the same here as on the contact's card.
  const writable = sourceNames(books, accounts).filter(([b]) => !b.readOnly);

  const list = (key: "emails" | "phones", type: string, placeholder: string) => (
    <div className="ct-list-edit">
      {p[key].map((v: Labeled, i: number) => (
        <div className="ct-line" key={i}>
          <input
            className="input"
            type={type}
            placeholder={placeholder}
            value={v.value}
            onChange={(e) =>
              set({
                [key]: p[key].map((x, j) => (j === i ? { ...x, value: e.target.value } : x)),
              })
            }
          />
          <select
            className="select"
            value={v.label}
            onChange={(e) =>
              set({
                [key]: p[key].map((x, j) => (j === i ? { ...x, label: e.target.value } : x)),
              })
            }
          >
            {LABELS.filter((l) => key === "phones" || l !== "mobile").map((l) => (
              <option key={l} value={l}>
                {l ? t(`ct.label.${l}` as "ct.label.home") : "—"}
              </option>
            ))}
          </select>
          <button
            className="btn icon"
            title={t("ct.removeLine")}
            onClick={() => set({ [key]: p[key].filter((_, j) => j !== i) })}
          >
            <X size={14} />
          </button>
        </div>
      ))}
      <span className="link small-note" onClick={() => set({ [key]: [...p[key], { value: "", label: "" }] })}>
        <Plus size={12} /> {t(key === "emails" ? "ct.addEmail" : "ct.addPhone")}
      </span>
    </div>
  );

  const save = async () => {
    setBusy(true);
    setError("");
    try {
      const saved = await api.contactSave(p);
      await useStore.getState().loadContacts();
      onSaved(saved);
    } catch (e) {
      const m = message(e);
      setError(m === "empty" ? t("ct.emptyError") : m === "read-only" ? t("ct.readOnly") : m);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="scroll form ct-view ct-form"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="ct-top">
        <div className="ct-photo" title={t("ct.photo")} onClick={() => photoInput.current?.click()}>
          <PersonAvatar p={p} size={64} />
        </div>
        <div style={{ minWidth: 0, flex: 1 }}>
          <h2>{person.id ? t("ct.editTitle") : t("ct.new")}</h2>
          <div className="data-btns">
            <span className="link small-note" onClick={() => photoInput.current?.click()}>
              {t("ct.photo")}
            </span>
            {p.photo && (
              <span className="link small-note" onClick={() => set({ photo: "" })}>
                {t("ct.photoRemove")}
              </span>
            )}
          </div>
          <input
            ref={photoInput}
            type="file"
            accept="image/*"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = "";
              if (f) void shrink(f).then((photo) => set({ photo }));
            }}
          />
        </div>
      </div>
      <div className="grid ct-grid">
        <label className="k">{t("ct.first")}</label>
        <div className="ct-line">
          <input className="input" autoFocus value={p.first} onChange={(e) => set({ first: e.target.value })} />
          <input
            className="input"
            placeholder={t("ct.last")}
            value={p.last}
            onChange={(e) => set({ last: e.target.value })}
          />
        </div>
        <label className="k">{t("ct.name")}</label>
        <input
          className="input"
          value={p.name}
          onChange={(e) => {
            setOwnName(true);
            set({ name: e.target.value });
          }}
        />
        <label className="k">{t("ct.emails")}</label>
        {list("emails", "email", "name@example.com")}
        <label className="k">{t("ct.phones")}</label>
        {list("phones", "tel", "+380 …")}
        <label className="k">{t("ct.org")}</label>
        <div className="ct-line">
          <input className="input" value={p.org} onChange={(e) => set({ org: e.target.value })} />
          <input
            className="input"
            placeholder={t("ct.jobTitle")}
            value={p.title}
            onChange={(e) => set({ title: e.target.value })}
          />
        </div>
        <label className="k">{t("ct.birthday")}</label>
        <input
          className="input"
          type="date"
          style={{ width: 170 }}
          value={/^\d{4}-\d{2}-\d{2}$/.test(p.birthday) ? p.birthday : ""}
          onChange={(e) => set({ birthday: e.target.value })}
        />
        <label className="k">{t("ct.address")}</label>
        <textarea className="textarea" rows={3} value={p.address} onChange={(e) => set({ address: e.target.value })} />
        <label className="k">{t("ct.url")}</label>
        <input className="input" value={p.url} onChange={(e) => set({ url: e.target.value })} />
        <label className="k">{t("ct.note")}</label>
        <textarea className="textarea" rows={3} value={p.note} onChange={(e) => set({ note: e.target.value })} />
        {writable.length > 0 && (
          <>
            <label className="k">{t("ct.book")}</label>
            <select className="select" value={p.book} onChange={(e) => set({ book: e.target.value })}>
              <option value="local">{t("ct.local")}</option>
              {writable.map(([b, name]) => (
                <option key={b.id} value={b.id}>
                  {name}
                </option>
              ))}
            </select>
          </>
        )}
      </div>
      {error && <div className="hint err">{error}</div>}
      <div className="data-btns ct-actions">
        <button className="btn brand" type="submit" disabled={busy}>
          {busy && <Loader2 size={14} className="spin" />}
          {t("ct.save")}
        </button>
        <button className="btn outline" type="button" onClick={onCancel}>
          {t("ct.cancel")}
        </button>
      </div>
    </form>
  );
}

/** Connect a CardDAV address book: find the server's books, pick, add. */
function AddBookDialog({
  onClose,
  onAdded,
  initial,
}: {
  onClose: () => void;
  onAdded: (id: string) => void;
  initial: string;
}) {
  const t = useT();
  const accounts = useStore((s) => s.accounts);
  const [account, setAccount] = useState<string>(initial || accounts[0]?.id || "");
  const acc = accounts.find((a) => a.id === account);
  // A Google mailbox: its contacts come with its Google sign-in, no server or password to give.
  const google = acc?.oauth === "google";
  const [url, setUrl] = useState("");
  const [user, setUser] = useState(acc?.email ?? "");
  const [password, setPassword] = useState("");
  const [samePassword, setSamePassword] = useState(!!acc);
  const [found, setFound] = useState<FoundBook[] | null>(null);
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const pickAccount = (id: string) => {
    setAccount(id);
    const a = accounts.find((x) => x.id === id);
    setUser(a?.email ?? "");
    setSamePassword(!!a);
    setFound(null);
  };
  const usesAccount = !!acc && samePassword;
  const find = async () => {
    setBusy(true);
    setError("");
    try {
      const books = await api.carddavDiscover(url, user, usesAccount ? "" : password, usesAccount ? account : null);
      setFound(books);
      setChosen(books.map((b) => b.url));
      if (!books.length) setError(t("ct.noneFound"));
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
      let last = "";
      for (const b of found!.filter((b) => chosen.includes(b.url))) {
        const added = await api.carddavAdd(
          {
            id: "",
            name: b.name,
            url: b.url,
            user,
            account: usesAccount ? account : null,
            synced: null,
            error: null,
            readOnly: b.readOnly,
          },
          usesAccount ? "" : password,
        );
        last = added.id;
      }
      await useStore.getState().loadContacts();
      if (last) onAdded(last);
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
            {t("ct.addBook")}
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
            {t("ct.addBookText")}
          </p>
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
          {acc && <div className="hint">{google ? t("dav.googleCard") : t("ct.appPasswordHint")}</div>}
          {found && found.length > 0 && (
            <div className="ct-found">
              {found.map((b) => (
                <label className="check" key={b.url}>
                  <input
                    type="checkbox"
                    checked={chosen.includes(b.url)}
                    onChange={(e) =>
                      setChosen(e.target.checked ? [...chosen, b.url] : chosen.filter((u) => u !== b.url))
                    }
                  />
                  <b>{b.name}</b>
                  {b.readOnly && <span className="dim"> · {t("ct.readOnly")}</span>}
                  <span className="dim mono ct-url">{b.url}</span>
                </label>
              ))}
            </div>
          )}
          {error && (
            <DavProblem
              error={error}
              account={acc}
              kind="card"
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
              <button
                className="btn brand"
                type="submit"
                disabled={busy || (!google && (!user || (!usesAccount && !password) || (!acc && !url)))}
              >
                {busy && <Loader2 size={14} className="spin" />}
                {t("ct.find")}
              </button>
            )}
          </div>
          {!isTauri && <div className="hint">{t("ct.demoNote")}</div>}
        </form>
      </div>
    </div>
  );
}

/**
 * Everyone, this computer's book, then each mailbox: a click lists its contacts, the arrow opens its address books,
 * ticked to be listed or not.
 */
function BookTree({
  people,
  groups,
  scope,
  onScope,
  hidden,
  onToggleBook,
  onAdd,
}: {
  people: Person[];
  groups: SourceGroup<AddressBook>[];
  scope: string;
  onScope: (s: string) => void;
  hidden: string[];
  onToggleBook: (id: string) => void;
  onAdd: (account?: string) => void;
}) {
  const t = useT();
  const opened = useStore((s) => s.collapsed);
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
  const count = (ids: string[]) => people.filter((p) => ids.includes(p.book)).length;
  const shownIds = (items: AddressBook[]) => items.filter((b) => !hidden.includes(b.id)).map((b) => b.id);
  const all = ["local", ...groups.flatMap((g) => shownIds(g.items))];
  return (
    <div className="cal-list book-list">
      <div className="cal-list-head">
        <span>{t("ct.books")}</span>
      </div>
      <Node
        icon={Users}
        label={t("ct.allBooks")}
        active={scope === "all"}
        count={{ n: count(all), unread: false }}
        onClick={() => onScope("all")}
        onContextMenu={(e) => connectMenu(e, t("ct.addAny"), "")}
      />
      <Node
        icon={Monitor}
        label={t("ct.local")}
        active={scope === "local"}
        count={{ n: count(["local"]), unread: false }}
        onClick={() => onScope("local")}
      />
      {groups.map((g) => {
        const key = `booksOpen:${g.key}`;
        return (
          <div key={g.key}>
            <GroupHead
              group={g}
              open={!!opened[key]}
              onToggle={() => useStore.getState().toggleCollapsed(key)}
              active={scope === `g:${g.key}`}
              onPick={() => onScope(`g:${g.key}`)}
              count={g.items.length ? count(shownIds(g.items)) : undefined}
              emptyHint={t("ct.noneHere")}
              onAdd={() => onAdd(g.account?.id)}
              addTitle={t("ct.addBook")}
              onContextMenu={(e) => connectMenu(e, g.account ? t("ct.addFor") : t("ct.addAny"), g.account?.id ?? "")}
            />
            {opened[key] &&
              g.items.map((b) => (
                <div key={b.id} className="cal-item" style={{ paddingLeft: 30 }}>
                  <label className="check" title={b.url}>
                    <input type="checkbox" checked={!hidden.includes(b.id)} onChange={() => onToggleBook(b.id)} />
                    <span className="cal-name">{b.name}</span>
                  </label>
                  {b.error && (
                    <span title={b.error}>
                      <AlertTriangle size={13} className="err-text" />
                    </span>
                  )}
                </div>
              ))}
          </div>
        );
      })}
      {menu && <ContextMenu key={menu.key} x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />}
    </div>
  );
}
