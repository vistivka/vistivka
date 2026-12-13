import { useEffect, useMemo, useRef, useState } from "react";
import {
  Download,
  Ellipsis,
  FileText,
  Image as ImageIcon,
  Loader2,
  Moon,
  PenLine,
  Printer,
  ShieldCheck,
  Sparkles,
  Sun,
} from "lucide-react";
import { LabelChips } from "./Labels";
import { api } from "../lib/api";
import { displayName, fileSize, folderName, fullDate } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { Addr, MessageFull } from "../lib/types";
import { printMessage } from "../lib/print";
import { ContextMenu, nativeMenuWanted } from "./ContextMenu";
import { messageMenu } from "./MessageMenu";
import { Avatar, Logo, PlainText } from "./common";
import { InviteCard } from "./Calendar";
import { BackToIssue } from "./Digest";
import { PgpCard, usePgp } from "./Pgp";
import { Toolbar } from "./Toolbar";

function buildDoc(html: string, allowRemote: boolean, dark: boolean): string {
  const remote = allowRemote ? " https: http:" : "";
  const csp = `default-src 'none'; img-src data: cid:${remote}; style-src 'unsafe-inline'${remote}; font-src data:${remote}; media-src data:${remote};`;
  const darkCss = dark
    ? `html{filter:invert(1) hue-rotate(180deg);background:#fff}
       img,video,picture,svg,[style*="background-image"],[background]{filter:invert(1) hue-rotate(180deg)}`
    : "";
  return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<base target="_blank">
<style>
html,body{margin:0;padding:0}
body{padding:16px 18px;font-family:-apple-system,"Segoe UI",system-ui,Roboto,sans-serif;font-size:14px;line-height:1.45;color:#202124;background:#fff;overflow-wrap:anywhere}
img{max-width:100%;height:auto}
pre{white-space:pre-wrap}
blockquote{margin:0 0 0 .8ex;border-left:2px solid #c4c7cc;padding-left:1ex;color:#555}
${darkCss}
</style></head><body>${html}</body></html>`;
}

function parseMailto(href: string): string {
  return decodeURIComponent(href.replace(/^mailto:/i, "").split("?")[0]);
}

function MailFrame({ html, allowRemote, dark }: { html: string; allowRemote: boolean; dark: boolean }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(160);
  const srcDoc = useMemo(() => buildDoc(html, allowRemote, dark), [html, allowRemote, dark]);
  const cleanup = useRef<() => void>(undefined);

  useEffect(() => () => cleanup.current?.(), []);

  const onLoad = () => {
    cleanup.current?.();
    const doc = ref.current?.contentDocument;
    if (!doc) return;
    const measure = () => setHeight(Math.max(120, doc.documentElement.scrollHeight + 2));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(doc.documentElement);
    doc.querySelectorAll("img").forEach((img) => img.addEventListener("load", measure));
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.("a");
      if (!a) return;
      e.preventDefault();
      const href = a.getAttribute("href") ?? "";
      if (/^https?:/i.test(href)) void api.openExternal(href);
      else if (/^mailto:/i.test(href)) void useStore.getState().compose("new", { to: parseMailto(href) });
    };
    // The mail body is a frame of its own: the same rule as the window.
    const onMenu = (e: MouseEvent) => {
      if (!nativeMenuWanted(e)) e.preventDefault();
    };
    doc.addEventListener("click", onClick);
    doc.addEventListener("auxclick", onClick);
    doc.addEventListener("contextmenu", onMenu);
    cleanup.current = () => {
      ro.disconnect();
      doc.removeEventListener("click", onClick);
      doc.removeEventListener("auxclick", onClick);
      doc.removeEventListener("contextmenu", onMenu);
    };
  };

  return (
    <div className={`mail-frame-wrap ${dark ? "dark" : ""}`}>
      <iframe
        ref={ref}
        className="mail-frame"
        title="message"
        sandbox="allow-same-origin"
        srcDoc={srcDoc}
        style={{ height }}
        onLoad={onLoad}
      />
    </div>
  );
}

const fmt = (list: Addr[]) => list.map((a) => (a.name ? `${a.name} <${a.address}>` : a.address)).join(", ");

function Message({ m }: { m: MessageFull }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const settings = useStore((s) => s.settings);
  const theme = useStore((s) => s.theme);
  const remoteAllowed = useStore((s) => s.remoteAllowed[m.id]);
  const accounts = useStore((s) => s.accounts);
  const folders = useStore((s) => s.folders);
  const [dark, setDark] = useState(theme === "dark" && settings.darkMailBody);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  useEffect(() => setDark(theme === "dark" && settings.darkMailBody), [theme, settings.darkMailBody, m.id]);

  const pgp = usePgp(m);
  // An encrypted letter shows what is inside once opened; a signed one, its text
  // without the signature (and an inline one without the armour).
  const opened = pgp.view && (pgp.view.html != null || pgp.view.text != null) ? pgp.view : null;
  const html = opened ? opened.html : m.html;
  const text = opened ? opened.text : m.text;
  const sealed = m.pgp === "encrypted";
  const attachments = sealed ? (pgp.view?.attachments ?? []) : m.attachments;
  const subject = (sealed && pgp.view?.subject) || m.subject;
  const hasRemote = sealed ? !!pgp.view?.hasRemote : m.hasRemoteContent;
  const account = accounts.find((a) => a.id === m.accountId);
  const folder = folders.find((f) => f.accountId === m.accountId && f.path === m.folder);
  const sender = m.from.address.trim().toLowerCase();
  const trusted = !!sender && !!account?.trustedSenders.includes(sender);
  const allowRemote = settings.loadRemoteImages || !!remoteAllowed || trusted;
  /** Per-mailbox list of senders whose images always load. */
  const trust = async (on: boolean) => {
    try {
      const acc = await api.accountTrustSender(m.accountId, sender, on);
      useStore.setState((s) => ({ accounts: s.accounts.map((a) => (a.id === acc.id ? acc : a)) }));
    } catch (e) {
      useStore.getState().showToast((e as Error).message, "error");
    }
  };
  const openLink = (url: string) => void api.openExternal(url);

  const save = async (index: number) => {
    try {
      const path = await api.attachmentSave(m.id, index);
      if (path) useStore.getState().showToast(t("toast.savedTo", { path }));
    } catch (e) {
      useStore.getState().showToast((e as Error).message, "error");
    }
  };
  const open = (index: number) =>
    api.attachmentOpen(m.id, index).catch((e) => useStore.getState().showToast((e as Error).message, "error"));

  return (
    <div className="scroll">
      {folder?.role === "drafts" && (
        <div className="notice draft-notice">
          <PenLine size={15} />
          <span style={{ flex: 1 }}>{t("reader.isDraft")}</span>
          <button
            className="btn brand sm"
            onClick={() => void useStore.getState().compose("draft", { messageId: m.id })}
          >
            {t("reader.continueDraft")}
          </button>
        </div>
      )}
      <div className="reader-head">
        <div className="reader-subject">
          <h1>{subject || t("list.noSubject")}</h1>
          {account && accounts.length > 1 && (
            <span className="chip">
              <span
                className="acc-avatar"
                style={{ width: 10, height: 10, borderRadius: 3, background: account.color }}
              />
              {account.name}
            </span>
          )}
          {folder && <span className="chip">{folderName(folder, lang)}</span>}
          <LabelChips ids={m.labels} max={6} />
        </div>
        <div className="sender">
          <Avatar name={m.from.name} address={m.from.address} size={40} />
          <div className="who">
            <div style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              <span className="name" onClick={() => void useStore.getState().compose("new", { to: m.from.address })}>
                {displayName(m.from)}
              </span>
              {m.from.name && <span className="addr">{m.from.address}</span>}
            </div>
            <div className="rcpt" title={fmt(m.to)}>
              {t("reader.to")}: {fmt(m.to) || "—"}
              {m.cc.length > 0 && ` · ${t("reader.cc")}: ${fmt(m.cc)}`}
            </div>
          </div>
          <div className="date">
            {fullDate(m.date, lang)}
            <div className="reader-tools">
              {settings.ai.length > 0 && (
                <button
                  className="btn icon"
                  title={t("ai.replyWith")}
                  onClick={() => useStore.getState().openAiReply(m.id)}
                >
                  <Sparkles size={15} />
                </button>
              )}
              {html != null && (
                <button
                  className="btn icon"
                  title={dark ? t("reader.lightBody") : t("reader.darkBody")}
                  onClick={() => setDark(!dark)}
                >
                  {dark ? <Sun size={15} /> : <Moon size={15} />}
                </button>
              )}
              <button className="btn icon" title={`${t("msg.print")} (Ctrl+P)`} onClick={() => void printMessage(m.id)}>
                <Printer size={15} />
              </button>
              <button
                className="btn icon"
                title={t("reader.more")}
                onClick={(e) => {
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu({ x: r.right - 240, y: r.bottom + 4 });
                }}
              >
                <Ellipsis size={15} />
              </button>
            </div>
          </div>
        </div>
      </div>
      {m.pgp && <PgpCard m={m} view={pgp.view} loading={pgp.loading} reload={pgp.reload} />}
      {hasRemote && !allowRemote && (
        <div className="notice">
          <ShieldCheck size={16} style={{ color: "var(--ok)", flexShrink: 0 }} />
          <span style={{ flex: 1 }}>{t("reader.remoteBlocked")}</span>
          <span className="link" onClick={() => useStore.getState().allowRemote(m.id)}>
            {t("reader.showImages")}
          </span>
          {sender && (
            <span className="link" onClick={() => void trust(true)}>
              {t("reader.alwaysShow", { address: m.from.address })}
            </span>
          )}
        </div>
      )}
      {hasRemote && trusted && !settings.loadRemoteImages && (
        <div className="notice subtle">
          <ImageIcon size={15} style={{ color: "var(--accent)", flexShrink: 0 }} />
          <span style={{ flex: 1 }}>{t("reader.trustedOn", { address: m.from.address })}</span>
          <span className="link" onClick={() => void trust(false)}>
            {t("reader.trustedOff")}
          </span>
        </div>
      )}
      {(m.invite ||
        m.attachments.some((a) => a.contentType === "text/calendar" || a.filename.toLowerCase().endsWith(".ics"))) && (
        <InviteCard key={m.id} m={m} />
      )}
      {attachments.length > 0 && (
        <div className="attachments">
          {attachments.map((a) => (
            <div
              className="att"
              key={a.index}
              title={`${t("reader.open")}: ${a.filename}`}
              onClick={() => void open(a.index)}
            >
              <FileText size={20} style={{ color: "var(--accent)", flexShrink: 0 }} />
              <div className="meta">
                <div className="fname">{a.filename}</div>
                <div className="fsize">{fileSize(a.size)}</div>
              </div>
              <button
                className="btn icon"
                title={t("reader.save")}
                onClick={(e) => {
                  e.stopPropagation();
                  void save(a.index);
                }}
              >
                <Download size={15} />
              </button>
            </div>
          ))}
        </div>
      )}
      {html != null ? (
        <MailFrame html={html} allowRemote={allowRemote} dark={dark} />
      ) : (
        (text || !sealed) && <PlainText text={text ?? ""} onLink={openLink} />
      )}
      {menu && <ContextMenu x={menu.x} y={menu.y} items={messageMenu([m.id])} onClose={() => setMenu(null)} />}
    </div>
  );
}

export function Reader() {
  const t = useT();
  // In Summaries this place shows the letters their links open.
  const digest = useStore((s) => s.module === "digest");
  const journal = useStore((s) => s.journal);
  const current = useStore((s) => s.current);
  const loading = useStore((s) => s.currentLoading);
  const error = useStore((s) => s.currentError);
  const selected = useStore((s) => s.selected);

  let content: React.ReactNode;
  if (selected.length > 1) {
    content = (
      <div className="empty">
        <Logo size={56} />
        <div>{t("reader.selected", { n: selected.length })}</div>
      </div>
    );
  } else if (current) {
    content = <Message key={current.id} m={current} />;
  } else if (loading) {
    content = (
      <div className="empty">
        <Loader2 size={22} className="spin" />
        {t("reader.loading")}
      </div>
    );
  } else if (error) {
    content = (
      <div className="empty" style={{ color: "var(--danger)" }}>
        {error}
      </div>
    );
  } else {
    content = (
      <div className="empty">
        <Logo size={56} />
        {digest ? (journal ? t("log.readerHint") : t("digest.readerHint")) : t("reader.empty")}
      </div>
    );
  }
  // The actions sit on top of the letter they act on, above its subject.
  return (
    <section className="reader">
      <Toolbar />
      <BackToIssue />
      {content}
    </section>
  );
}
