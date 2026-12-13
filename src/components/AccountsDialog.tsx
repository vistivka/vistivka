import { useEffect, useRef, useState } from "react";
import { Loader2, Plus, Save, Star, Trash2, X } from "lucide-react";
import type { Key } from "../i18n";
import { api } from "../lib/api";
import { ACCOUNT_COLORS, fileSize } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { Account, AccountInput, CacheSize, OAuthInfo, Security, ServerConfig } from "../lib/types";
import { describeOAuthError, OAuthPanel } from "./OAuthPanel";

function emptyInput(colorIndex: number): AccountInput {
  return {
    email: "",
    name: "",
    displayName: "",
    color: ACCOUNT_COLORS[colorIndex % ACCOUNT_COLORS.length],
    imap: { host: "", port: 993, security: "ssl", username: "" },
    smtp: { host: "", port: 465, security: "ssl", username: "" },
    signature: "",
    saveSent: true,
    enabled: true,
    password: "",
    oauth: null,
    oauthFlow: null,
    trustedSenders: [],
  };
}

function fromAccount(a: Account): AccountInput {
  const { isDefault: _d, ...rest } = a;
  return { ...rest, password: "", oauthFlow: null };
}

const DEFAULT_PORTS: Record<"imap" | "smtp", Record<Security, number>> = {
  imap: { ssl: 993, starttls: 143, none: 143 },
  smtp: { ssl: 465, starttls: 587, none: 25 },
};

function ServerForm({
  kind,
  value,
  onChange,
}: {
  kind: "imap" | "smtp";
  value: ServerConfig;
  onChange: (v: ServerConfig) => void;
}) {
  const t = useT();
  return (
    <div className="grid">
      <label className="k">{t("acc.server")}</label>
      <input
        className="input"
        value={value.host}
        spellCheck={false}
        onChange={(e) => onChange({ ...value, host: e.target.value.trim() })}
      />
      <label className="k">{t("acc.port")}</label>
      <input
        className="input"
        style={{ width: 110 }}
        type="number"
        value={value.port}
        onChange={(e) => onChange({ ...value, port: Number(e.target.value) || 0 })}
      />
      <label className="k">{t("acc.security")}</label>
      <select
        className="select"
        style={{ width: 220 }}
        value={value.security}
        onChange={(e) => {
          const security = e.target.value as Security;
          onChange({ ...value, security, port: DEFAULT_PORTS[kind][security] });
        }}
      >
        <option value="ssl">{t("acc.secSsl")}</option>
        <option value="starttls">{t("acc.secStarttls")}</option>
        <option value="none">{t("acc.secNone")}</option>
      </select>
      <label className="k">{t("acc.username")}</label>
      <input
        className="input"
        value={value.username}
        spellCheck={false}
        onChange={(e) => onChange({ ...value, username: e.target.value })}
      />
    </div>
  );
}

/** How much the mailbox's downloaded mail takes here, and dropping it to download afresh. */
function CacheRow({ account }: { account: Account }) {
  const t = useT();
  const [size, setSize] = useState<CacheSize | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    api
      .accountCacheSize(account.id)
      .then((s) => alive && setSize(s))
      .catch(() => alive && setSize(null));
    return () => {
      alive = false;
    };
  }, [account.id]);

  const clear = async () => {
    setBusy(true);
    try {
      await api.accountClearCache(account.id);
      setSize({ bytes: 0, messages: 0 });
      setConfirm(false);
      useStore.getState().showToast(t("acc.cacheCleared", { email: account.email }));
    } catch (e) {
      useStore.getState().showToast((e as Error).message, "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <label className="k">{t("acc.cache")}</label>
      <div className="data-btns">
        <span>{size ? t("acc.cacheSize", { size: fileSize(size.bytes), n: size.messages }) : "…"}</span>
        <button className="btn outline sm" disabled={busy} onClick={() => setConfirm(true)}>
          {t("acc.cacheClear")}
        </button>
      </div>
      {confirm && (
        <>
          <span />
          <div className="data-box">
            <div>{t("acc.cacheConfirm", { email: account.email })}</div>
            <div className="data-btns">
              <button className="btn danger sm" disabled={busy} onClick={() => void clear()}>
                {busy && <Loader2 size={13} className="spin" />}
                {t("acc.cacheClearYes")}
              </button>
              <button className="btn outline sm" onClick={() => setConfirm(false)}>
                {t("set.cancel")}
              </button>
            </div>
          </div>
        </>
      )}
    </>
  );
}

export function AccountsDialog() {
  const t = useT();
  const accounts = useStore((s) => s.accounts);
  const focus = useStore((s) => s.accountsFocus);
  const { openDialog, reloadAccounts, showToast } = useStore.getState();
  const close = () => openDialog(null);

  const [selId, setSelId] = useState<string>(focus ?? accounts[0]?.id ?? "new");
  const [form, setForm] = useState<AccountInput>(emptyInput(accounts.length));
  const [tab, setTab] = useState<"general" | "imap" | "smtp">("general");
  const [hint, setHint] = useState<Key | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [test, setTest] = useState<{ kind: "ok" | "err" | "busy"; text: string } | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [oauthInfo, setOauthInfo] = useState<OAuthInfo | null>(null);
  const [oauthEmail, setOauthEmail] = useState<string | null>(null);
  const [oauthNote, setOauthNote] = useState<string | null>(null);
  const syncError = useStore((s) => s.status[selId]?.error ?? null);

  useEffect(() => {
    const acc = accounts.find((a) => a.id === selId);
    setForm(acc ? fromAccount(acc) : emptyInput(accounts.length));
    setTab("general");
    setHint(null);
    setTest(null);
    setConfirmDelete(false);
    setOauthEmail(null);
    setOauthNote(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selId]);

  // Answers for a host the form no longer has must not touch it.
  const hostRef = useRef(form.imap.host);
  hostRef.current = form.imap.host;
  const loadOauthInfo = (host: string) =>
    api.oauthInfo(host).then((info) => {
      if (host !== hostRef.current) return info;
      setOauthInfo(info);
      // Browser sign-in only exists for some servers.
      if (!info.provider)
        setForm((f) => (f.oauth && f.imap.host === host ? { ...f, oauth: null, oauthFlow: null } : f));
      return info;
    });

  useEffect(() => {
    void loadOauthInfo(form.imap.host);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [form.imap.host]);

  const isNew = selId === "new";
  const selectedAcc = accounts.find((a) => a.id === selId);
  /** Tokens already in the keyring for this account and provider. */
  const savedOauth = !!form.oauth && selectedAcc?.oauth === form.oauth;
  const oauthReady = !form.oauth || !!form.oauthFlow || savedOauth;

  const detect = async () => {
    const email = form.email.trim();
    if (!email.includes("@") || (!isNew && form.imap.host)) return;
    setDetecting(true);
    try {
      const cfg = await api.accountAutoconfig(email);
      const info = await loadOauthInfo(cfg.imap.host);
      setForm((f) => ({
        ...f,
        imap: cfg.imap,
        smtp: cfg.smtp,
        name: f.name || email,
        // New Gmail accounts sign in through the browser by default.
        oauth: isNew && info.provider ? info.provider : f.oauth,
      }));
      setHint((cfg.note as Key) ?? null);
    } finally {
      setDetecting(false);
    }
  };

  const save = async (): Promise<boolean> => {
    if (!form.email.includes("@")) {
      setTab("general");
      return false;
    }
    if (!oauthReady) {
      setTab("general");
      setTest({ kind: "err", text: t("oauth.needSignIn") });
      return false;
    }
    setSaving(true);
    try {
      const acc = await api.accountSave({ ...form, id: isNew ? undefined : selId });
      await reloadAccounts();
      setSelId(acc.id);
      // The browser sign-in is stored now; the form must not offer it again.
      setForm(fromAccount(acc));
      setOauthEmail(null);
      setOauthNote(null);
      setTest(null);
      showToast(t("acc.saved"));
      return true;
    } catch (e) {
      const msg = (e as Error).message;
      const text = msg.includes("master password required")
        ? t("unlock.needed")
        : msg.includes("the system keychain did not answer")
          ? t("sync.keychain")
          : form.oauth && msg.includes("password required")
            ? t("oauth.needSignIn")
            : msg;
      setTest({ kind: "err", text });
      return false;
    } finally {
      setSaving(false);
    }
  };

  const runTest = async () => {
    if (!oauthReady) {
      setTest({ kind: "err", text: t("oauth.needSignIn") });
      return;
    }
    setTest({ kind: "busy", text: t("acc.testing") });
    try {
      await api.accountTest({ ...form, id: isNew ? undefined : selId });
      setTest({ kind: "ok", text: t("acc.testOk") });
    } catch (e) {
      const msg = (e as Error).message;
      const friendly = /REAUTH|OAUTH_/.test(msg) ? describeOAuthError(t, msg) : null;
      setTest({ kind: "err", text: friendly ? `${friendly}\n\n${msg}` : msg });
    }
  };

  const remove = async () => {
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    await api.accountDelete(selId);
    await reloadAccounts();
    setSelId(useStore.getState().accounts[0]?.id ?? "new");
  };

  const set = <K extends keyof AccountInput>(k: K, v: AccountInput[K]) => setForm((f) => ({ ...f, [k]: v }));

  /** Browser sign-in finished: keep its tokens for Save, and use the address
   *  that actually signed in (XOAUTH2 needs it to match). */
  const onSignedIn = (flowId: string, signedEmail: string | null) => {
    const typed = form.email.trim();
    const email = signedEmail && signedEmail.toLowerCase() !== typed.toLowerCase() ? signedEmail : typed;
    setTest(null);
    setOauthEmail(email);
    setOauthNote(typed && email !== typed ? t("oauth.otherEmail", { email }) : null);
    setForm((f) => ({
      ...f,
      oauthFlow: flowId,
      email,
      name: !f.name || f.name === f.email ? email : f.name,
      imap: { ...f.imap, username: email },
      smtp: { ...f.smtp, username: email },
    }));
  };
  const selected = accounts.find((a) => a.id === selId);

  return (
    <div className="overlay">
      <div className="dialog">
        <div className="dialog-head">
          <h3>{t("acc.title")}</h3>
          <button className="btn primary" disabled={saving} onClick={async () => (await save()) && close()}>
            <Save size={15} />
            {t("acc.saveClose")}
          </button>
          <button className="btn" onClick={() => setSelId("new")}>
            <Plus size={16} />
            {t("acc.add")}
          </button>
          <button
            className="btn"
            disabled={isNew || selected?.isDefault}
            onClick={async () => {
              await api.accountSetDefault(selId);
              await reloadAccounts();
            }}
          >
            <Star size={15} />
            {t("acc.setDefault")}
          </button>
          <button className="btn danger" disabled={isNew} onClick={() => void remove()}>
            <Trash2 size={15} />
            {confirmDelete ? "?" : t("acc.delete")}
          </button>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        {confirmDelete && selected && (
          <div className="notice" style={{ margin: "10px 16px 0" }}>
            <span style={{ flex: 1 }}>{t("acc.deleteConfirm", { email: selected.email })}</span>
            <span className="link" style={{ color: "var(--danger)" }} onClick={() => void remove()}>
              {t("acc.delete")}
            </span>
            <span className="link" onClick={() => setConfirmDelete(false)}>
              ✕
            </span>
          </div>
        )}
        <div className="dialog-body">
          <div className="acc-list">
            {accounts.length === 0 && !isNew && <div className="empty">{t("acc.empty")}</div>}
            {accounts.map((a) => (
              <div key={a.id} className={`acc-item ${a.id === selId ? "on" : ""}`} onClick={() => setSelId(a.id)}>
                <span
                  className="acc-avatar"
                  style={{ background: a.color, width: 32, height: 32, fontSize: 14, borderRadius: 8 }}
                >
                  {(a.name || a.email).charAt(0).toUpperCase()}
                </span>
                <div style={{ minWidth: 0 }}>
                  <div className="t1">
                    {a.name}
                    {a.isDefault && <Star size={11} fill="currentColor" style={{ marginLeft: 5, verticalAlign: -1 }} />}
                  </div>
                  <div className="t2">{a.email === a.name ? t("acc.mailOnly") : a.email}</div>
                </div>
              </div>
            ))}
            {isNew && (
              <div className="acc-item on">
                <span
                  className="acc-avatar"
                  style={{ background: form.color, width: 32, height: 32, fontSize: 16, borderRadius: 8 }}
                >
                  +
                </span>
                <div className="t1">{form.email || t("acc.newAccount")}</div>
              </div>
            )}
          </div>
          <div style={{ flex: 1, display: "flex", flexDirection: "column", minWidth: 0 }}>
            <div className="tabs" style={{ paddingTop: 4 }}>
              {(["general", "imap", "smtp"] as const).map((k) => (
                <button key={k} className={`tab ${tab === k ? "on" : ""}`} onClick={() => setTab(k)}>
                  {t(`acc.${k}` as Key)}
                </button>
              ))}
            </div>
            <div className="form">
              {tab === "general" && (
                <div className="grid">
                  <label className="k">{t("acc.email")}</label>
                  <input
                    className="input"
                    value={form.email}
                    autoFocus={isNew}
                    spellCheck={false}
                    placeholder="name@example.com"
                    onChange={(e) => {
                      const email = e.target.value;
                      setForm((f) => ({
                        ...f,
                        email,
                        imap: f.imap.username === f.email ? { ...f.imap, username: email } : f.imap,
                        smtp: f.smtp.username === f.email ? { ...f.smtp, username: email } : f.smtp,
                      }));
                    }}
                    onBlur={() => void detect()}
                  />
                  {oauthInfo?.provider && (
                    <>
                      <label className="k">{t("acc.signInMethod")}</label>
                      <div className="seg">
                        <button
                          className={`btn ${form.oauth ? "active" : ""}`}
                          onClick={() => setForm((f) => ({ ...f, oauth: oauthInfo.provider }))}
                        >
                          {t("oauth.methodBrowser")}
                        </button>
                        <button
                          className={`btn ${!form.oauth ? "active" : ""}`}
                          onClick={() => setForm((f) => ({ ...f, oauth: null, oauthFlow: null }))}
                        >
                          {t("oauth.methodPassword")}
                        </button>
                      </div>
                    </>
                  )}
                  {form.oauth && oauthInfo?.provider ? (
                    <>
                      <span />
                      <div>
                        <OAuthPanel
                          provider={form.oauth}
                          email={form.email}
                          info={oauthInfo}
                          signedIn={
                            form.oauthFlow ? (oauthEmail ?? form.email) : savedOauth ? t("oauth.connected") : null
                          }
                          reauth={
                            !form.oauthFlow && savedOauth && syncError?.includes("REAUTH")
                              ? describeOAuthError(t, syncError)
                              : null
                          }
                          onInfoChange={() => void loadOauthInfo(form.imap.host)}
                          onSignedIn={onSignedIn}
                        />
                        {form.oauthFlow && (
                          <div className="hint ok">{t("oauth.done", { email: oauthEmail ?? form.email })}</div>
                        )}
                        {oauthNote && <div className="hint">{oauthNote}</div>}
                      </div>
                    </>
                  ) : (
                    <>
                      <label className="k">{t("acc.password")}</label>
                      <input
                        className="input"
                        type="password"
                        value={form.password}
                        placeholder={isNew || selectedAcc?.oauth ? "" : t("acc.passwordKeep")}
                        onChange={(e) => set("password", e.target.value)}
                      />
                    </>
                  )}
                  <label className="k">{t("acc.displayName")}</label>
                  <input
                    className="input"
                    value={form.displayName}
                    onChange={(e) => set("displayName", e.target.value)}
                  />
                  <label className="k">{t("acc.name")}</label>
                  <input
                    className="input"
                    value={form.name}
                    placeholder={form.email}
                    onChange={(e) => set("name", e.target.value)}
                  />
                  <label className="k">{t("acc.color")}</label>
                  <div className="swatches">
                    {ACCOUNT_COLORS.map((c) => (
                      <span
                        key={c}
                        className={`swatch ${form.color === c ? "on" : ""}`}
                        style={{ background: c }}
                        onClick={() => set("color", c)}
                      />
                    ))}
                  </div>
                  <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
                    {t("acc.signature")}
                  </label>
                  <textarea
                    className="textarea"
                    rows={4}
                    value={form.signature}
                    onChange={(e) => set("signature", e.target.value)}
                  />
                  <label className="k" style={{ alignSelf: "start", paddingTop: 4 }}>
                    {t("acc.trustedSenders")}
                  </label>
                  <div className="chips">
                    {form.trustedSenders.length === 0 && <span className="dim">{t("acc.trustedNone")}</span>}
                    {form.trustedSenders.map((a) => (
                      <span key={a} className="chip-x">
                        {a}
                        <button
                          title={t("acc.trustedRemove")}
                          onClick={() =>
                            set(
                              "trustedSenders",
                              form.trustedSenders.filter((x) => x !== a),
                            )
                          }
                        >
                          <X size={12} />
                        </button>
                      </span>
                    ))}
                  </div>
                  <span />
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={form.saveSent}
                      onChange={(e) => set("saveSent", e.target.checked)}
                    />
                    {t("acc.saveSent")}
                  </label>
                  <span />
                  <label className="check">
                    <input type="checkbox" checked={form.enabled} onChange={(e) => set("enabled", e.target.checked)} />
                    {t("acc.enabled")}
                  </label>
                  {selected && <CacheRow key={selected.id} account={selected} />}
                </div>
              )}
              {tab === "imap" && <ServerForm kind="imap" value={form.imap} onChange={(v) => set("imap", v)} />}
              {tab === "smtp" && <ServerForm kind="smtp" value={form.smtp} onChange={(v) => set("smtp", v)} />}
              {detecting && (
                <div className="hint">
                  <Loader2 size={13} className="spin" style={{ verticalAlign: -2, marginRight: 6 }} />
                  {t("acc.detecting")}
                </div>
              )}
              {hint && !(hint === "hint.gmail" && form.oauth) && <div className="hint">{t(hint)}</div>}
              {test && (
                <div className={`hint ${test.kind === "ok" ? "ok" : test.kind === "err" ? "err" : ""}`}>
                  {test.text}
                </div>
              )}
            </div>
            <div className="form-actions">
              <button
                className="btn outline"
                disabled={test?.kind === "busy" || !form.imap.host}
                onClick={() => void runTest()}
              >
                {test?.kind === "busy" && <Loader2 size={14} className="spin" />}
                {t("acc.test")}
              </button>
              <button className="btn primary" disabled={saving} onClick={() => void save()}>
                {t("acc.save")}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
