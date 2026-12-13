import { useState } from "react";
import { AlertCircle, Clock, FilePen, Loader2, Send, Trash2 } from "lucide-react";
import { api } from "../lib/api";
import { shortTime } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { OutboxItem } from "../lib/types";

/** Messages that wait for the server: try again now or drop them. */
export function OutboxList() {
  const t = useT();
  const items = useStore((s) => s.outbox);
  const drafts = useStore((s) => s.waitingDrafts);
  const accounts = useStore((s) => s.accounts);
  const lang = useStore((s) => s.lang);
  const [busy, setBusy] = useState<number | null>(null);
  // Deleting loses the message for good, so it takes a second click.
  const [confirm, setConfirm] = useState<number | null>(null);

  if (!items.length && !drafts.length) return <div className="empty">{t("outbox.empty")}</div>;

  const sendNow = async (it: OutboxItem) => {
    setBusy(it.id);
    try {
      await api.outboxSend(it.id);
    } catch (e) {
      useStore.getState().showToast(`${t("cmp.sendFailed")}: ${(e as Error).message}`, "error");
    } finally {
      setBusy(null);
    }
  };
  const remove = async (it: OutboxItem) => {
    if (confirm !== it.id) {
      setConfirm(it.id);
      return;
    }
    setConfirm(null);
    try {
      await api.outboxDelete(it.id);
    } catch (e) {
      useStore.getState().showToast((e as Error).message, "error");
    }
  };

  return (
    <div className="scroll">
      {drafts.length > 0 && (
        <>
          <div className="group">{t("outbox.drafts")}</div>
          {drafts.map((d) => {
            const acc = accounts.find((a) => a.id === d.accountId);
            return (
              <div key={d.draftId} className="row outbox-row">
                {acc && accounts.length > 1 && <span className="acc-stripe" style={{ background: acc.color }} />}
                <div className="body">
                  <div className="line">
                    <span className="from" title={d.to}>
                      {d.to || "—"}
                    </span>
                    <span className="time">{shortTime(d.updated, lang)}</span>
                  </div>
                  <div className="line">
                    <span className="subj">{d.subject || t("list.noSubject")}</span>
                  </div>
                  <div className="outbox-state" title={d.error ?? ""}>
                    <Clock size={13} />
                    <span>{t("outbox.draftWaiting")}</span>
                  </div>
                  <div className="outbox-actions">
                    <button
                      className="btn outline sm"
                      onClick={() =>
                        void api
                          .draftOpenWaiting(d.draftId)
                          .catch((e) => useStore.getState().showToast((e as Error).message, "error"))
                      }
                    >
                      <FilePen size={14} />
                      {t("outbox.draftOpen")}
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
          {items.length > 0 && <div className="group">{t("outbox.messages")}</div>}
        </>
      )}
      {items.map((it) => {
        const acc = accounts.find((a) => a.id === it.accountId);
        return (
          <div key={it.id} className="row outbox-row" onMouseLeave={() => confirm === it.id && setConfirm(null)}>
            {acc && accounts.length > 1 && <span className="acc-stripe" style={{ background: acc.color }} />}
            <div className="body">
              <div className="line">
                <span className="from" title={it.to}>
                  {it.to || "—"}
                </span>
                <span className="time">{shortTime(it.created, lang)}</span>
              </div>
              <div className="line">
                <span className="subj">{it.subject || t("list.noSubject")}</span>
              </div>
              <div className={`outbox-state ${it.failed ? "err" : ""}`} title={it.error ?? ""}>
                {it.failed ? <AlertCircle size={13} /> : <Clock size={13} />}
                <span>{it.failed ? `${t("outbox.failed")}: ${it.error ?? ""}` : t("outbox.waiting")}</span>
              </div>
              <div className="outbox-actions">
                <button className="btn outline sm" disabled={busy != null} onClick={() => void sendNow(it)}>
                  {busy === it.id ? <Loader2 size={14} className="spin" /> : <Send size={14} />}
                  {t("outbox.send")}
                </button>
                <button
                  className={`btn outline sm ${confirm === it.id ? "danger" : ""}`}
                  disabled={busy === it.id}
                  onClick={() => void remove(it)}
                >
                  <Trash2 size={14} />
                  {confirm === it.id ? t("outbox.confirmDelete") : t("outbox.delete")}
                </button>
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
