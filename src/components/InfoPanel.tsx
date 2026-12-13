import { Fragment, useEffect, useMemo, useState } from "react";
import { Contact, Download, FileText, Info, Loader2, Mail, Sparkles, SquarePen, UserPlus } from "lucide-react";
import { api } from "../lib/api";
import { displayName, fileSize, groupLabel, shortTime } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { FileRef, Files, MessageSummary } from "../lib/types";
import { MailChat } from "./AiTools";
import { sourceNames } from "./SourceGroups";
import { LetterJournal } from "./Journal";
import { Avatar } from "./common";
import { ContextMenu, nextMenuKey } from "./ContextMenu";
import { messageMenu } from "./MessageMenu";

type Mode = "info" | "chat";
const MODE_KEY = "vistivka.infoMode";

export function InfoPanel({ width }: { width: number }) {
  const t = useT();
  const current = useStore((s) => s.current);
  const box = useStore((s) => (s.view.type === "folder" ? s.view.accountId : null));
  const [mode, setModeState] = useState<Mode>(() => (localStorage.getItem(MODE_KEY) === "chat" ? "chat" : "info"));
  const setMode = (m: Mode) => {
    localStorage.setItem(MODE_KEY, m);
    setModeState(m);
  };
  return (
    <aside className="info" style={{ width }}>
      {/* The same buttons as the left column's Mail, Calendar and Contacts. */}
      <div className="side-nav">
        <button
          className={`btn ${mode === "info" ? "active" : ""}`}
          title={t("info.title")}
          onClick={() => setMode("info")}
        >
          <Info size={18} />
        </button>
        <button
          className={`btn ${mode === "chat" ? "active" : ""}`}
          title={current ? t("info.chat") : box ? t("info.chatBox") : t("info.chatAll")}
          onClick={() => setMode("chat")}
        >
          <Sparkles size={18} />
        </button>
      </div>
      {mode === "chat" ? <MailChat message={current} /> : current && <About current={current} />}
    </aside>
  );
}

const ADD_TO_KEY = "vistivka.addContactTo";

/**
 * Add the sender to the contacts: with no address book on a server, straight to this computer's; otherwise ticked
 * books, the mailbox's own first time, then the last choice. A known sender's card opens instead.
 */
function AddContact({
  name,
  address,
  accountId,
  known,
}: {
  name: string;
  address: string;
  accountId: string;
  known: boolean;
}) {
  const t = useT();
  const view = useStore((s) => s.contacts);
  const accounts = useStore((s) => s.accounts);
  const [at, setAt] = useState<DOMRect | null>(null);
  const [chosen, setChosen] = useState<string[]>([]);
  useEffect(() => {
    if (!useStore.getState().contacts) void useStore.getState().loadContacts();
  }, []);
  const books = sourceNames(view?.books ?? [], accounts).filter(([b]) => !b.readOnly);
  const st = useStore.getState();
  const open = (e: React.MouseEvent<HTMLButtonElement>) => {
    if (known || !books.length) return void st.addToContacts(name, address);
    const ids = new Set(["local", ...books.map(([b]) => b.id)]);
    let pick: string[] = [];
    try {
      pick = (JSON.parse(localStorage.getItem(ADD_TO_KEY) ?? "[]") as string[]).filter((id) => ids.has(id));
    } catch {
      /* the default */
    }
    if (!pick.length) pick = [books.find(([b]) => b.account === accountId)?.[0].id ?? "local"];
    setChosen(pick);
    setAt(e.currentTarget.getBoundingClientRect());
  };
  const add = () => {
    localStorage.setItem(ADD_TO_KEY, JSON.stringify(chosen));
    setAt(null);
    void st.addToContacts(name, address, chosen).catch((e) => st.showToast(String(e?.message ?? e), "error"));
  };
  const tick = (id: string) => setChosen((c) => (c.includes(id) ? c.filter((x) => x !== id) : [...c, id]));
  const choices: [string, string][] = [["local", t("ct.local")], ...books.map(([b, n]): [string, string] => [b.id, n])];
  return (
    <>
      <button className="btn icon" title={known ? t("ct.open") : t("ct.addSender")} onClick={open}>
        {known ? <Contact size={17} /> : <UserPlus size={17} />}
      </button>
      {at && (
        <>
          <div style={{ position: "fixed", inset: 0, zIndex: 49 }} onMouseDown={() => setAt(null)} />
          <div
            className="menu add-contact"
            style={{ top: at.bottom + 4, right: Math.max(4, window.innerWidth - at.right) }}
            onKeyDown={(e) => e.key === "Escape" && setAt(null)}
          >
            <div className="add-contact-title">{t("ct.addTo")}</div>
            {choices.map(([id, label]) => (
              <label key={id} className="menu-item check">
                <input type="checkbox" checked={chosen.includes(id)} onChange={() => tick(id)} />
                {label}
              </label>
            ))}
            <div className="add-contact-btns">
              <button className="btn brand sm" disabled={!chosen.length} autoFocus onClick={add}>
                {t("ct.addHere")}
              </button>
            </div>
          </div>
        </>
      )}
    </>
  );
}

/** Who wrote the open letter, the mail with them, and the files of both. */
function About({ current }: { current: MessageSummary }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const messages = useStore((s) => s.messages);
  const [tab, setTab] = useState<"history" | "attachments">("history");
  const [items, setItems] = useState<MessageSummary[]>([]);
  const address = current.from.address;
  const known = useStore((s) => (address ? s.personOf(address) : null));
  // Only the mailbox the open message is in.
  const accountId = current.accountId;
  // The panel's own selection (Ctrl / Shift + click) and right-click menu.
  const [sel, setSel] = useState<number[]>([]);
  const [anchor, setAnchor] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; ids: number[]; outside: boolean; key: number } | null>(null);

  useEffect(() => {
    if (!address) {
      setItems([]);
      return;
    }
    let alive = true;
    api
      .history(address, accountId)
      .then((r) => alive && setItems(r))
      .catch(() => alive && setItems([]));
    return () => {
      alive = false;
    };
  }, [address, accountId, messages]);

  useEffect(() => {
    setSel([current.id]);
    setAnchor(current.id);
  }, [current.id]);

  const groups = useMemo(() => {
    const out: { label: string; items: MessageSummary[] }[] = [];
    for (const m of items) {
      const label = groupLabel(m.date, lang);
      if (out.length && out[out.length - 1].label === label) out[out.length - 1].items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [items, lang]);

  // Messages gone from the list (deleted, moved) drop out of the selection.
  const shown = new Set(items.map((m) => m.id));
  const selected = sel.filter((id) => shown.has(id));
  const click = (e: React.MouseEvent, id: number) => {
    if (e.shiftKey && anchor != null) {
      const a = items.findIndex((m) => m.id === anchor);
      const b = items.findIndex((m) => m.id === id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        setSel(items.slice(lo, hi + 1).map((m) => m.id));
        return;
      }
    }
    setAnchor(id);
    if (e.ctrlKey || e.metaKey) {
      setSel(selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id]);
      return;
    }
    setSel([id]);
    openLetter(id);
  };
  // Inside the selection: all of it; any other row: that one alone.
  const rightClick = (e: React.MouseEvent, id: number) => {
    e.preventDefault();
    const inside = selected.includes(id);
    setMenu({ x: e.clientX, y: e.clientY, ids: inside ? selected : [id], outside: !inside, key: nextMenuKey() });
  };

  return (
    <>
      <div className="contact">
        <Avatar name={current.from.name} address={address} size={44} />
        <div style={{ minWidth: 0, flex: 1 }}>
          <div className="n">{displayName(current.from)}</div>
          <div className="a">
            {t("info.addressLabel")}: {address}
          </div>
        </div>
        <AddContact name={current.from.name} address={address} accountId={current.accountId} known={!!known} />
        <button
          className="btn icon"
          title={t("info.write")}
          onClick={() => void useStore.getState().compose("new", { to: address })}
        >
          <SquarePen size={17} />
        </button>
      </div>
      <LetterJournal id={current.id} />
      <div className="tabs">
        <button className={`tab ${tab === "history" ? "on" : ""}`} onClick={() => setTab("history")}>
          {t("info.history")}
        </button>
        <button className={`tab ${tab === "attachments" ? "on" : ""}`} onClick={() => setTab("attachments")}>
          {t("info.attachments")}
        </button>
      </div>
      {tab === "attachments" ? (
        <FileList current={current} items={items} />
      ) : (
        <div
          className="hist"
          // Focused by a click on its letters: the Delete key then removes the letters chosen here, not the list's
          // (the window's own handler never sees the key).
          tabIndex={-1}
          onKeyDown={(e) => {
            if (e.key !== "Delete" || !selected.length) return;
            e.preventDefault();
            e.stopPropagation();
            void useStore.getState().trash(selected);
          }}
        >
          {groups.length === 0 && <div className="empty">{t("info.noHistory")}</div>}
          {groups.map((g) => (
            <Fragment key={g.label}>
              <div className="group">{g.label}</div>
              {g.items.map((m) => (
                <div
                  key={m.id}
                  className={`hist-item ${selected.includes(m.id) ? "on" : ""} ${
                    menu?.outside && menu.ids[0] === m.id ? "ctx" : ""
                  }`}
                  onClick={(e) => click(e, m.id)}
                  onContextMenu={(e) => rightClick(e, m.id)}
                >
                  <div className="l1">
                    <span style={{ fontWeight: m.seen ? 400 : 650 }}>{displayName(m.from)}</span>
                    <span style={{ color: "var(--text-faint)", fontSize: 11.5 }}>{shortTime(m.date, lang)}</span>
                  </div>
                  <div className="l2">{m.subject || t("list.noSubject")}</div>
                </div>
              ))}
            </Fragment>
          ))}
        </div>
      )}
      {menu && (
        <ContextMenu
          key={menu.key}
          x={menu.x}
          y={menu.y}
          items={messageMenu(menu.ids, items)}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

function openLetter(id: number) {
  const s = useStore.getState();
  if (s.messages.some((m) => m.id === id)) s.select(id);
  else void s.openMessage(id);
}

/** The files of the open letter, then those of the earlier mail with the same person. */
function FileList({ current, items }: { current: MessageSummary; items: MessageSummary[] }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const ids = useMemo(
    () => [current.id, ...items.filter((m) => m.hasAttachments && m.id !== current.id).map((m) => m.id)],
    [current.id, items],
  );
  const key = ids.join(",");
  const [got, setGot] = useState<{ key: string; files: Files } | null>(null);
  useEffect(() => {
    let alive = true;
    api
      .messageFiles(ids)
      .then((files) => alive && setGot({ key, files }))
      .catch(() => alive && setGot({ key, files: { files: [], missing: ids.length } }));
    return () => {
      alive = false;
    };
  }, [key]);
  const byId = useMemo(() => new Map([current, ...items].map((m) => [m.id, m])), [current, items]);
  const files = got?.key === key ? got.files : null;
  if (!files) {
    return (
      <div className="empty">
        <Loader2 size={18} className="spin" />
      </div>
    );
  }
  const own = files.files.filter((f) => f.messageId === current.id);
  const rest = files.files.filter((f) => f.messageId !== current.id);

  // A letter not read yet names its files but not their places in it: reading it finds them.
  const indexOf = async (f: FileRef): Promise<number> => {
    if (f.index != null) return f.index;
    const full = await api.messageGet(f.messageId, true);
    const same = files.files.filter((x) => x.messageId === f.messageId);
    const a = full.attachments.find((x) => x.filename === f.name) ?? full.attachments[same.indexOf(f)];
    if (!a) throw new Error(t("info.fileGone"));
    f.index = a.index;
    return a.index;
  };
  const fail = (e: unknown) => useStore.getState().showToast((e as Error).message ?? String(e), "error");
  const open = (f: FileRef) =>
    indexOf(f)
      .then((i) => api.attachmentOpen(f.messageId, i))
      .catch(fail);
  const save = (f: FileRef) =>
    indexOf(f)
      .then((i) => api.attachmentSave(f.messageId, i))
      .then((path) => path && useStore.getState().showToast(t("toast.savedTo", { path })))
      .catch(fail);

  const row = (f: FileRef, i: number) => {
    const m = byId.get(f.messageId);
    return (
      <div
        key={`${f.messageId}-${i}`}
        className="file-row"
        title={`${t("reader.open")}: ${f.name}`}
        onClick={() => void open(f)}
      >
        <FileText size={18} />
        <div className="meta">
          <div className="fname">{f.name}</div>
          <div className="fsub">
            {fileSize(f.size)}
            {m && f.messageId !== current.id && ` · ${m.subject || t("list.noSubject")} · ${shortTime(m.date, lang)}`}
          </div>
        </div>
        {f.messageId !== current.id && (
          <button
            className="btn icon"
            title={t("info.showLetter")}
            onClick={(e) => {
              e.stopPropagation();
              openLetter(f.messageId);
            }}
          >
            <Mail size={15} />
          </button>
        )}
        <button
          className="btn icon"
          title={t("reader.save")}
          onClick={(e) => {
            e.stopPropagation();
            void save(f);
          }}
        >
          <Download size={15} />
        </button>
      </div>
    );
  };
  return (
    <div className="hist">
      {own.length > 0 && (
        <>
          <div className="group">{t("info.thisLetter")}</div>
          {own.map(row)}
        </>
      )}
      {rest.length > 0 && (
        <>
          <div className="group">{t("info.correspondence")}</div>
          {rest.map(row)}
        </>
      )}
      {files.files.length === 0 && <div className="empty">{t("info.noFiles")}</div>}
      {files.missing > 0 && <div className="hint file-note">{t("info.filesOffline", { n: files.missing })}</div>}
    </div>
  );
}
