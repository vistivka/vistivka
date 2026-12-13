import { useEffect, useState } from "react";
import { ShieldQuestion } from "lucide-react";
import type { Key } from "../i18n";
import { useStore, useT } from "../lib/store";

const ROLES = ["inbox", "archive", "junk", "trash"];

/** What an AI program wants to change, waiting for the user's OK (Settings → MCP server → "Ask"). */
export function McpAskDialog() {
  const t = useT();
  const ask = useStore((s) => s.mcpAsks[0]);
  const waiting = useStore((s) => s.mcpAsks.length - 1);
  const [always, setAlways] = useState(false);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const i = window.setInterval(() => setNow(Date.now()), 500);
    return () => window.clearInterval(i);
  }, []);
  useEffect(() => setAlways(false), [ask?.id]);
  if (!ask) return null;

  const left = Math.max(0, Math.ceil((ask.expires - now) / 1000));
  const answer = (allow: boolean) => void useStore.getState().answerMcp(ask.id, allow, allow && always);
  const folder = (f: string) => (ROLES.includes(f) ? t(`role.${f}` as Key) : f);
  const what = (() => {
    switch (ask.tool) {
      case "mark_messages": {
        const marks = [
          ask.read != null && t(ask.read ? "ask.read" : "ask.unread"),
          ask.flagged != null && t(ask.flagged ? "ask.flagged" : "ask.unflagged"),
        ].filter(Boolean);
        return t("ask.mark", { what: marks.join(", ") });
      }
      case "move_messages":
        return t("ask.move", { folder: (ask.target ?? "").split(", ").map(folder).join(", ") });
      case "delete_messages":
        return t("ask.delete");
      case "label_messages":
        return t(ask.on === false ? "ask.unlabel" : "ask.label", { label: ask.label ?? "" });
      case "save_attachment":
        return t("ask.save");
      case "connect":
        return t("ask.connect");
      default:
        return t("ask.send");
    }
  })();
  const connect = ask.tool === "connect";

  return (
    <div className="overlay mcp-ask-overlay">
      <div className="dialog small mcp-ask" role="alertdialog" aria-labelledby="mcp-ask-title">
        <div className="dialog-head">
          <h3 id="mcp-ask-title">
            <ShieldQuestion size={17} />
            {t(connect ? "ask.connectTitle" : "ask.title", { client: ask.client })}
          </h3>
        </div>
        <div className="form">
          <p className="mcp-ask-what">{what}</p>
          {ask.tool === "send_message" ? (
            <div className="mcp-ask-letter">
              {(
                [
                  ["ask.from", ask.from],
                  ["ask.to", ask.to],
                  ["ask.cc", ask.cc],
                  ["ask.bcc", ask.bcc],
                  ["ask.subject", ask.subject],
                ] as [Key, string | null][]
              )
                .filter(([, v]) => v)
                .map(([k, v]) => (
                  <div key={k} className="mcp-ask-field">
                    <span className="dim">{t(k)}</span>
                    <span>{v}</span>
                  </div>
                ))}
              <pre className="mcp-ask-body">{ask.body}</pre>
            </div>
          ) : connect ? (
            ask.target && <div className="dim small-note">{t("ask.returnTo", { target: ask.target })}</div>
          ) : (
            <>
              {ask.tool === "save_attachment" && ask.target && <div className="mono mcp-ask-dir">{ask.target}</div>}
              <div className="dim">
                {t(ask.tool === "save_attachment" ? "ask.files" : "ask.messages", { n: ask.count })}
              </div>
              <ul className="mcp-ask-list">
                {ask.messages.map((m, i) => (
                  <li key={i}>{m}</li>
                ))}
                {ask.count > ask.messages.length && (
                  <li className="dim">{t("ask.more", { n: ask.count - ask.messages.length })}</li>
                )}
              </ul>
            </>
          )}
          {!connect && (
            <label className="check">
              <input type="checkbox" checked={always} onChange={(e) => setAlways(e.target.checked)} />
              {t("ask.always")}
            </label>
          )}
          <div className="data-btns mcp-ask-btns">
            <span className="dim">
              {t("ask.left", { s: left })}
              {waiting > 0 && ` · ${t("ask.queue", { n: waiting })}`}
            </span>
            <span style={{ flex: 1 }} />
            <button className="btn outline" autoFocus onClick={() => answer(false)}>
              {t("ask.deny")}
            </button>
            <button className="btn primary" onClick={() => answer(true)}>
              {t("ask.allow")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
