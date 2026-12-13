import { useCallback, useEffect, useState } from "react";
import {
  ClipboardPaste,
  Copy,
  FileDown,
  FileUp,
  KeyRound,
  Loader2,
  Lock,
  Search,
  ShieldAlert,
  ShieldCheck,
  ShieldQuestion,
  Trash2,
} from "lucide-react";
import { api, on } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { KeyInfo, MessageFull, PgpOverview, PgpView } from "../lib/types";
import { localeOf } from "../i18n";

const toast = (text: string, kind?: "error") => useStore.getState().showToast(text, kind);
const fail = (e: unknown) => toast((e as Error).message ?? String(e), "error");

/** A fingerprint in groups of four, as people read it out. */
export function groups(fpr: string) {
  return fpr.replace(/(.{4})/g, "$1 ").trim();
}

function who(k: KeyInfo) {
  const email = k.emails[0] ?? "";
  return k.name ? `${k.name} <${email}>` : email || k.userIds[0] || groups(k.fingerprint).slice(-19);
}

function day(ms: number, lang: string) {
  return new Date(ms).toLocaleDateString(localeOf(lang), { year: "numeric", month: "short", day: "numeric" });
}

/** Password for a secret key: typed here, kept in the password store if asked. */
function UnlockForm(props: { k: KeyInfo; onDone: (ok: boolean) => void; compact?: boolean }) {
  const t = useT();
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(true);
  const [busy, setBusy] = useState(false);
  const [wrong, setWrong] = useState(false);
  const go = async () => {
    if (!password || busy) return;
    setBusy(true);
    setWrong(false);
    try {
      const ok = await api.pgpUnlock(props.k.fingerprint, password, remember);
      setBusy(false);
      if (ok) props.onDone(true);
      else setWrong(true);
    } catch (e) {
      setBusy(false);
      fail(e);
    }
  };
  return (
    <form
      className={`pgp-unlock${props.compact ? " compact" : ""}`}
      onSubmit={(e) => {
        e.preventDefault();
        void go();
      }}
    >
      <input
        className="input"
        type="password"
        autoFocus
        autoComplete="off"
        placeholder={t("pgp.password")}
        value={password}
        onChange={(e) => setPassword(e.target.value)}
      />
      <label className="check">
        <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
        {t("pgp.remember")}
      </label>
      <button className="btn brand sm" type="submit" disabled={!password || busy}>
        {busy && <Loader2 size={13} className="spin" />}
        {t("pgp.open")}
      </button>
      {wrong && <span className="hint err">{t("pgp.wrongPassword")}</span>}
    </form>
  );
}

/** A backup of one's secret key, locked with a password of one's own. */
function BackupForm(props: { k: KeyInfo; onDone: () => void }) {
  const t = useT();
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    if (first.length < 8) return setError(t("pgp.backupShort"));
    if (first !== second) return setError(t("pgp.backupMismatch"));
    setBusy(true);
    setError(null);
    try {
      const path = await api.pgpExport(props.k.fingerprint, first);
      setBusy(false);
      if (path) {
        toast(t("toast.savedTo", { path }));
        props.onDone();
      }
    } catch (e) {
      setBusy(false);
      setError((e as Error).message);
    }
  };
  return (
    <form
      className="data-box"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="dim">{t("pgp.backupHint")}</div>
      <input
        className="input"
        type="password"
        autoFocus
        autoComplete="new-password"
        placeholder={t("pgp.backupPassword")}
        value={first}
        onChange={(e) => setFirst(e.target.value)}
      />
      <input
        className="input"
        type="password"
        autoComplete="new-password"
        placeholder={t("set.masterRepeat")}
        value={second}
        onChange={(e) => setSecond(e.target.value)}
      />
      {error && <div className="hint err">{error}</div>}
      <div className="data-btns">
        <button className="btn brand sm" type="submit" disabled={busy}>
          {busy && <Loader2 size={13} className="spin" />}
          {t("pgp.backupSave")}
        </button>
        <button className="btn outline sm" type="button" onClick={props.onDone}>
          {t("set.cancel")}
        </button>
      </div>
    </form>
  );
}

function KeyRow(props: { k: KeyInfo; onChanged: () => void }) {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const { k } = props;
  const [form, setForm] = useState<"" | "backup" | "unlock" | "delete">("");
  const state = k.revoked
    ? t("pgp.revoked")
    : k.expired
      ? t("pgp.expired")
      : !k.canEncrypt && !k.canSign
        ? t("pgp.unusable")
        : "";
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(await api.pgpPublic(k.fingerprint));
      toast(t("pgp.copied"));
    } catch (e) {
      fail(e);
    }
  };
  const saveFile = async () => {
    try {
      const path = await api.pgpExport(k.fingerprint);
      if (path) toast(t("toast.savedTo", { path }));
    } catch (e) {
      fail(e);
    }
  };
  const remove = async () => {
    try {
      await api.pgpDelete(k.fingerprint);
      props.onChanged();
    } catch (e) {
      fail(e);
    }
  };
  return (
    <div className={`pgp-key${state ? " dead" : ""}`}>
      <div className="pgp-key-head">
        <KeyRound size={16} className={k.secret ? "own" : ""} />
        <div className="pgp-key-who">
          <div className="name">{who(k)}</div>
          <div className="mono dim" title={t("pgp.fingerprint")}>
            {groups(k.fingerprint)}
          </div>
          <div className="dim small-note">
            {[
              k.algorithm,
              t("pgp.created", { date: day(k.created, lang) }),
              k.expires ? t("pgp.expires", { date: day(k.expires, lang) }) : "",
              k.secret ? "" : k.source === "keys.openpgp.org" ? k.source : t(`pgp.src.${k.source || "file"}` as never),
              state,
            ]
              .filter(Boolean)
              .join(" · ")}
          </div>
          {k.userIds.length > 1 && <div className="dim small-note">{k.userIds.slice(1).join(", ")}</div>}
        </div>
        <div className="pgp-key-btns">
          <button className="btn icon" title={t("pgp.copyPublic")} onClick={() => void copy()}>
            <Copy size={15} />
          </button>
          <button className="btn icon" title={t("pgp.savePublic")} onClick={() => void saveFile()}>
            <FileDown size={15} />
          </button>
          {k.secret && (
            <button className="btn outline sm" onClick={() => setForm(form === "backup" ? "" : "backup")}>
              {t("pgp.backup")}
            </button>
          )}
          <button className="btn icon" title={t("pgp.delete")} onClick={() => setForm("delete")}>
            <Trash2 size={15} />
          </button>
        </div>
      </div>
      {k.locked && form !== "unlock" && (
        <div className="hint warn pgp-key-note">
          {t("pgp.lockedNote")}{" "}
          <span className="link" onClick={() => setForm("unlock")}>
            {t("pgp.enterPassword")}
          </span>
        </div>
      )}
      {form === "unlock" && (
        <UnlockForm
          k={k}
          onDone={() => {
            setForm("");
            props.onChanged();
          }}
        />
      )}
      {form === "backup" &&
        (k.locked ? <UnlockForm k={k} onDone={props.onChanged} /> : <BackupForm k={k} onDone={() => setForm("")} />)}
      {form === "delete" && (
        <div className="data-box">
          <div>{k.secret ? t("pgp.deleteOwn") : t("pgp.deleteOther")}</div>
          <div className="data-btns">
            <button className="btn danger sm" onClick={() => void remove()}>
              {t("pgp.delete")}
            </button>
            <button className="btn outline sm" onClick={() => setForm("")}>
              {t("set.cancel")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Settings → Encryption: one's own keys, other people's, and how letters go out. */
export function PgpSection() {
  const t = useT();
  const accounts = useStore((s) => s.accounts);
  const [data, setData] = useState<PgpOverview | null>(null);
  const [making, setMaking] = useState<string | null>(null);
  const [paste, setPaste] = useState<string | null>(null);
  const [find, setFind] = useState("");
  const [finding, setFinding] = useState(false);

  const load = useCallback(() => void api.pgpKeys().then(setData, fail), []);
  useEffect(() => {
    load();
    const off = on("pgp-changed", load);
    return () => void off.then((f) => f());
  }, [load]);
  if (!data) return null;

  const own = data.keys.filter((k) => k.secret);
  const others = data.keys.filter((k) => !k.secret);
  const importFail = (e: unknown) => {
    const text = (e as Error).message ?? String(e);
    toast(text === "no-keys" ? t("pgp.noKeysIn") : text, "error");
  };
  const imported = (r: { added: number; updated: number } | null) => {
    if (r) toast(t("pgp.imported", { added: r.added, updated: r.updated }));
    load();
  };
  const generate = async (accountId: string) => {
    setMaking(accountId);
    try {
      await api.pgpGenerate(accountId);
      load();
    } catch (e) {
      fail(e);
    }
    setMaking(null);
  };
  const lookup = async () => {
    const email = find.trim();
    if (!email.includes("@") || finding) return;
    setFinding(true);
    try {
      const k = await api.pgpLookup(email);
      toast(k ? t("pgp.found", { who: who(k) }) : t("pgp.notFound", { email }), k ? undefined : "error");
      if (k) setFind("");
      load();
    } catch (e) {
      fail(e);
    }
    setFinding(false);
  };

  return (
    <>
      <div className="hint" style={{ marginTop: 0 }}>
        {t("pgp.intro")}
      </div>

      <h5 className="pgp-h">{t("pgp.ownKeys")}</h5>
      {accounts
        .filter((a) => a.enabled)
        .map((a) => {
          const mine = own.filter((k) => k.emails.includes(a.email.toLowerCase()));
          return (
            <div key={a.id} className="pgp-account">
              <div className="pgp-account-head">
                <span className="acc-avatar" style={{ width: 10, height: 10, borderRadius: 3, background: a.color }} />
                <b>{a.email}</b>
                {mine.length === 0 && (
                  <>
                    <span className="dim">{t("pgp.noOwnKey")}</span>
                    <span style={{ flex: 1 }} />
                    <button className="btn brand sm" disabled={making !== null} onClick={() => void generate(a.id)}>
                      {making === a.id && <Loader2 size={13} className="spin" />}
                      {t("pgp.generate")}
                    </button>
                  </>
                )}
              </div>
              {mine.map((k) => (
                <KeyRow key={k.fingerprint} k={k} onChanged={load} />
              ))}
            </div>
          );
        })}
      {own
        .filter((k) => !accounts.some((a) => k.emails.includes(a.email.toLowerCase())))
        .map((k) => (
          <KeyRow key={k.fingerprint} k={k} onChanged={load} />
        ))}
      <div className="data-btns" style={{ marginTop: 8 }}>
        <button className="btn outline sm" onClick={() => void api.pgpImport().then(imported, importFail)}>
          <FileUp size={14} />
          {t("pgp.importFile")}
        </button>
        <button className="btn outline sm" onClick={() => setPaste(paste === null ? "" : null)}>
          <ClipboardPaste size={14} />
          {t("pgp.paste")}
        </button>
      </div>
      {paste !== null && (
        <div className="data-box">
          <textarea
            className="input mono pgp-paste"
            autoFocus
            spellCheck={false}
            placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----"
            value={paste}
            onChange={(e) => setPaste(e.target.value)}
          />
          <div className="data-btns">
            <button
              className="btn brand sm"
              disabled={!paste.trim()}
              onClick={() =>
                void api.pgpImport(paste).then((r) => {
                  setPaste(null);
                  imported(r);
                }, importFail)
              }
            >
              {t("pgp.add")}
            </button>
            <button className="btn outline sm" onClick={() => setPaste(null)}>
              {t("set.cancel")}
            </button>
          </div>
        </div>
      )}

      <h5 className="pgp-h">{t("pgp.otherKeys")}</h5>
      {others.length === 0 && <div className="dim small-note">{t("pgp.noOtherKeys")}</div>}
      {others.map((k) => (
        <KeyRow key={k.fingerprint} k={k} onChanged={load} />
      ))}
      <form
        className="pgp-find"
        onSubmit={(e) => {
          e.preventDefault();
          void lookup();
        }}
      >
        <input
          className="input"
          placeholder={t("pgp.findPlaceholder")}
          value={find}
          onChange={(e) => setFind(e.target.value)}
        />
        <button className="btn outline sm" type="submit" disabled={!find.includes("@") || finding}>
          {finding ? <Loader2 size={13} className="spin" /> : <Search size={14} />}
          {t("pgp.find")}
        </button>
      </form>
      <div className="dim small-note">{t("pgp.findHint")}</div>

      <h5 className="pgp-h">{t("pgp.letters")}</h5>
      <label className="check">
        <input
          type="checkbox"
          checked={data.sign}
          onChange={(e) => void api.pgpSettings(e.target.checked, data.autocrypt).then(load, fail)}
        />
        {t("pgp.signDefault")}
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={data.autocrypt}
          onChange={(e) => void api.pgpSettings(data.sign, e.target.checked).then(load, fail)}
        />
        {t("pgp.autocrypt")}
      </label>
      <div className="dim small-note">{t("pgp.autocryptHint")}</div>
    </>
  );
}

/** A letter's OpenPGP, opened: asked again after a password or a new key. */
export function usePgp(m: MessageFull) {
  const [view, setView] = useState<PgpView | null>(null);
  const [loading, setLoading] = useState(!!m.pgp);
  const load = useCallback(() => {
    if (!m.pgp) return;
    setLoading(true);
    api.pgpOpen(m.id).then(
      (v) => {
        setView(v);
        setLoading(false);
      },
      (e) => {
        setLoading(false);
        setView({
          encrypted: m.pgp === "encrypted",
          problem: "broken",
          detail: (e as Error).message,
          key: null,
          html: null,
          text: null,
          attachments: [],
          hasRemote: false,
          subject: null,
          signatures: [],
          found: [],
        });
      },
    );
  }, [m.id, m.pgp]);
  useEffect(() => {
    load();
    const off = on("pgp-changed", load);
    return () => void off.then((f) => f());
  }, [load]);
  return { view, loading, reload: load };
}

/** Above the letter: encrypted or not, whose signature, keys that came with it. */
export function PgpCard(props: { m: MessageFull; view: PgpView | null; loading: boolean; reload: () => void }) {
  const t = useT();
  const { m, view, loading } = props;
  const [looking, setLooking] = useState(false);
  if (loading && !view)
    return (
      <div className="pgp-card">
        <div className="pgp-line">
          <Loader2 size={16} className="spin" />
          <span>{m.pgp === "encrypted" ? t("pgp.decrypting") : t("pgp.checking")}</span>
        </div>
      </div>
    );
  if (!view) return null;
  const lookup = async () => {
    setLooking(true);
    try {
      const k = await api.pgpLookup(m.from.address);
      if (!k) toast(t("pgp.notFound", { email: m.from.address }), "error");
      props.reload();
    } catch (e) {
      fail(e);
    }
    setLooking(false);
  };
  const lines: React.ReactNode[] = [];
  if (view.encrypted) {
    if (view.problem === "locked" && view.key)
      lines.push(
        <div key="locked" className="pgp-line">
          <Lock size={16} className="warn" />
          <div className="grow">
            <div>{t("pgp.needPassword", { who: who(view.key) })}</div>
            <UnlockForm k={view.key} compact onDone={() => props.reload()} />
          </div>
        </div>,
      );
    else if (view.problem === "no-key")
      lines.push(
        <div key="nokey" className="pgp-line">
          <Lock size={16} className="danger" />
          <div className="grow">
            <div>{t("pgp.noKey")}</div>
            {view.detail && <div className="dim small-note mono">{view.detail}</div>}
            <span className="link" onClick={() => useStore.getState().openDialog("settings", "pgp")}>
              {t("pgp.toSettings")}
            </span>
          </div>
        </div>,
      );
    else if (view.problem === "broken")
      lines.push(
        <div key="broken" className="pgp-line">
          <ShieldAlert size={16} className="danger" />
          <div className="grow">
            {t("pgp.broken")}
            {view.detail && <div className="dim small-note">{view.detail}</div>}
          </div>
        </div>,
      );
    else
      lines.push(
        <div key="enc" className="pgp-line">
          <Lock size={16} className="ok" />
          <div className="grow">{t("pgp.encrypted")}</div>
        </div>,
      );
  } else if (view.problem === "broken") {
    lines.push(
      <div key="broken" className="pgp-line">
        <ShieldAlert size={16} className="danger" />
        <div className="grow">
          {t("pgp.broken")}
          {view.detail && <div className="dim small-note">{view.detail}</div>}
        </div>
      </div>,
    );
  }
  view.signatures.forEach((s, i) => {
    if (s.status === "good" && s.key)
      lines.push(
        <div key={`s${i}`} className="pgp-line">
          {s.senderOk ? <ShieldCheck size={16} className="ok" /> : <ShieldAlert size={16} className="warn" />}
          <div className="grow">
            <div>{s.senderOk ? t("pgp.sigGood", { who: who(s.key) }) : t("pgp.sigOtherKey", { who: who(s.key) })}</div>
            <div className="dim small-note mono">{groups(s.key.fingerprint)}</div>
          </div>
        </div>,
      );
    else if (s.status === "bad")
      lines.push(
        <div key={`s${i}`} className="pgp-line">
          <ShieldAlert size={16} className="danger" />
          <div className="grow">{t("pgp.sigBad", { who: s.key ? who(s.key) : s.keyId })}</div>
        </div>,
      );
    else
      lines.push(
        <div key={`s${i}`} className="pgp-line">
          <ShieldQuestion size={16} className="warn" />
          <div className="grow">
            <div>{t("pgp.sigUnknown", { id: s.keyId })}</div>
            <span className="link" onClick={() => void lookup()}>
              {looking && <Loader2 size={12} className="spin" />} {t("pgp.findSender")}
            </span>
          </div>
        </div>,
      );
  });
  view.found
    .filter((f) => !f.known)
    .forEach((f) =>
      lines.push(
        <div key={f.key.fingerprint} className="pgp-line">
          <KeyRound size={16} />
          <div className="grow">
            <div>{t("pgp.keyCame", { who: who(f.key) })}</div>
            <div className="dim small-note mono">{groups(f.key.fingerprint)}</div>
          </div>
          <button
            className="btn outline sm"
            onClick={() => void api.pgpImport(f.armored, null, "letter").then(() => props.reload(), fail)}
          >
            {t("pgp.addKey")}
          </button>
        </div>,
      ),
    );
  if (!lines.length) return null;
  return <div className="pgp-card">{lines}</div>;
}
