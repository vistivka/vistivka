import { useEffect, useRef, useState } from "react";
import { Check, Copy, ExternalLink, Loader2, LogIn, RotateCcw } from "lucide-react";
import type { Key } from "../i18n";
import { api, on } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { OAuthInfo, OAuthResult } from "../lib/types";

const CONSOLE_URL = "https://console.cloud.google.com/auth/clients";

type T = ReturnType<typeof useT>;

/** Readable text for sign-in errors: our codes and the provider's, in the UI
 *  language. `REAUTH` marks errors only a new browser sign-in fixes. */
export function describeOAuthError(t: T, err: string): string {
  const m = err.match(/\b(OAUTH_[A-Z_]+|access_denied|invalid_grant|invalid_client)\b/);
  if (m) {
    const key = `oauth.err.${m[1]}` as Key;
    const text = t(key);
    if (text !== key) return text;
  }
  if (err.includes("REAUTH")) return t("oauth.reauth");
  return err;
}

/** Browser sign-in (OAuth 2.0): link with copy/open, automatic return through
 *  a local redirect, and a field to paste the final address if that fails. */
export function OAuthPanel({
  provider,
  email,
  info,
  signedIn,
  reauth,
  onInfoChange,
  onSignedIn,
}: {
  provider: string;
  email: string;
  info: OAuthInfo;
  /** Tokens are stored (saved account) or a sign-in just finished. */
  signedIn: string | null;
  /** Why the stored sign-in no longer works, if it doesn't. */
  reauth: string | null;
  onInfoChange: () => void;
  onSignedIn: (flowId: string, email: string | null) => void;
}) {
  const t = useT();
  const describe = (err: string) => describeOAuthError(t, err);
  const [flow, setFlow] = useState<{ flowId: string; url: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pasted, setPasted] = useState("");
  const [copied, setCopied] = useState(false);
  const [showClient, setShowClient] = useState(false);
  const flowRef = useRef<string | null>(null);
  flowRef.current = flow?.flowId ?? null;
  // The result can arrive through an event subscribed once: call the latest callback.
  const signedInRef = useRef(onSignedIn);
  signedInRef.current = onSignedIn;

  /** `fromBrowser`: the local listener got the redirect and has closed, so a
   *  failed attempt can't continue and the user starts over. */
  const finish = (r: OAuthResult, fromBrowser: boolean) => {
    if (r.flowId !== flowRef.current) return;
    setBusy(false);
    if (r.ok) {
      setFlow(null);
      setError(null);
      signedInRef.current(r.flowId, r.email);
    } else {
      setError(r.error ? describe(r.error) : t("oauth.failed"));
      if (fromBrowser) {
        void api.oauthCancel(r.flowId);
        setFlow(null);
      }
    }
  };

  useEffect(() => {
    const off = on<OAuthResult>("oauth-done", (r) => finish(r, true));
    return () => {
      void off.then((f) => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Abandoned sign-in: stop its local listener.
  useEffect(
    () => () => {
      if (flowRef.current) void api.oauthCancel(flowRef.current);
    },
    [],
  );

  const start = async () => {
    setError(null);
    setPasted("");
    setCopied(false);
    if (flow) void api.oauthCancel(flow.flowId);
    try {
      setFlow(await api.oauthBegin(provider, email));
    } catch (e) {
      const msg = (e as Error).message;
      if (msg.includes("NO_CLIENT")) onInfoChange();
      else setError(describe(msg));
    }
  };

  const cancel = () => {
    if (flow) void api.oauthCancel(flow.flowId);
    setFlow(null);
    setError(null);
  };

  const copy = async () => {
    if (!flow) return;
    try {
      await navigator.clipboard.writeText(flow.url);
    } catch {
      const el = document.getElementById("oauth-url") as HTMLInputElement | null;
      el?.select();
      document.execCommand("copy");
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };

  const submitPasted = async () => {
    if (!flow || !pasted.trim()) return;
    setBusy(true);
    setError(null);
    finish(await api.oauthComplete(flow.flowId, pasted), false);
  };

  if (!info.ready || showClient) {
    return (
      <ClientSetup
        ready={info.ready}
        onSaved={() => {
          setShowClient(false);
          onInfoChange();
        }}
        onClose={info.ready ? () => setShowClient(false) : undefined}
      />
    );
  }

  return (
    <div className="oauth">
      {!flow && (
        <div className="oauth-row">
          {signedIn && !reauth && (
            <span className="oauth-ok">
              <Check size={15} />
              {signedIn}
            </span>
          )}
          {reauth && <span className="oauth-warn">{reauth}</span>}
          <button
            type="button"
            className={`btn ${signedIn && !reauth ? "outline" : "primary"}`}
            onClick={() => void start()}
          >
            {signedIn ? <RotateCcw size={14} /> : <LogIn size={15} />}
            {signedIn ? t("oauth.signInAgain") : t("oauth.signIn")}
          </button>
        </div>
      )}

      {flow && (
        <div className="oauth-flow">
          <div className="oauth-step">{t("oauth.openStep")}</div>
          <div className="oauth-row">
            <input
              id="oauth-url"
              className="input oauth-url"
              readOnly
              value={flow.url}
              onFocus={(e) => e.target.select()}
            />
            <button type="button" className="btn outline" onClick={() => void copy()}>
              {copied ? <Check size={14} /> : <Copy size={14} />}
              {copied ? t("oauth.copied") : t("oauth.copy")}
            </button>
            <button type="button" className="btn primary" onClick={() => void api.openExternal(flow.url)}>
              <ExternalLink size={14} />
              {t("oauth.open")}
            </button>
          </div>
          <div className="oauth-wait">
            <Loader2 size={13} className="spin" />
            {t("oauth.waiting")}
          </div>
          <div className="oauth-step">{t("oauth.pasteStep")}</div>
          <div className="oauth-row">
            <input
              className="input oauth-url"
              value={pasted}
              spellCheck={false}
              placeholder={t("oauth.pastePlaceholder")}
              onChange={(e) => setPasted(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && void submitPasted()}
            />
            <button
              type="button"
              className="btn outline"
              disabled={busy || !pasted.trim()}
              onClick={() => void submitPasted()}
            >
              {busy && <Loader2 size={14} className="spin" />}
              {t("oauth.submit")}
            </button>
            <button type="button" className="btn" onClick={cancel}>
              {t("oauth.cancel")}
            </button>
          </div>
        </div>
      )}

      {error && <div className="hint err">{`${t("oauth.failed")}: ${error}`}</div>}

      {!info.builtin && !flow && (
        <span className="link oauth-client-link" onClick={() => setShowClient(true)}>
          {t("oauth.clientChange")}
        </span>
      )}
    </div>
  );
}

/** One-time setup of the user's own Google OAuth client ("Desktop app"). */
function ClientSetup({ ready, onSaved, onClose }: { ready: boolean; onSaved: () => void; onClose?: () => void }) {
  const t = useT();
  const settings = useStore((s) => s.settings);
  const [id, setId] = useState(settings.googleClientId);
  const [secret, setSecret] = useState(settings.googleClientSecret);
  const [saving, setSaving] = useState(false);

  const save = async () => {
    setSaving(true);
    try {
      await useStore.getState().updateSettings({ googleClientId: id.trim(), googleClientSecret: secret.trim() });
      onSaved();
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="oauth oauth-client">
      <div className="oauth-title">{t("oauth.clientTitle")}</div>
      {!ready && <div className="oauth-step">{t("oauth.clientNeeded")}</div>}
      <ol className="oauth-steps">
        <li>{t("oauth.step1")}</li>
        <li>{t("oauth.step2")}</li>
        <li>{t("oauth.step3")}</li>
        <li>{t("oauth.step4")}</li>
      </ol>
      <span className="link" onClick={() => void api.openExternal(CONSOLE_URL)}>
        <ExternalLink size={13} style={{ verticalAlign: -2, marginRight: 5 }} />
        {t("oauth.console")}
      </span>
      <div className="oauth-fields">
        <label className="k">{t("oauth.clientId")}</label>
        <input
          className="input"
          value={id}
          spellCheck={false}
          placeholder="1234567890-abc….apps.googleusercontent.com"
          onChange={(e) => setId(e.target.value)}
        />
        <label className="k">{t("oauth.clientSecret")}</label>
        <input
          className="input"
          value={secret}
          spellCheck={false}
          placeholder="GOCSPX-…"
          onChange={(e) => setSecret(e.target.value)}
        />
      </div>
      <div className="oauth-step dim">{t("oauth.unverifiedNote")}</div>
      <div className="oauth-row">
        <button type="button" className="btn primary" disabled={saving || !id.trim()} onClick={() => void save()}>
          {saving && <Loader2 size={14} className="spin" />}
          {t("oauth.clientSave")}
        </button>
        {onClose && (
          <button type="button" className="btn" onClick={onClose}>
            {t("oauth.cancel")}
          </button>
        )}
      </div>
    </div>
  );
}
