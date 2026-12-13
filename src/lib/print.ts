import { api } from "./api";
import { fileSize, fullDate } from "./format";
import { useStore } from "./store";
import type { Addr, MessageFull } from "./types";

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const addr = (a: Addr) => (a.name ? `${a.name} <${a.address}>` : a.address);
const addrs = (list: Addr[]) => list.map(addr).join(", ");

/** The open message, or the one asked for, loaded without marking it read. */
export async function loadMessage(id: number): Promise<MessageFull> {
  const cur = useStore.getState().current;
  return cur?.id === id ? cur : api.messageGet(id, true);
}

/** Remote images as in the reader: the setting, "show images" for this
 * message, or a sender whose images always load. */
function remoteAllowed(m: MessageFull): boolean {
  const s = useStore.getState();
  const sender = m.from.address.trim().toLowerCase();
  const trusted = !!sender && !!s.accounts.find((a) => a.id === m.accountId)?.trustedSenders.includes(sender);
  return s.settings.loadRemoteImages || !!s.remoteAllowed[m.id] || trusted;
}

/** A page with the message's headers and body, light, for paper and PDF.
 * Scripts never run in it: the policy allows none. */
export function printPage(m: MessageFull, forPrinter = false): string {
  const s = useStore.getState();
  const t = s.t;
  const remote = remoteAllowed(m) ? " https: http:" : "";
  const csp = `default-src 'none'; img-src data: cid:${remote}; style-src 'unsafe-inline'${remote}; font-src data:${remote}; media-src data:${remote};`;
  const row = (k: string, v: string) => (v ? `<tr><th>${esc(k)}:</th><td>${esc(v)}</td></tr>` : "");
  const files = m.attachments.map((a) => `${a.filename} (${fileSize(a.size)})`).join(", ");
  const body =
    m.html != null ? m.html : `<div style="white-space:pre-wrap;font-family:inherit">${esc(m.text ?? "")}</div>`;
  return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<title>${esc(m.subject || t("list.noSubject"))}</title>
<style>
${
  forPrinter
    ? // No page margins leaves the browser no room for its own header and
      // footer (date, "about:srcdoc"); the body keeps the margin on every page.
      "@page{margin:0}html,body{margin:0;background:#fff}body{padding:12mm 14mm;box-decoration-break:clone;-webkit-box-decoration-break:clone}"
    : "@page{margin:12mm}html,body{margin:0;padding:0;background:#fff}"
}
body{font-family:-apple-system,"Segoe UI",system-ui,Roboto,sans-serif;font-size:13.5px;line-height:1.45;color:#202124;overflow-wrap:anywhere}
.lv-head{margin:0 0 14px;padding:0 0 10px;border-bottom:1px solid #c4c7cc;font-family:-apple-system,"Segoe UI",system-ui,Roboto,sans-serif!important;color:#202124!important}
.lv-head h1{margin:0 0 8px;font-size:18px!important;font-weight:600;line-height:1.3}
.lv-head table{border-collapse:collapse;font-size:12.5px!important}
.lv-head th{padding:1px 10px 1px 0;text-align:left;vertical-align:top;font-weight:600;color:#5f6368;white-space:nowrap}
.lv-head td{padding:1px 0}
img{max-width:100%;height:auto}
pre{white-space:pre-wrap}
blockquote{margin:0 0 0 .8ex;border-left:2px solid #c4c7cc;padding-left:1ex;color:#555}
</style></head><body>
<div class="lv-head"><h1>${esc(m.subject || t("list.noSubject"))}</h1><table>
${row(t("print.from"), addr(m.from))}
${row(t("print.to"), addrs(m.to))}
${row(t("print.cc"), addrs(m.cc))}
${row(t("print.date"), fullDate(m.date, s.lang))}
${row(t("print.attachments"), files)}
</table></div>
${body}
</body></html>`;
}

let printFrame: HTMLIFrameElement | null = null;

/** Print through the system dialog, from a hidden frame of its own: the app
 * around it never gets on paper. */
export async function printMessage(id: number) {
  const s = useStore.getState();
  try {
    const m = await loadMessage(id);
    printFrame?.remove();
    const frame = document.createElement("iframe");
    printFrame = frame;
    // Modals: print() needs them; scripts stay off.
    frame.setAttribute("sandbox", "allow-same-origin allow-modals");
    frame.style.cssText = "position:fixed;left:-10000px;top:0;width:800px;height:600px;border:0";
    frame.onload = () => {
      const win = frame.contentWindow;
      if (!win) return;
      win.addEventListener("afterprint", () => setTimeout(() => frame.remove(), 1000));
      win.focus();
      win.print();
    };
    frame.srcdoc = printPage(m, true);
    document.body.appendChild(frame);
  } catch (e) {
    s.showToast((e as Error).message, "error");
  }
}

/** Save as PDF: straight to a file on Windows; elsewhere the print dialog,
 * whose printers include "Save as PDF". */
export async function savePdf(id: number) {
  const s = useStore.getState();
  if (s.platform !== "windows") {
    s.showToast(s.t("msg.pdfViaPrint"));
    return printMessage(id);
  }
  try {
    const m = await loadMessage(id);
    const path = await api.messageSavePdf(id, printPage(m));
    if (path) s.showToast(s.t("toast.savedTo", { path }));
  } catch (e) {
    s.showToast((e as Error).message, "error");
  }
}

export async function saveEml(id: number) {
  const s = useStore.getState();
  try {
    const path = await api.messageSaveEml(id);
    if (path) s.showToast(s.t("toast.savedTo", { path }));
  } catch (e) {
    s.showToast((e as Error).message, "error");
  }
}
