import { useEffect, useState } from "react";
import { Loader2, Lock, X } from "lucide-react";
import { api } from "../lib/api";
import { fileSize } from "../lib/format";
import { useStore, useT } from "../lib/store";
import type { DataChoice } from "../lib/types";

/** The same limit as the backend's. */
const MASTER_MIN = 8;

const message = (e: unknown) => String((e as Error)?.message ?? e);

/** Use the picked folder: carry the current data there, or use what it holds. */
async function applyFolder(choice: DataChoice) {
  const st = useStore.getState();
  try {
    const info = await api.dataUse(choice.dir, choice.accounts === null);
    useStore.setState({ data: info });
    st.showToast(st.t("set.dataDone", { dir: info.dir }));
  } catch (e) {
    st.showToast(message(e), "error");
  }
}

/** Welcome screen: pick a synced or carried-over data folder and use it. */
export async function openDataFolder() {
  try {
    const choice = await api.dataChoose();
    if (choice && !choice.same) await applyFolder(choice);
  } catch (e) {
    useStore.getState().showToast(message(e), "error");
  }
}

function MasterForm({ onDone }: { onDone: () => void }) {
  const t = useT();
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const save = async () => {
    if ([...first].length < MASTER_MIN) return setError(t("set.masterShort"));
    if (first !== second) return setError(t("set.masterMismatch"));
    setBusy(true);
    setError(null);
    try {
      useStore.setState({ data: await api.masterSet(first) });
      useStore.getState().showToast(t("set.masterSaved"));
      onDone();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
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
      <input
        className="input"
        type="password"
        autoFocus
        autoComplete="new-password"
        placeholder={t("set.masterNew")}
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
      <div className="dim">{t("set.masterWarn")}</div>
      <div className="data-btns">
        <button className="btn brand sm" type="submit" disabled={busy}>
          {busy && <Loader2 size={13} className="spin" />}
          {t("set.masterSave")}
        </button>
        <button className="btn outline sm" type="button" onClick={onDone}>
          {t("set.cancel")}
        </button>
      </div>
    </form>
  );
}

/** Settings: where the data folder is, and the master password. */
export function DataSection() {
  const t = useT();
  const data = useStore((s) => s.data);
  const [choice, setChoice] = useState<DataChoice | null>(null);
  const [busy, setBusy] = useState(false);
  const [masterForm, setMasterForm] = useState(false);

  useEffect(() => {
    if (!data) void api.dataInfo().then((info) => useStore.setState({ data: info }));
  }, [data]);

  if (!data) return null;

  const change = async () => {
    try {
      const c = await api.dataChoose();
      if (c && !c.same) setChoice(c);
    } catch (e) {
      useStore.getState().showToast(message(e), "error");
    }
  };

  const confirm = async () => {
    if (!choice) return;
    setBusy(true);
    await applyFolder(choice);
    setBusy(false);
    setChoice(null);
  };

  const status = { none: t("set.masterNone"), set: t("set.masterOn"), locked: t("set.masterLocked") }[data.master];

  return (
    <>
      <div className="grid">
        <label className="k">{t("set.dataDir")}</label>
        <div className="data-dir">
          <span className="path" title={data.dir}>
            {data.dir}
          </span>
          {data.isDefault && <span className="dim">({t("set.dataDefault")})</span>}
        </div>
        <span />
        <div className="data-btns">
          <button className="btn outline sm" onClick={() => void api.dataOpen()}>
            {t("set.dataOpen")}
          </button>
          <button className="btn outline sm" onClick={() => void change()}>
            {t("set.dataChange")}
          </button>
          <button className="btn outline sm" onClick={() => useStore.getState().openDialog("transfer")}>
            {t("set.transfer")}
          </button>
        </div>
        {choice && (
          <>
            <span />
            <div className="data-box">
              <div>
                {choice.accounts === null
                  ? t("set.dataMove", { dir: choice.dir })
                  : t("set.dataSwitch", { dir: choice.dir, n: choice.accounts })}
              </div>
              {choice.accounts === null && data.master === "none" && (
                <div className="dim">{t("set.dataMoveNoMaster")}</div>
              )}
              <div className="data-btns">
                <button className="btn brand sm" disabled={busy} onClick={() => void confirm()}>
                  {busy && <Loader2 size={13} className="spin" />}
                  {choice.accounts === null ? t("set.dataMoveBtn") : t("set.dataSwitchBtn")}
                </button>
                <button className="btn outline sm" onClick={() => setChoice(null)}>
                  {t("set.cancel")}
                </button>
              </div>
            </div>
          </>
        )}
        <label className="k">{t("set.mailDir")}</label>
        <div className="data-dir">
          <span className="path" title={data.mailDir}>
            {data.mailDir}
          </span>
          <span className="dim">({fileSize(data.mailSize)})</span>
        </div>
        {data.mailLocal && (
          <>
            <span />
            <div className="hint warn" style={{ margin: 0 }}>
              {data.mailBusyBy ? t("set.mailBusy", { name: data.mailBusyBy }) : t("set.mailNoAccess")}
            </div>
          </>
        )}
        <span />
        <div className="hint" style={{ margin: 0 }}>
          {t("set.dataHint")}
        </div>

        <label className="k">{t("set.master")}</label>
        <div className="data-btns">
          <span className={`master ${data.master}`}>
            {data.master !== "none" && <Lock size={13} />}
            {status}
          </span>
          {!masterForm && (
            <button
              className="btn outline sm"
              onClick={() =>
                data.master === "locked" ? useStore.getState().openDialog("unlock") : setMasterForm(true)
              }
            >
              {{ none: t("set.masterSet"), set: t("set.masterChange"), locked: t("set.masterEnter") }[data.master]}
            </button>
          )}
        </div>
        {masterForm && (
          <>
            <span />
            <MasterForm onDone={() => setMasterForm(false)} />
          </>
        )}
        <span />
        <div className="hint" style={{ margin: 0 }}>
          {data.master === "none" ? t("set.masterHintNone") : t("set.masterHintOn")}
        </div>
      </div>
    </>
  );
}

/** Asks for the master password when this computer does not know it yet. */
export function UnlockDialog() {
  const t = useT();
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [forgot, setForgot] = useState(false);
  const close = () => useStore.getState().openDialog(null);

  const unlock = async () => {
    setBusy(true);
    setError(null);
    try {
      if (await api.masterUnlock(password)) close();
      else setError(t("unlock.wrong"));
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const reset = async () => {
    try {
      useStore.setState({ data: await api.masterReset() });
      close();
    } catch (e) {
      setError(message(e));
    }
  };

  return (
    <div className="overlay">
      <div className="dialog small" style={{ width: 440 }}>
        <div className="dialog-head">
          <h3 style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Lock size={16} />
            {t("unlock.title")}
          </h3>
          <button className="btn icon" onClick={close}>
            <X size={17} />
          </button>
        </div>
        <form
          className="form data-unlock"
          onSubmit={(e) => {
            e.preventDefault();
            if (password) void unlock();
          }}
        >
          <p>{t("unlock.text")}</p>
          <input
            className="input"
            type="password"
            autoFocus
            autoComplete="current-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
          {error && <div className="hint err">{error}</div>}
          <div className="data-btns" style={{ justifyContent: "space-between" }}>
            <span className="link" onClick={() => setForgot(!forgot)}>
              {t("unlock.forgot")}
            </span>
            <div className="data-btns">
              <button className="btn outline" type="button" onClick={close}>
                {t("unlock.later")}
              </button>
              <button className="btn brand" type="submit" disabled={busy || !password}>
                {busy && <Loader2 size={14} className="spin" />}
                {t("unlock.open")}
              </button>
            </div>
          </div>
          {forgot && (
            <div className="hint">
              {t("unlock.resetText")}
              <div className="data-btns" style={{ marginTop: 8 }}>
                <button className="btn danger sm" type="button" onClick={() => void reset()}>
                  {t("unlock.reset")}
                </button>
              </div>
            </div>
          )}
        </form>
      </div>
    </div>
  );
}
