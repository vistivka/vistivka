import { useRef, useState } from "react";
import { DigestTree, newNotes } from "./Digest";
import { type Draggable, useReorder } from "../lib/reorder";
import {
  AlertCircle,
  Archive,
  Bookmark,
  Calendar,
  ChevronRight,
  File,
  Flag,
  Folder as FolderIcon,
  Inbox,
  Loader2,
  Mail,
  MailOpen,
  Mails,
  RefreshCw,
  Sparkles,
  Send,
  SendHorizontal,
  Settings,
  ShieldAlert,
  SquarePen,
  Star,
  Trash2,
  UserCog,
  Users,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { folderName } from "../lib/format";
import { searchFor, useStore, useT, type Module } from "../lib/store";
import { api } from "../lib/api";
import type { Account, Folder, View } from "../lib/types";
import { ContextMenu, nextMenuKey, type MenuItem } from "./ContextMenu";
import { describeOAuthError } from "./OAuthPanel";
import { LabelDot } from "./Labels";

const ROLE_ICONS: Record<string, LucideIcon> = {
  inbox: Inbox,
  sent: Send,
  drafts: File,
  trash: Trash2,
  junk: ShieldAlert,
  archive: Archive,
  all: Mails,
  flagged: Star,
  important: Bookmark,
};

function countFor(f: Folder): { n: number; unread: boolean } | null {
  if (f.role === "drafts") return f.total ? { n: f.total, unread: false } : null;
  if (["trash", "all", "sent", "flagged", "important"].includes(f.role ?? "")) return null;
  return f.unseen ? { n: f.unseen, unread: true } : null;
}

export function Node(props: {
  icon?: LucideIcon;
  label: React.ReactNode;
  depth?: number;
  active?: boolean;
  count?: { n: number; unread: boolean } | null;
  onClick?: () => void;
  onContextMenu?: (e: React.MouseEvent) => void;
  chevron?: { open: boolean; toggle: () => void };
  extra?: React.ReactNode;
  lead?: React.ReactNode;
  className?: string;
  drag?: Draggable;
}) {
  const Icon = props.icon;
  return (
    <div
      className={`node ${props.active ? "active" : ""} ${props.className ?? ""} ${props.drag?.className ?? ""}`}
      style={{ paddingLeft: 8 + (props.depth ?? 0) * 16 }}
      onClick={props.onClick}
      onContextMenu={props.onContextMenu}
      onPointerDown={props.drag?.onPointerDown}
      data-drop={props.drag?.drop}
    >
      {props.chevron && (
        <ChevronRight
          size={14}
          className={`chev ${props.chevron.open ? "open" : ""}`}
          onClick={(e) => {
            e.stopPropagation();
            props.chevron!.toggle();
          }}
        />
      )}
      {Icon && <Icon size={16} className="ico" />}
      {props.lead}
      <span className="label">{props.label}</span>
      {props.extra}
      {props.count && props.count.n > 0 && (
        <span className={`count ${props.count.unread ? "unread" : ""}`}>{props.count.n}</span>
      )}
    </div>
  );
}

const isView = (a: View, b: View) => JSON.stringify(a) === JSON.stringify(b);

/** The left column: the sections on top, under them what the open section lists. */
export function Sidebar({ width, slot }: { width: number; slot: (el: HTMLDivElement | null) => void }) {
  const t = useT();
  const module = useStore((s) => s.module);
  const { setModule } = useStore.getState();
  // Summaries: once there is an AI to write them, or summaries to read.
  const digests = useStore((s) => s.settings.ai.length > 0 || s.settings.digests.length > 0 || s.notes.length > 0);
  const fresh = useStore((s) => newNotes(s.notes, s.notesSeen, s.settings.digests));
  const tab = (m: Module, Icon: LucideIcon, label: string, open = () => setModule(m), badge = 0) => (
    <button className={`btn ${module === m ? "active" : ""}`} title={label} onClick={open}>
      <Icon size={18} />
      {badge > 0 && <span className="nav-badge">{badge}</span>}
    </button>
  );
  return (
    <aside className="sidebar" style={{ width }}>
      <div className="side-nav">
        {tab("mail", Mail, t("nav.mail"))}
        {tab("calendar", Calendar, t("nav.calendar"))}
        {tab("contacts", Users, t("nav.contacts"))}
        {digests && tab("digest", Sparkles, t("nav.digest"), () => useStore.getState().showDigest(), fresh)}
      </div>
      {module === "mail" ? <MailTree /> : module === "digest" ? <DigestTree /> : <div className="scroll" ref={slot} />}
    </aside>
  );
}

function MailTree() {
  const t = useT();
  const accounts = useStore((s) => s.accounts);
  const outbox = useStore((s) => s.outbox);
  const waitingDrafts = useStore((s) => s.waitingDrafts);
  const folders = useStore((s) => s.folders);
  const labels = useStore((s) => s.settings.labels);
  const labelCounts = useStore((s) => s.labelCounts);
  const view = useStore((s) => s.view);
  const search = useStore((s) => searchFor(s, "mail"));
  const status = useStore((s) => s.status);
  const collapsed = useStore((s) => s.collapsed);
  const lang = useStore((s) => s.lang);
  const { setView, toggleCollapsed, openDialog } = useStore.getState();
  const scroller = useRef<HTMLDivElement>(null);
  const reorder = useReorder(
    accounts.map((a) => a.id),
    (ids) => {
      // At once here; the backend's word follows with the next refresh.
      const byId = new Map(accounts.map((a) => [a.id, a]));
      useStore.setState({ accounts: ids.flatMap((id) => byId.get(id) ?? []) });
      void api.accountsReorder(ids).catch((e) => useStore.getState().showToast(String(e?.message ?? e), "error"));
    },
    scroller,
  );

  const enabled = new Set(accounts.filter((a) => a.enabled).map((a) => a.id));
  const unseenIn = (role: string) =>
    folders.filter((f) => f.role === role && enabled.has(f.accountId)).reduce((n, f) => n + f.unseen, 0);
  const inboxUnread = unseenIn("inbox");
  const junkUnread = unseenIn("junk");
  const active = (v: View) => !search && isView(v, view);
  // Some views have two entries ("All inboxes"; each mailbox's inbox, in the
  // group and in its folder tree): light up the one that was clicked.
  const [picked, setPicked] = useState("group");
  const go = (key: string, v: View) => {
    setPicked(key);
    setView(v);
  };
  const allActive = active({ type: "allInbox" });

  // Right-click menus: mailboxes, inboxes, spam.
  const [menu, setMenu] = useState<{ x: number; y: number; items: MenuItem[]; key: number } | null>(null);
  const openMenu = (items: MenuItem[]) => (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: e.clientX, y: e.clientY, items, key: nextMenuKey() });
  };
  const nameOf = (id: string) => accounts.find((a) => a.id === id)?.name ?? id;
  /** Run an operation on each folder; true if none failed (failures are shown). */
  const runAll = async (fs: Folder[], op: (f: Folder) => Promise<unknown>) => {
    const failed = (await Promise.allSettled(fs.map(op))).flatMap((r, i) =>
      r.status === "rejected" ? [`${nameOf(fs[i].accountId)}: ${(r.reason as Error)?.message ?? r.reason}`] : [],
    );
    if (failed.length) useStore.getState().showToast(failed.join(" · "), "error");
    return failed.length === 0;
  };
  const withRole = (role: string, ids?: string[]) =>
    folders.filter((f) => f.role === role && enabled.has(f.accountId) && (!ids || ids.includes(f.accountId)));
  // Only inboxes, even for "all inboxes".
  const markRead = (fs: Folder[]): MenuItem => ({
    icon: <MailOpen size={16} />,
    label: t("ctx.markAllRead"),
    disabled: !fs.some((f) => f.unseen > 0),
    action: () => void runAll(fs, (f) => api.folderMarkRead(f.accountId, f.path)),
  });
  const emptySpam = (fs: Folder[], all: boolean): MenuItem => {
    // The server's count, refreshed on every check.
    const n = fs.reduce((sum, f) => sum + f.total, 0);
    return {
      icon: <Trash2 size={16} />,
      label: t("ctx.emptySpam"),
      danger: true,
      disabled: n === 0,
      confirm: {
        text: `${t(all ? "ctx.emptySpamConfirmAll" : "ctx.emptySpamConfirm")} ${t("ctx.emptySpamCount", { n })}`,
        button: t("ctx.emptySpamYes"),
        cancel: t("set.cancel"),
      },
      action: async () => {
        const ok = await runAll(fs, (f) => api.folderEmpty(f.accountId, f.path));
        const cur = useStore.getState().current;
        if (cur && fs.some((f) => f.accountId === cur.accountId && f.path === cur.folder))
          useStore.setState({ current: null });
        if (ok) useStore.getState().showToast(t("ctx.spamEmptied"));
      },
    };
  };
  const accountMenu = (acc: Account, withInbox: boolean) =>
    openMenu([
      {
        icon: <RefreshCw size={16} />,
        label: t("ctx.refresh"),
        disabled: !acc.enabled,
        action: () =>
          void api.syncAccount(acc.id).catch((e) => useStore.getState().showToast(String(e?.message ?? e), "error")),
      },
      {
        icon: <SquarePen size={16} />,
        label: t("ctx.composeFrom"),
        action: () => void useStore.getState().compose("new", { accountId: acc.id }),
      },
      ...(withInbox ? [markRead(withRole("inbox", [acc.id]))] : []),
      {
        icon: <UserCog size={16} />,
        label: t("ctx.accountSettings"),
        separated: true,
        action: () => openDialog("accounts", acc.id),
      },
    ]);
  const showAll = (key: "group" | "fav") => go(key, { type: "allInbox" });
  const boxKey = (accountId: string) => `box:${accountId}`;
  const inGroup = (accountId: string) => picked === boxKey(accountId) && !collapsed.__inboxes;

  return (
    <>
      <div className="scroll" ref={scroller}>
        <div className="side-title">{t("side.mail")}</div>
        <Node
          icon={Inbox}
          label={t("side.inboxes")}
          className="group-node"
          active={allActive && (picked !== "fav" || !!collapsed.__fav)}
          chevron={{
            open: !collapsed.__inboxes,
            toggle: () => toggleCollapsed("__inboxes"),
          }}
          // Shows every inbox; the list of mailboxes opens only from the arrow.
          onClick={() => showAll("group")}
          onContextMenu={openMenu([markRead(withRole("inbox"))])}
        />
        {!collapsed.__inboxes &&
          accounts.map((acc) => {
            // Each mailbox's own inbox, with how many unread wait there.
            const inbox = folders.find((f) => f.accountId === acc.id && f.role === "inbox");
            const v: View | null = inbox ? { type: "folder", accountId: acc.id, path: inbox.path } : null;
            return (
              <Node
                key={acc.id}
                depth={1}
                drag={reorder("inbox", acc.id)}
                className={acc.enabled ? "" : "dim"}
                label={<span title={acc.email}>{acc.name}</span>}
                active={!!v && active(v) && inGroup(acc.id)}
                onClick={() => v && go(boxKey(acc.id), v)}
                onContextMenu={accountMenu(acc, true)}
                lead={
                  <span className="acc-avatar" style={{ background: acc.color }}>
                    {(acc.name || acc.email).charAt(0).toUpperCase()}
                  </span>
                }
                extra={inbox && inbox.unseen > 0 && <span className="count plus">+{inbox.unseen}</span>}
              />
            );
          })}
        <Node
          icon={Star}
          label={t("side.favorites")}
          className="group-node"
          chevron={{
            open: !collapsed.__fav,
            toggle: () => toggleCollapsed("__fav"),
          }}
          onClick={() => {
            if (collapsed.__fav) toggleCollapsed("__fav");
            showAll("fav");
          }}
        />
        {!collapsed.__fav && (
          <>
            <Node
              depth={1}
              icon={Mails}
              label={t("side.allInboxes")}
              active={allActive && picked === "fav"}
              count={{ n: inboxUnread, unread: true }}
              onClick={() => showAll("fav")}
              onContextMenu={openMenu([markRead(withRole("inbox"))])}
            />
            <Node
              depth={1}
              icon={ShieldAlert}
              label={t("side.junk")}
              active={active({ type: "junk" })}
              count={{ n: junkUnread, unread: false }}
              onClick={() => setView({ type: "junk" })}
              onContextMenu={openMenu([emptySpam(withRole("junk"), true)])}
            />
            <Node
              depth={1}
              icon={SendHorizontal}
              label={t("side.outbox")}
              active={active({ type: "outbox" })}
              count={{ n: outbox.length + waitingDrafts.length, unread: outbox.some((o) => o.failed) }}
              onClick={() => setView({ type: "outbox" })}
            />
            <Node
              depth={1}
              icon={Mail}
              label={t("side.unread")}
              active={active({ type: "unread" })}
              count={{ n: inboxUnread, unread: false }}
              onClick={() => setView({ type: "unread" })}
            />
            <Node
              depth={1}
              icon={Flag}
              label={t("side.flagged")}
              active={active({ type: "flagged" })}
              onClick={() => setView({ type: "flagged" })}
            />
            {labels.map((l) => (
              <Node
                key={l.id}
                depth={1}
                lead={
                  <span className="ico label-ico">
                    <LabelDot color={l.color} size={10} />
                  </span>
                }
                label={l.name}
                active={active({ type: "label", id: l.id })}
                count={{ n: labelCounts[l.id]?.unseen ?? 0, unread: false }}
                onClick={() => setView({ type: "label", id: l.id })}
                onContextMenu={openMenu([
                  {
                    icon: <Settings size={16} />,
                    label: t("lbl.manage"),
                    action: () => openDialog("settings", "labels"),
                  },
                ])}
              />
            ))}
          </>
        )}

        {accounts.map((acc) => {
          const fs = folders.filter((f) => f.accountId === acc.id && f.selectable);
          const inbox = fs.find((f) => f.role === "inbox");
          const st = status[acc.id];
          const open = !collapsed[acc.id];
          const block = reorder("tree", acc.id);
          return (
            <div
              key={acc.id}
              className={`acc-block ${acc.enabled ? "" : "off"} ${block.className}`}
              data-drop={block.drop}
            >
              <Node
                className="account"
                drag={{ onPointerDown: block.onPointerDown }}
                label={acc.name}
                onContextMenu={accountMenu(acc, false)}
                chevron={{ open, toggle: () => toggleCollapsed(acc.id) }}
                onClick={() =>
                  inbox
                    ? go("tree", {
                        type: "folder",
                        accountId: acc.id,
                        path: inbox.path,
                      })
                    : toggleCollapsed(acc.id)
                }
                lead={
                  <span className="acc-avatar" style={{ background: acc.color }}>
                    {(acc.name || acc.email).charAt(0).toUpperCase()}
                  </span>
                }
                extra={
                  <>
                    {st?.state === "syncing" && <Loader2 size={13} className="spin ico" />}
                    {st?.state === "error" && (
                      <span
                        title={
                          st.error?.includes("REAUTH")
                            ? describeOAuthError(t, st.error)
                            : st.error?.includes("the system keychain did not answer")
                              ? t("sync.keychain")
                              : `${t("sync.error")}: ${st.error ?? ""}`
                        }
                        onClick={(e) => {
                          e.stopPropagation();
                          openDialog("accounts", acc.id);
                        }}
                      >
                        <AlertCircle size={14} className="err" />
                      </span>
                    )}
                    {!open && inbox && inbox.unseen > 0 && <span className="count unread">{inbox.unseen}</span>}
                  </>
                }
              />
              {open &&
                fs.map((f) => {
                  const v: View = {
                    type: "folder",
                    accountId: acc.id,
                    path: f.path,
                  };
                  return (
                    <Node
                      key={f.path}
                      depth={1 + f.depth}
                      icon={(f.role && ROLE_ICONS[f.role]) || FolderIcon}
                      label={folderName(f, lang)}
                      active={active(v) && !(f.role === "inbox" && inGroup(acc.id))}
                      count={countFor(f)}
                      onClick={() => go("tree", v)}
                      onContextMenu={
                        f.role === "inbox"
                          ? openMenu([markRead(withRole("inbox", [acc.id]))])
                          : f.role === "junk"
                            ? openMenu([emptySpam(withRole("junk", [acc.id]), false)])
                            : undefined
                      }
                    />
                  );
                })}
            </div>
          );
        })}
      </div>
      {menu && (
        // A new key per menu: it starts afresh, not in the last one's confirmation.
        <ContextMenu key={menu.key} x={menu.x} y={menu.y} onClose={() => setMenu(null)} items={menu.items} />
      )}
    </>
  );
}
