import { useEffect, useState } from "react";
import { Copy, FileDown, Loader2, X } from "lucide-react";
import { api } from "../lib/api";
import { fileSize, folderName, fullDate } from "../lib/format";
import { saveEml, loadMessage } from "../lib/print";
import { useStore, useT, type InfoTab } from "../lib/store";
import type { Addr, MessageFull, MessageHeaders, MessageSource } from "../lib/types";

const addr = (a: Addr) => (a.name ? `${a.name} <${a.address}>` : a.address);

/** Header fields by lower-case name, folded lines joined, in order. */
function parseHeaders(raw: string): [string, string][] {
  return raw
    .replace(/\r?\n[ \t]+/g, " ")
    .split(/\r?\n/)
    .map((l) => {
      const i = l.indexOf(":");
      return i > 0 ? ([l.slice(0, i).trim().toLowerCase(), l.slice(i + 1).trim()] as [string, string]) : null;
    })
    .filter((x): x is [string, string] => !!x);
}

/** SPF, DKIM and DMARC verdicts from the receiving server's own check. */
function authResults(fields: [string, string][]): [string, string][] {
  const ar = fields.find(([k]) => k === "authentication-results")?.[1];
  if (!ar) return [];
  return ["spf", "dkim", "dmarc"].flatMap((k) => {
    const m = new RegExp(`\\b${k}=([a-z]+)`, "i").exec(ar);
    return m ? [[k.toUpperCase(), m[1].toLowerCase()] as [string, string]] : [];
  });
}

function Props({ m, h }: { m: MessageFull; h: MessageHeaders }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const accounts = useStore((s) => s.accounts);
  const folders = useStore((s) => s.folders);
  const fields = parseHeaders(h.raw);
  const field = (name: string) => fields.find(([k]) => k === name)?.[1] ?? "";
  const folder = folders.find((f) => f.accountId === m.accountId && f.path === m.folder);
  const auth = authResults(fields);
  const state = [
    m.seen ? t("props.read") : t("props.unread"),
    m.flagged && t("props.flagged"),
    m.answered && t("props.answered"),
  ].filter(Boolean);

  const rows: [string, React.ReactNode][] = [
    [t("print.from"), addr(m.from)],
    [t("props.replyTo"), m.replyTo.map(addr).join(", ")],
    [t("print.to"), m.to.map(addr).join(", ")],
    [t("print.cc"), m.cc.map(addr).join(", ")],
    [t("print.date"), fullDate(m.date, lang)],
    [t("props.size"), h.size > 0 ? fileSize(h.size) : ""],
    [t("props.account"), accounts.find((a) => a.id === m.accountId)?.email ?? ""],
    [t("props.folder"), folder ? folderName(folder, lang) : m.folder],
    [t("props.state"), state.join(", ")],
    [
      t("print.attachments"),
      m.attachments.length
        ? m.attachments.map((a) => `${a.filename} (${fileSize(a.size)})`).join(", ")
        : t("props.none"),
    ],
    [
      t("props.auth"),
      auth.length ? (
        <span className="auth">
          {auth.map(([k, v]) => (
            <span key={k} className={`auth-v ${v === "pass" ? "ok" : v === "fail" || v === "softfail" ? "bad" : ""}`}>
              {k}: {v}
            </span>
          ))}
        </span>
      ) : (
        <span className="dim">{t("props.noAuth")}</span>
      ),
    ],
    [t("props.mailer"), field("x-mailer") || field("user-agent")],
    ["Return-Path", field("return-path")],
    ["Message-ID", m.messageId],
  ];
  return (
    <div className="props">
      <h2>{m.subject || t("list.noSubject")}</h2>
      <table>
        <tbody>
          {rows
            .filter(([, v]) => v !== "" && v != null)
            .map(([k, v]) => (
              <tr key={k}>
                <th>{k}</th>
                <td>{v}</td>
              </tr>
            ))}
        </tbody>
      </table>
    </div>
  );
}

/** Properties, headers and source of one message, in tabs. */
export function MessageInfoDialog() {
  const t = useT();
  const info = useStore((s) => s.messageInfo)!;
  const [tab, setTab] = useState<InfoTab>(info.tab);
  const [msg, setMsg] = useState<MessageFull | null>(null);
  const [headers, setHeaders] = useState<MessageHeaders | null>(null);
  const [source, setSource] = useState<MessageSource | null>(null);
  const [error, setError] = useState<string | null>(null);
  const close = () => useStore.getState().openDialog(null);
  const id = info.id;

  useEffect(() => {
    const fail = (e: unknown) => setError((e as Error).message ?? String(e));
    if ((tab === "props" || tab === "headers") && !headers) api.messageHeaders(id).then(setHeaders, fail);
    if (tab === "props" && !msg) loadMessage(id).then(setMsg, fail);
    if (tab === "source" && !source) api.messageSource(id).then(setSource, fail);
  }, [tab, id, headers, msg, source]);

  const text = tab === "headers" ? headers?.raw : tab === "source" ? source?.text : undefined;
  const ready = tab === "props" ? !!(msg && headers) : text != null;
  const copy = () =>
    text != null &&
    navigator.clipboard.writeText(text).then(
      () => useStore.getState().showToast(t("props.copied")),
      (e) => useStore.getState().showToast(String(e), "error"),
    );

  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="dialog info-dialog">
        <div className="dialog-head">
          <h3>{t("props.title")}</h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <div className="tabs">
          {(["props", "headers", "source"] as InfoTab[]).map((k) => (
            <button key={k} className={`tab ${tab === k ? "on" : ""}`} onClick={() => setTab(k)}>
              {t(k === "props" ? "msg.props" : k === "headers" ? "msg.headers" : "msg.source")}
            </button>
          ))}
          <div className="grow" />
          {tab !== "props" && ready && (
            <button className="btn sm" onClick={() => void copy()}>
              <Copy size={14} />
              {t("props.copy")}
            </button>
          )}
          {tab === "source" && (
            <button className="btn sm" onClick={() => void saveEml(id)}>
              <FileDown size={14} />
              {t("msg.saveEml")}
            </button>
          )}
        </div>
        <div className="info-body">
          {error ? (
            <div className="empty" style={{ color: "var(--danger)" }}>
              {error}
            </div>
          ) : !ready ? (
            <div className="empty">
              <Loader2 size={20} className="spin" />
            </div>
          ) : tab === "props" ? (
            <Props m={msg!} h={headers!} />
          ) : (
            <>
              {tab === "source" && source?.truncated && (
                <div className="notice subtle">{t("props.truncated", { size: fileSize(source.size) })}</div>
              )}
              <pre className="raw">{text}</pre>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
