import { useEffect, useMemo, useRef, useState } from "react";
import { AppWindow, ArchiveRestore, FolderInput, FolderOutput, Loader2, X } from "lucide-react";
import { api } from "../lib/api";
import { fileSize, folderName } from "../lib/format";
import { transferSummary, useStore, useT } from "../lib/store";
import type { Key } from "../i18n";
import type { ForeignAccount, ImportFile, ImportResult, TransferPreview } from "../lib/types";

type Section = "backup" | "apps" | "export" | "import";

const SECTIONS: { key: Section; icon: React.ReactNode; label: Key }[] = [
  { key: "backup", icon: <ArchiveRestore size={16} />, label: "tr.backup" },
  { key: "apps", icon: <AppWindow size={16} />, label: "tr.apps" },
  { key: "export", icon: <FolderOutput size={16} />, label: "tr.exportMail" },
  { key: "import", icon: <FolderInput size={16} />, label: "tr.importMail" },
];

let lastSection: Section = "backup";

/** Backend error codes the user should read in their language. */
const ERRORS: Record<string, Key> = {
  "wrong-password": "tr.wrongPassword",
  "not-a-vistivka-file": "tr.notOurs",
  "transfer-busy": "tr.busy",
  "master password required": "tr.locked",
};

function useErrText() {
  const t = useT();
  return (e: unknown) => {
    const m = e instanceof Error ? e.message : String(e);
    return ERRORS[m] ? t(ERRORS[m]) : m;
  };
}

/** Folders not worth exporting by default: copies of others (Gmail's All Mail, Starred) and junk. */
const SKIP_ROLES = ["all", "junk", "trash", "flagged", "important"];

function AccountSelect({ value, onChange }: { value: string; onChange: (id: string) => void }) {
  const accounts = useStore((s) => s.accounts);
  return (
    <select className="select" value={value} onChange={(e) => onChange(e.target.value)}>
      {accounts.map((a) => (
        <option key={a.id} value={a.id}>
          {a.name === a.email ? a.email : `${a.name} — ${a.email}`}
        </option>
      ))}
    </select>
  );
}

/** "Added: 2. For 1 of them type the password" and a way to do it. */
function ResultNote({ r }: { r: ImportResult }) {
  const t = useT();
  const openDialog = useStore((s) => s.openDialog);
  const parts = [t("tr.added", { n: r.added.length })];
  if (r.skipped.length) parts.push(t("tr.alreadyHere", { list: r.skipped.join(", ") }));
  if (r.settings) parts.push(t("tr.settingsReplaced"));
  return (
    <div className="hint ok">
      {parts.join(" ")}
      {r.needPassword.length > 0 && (
        <>
          {" "}
          {t("tr.needPassword", { n: r.needPassword.length })}{" "}
          <span className="link" onClick={() => openDialog("accounts", r.needPassword[0])}>
            {t("tr.openAccounts")}
          </span>
        </>
      )}
    </div>
  );
}

function BackupSection() {
  const t = useT();
  const errText = useErrText();
  const [withSettings, setWithSettings] = useState(true);
  const [withSecrets, setWithSecrets] = useState(true);
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [busy, setBusy] = useState<"" | "save" | "load">("");
  const [saved, setSaved] = useState<string | null>(null);
  const [saveErr, setSaveErr] = useState<string | null>(null);

  const [file, setFile] = useState<TransferPreview | null>(null);
  const [pick, setPick] = useState<string[]>([]);
  const [replaceSettings, setReplaceSettings] = useState(false);
  const [filePw, setFilePw] = useState("");
  const [result, setResult] = useState<ImportResult | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);

  const pwOk = !withSecrets || (pw.length >= 4 && pw === pw2);
  const save = async () => {
    setBusy("save");
    setSaveErr(null);
    setSaved(null);
    try {
      setSaved(await api.transferExport(withSettings, withSecrets ? pw : null));
    } catch (e) {
      setSaveErr(errText(e));
    } finally {
      setBusy("");
    }
  };
  const open = async () => {
    setLoadErr(null);
    setResult(null);
    try {
      const f = await api.transferOpen();
      if (!f) return;
      setFile(f);
      setPick(f.accounts.filter((a) => !a.exists).map((a) => a.id));
      setReplaceSettings(false);
      setFilePw("");
    } catch (e) {
      setLoadErr(errText(e));
    }
  };
  const load = async () => {
    if (!file) return;
    setBusy("load");
    setLoadErr(null);
    try {
      setResult(await api.transferImport(file.path, pick, replaceSettings, file.secrets ? filePw : null));
      setFile(null);
    } catch (e) {
      setLoadErr(errText(e));
    } finally {
      setBusy("");
    }
  };

  return (
    <>
      <div className="section" style={{ marginTop: 0 }}>
        {t("tr.saveTitle")}
      </div>
      <div className="set-list">
        <label className="check">
          <input type="checkbox" checked disabled />
          {t("tr.withAccounts")}
        </label>
        <label className="check">
          <input type="checkbox" checked={withSettings} onChange={(e) => setWithSettings(e.target.checked)} />
          {t("tr.withSettings")}
        </label>
        <label className="check">
          <input type="checkbox" checked={withSecrets} onChange={(e) => setWithSecrets(e.target.checked)} />
          {t("tr.withSecrets")}
        </label>
        {withSecrets && (
          <div className="tr-pw">
            <input
              className="input"
              type="password"
              placeholder={t("tr.filePassword")}
              value={pw}
              onChange={(e) => setPw(e.target.value)}
            />
            <input
              className="input"
              type="password"
              placeholder={t("tr.filePassword2")}
              value={pw2}
              onChange={(e) => setPw2(e.target.value)}
            />
          </div>
        )}
      </div>
      <div className="hint">{t(withSecrets ? "tr.saveHintSecrets" : "tr.saveHint")}</div>
      <div className="tr-actions">
        <button className="btn primary" disabled={!pwOk || !!busy} onClick={() => void save()}>
          {busy === "save" && <Loader2 size={14} className="spin" />}
          {t("tr.saveFile")}
        </button>
        {withSecrets && pw2 && pw !== pw2 && <span className="warn-text">{t("tr.pwMismatch")}</span>}
      </div>
      {saved && <div className="hint ok">{t("tr.savedTo", { path: saved })}</div>}
      {saveErr && <div className="hint err">{saveErr}</div>}

      <div className="section">{t("tr.loadTitle")}</div>
      {!file && (
        <>
          <div className="small-note">{t("tr.loadHint")}</div>
          <div className="tr-actions">
            <button className="btn outline" onClick={() => void open()}>
              {t("tr.openFile")}
            </button>
          </div>
        </>
      )}
      {file && (
        <>
          <div className="small-note">
            {t("tr.fileFrom", { date: new Date(file.exported).toLocaleString() })} ·{" "}
            <span className="mono">{file.path}</span>
          </div>
          <div className="tr-list">
            {file.accounts.map((a) => (
              <label key={a.id} className={`check tr-row ${a.exists ? "dim" : ""}`}>
                <input
                  type="checkbox"
                  disabled={a.exists}
                  checked={!a.exists && pick.includes(a.id)}
                  onChange={(e) => setPick(e.target.checked ? [...pick, a.id] : pick.filter((x) => x !== a.id))}
                />
                <span className="scope-dot" style={{ background: a.color }} />
                <span className="tr-main">{a.email}</span>
                <span className="tr-side">
                  {[a.name !== a.email ? a.name : "", a.exists ? t("tr.exists") : ""].filter(Boolean).join(" · ")}
                </span>
              </label>
            ))}
          </div>
          {file.settings && (
            <label className="check" style={{ marginTop: 10 }}>
              <input type="checkbox" checked={replaceSettings} onChange={(e) => setReplaceSettings(e.target.checked)} />
              {t("tr.replaceSettings")}
            </label>
          )}
          {file.secrets ? (
            <div className="tr-pw">
              <input
                className="input"
                type="password"
                placeholder={t("tr.filePassword")}
                value={filePw}
                onChange={(e) => setFilePw(e.target.value)}
              />
              <span className="small-note">{t("tr.filePwHint")}</span>
            </div>
          ) : (
            <div className="small-note" style={{ marginTop: 8 }}>
              {t("tr.noSecrets")}
            </div>
          )}
          <div className="tr-actions">
            <button
              className="btn primary"
              disabled={!!busy || (pick.length === 0 && !replaceSettings)}
              onClick={() => void load()}
            >
              {busy === "load" && <Loader2 size={14} className="spin" />}
              {t("tr.load")}
            </button>
            <button className="btn outline" onClick={() => setFile(null)}>
              {t("set.cancel")}
            </button>
          </div>
        </>
      )}
      {result && <ResultNote r={result} />}
      {loadErr && <div className="hint err">{loadErr}</div>}
    </>
  );
}

function AppsSection() {
  const t = useT();
  const errText = useErrText();
  const [found, setFound] = useState<ForeignAccount[] | null>(null);
  const [pick, setPick] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<ImportResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const show = (list: ForeignAccount[]) => {
    setFound(list);
    setPick(list.filter((a) => !a.exists && !a.problem).map((a) => a.key));
  };
  useEffect(() => {
    void api.foreignScan().then(show, (e) => setError(errText(e)));
  }, []);
  const folder = async () => {
    try {
      const list = await api.foreignScanFolder();
      if (list) show(list);
    } catch (e) {
      setError(errText(e));
    }
  };
  const add = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await api.foreignImport((found ?? []).filter((a) => pick.includes(a.key)));
      setResult(r);
      show(await api.foreignScan());
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="small-note">{t("tr.appsIntro")}</div>
      {found === null && !error && (
        <div className="small-note">
          <Loader2 size={14} className="spin" /> {t("tr.searching")}
        </div>
      )}
      {found && found.length === 0 && <div className="hint">{t("tr.appsNone")}</div>}
      {found && found.length > 0 && (
        <div className="tr-list">
          {found.map((a) => {
            const off = a.exists || !!a.problem;
            return (
              <label key={a.key} className={`check tr-row ${off ? "dim" : ""}`}>
                <input
                  type="checkbox"
                  disabled={off}
                  checked={!off && pick.includes(a.key)}
                  onChange={(e) => setPick(e.target.checked ? [...pick, a.key] : pick.filter((x) => x !== a.key))}
                />
                <span className="tr-main">{a.email}</span>
                <span className="tr-side">
                  {a.exists
                    ? t("tr.exists")
                    : a.problem === "pop3"
                      ? t("tr.pop3")
                      : `${a.source} · ${a.profile} · ${a.imap.host}`}
                </span>
              </label>
            );
          })}
        </div>
      )}
      <div className="tr-actions">
        <button className="btn primary" disabled={busy || pick.length === 0} onClick={() => void add()}>
          {busy && <Loader2 size={14} className="spin" />}
          {t("tr.addChosen")}
        </button>
        <button className="btn outline" onClick={() => void folder()}>
          {t("tr.profileFolder")}
        </button>
      </div>
      {result && <ResultNote r={result} />}
      {error && <div className="hint err">{error}</div>}
      <div className="hint">{t("tr.appsPasswords")}</div>
      <div className="hint">{t("tr.otherApps")}</div>
    </>
  );
}

/** Progress of the running (or last) export or import of this kind. */
function TransferBar({ kind }: { kind: "export" | "import" }) {
  const t = useT();
  const p = useStore((s) => s.transfer);
  const accounts = useStore((s) => s.accounts);
  const box = useRef<HTMLDivElement>(null);
  // A long folder list pushes the bar below the edge: bring it into view on start.
  const job = p?.kind === kind && p.state === "running" ? p.job : null;
  useEffect(() => {
    if (job) box.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [job]);
  if (!p || p.kind !== kind) return null;
  if (p.state !== "running") {
    const { text, kind: k, action } = transferSummary(p, t);
    return (
      <div className={`hint ${k === "error" ? "err" : "ok"}`}>
        {text}
        {action && (
          <>
            {" "}
            <span className="link" onClick={action.run}>
              {action.label}
            </span>
          </>
        )}
        {p.state !== "error" && p.failed > 0 && p.error && <div className="small-note">{p.error}</div>}
      </div>
    );
  }
  const frac =
    kind === "export"
      ? p.total
        ? (p.done + p.skipped + p.failed) / p.total
        : 0
      : p.totalBytes
        ? p.bytes / p.totalBytes
        : 0;
  const acc = accounts.find((a) => a.id === p.accountId);
  return (
    <div className="tr-progress" ref={box}>
      <div className="tr-progress-head">
        <Loader2 size={14} className="spin" />
        <span className="tr-main">
          {t(kind === "export" ? "tr.exporting" : "tr.importing", { current: p.current || "…" })}
        </span>
        {acc && <span className="tr-side">{acc.email}</span>}
      </div>
      <div className="tr-bar">
        <div style={{ width: `${Math.round(Math.min(1, frac) * 100)}%` }} />
      </div>
      <div className="tr-progress-foot">
        <span>
          {kind === "export" && p.total > 0
            ? t("tr.countOf", { done: p.done, total: p.total })
            : t("tr.count", { done: p.done })}
          {p.skipped > 0 && ` · ${t("tr.skipped", { n: p.skipped })}`}
          {p.failed > 0 && ` · ${t("tr.failed", { n: p.failed })}`}
          {p.totalBytes > 0 && ` · ${fileSize(p.bytes)} / ${fileSize(p.totalBytes)}`}
        </span>
        <button className="btn outline" onClick={() => void api.transferCancel()}>
          {t("tr.stop")}
        </button>
      </div>
    </div>
  );
}

function useAccountFolders(accountId: string) {
  const folders = useStore((s) => s.folders);
  return useMemo(() => folders.filter((f) => f.accountId === accountId && f.selectable), [folders, accountId]);
}

function ExportSection() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const errText = useErrText();
  const accounts = useStore((s) => s.accounts);
  const running = useStore((s) => s.transfer?.state === "running");
  const [accountId, setAccountId] = useState(accounts[0]?.id ?? "");
  const folders = useAccountFolders(accountId);
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setChosen(folders.filter((f) => !SKIP_ROLES.includes(f.role ?? "")).map((f) => f.path));
  }, [accountId, folders.length]);
  const toggle = (path: string, on: boolean) => setChosen(on ? [...chosen, path] : chosen.filter((p) => p !== path));
  const start = async () => {
    setError(null);
    try {
      await api.mailExport(accountId, chosen);
    } catch (e) {
      setError(errText(e));
    }
  };
  if (!accounts.length) return <div className="hint">{t("tr.noAccounts")}</div>;
  return (
    <>
      <div className="grid">
        <label className="k">{t("tr.mailbox")}</label>
        <AccountSelect value={accountId} onChange={setAccountId} />
        <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
          {t("tr.folders")}
        </label>
        <div>
          <div className="tr-list tr-folders">
            {folders.map((f) => (
              <label key={f.path} className="check tr-row" style={{ paddingLeft: 8 + f.depth * 18 }}>
                <input
                  type="checkbox"
                  checked={chosen.includes(f.path)}
                  onChange={(e) => toggle(f.path, e.target.checked)}
                />
                <span className="tr-main">{folderName(f, lang)}</span>
                {f.total > 0 && <span className="tr-side">{f.total}</span>}
              </label>
            ))}
          </div>
          <div className="scope-tools">
            <span className="link" onClick={() => setChosen(folders.map((f) => f.path))}>
              {t("tr.all")}
            </span>
            <span className="link" onClick={() => setChosen([])}>
              {t("tr.none")}
            </span>
          </div>
        </div>
      </div>
      <div className="hint">{t("tr.exportHint")}</div>
      <div className="tr-actions">
        <button className="btn primary" disabled={running || chosen.length === 0} onClick={() => void start()}>
          {t("tr.saveToFolder")}
        </button>
      </div>
      {error && <div className="hint err">{error}</div>}
      <TransferBar kind="export" />
    </>
  );
}

function ImportSection() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const errText = useErrText();
  const accounts = useStore((s) => s.accounts);
  const running = useStore((s) => s.transfer?.state === "running");
  const [accountId, setAccountId] = useState(accounts[0]?.id ?? "");
  const folders = useAccountFolders(accountId);
  const [folder, setFolder] = useState("");
  const [files, setFiles] = useState<ImportFile[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setFolder((folders.find((f) => f.role === "inbox") ?? folders[0])?.path ?? "");
  }, [accountId, folders.length]);
  const add = async (dir: boolean) => {
    setError(null);
    try {
      const got = await api.mailImportPick(dir);
      if (dir && got.length === 0) setError(t("tr.noMailFiles"));
      setFiles([...files, ...got.filter((g) => !files.some((f) => f.path === g.path))]);
    } catch (e) {
      setError(errText(e));
    }
  };
  const start = async () => {
    setError(null);
    try {
      await api.mailImport(
        accountId,
        folder,
        files.map((f) => f.path),
      );
      setFiles([]);
    } catch (e) {
      setError(errText(e));
    }
  };
  if (!accounts.length) return <div className="hint">{t("tr.noAccounts")}</div>;
  const total = files.reduce((n, f) => n + f.size, 0);
  return (
    <>
      <div className="grid">
        <label className="k">{t("tr.mailbox")}</label>
        <AccountSelect value={accountId} onChange={setAccountId} />
        <label className="k">{t("tr.intoFolder")}</label>
        <select className="select" value={folder} onChange={(e) => setFolder(e.target.value)}>
          {folders.map((f) => (
            <option key={f.path} value={f.path}>
              {" ".repeat(f.depth * 4) + folderName(f, lang)}
            </option>
          ))}
        </select>
        <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
          {t("tr.files")}
        </label>
        <div>
          {files.length > 0 && (
            <div className="tr-list">
              {files.map((f) => (
                <div key={f.path} className="tr-row" title={f.path}>
                  <span className="tr-kind">{f.kind}</span>
                  <span className="tr-main">{f.name}</span>
                  <span className="tr-side">{fileSize(f.size)}</span>
                  <button
                    className="btn icon sm"
                    title={t("tr.remove")}
                    onClick={() => setFiles(files.filter((x) => x.path !== f.path))}
                  >
                    <X size={13} />
                  </button>
                </div>
              ))}
            </div>
          )}
          <div className="tr-actions" style={{ marginTop: files.length ? 8 : 0 }}>
            <button className="btn outline" onClick={() => void add(false)}>
              {t("tr.pickFiles")}
            </button>
            <button className="btn outline" onClick={() => void add(true)}>
              {t("tr.pickFolder")}
            </button>
            {files.length > 1 && (
              <span className="small-note">{t("tr.filesTotal", { n: files.length, size: fileSize(total) })}</span>
            )}
          </div>
        </div>
      </div>
      <div className="hint">{t("tr.importHint")}</div>
      <div className="tr-actions">
        <button className="btn primary" disabled={running || !files.length || !folder} onClick={() => void start()}>
          {t("tr.upload")}
        </button>
      </div>
      {error && <div className="hint err">{error}</div>}
      <TransferBar kind="import" />
    </>
  );
}

export function ImportExportDialog() {
  const t = useT();
  const focus = useStore((s) => s.accountsFocus);
  const openDialog = useStore((s) => s.openDialog);
  // Opened from Settings → Data: back there on close.
  const back = useRef(useStore.getState().dialogBack);
  const close = () => openDialog(back.current === "settings" ? "settings" : null);
  const [section, setSection] = useState<Section>(() => {
    if (focus && SECTIONS.some((x) => x.key === focus)) lastSection = focus as Section;
    return lastSection;
  });
  const go = (key: Section) => {
    lastSection = key;
    setSection(key);
  };
  const current = SECTIONS.find((x) => x.key === section)!;
  return (
    <div className="overlay">
      <div className="dialog settings-dialog">
        <div className="dialog-head">
          <h3>{t("tr.title")}</h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <div className="dialog-body">
          <nav className="set-nav">
            {SECTIONS.map((x) => (
              <button key={x.key} className={`set-nav-item ${x.key === section ? "on" : ""}`} onClick={() => go(x.key)}>
                {x.icon}
                {t(x.label)}
              </button>
            ))}
          </nav>
          <div className="form">
            <h4 className="set-title">{t(current.label)}</h4>
            {section === "backup" && <BackupSection />}
            {section === "apps" && <AppsSection />}
            {section === "export" && <ExportSection />}
            {section === "import" && <ImportSection />}
          </div>
        </div>
      </div>
    </div>
  );
}
