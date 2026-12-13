import { Monitor, Plus, Server } from "lucide-react";
import type { Account } from "../lib/types";
import { Node } from "./Sidebar";

/** A calendar or an address book on a server: signed in to with a mailbox's password, or with its own. */
interface Source {
  url: string;
  user: string;
  account: string | null;
}

export interface SourceGroup<T> {
  key: string;
  /** The mailbox it stands for; none for a server signed in to apart from any mailbox. */
  account: Account | null;
  label: string;
  items: T[];
}

/**
 * Server calendars or address books the way the mail is listed: under each mailbox, in the folder list's order,
 * with the mailboxes that have none too, so every mailbox is in its place; then the servers signed in to on
 * their own. Things kept on this computer have no address and are left out: they get their own line.
 */
export function groupByMailbox<T extends Source>(items: T[], accounts: Account[]): SourceGroup<T>[] {
  const groups: SourceGroup<T>[] = accounts.map((a) => ({
    key: a.id,
    account: a,
    label: a.name || a.email,
    items: [],
  }));
  const byKey = new Map(groups.map((g) => [g.key, g]));
  for (const item of items) {
    if (!item.url) continue;
    let group = item.account ? byKey.get(item.account) : undefined;
    if (!group) {
      const host = hostOf(item.url);
      const key = `server:${item.user}@${host}`;
      group = byKey.get(key);
      if (!group) {
        group = { key, account: null, label: item.user ? `${item.user} · ${host}` : host, items: [] };
        byKey.set(key, group);
        groups.push(group);
      }
    }
    group.items.push(item);
  }
  return groups;
}

/**
 * What to call each one where it stands alone, in a picker or under a contact's name: by its mailbox's address,
 * since servers name their one address book alike ("Address book", "card"); with its own name as well when the
 * mailbox has more than one. In the left column's order.
 */
export function sourceNames<T extends Source & { name: string }>(items: T[], accounts: Account[]): [T, string][] {
  return groupByMailbox(items, accounts).flatMap((g) => {
    const who = g.account?.email || g.label;
    return g.items.map((it): [T, string] => [it, g.items.length > 1 ? `${who} · ${it.name}` : who]);
  });
}

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/**
 * A group's line: the mailbox's letter and colour, as in the folder list. A click shows what the group holds, the
 * arrow on the left opens the list of its calendars or books; "+" connects some, only while it has none. Dim when
 * it holds nothing.
 */
export function GroupHead({
  group,
  open,
  onToggle,
  active,
  onPick,
  count,
  emptyHint,
  onAdd,
  addTitle,
  onContextMenu,
}: {
  group: SourceGroup<unknown>;
  open: boolean;
  onToggle: () => void;
  active?: boolean;
  onPick?: () => void;
  count?: number;
  emptyHint: string;
  onAdd?: () => void;
  addTitle?: string;
  onContextMenu?: (e: React.MouseEvent) => void;
}) {
  const empty = group.items.length === 0;
  const acc = group.account;
  return (
    <div title={empty ? emptyHint : undefined}>
      <Node
        className={`account source-head ${empty ? "no-items" : ""}`}
        label={group.label}
        icon={acc ? undefined : Server}
        active={active}
        count={count != null ? { n: count, unread: false } : null}
        chevron={empty ? undefined : { open, toggle: onToggle }}
        onClick={empty ? undefined : (onPick ?? onToggle)}
        onContextMenu={onContextMenu}
        lead={
          acc ? (
            <>
              {/* Where the arrow would be, so the letters line up. */}
              {empty && <span className="chev-space" />}
              <span className="acc-avatar" style={{ background: acc.color }}>
                {(acc.name || acc.email).charAt(0).toUpperCase()}
              </span>
            </>
          ) : undefined
        }
        extra={
          acc && onAdd && empty ? (
            <button
              className="btn icon node-btn"
              title={addTitle}
              onClick={(e) => {
                e.stopPropagation();
                onAdd();
              }}
            >
              <Plus size={14} />
            </button>
          ) : undefined
        }
      />
    </div>
  );
}

/**
 * Where an event or a contact comes from, the way a letter shows its mailbox: a chip with the mailbox's colour (or
 * the calendar's own) and its address, or this computer.
 */
export function SourceChip({
  label,
  color,
  local,
  title,
}: {
  label: string;
  /** The mailbox's or the calendar's colour; none for a server signed in to on its own. */
  color?: string;
  local?: boolean;
  title?: string;
}) {
  return (
    <span className="chip source-chip" title={title}>
      {local ? (
        <Monitor size={12} />
      ) : color ? (
        <span className="acc-avatar" style={{ width: 10, height: 10, borderRadius: 3, background: color }} />
      ) : (
        <Server size={12} />
      )}
      <span className="source-chip-text">{label}</span>
    </span>
  );
}
