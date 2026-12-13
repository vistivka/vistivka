import {
  Archive,
  Ban,
  FileCode,
  FileDown,
  FileText,
  Flag,
  Sparkles,
  Forward,
  Inbox,
  Info,
  ListTree,
  Mail,
  MailOpen,
  Printer,
  Reply,
  ReplyAll,
  ShieldAlert,
  Trash2,
  UserCheck,
} from "lucide-react";
import { api } from "../lib/api";
import { printMessage, saveEml, savePdf } from "../lib/print";
import { useStore } from "../lib/store";
import type { MessageSummary } from "../lib/types";
import type { MenuItem } from "./ContextMenu";
import { labelMenuItems } from "./Labels";

/** Free mail services: blocking one of these blocks all of its users. */
const PUBLIC_DOMAINS = new Set(
  (
    "gmail.com googlemail.com yahoo.com ymail.com outlook.com hotmail.com live.com msn.com icloud.com me.com " +
    "aol.com gmx.com gmx.de gmx.net web.de mail.com zoho.com proton.me protonmail.com tutanota.com yandex.ru " +
    "yandex.ua yandex.com ya.ru mail.ru bk.ru inbox.ru list.ru rambler.ru ukr.net i.ua meta.ua bigmir.net"
  ).split(" "),
);

/** The block-list entry that covers this address, if any. */
export function blockedBy(address: string, list: string[]): string | undefined {
  const a = address.trim().toLowerCase();
  const domain = a.split("@").pop() ?? "";
  return list.find((e) => (e.startsWith("@") ? domain === e.slice(1) || domain.endsWith(`.${e.slice(1)}`) : e === a));
}

/** Add to or take off the block list; adding offers to undo. */
export async function setBlocked(input: string, blocked: boolean) {
  const s = useStore.getState();
  const entry = input.trim().toLowerCase();
  try {
    const r = await api.senderBlock(entry, blocked);
    useStore.setState({ settings: r.settings });
    if (!blocked) return s.showToast(s.t("msg.unblocked", { entry }));
    const text = s.t("msg.blocked", { entry }) + (r.moved > 0 ? ` ${s.t("msg.blockedMoved", { n: r.moved })}` : "");
    s.showToast(text, "info", { label: s.t("msg.undo"), run: () => void setBlocked(entry, false) });
    // Show what went to Spam (its folders are checked again).
    if (r.moved > 0) s.refresh();
  } catch (e) {
    s.showToast((e as Error).message, "error");
  }
}

/** Right-click menu for messages: the selection, or the one row clicked.
 * `from`: where else to look them up (the info panel's own list). */
export function messageMenu(ids: number[], from: MessageSummary[] = []): MenuItem[] {
  const s = useStore.getState();
  const t = s.t;
  const msgs: MessageSummary[] = ids
    .map(
      (id) =>
        from.find((m) => m.id === id) ??
        s.messages.find((m) => m.id === id) ??
        (s.current?.id === id ? s.current : undefined),
    )
    .filter((m): m is MessageSummary => !!m);
  if (!msgs.length) return [];
  const one = msgs.length === 1;
  const m = msgs[0];
  const role = (x: MessageSummary) =>
    s.folders.find((f) => f.accountId === x.accountId && f.path === x.folder)?.role ?? null;
  const allJunk = msgs.every((x) => role(x) === "junk");
  const noneJunk = msgs.every((x) => role(x) !== "junk");
  const own = msgs.every((x) => role(x) === "sent" || role(x) === "drafts");
  const allSeen = msgs.every((x) => x.seen);
  const noneSeen = msgs.every((x) => !x.seen);
  const allFlagged = msgs.every((x) => x.flagged);

  const items: MenuItem[] = [
    {
      icon: <Reply size={16} />,
      label: t("tb.reply"),
      disabled: !one,
      action: () => void s.compose("reply", { messageId: m.id }),
    },
    {
      icon: <ReplyAll size={16} />,
      label: t("tb.replyAll"),
      disabled: !one,
      action: () => void s.compose("replyAll", { messageId: m.id }),
    },
    {
      icon: <Forward size={16} />,
      label: t("tb.forward"),
      disabled: !one,
      action: () => void s.compose("forward", { messageId: m.id }),
    },
    ...(s.settings.ai.length
      ? [
          {
            icon: <Sparkles size={16} />,
            label: t("ai.replyWith"),
            disabled: !one,
            action: () => s.openAiReply(m.id),
          },
        ]
      : []),

    {
      icon: <MailOpen size={16} />,
      label: t("msg.markRead"),
      disabled: allSeen,
      separated: true,
      action: () => void s.setSeen(true, ids),
    },
    {
      icon: <Mail size={16} />,
      label: t("msg.markUnread"),
      disabled: noneSeen,
      action: () => void s.setSeen(false, ids),
    },
    {
      icon: <Flag size={16} />,
      label: allFlagged ? t("msg.unflag") : t("msg.flag"),
      action: () => void s.toggleFlag(ids, !allFlagged),
    },
    ...labelMenuItems(msgs),

    {
      icon: <FileDown size={16} />,
      label: t("msg.saveEml"),
      disabled: !one,
      separated: true,
      action: () => void saveEml(m.id),
    },
    { icon: <FileText size={16} />, label: t("msg.savePdf"), disabled: !one, action: () => void savePdf(m.id) },
    { icon: <Archive size={16} />, label: t("msg.archive"), action: () => void s.archive(ids) },
    { icon: <Trash2 size={16} />, label: t("tb.delete"), action: () => void s.trash(ids) },
  ];

  // Spam: from anywhere but one's own mail; out of it back to the inbox.
  const sender = m.from.address.trim().toLowerCase();
  const domain = sender.includes("@") ? sender.split("@").pop()! : "";
  const blocked = blockedBy(sender, s.settings.blockedSenders);
  const spamItems: MenuItem[] = [];
  if (allJunk) spamItems.push({ icon: <Inbox size={16} />, label: t("msg.notSpam"), action: () => void s.spam(ids) });
  else if (noneJunk && !own)
    spamItems.push({ icon: <ShieldAlert size={16} />, label: t("msg.toSpam"), action: () => void s.spam(ids) });
  if (one && sender.includes("@") && blocked) {
    spamItems.push({
      icon: <UserCheck size={16} />,
      label: t("msg.unblock", { entry: blocked }),
      action: () => void setBlocked(blocked, false),
    });
  } else if (one && sender.includes("@") && allJunk) {
    spamItems.push({
      icon: <Ban size={16} />,
      label: t("msg.blockAddress", { address: sender }),
      action: () => void setBlocked(sender, true),
    });
    spamItems.push({
      icon: <Ban size={16} />,
      label: t("msg.blockDomain", { domain }),
      danger: true,
      confirm: {
        text: `${t("msg.blockDomainConfirm", { domain })}${PUBLIC_DOMAINS.has(domain) ? ` ${t("msg.blockDomainPublic", { domain })}` : ""}`,
        button: t("msg.blockDomainYes"),
        cancel: t("set.cancel"),
      },
      action: () => void setBlocked(`@${domain}`, true),
    });
  }
  if (spamItems.length) {
    spamItems[0].separated = true;
    items.push(...spamItems);
  }

  items.push(
    {
      icon: <Printer size={16} />,
      label: t("msg.print"),
      disabled: !one,
      separated: true,
      action: () => void printMessage(m.id),
    },
    {
      icon: <Info size={16} />,
      label: t("msg.props"),
      disabled: !one,
      separated: true,
      action: () => s.openMessageInfo(m.id, "props"),
    },
    {
      icon: <ListTree size={16} />,
      label: t("msg.headers"),
      disabled: !one,
      action: () => s.openMessageInfo(m.id, "headers"),
    },
    {
      icon: <FileCode size={16} />,
      label: t("msg.source"),
      disabled: !one,
      action: () => s.openMessageInfo(m.id, "source"),
    },
  );
  return items;
}
