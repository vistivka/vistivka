import { useEffect, useRef } from "react";
import { ExternalLink, UserCog } from "lucide-react";
import { api } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { Account } from "../lib/types";

// Straight to the API's page: searching the library for "Contacts" finds the long-closed Contacts API first.
const API_PAGE = {
  cal: "https://console.cloud.google.com/apis/library/caldav.googleapis.com",
  card: "https://console.cloud.google.com/apis/library/carddav.googleapis.com",
};

/**
 * Why a Google mailbox's calendars or contacts could not be found, in short, and where to put it right: its account
 * (sign in to Google again and allow them), or the Google Cloud project of the user's own OAuth client (switch the
 * API on). Back from the account's window, it looks again by itself.
 */
export function DavProblem({
  error,
  account,
  kind,
  onRetry,
}: {
  error: string;
  account: Account | undefined;
  kind: "cal" | "card";
  onRetry: () => void;
}) {
  const t = useT();
  const dialog = useStore((s) => s.dialog);
  const wentToAccount = useRef(false);
  const retry = useRef(onRetry);
  retry.current = onRetry;
  useEffect(() => {
    if (dialog === "accounts") wentToAccount.current = true;
    else if (wentToAccount.current && dialog == null) {
      wentToAccount.current = false;
      retry.current();
    }
  }, [dialog]);

  if (account?.oauth !== "google") return <div className="hint err">{error}</div>;
  const cal = kind === "cal";
  // The server's own words, for anything but a missing permission.
  const detail = error.replace(/^.*?(OAUTH_API_OFF|REAUTH):\s*/, "");
  if (/OAUTH_SCOPE_DAV|REAUTH/.test(error)) {
    const scope = error.includes("OAUTH_SCOPE_DAV");
    return (
      <div className="notice dav-notice">
        <div>{scope ? t(cal ? "dav.grantCal" : "dav.grantCard") : t("dav.signIn")}</div>
        <button
          type="button"
          className="btn outline sm"
          onClick={() => useStore.getState().openDialog("accounts", account.id)}
        >
          <UserCog size={13} />
          {t("dav.openAccount")}
        </button>
        {!scope && <div className="dim small-note">{detail}</div>}
      </div>
    );
  }
  const off = error.includes("OAUTH_API_OFF");
  return (
    <div className="notice dav-notice">
      <div>{t(off ? (cal ? "dav.apiOffCal" : "dav.apiOffCard") : cal ? "dav.failedCal" : "dav.failedCard")}</div>
      <button type="button" className="btn outline sm" onClick={() => void api.openExternal(API_PAGE[kind])}>
        <ExternalLink size={13} />
        {t("dav.openLibrary")}
      </button>
      <div className="dim small-note">{detail}</div>
    </div>
  );
}
