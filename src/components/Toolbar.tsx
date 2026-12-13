import {
  Archive,
  Flag,
  Forward,
  Mail,
  MailOpen,
  PanelRight,
  Reply,
  ReplyAll,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useStore, useT } from "../lib/store";

/** Actions on the chosen letters, on top of the reading pane. */
export function Toolbar() {
  const t = useT();
  const selected = useStore((s) => s.selected);
  const messages = useStore((s) => s.messages);
  const folders = useStore((s) => s.folders);
  const view = useStore((s) => s.view);
  const settings = useStore((s) => s.settings);
  const st = useStore.getState();

  const sel = selected.length;
  const selMsgs = messages.filter((m) => selected.includes(m.id));
  const allSeen = selMsgs.length > 0 && selMsgs.every((m) => m.seen);
  const allFlagged = selMsgs.length > 0 && selMsgs.every((m) => m.flagged);
  const inJunk =
    view.type === "folder" &&
    folders.find((f) => f.accountId === view.accountId && f.path === view.path)?.role === "junk";

  // "main": the replies, which keep their labels longest as the pane narrows.
  const act = (
    icon: React.ReactNode,
    label: string,
    onClick: () => void,
    disabled = false,
    active = false,
    main = false,
  ) => (
    <button
      className={`btn act ${active ? "active" : ""} ${main ? "keep-label" : ""}`}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      {icon}
      <span className="lbl">{label}</span>
    </button>
  );

  return (
    <div className="toolbar">
      {act(<Reply size={16} />, t("tb.reply"), () => void st.compose("reply"), sel !== 1, false, true)}
      {act(<ReplyAll size={16} />, t("tb.replyAll"), () => void st.compose("replyAll"), sel !== 1, false, true)}
      {act(<Forward size={16} />, t("tb.forward"), () => void st.compose("forward"), sel !== 1, false, true)}
      <div className="sep" />
      {act(<Flag size={16} />, t("tb.flag"), () => void st.toggleFlag(), !sel, allFlagged)}
      {allSeen
        ? act(<Mail size={16} />, t("tb.unread"), () => void st.setSeen(false), !sel)
        : act(<MailOpen size={16} />, t("tb.read"), () => void st.setSeen(true), !sel)}
      <div className="sep" />
      {act(<Archive size={16} />, t("tb.archive"), () => void st.archive(), !sel)}
      {inJunk
        ? act(<ShieldCheck size={16} />, t("tb.notSpam"), () => void st.spam(), !sel)
        : act(<ShieldAlert size={16} />, t("tb.spam"), () => void st.spam(), !sel)}
      {act(<Trash2 size={16} />, t("tb.delete"), () => void st.trash(), !sel)}
      <div className="grow" />
      <button
        className={`btn icon info-toggle ${settings.showInfoPanel ? "active" : ""}`}
        title={t("tb.infoPanel")}
        onClick={() => void st.updateSettings({ showInfoPanel: !settings.showInfoPanel })}
      >
        <PanelRight size={17} />
      </button>
    </div>
  );
}
