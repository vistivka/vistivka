import { Fragment, memo, useCallback, useMemo, useState } from "react";
import { ChevronDown, Search, Flag, Loader2, Mail, MailOpen, Paperclip, Trash2, CloudOff } from "lucide-react";
import type { Lang } from "../i18n";
import { displayName, folderName, groupLabel, shortTime } from "../lib/format";
import { searchFor, useStore, useT } from "../lib/store";
import type { Addr, MessageSummary } from "../lib/types";
import { Avatar, Logo } from "./common";
import { ContextMenu, nextMenuKey } from "./ContextMenu";
import { messageMenu } from "./MessageMenu";
import { openDataFolder } from "./DataSettings";
import { OutboxList } from "./OutboxList";
import { LabelChips } from "./Labels";

const Row = memo(function Row(props: {
  m: MessageSummary;
  selected: boolean;
  /** Right-clicked outside the selection: the menu is about this row. */
  ctx: boolean;
  onMenu: (id: number, x: number, y: number) => void;
  stripe: string | null;
  /** In a Drafts folder: a double click goes on with it. */
  draft: boolean;
  who: Addr;
  lang: Lang;
  noSubject: string;
  labels: { read: string; unread: string; flag: string; del: string };
}) {
  const { m, selected, stripe, who, lang, labels } = props;
  const s = useStore.getState();
  const stop = (e: React.MouseEvent) => e.stopPropagation();
  return (
    <div
      className={`row ${selected ? "selected" : ""} ${m.seen ? "" : "unread"} ${props.ctx ? "ctx" : ""}`}
      data-msg-id={m.id}
      onMouseDown={(e) => {
        if (e.button === 0) s.select(m.id, { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
      }}
      onDoubleClick={() => props.draft && void s.compose("draft", { messageId: m.id })}
      onContextMenu={(e) => {
        e.preventDefault();
        props.onMenu(m.id, e.clientX, e.clientY);
      }}
    >
      {stripe && <span className="acc-stripe" style={{ background: stripe }} />}
      {!m.seen && <span className="dot" />}
      <Avatar name={who.name} address={who.address} size={34} />
      <div className="body">
        <div className="line">
          <span className="from">{displayName(who) || "—"}</span>
          <span className="time hide-on-hover">{shortTime(m.date, lang)}</span>
          <span className="hover-actions" onMouseDown={stop}>
            <button
              className="mini"
              title={m.seen ? labels.unread : labels.read}
              onClick={() => void s.setSeen(!m.seen, [m.id])}
            >
              {m.seen ? <Mail size={14} /> : <MailOpen size={14} />}
            </button>
            <button className="mini" title={labels.flag} onClick={() => void s.toggleFlag([m.id])}>
              <Flag size={14} fill={m.flagged ? "currentColor" : "none"} />
            </button>
            <button className="mini" title={labels.del} onClick={() => void s.trash([m.id])}>
              <Trash2 size={14} />
            </button>
          </span>
        </div>
        <div className="line">
          <span className="subj">{m.subject || props.noSubject}</span>
          {m.labels.length > 0 && <LabelChips ids={m.labels} max={2} />}
          {m.hasAttachments && <Paperclip size={13} className="clip" />}
          {m.flagged && <Flag size={13} className="flag" fill="currentColor" />}
        </div>
        <div className="prev">{m.preview || " "}</div>
      </div>
    </div>
  );
});

/** "Search on the server" over search results, and how that search went. */
function ServerSearchBar() {
  const t = useT();
  const server = useStore((s) => s.server);
  const accounts = useStore((s) => s.accounts);
  const run = () => void useStore.getState().searchServer();
  if (!server)
    return (
      <div className="server-search">
        <button className="btn outline sm" onClick={run}>
          <Search size={14} />
          {t("search.server")}
        </button>
        <span className="hint">{t("search.serverHint")}</span>
      </div>
    );
  if (server.busy)
    return (
      <div className="server-search">
        <Loader2 size={14} className="spin" />
        <span>{t("search.serverBusy")}</span>
      </div>
    );
  const enabled = accounts.filter((a) => a.enabled).length;
  const allFailed = server.error != null || (server.failed.length > 0 && server.failed.length >= enabled);
  const offline = server.error == null && server.failed.length > 0 && server.failed.every((f) => f.offline);
  if (allFailed)
    return (
      <div
        className="server-search warn"
        title={server.error ?? server.failed.map((f) => `${f.email}: ${f.error}`).join("\n")}
      >
        <CloudOff size={14} />
        <span>{offline ? t("search.serverOffline") : t("search.serverFailed")}</span>
        <button className="btn outline sm" onClick={run}>
          {t("search.retry")}
        </button>
      </div>
    );
  return (
    <div className="server-search">
      <Search size={14} />
      <span>
        {t("search.serverFound", { n: server.ids.length })}
        {server.truncated && ` ${t("search.serverMore")}`}
      </span>
      {server.failed.length > 0 && (
        <span className="warn" title={server.failed.map((f) => `${f.email}: ${f.error}`).join("\n")}>
          {t("search.serverPartly", {
            list: server.failed.map((f) => `${f.email}${f.offline ? ` (${t("search.noConnection")})` : ""}`).join(", "),
          })}
        </span>
      )}
      {server.failed.length > 0 && (
        <button className="btn outline sm" onClick={run}>
          {t("search.retry")}
        </button>
      )}
    </div>
  );
}

function Welcome() {
  const t = useT();
  return (
    <div className="empty">
      <Logo size={72} />
      <h2>{t("welcome.title")}</h2>
      <p>{t("welcome.text")}</p>
      <button
        className="btn brand"
        style={{ marginTop: 8 }}
        onClick={() => useStore.getState().openDialog("accounts", "new")}
      >
        {t("welcome.add")}
      </button>
      <span className="link" style={{ marginTop: 4 }} onClick={() => void openDataFolder()}>
        {t("welcome.openData")}
      </span>
    </div>
  );
}

export function MessageList({ width }: { width: number }) {
  const t = useT();
  const messages = useStore((s) => s.messages);
  const selected = useStore((s) => s.selected);
  const view = useStore((s) => s.view);
  const search = useStore((s) => searchFor(s, "mail"));
  const unreadOnly = useStore((s) => s.unreadOnly);
  const listLoading = useStore((s) => s.listLoading);
  const loadingOlder = useStore((s) => s.loadingOlder);
  const limit = useStore((s) => s.limit);
  const accounts = useStore((s) => s.accounts);
  const folders = useStore((s) => s.folders);
  const lang = useStore((s) => s.lang);
  const [closedGroups, setClosedGroups] = useState<Record<string, boolean>>({});
  // A row inside the selection acts on all of it; any other row on itself
  // alone, without opening it (that would mark it read).
  const [menu, setMenu] = useState<{ x: number; y: number; ids: number[]; outside: boolean; key: number } | null>(null);
  const onMenu = useCallback((id: number, x: number, y: number) => {
    const sel = useStore.getState().selected;
    const inside = sel.includes(id);
    setMenu({ x, y, ids: inside ? sel : [id], outside: !inside, key: nextMenuKey() });
  }, []);

  const labelDefs = useStore((s) => s.settings.labels);
  const folder =
    view.type === "folder" ? folders.find((f) => f.accountId === view.accountId && f.path === view.path) : undefined;
  const sentLike = folder?.role === "sent" || folder?.role === "drafts";
  const draftFolders = useMemo(
    () => new Set(folders.filter((f) => f.role === "drafts").map((f) => `${f.accountId}\n${f.path}`)),
    [folders],
  );
  const colors = useMemo(() => Object.fromEntries(accounts.map((a) => [a.id, a.color])), [accounts]);
  const showStripe = (view.type !== "folder" || !!search) && accounts.length > 1;

  const list = unreadOnly ? messages.filter((m) => !m.seen) : messages;
  const groups = useMemo(() => {
    const out: { label: string; items: MessageSummary[] }[] = [];
    const now = new Date();
    for (const m of list) {
      const label = groupLabel(m.date, lang, now);
      if (out.length && out[out.length - 1].label === label) out[out.length - 1].items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [list, lang]);

  const selSet = useMemo(() => new Set(selected), [selected]);
  const labels = {
    read: t("list.markRead"),
    unread: t("list.markUnread"),
    flag: t("tb.flag"),
    del: t("tb.delete"),
  };

  let title: string;
  if (search) title = t("list.searchResults", { q: search });
  else if (view.type === "allInbox") title = t("side.allInboxes");
  else if (view.type === "unread") title = t("side.unread");
  else if (view.type === "flagged") title = t("side.flagged");
  else if (view.type === "junk") title = t("side.junk");
  else if (view.type === "outbox") title = t("side.outbox");
  else if (view.type === "label") title = labelDefs.find((l) => l.id === view.id)?.name ?? "";
  else {
    const acc = accounts.find((a) => a.id === view.accountId);
    title = `${folder ? folderName(folder, lang) : view.path}${acc && accounts.length > 1 ? ` · ${acc.name}` : ""}`;
  }

  const canLoadMore =
    !search && (view.type === "folder" ? !!folder && folder.total > messages.length : messages.length >= limit);

  return (
    <section className="list" style={{ width }}>
      <div className="list-head">
        <div className="title" title={title}>
          {title}
        </div>
        {listLoading && <Loader2 size={14} className="spin" style={{ color: "var(--text-faint)" }} />}
        <span className="sub">{list.length > 0 ? list.length : ""}</span>
        {view.type !== "outbox" && (
          <button
            className={`btn icon ${unreadOnly ? "active" : ""}`}
            title={t("list.unreadOnly")}
            onClick={() => useStore.getState().setUnreadOnly(!unreadOnly)}
          >
            <Mail size={16} />
          </button>
        )}
      </div>
      {search && accounts.length > 0 && <ServerSearchBar />}
      {accounts.length === 0 ? (
        <Welcome />
      ) : view.type === "outbox" && !search ? (
        <OutboxList />
      ) : list.length === 0 ? (
        <div className="empty">{listLoading ? t("list.loading") : t("list.empty")}</div>
      ) : (
        <div className="scroll">
          {groups.map((g) => (
            <Fragment key={g.label}>
              <div
                className="group"
                onClick={() =>
                  setClosedGroups({
                    ...closedGroups,
                    [g.label]: !closedGroups[g.label],
                  })
                }
              >
                <ChevronDown
                  size={14}
                  style={{
                    transform: closedGroups[g.label] ? "rotate(-90deg)" : undefined,
                  }}
                />
                {g.label}
              </div>
              {!closedGroups[g.label] &&
                g.items.map((m) => (
                  <Row
                    key={m.id}
                    m={m}
                    selected={selSet.has(m.id)}
                    ctx={!!menu?.outside && menu.ids[0] === m.id}
                    onMenu={onMenu}
                    stripe={showStripe ? (colors[m.accountId] ?? null) : null}
                    draft={draftFolders.has(`${m.accountId}\n${m.folder}`)}
                    who={sentLike ? (m.to[0] ?? m.from) : m.from}
                    lang={lang}
                    noSubject={t("list.noSubject")}
                    labels={labels}
                  />
                ))}
            </Fragment>
          ))}
          {canLoadMore && (
            <div className="more">
              <button
                className="btn outline"
                disabled={loadingOlder}
                onClick={() => void useStore.getState().loadOlder()}
              >
                {loadingOlder && <Loader2 size={14} className="spin" />}
                {t("list.loadMore")}
              </button>
            </div>
          )}
        </div>
      )}
      {menu && (
        <ContextMenu key={menu.key} x={menu.x} y={menu.y} items={messageMenu(menu.ids)} onClose={() => setMenu(null)} />
      )}
    </section>
  );
}
