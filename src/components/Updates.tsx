import { useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { api, on } from "../lib/api";
import { fullDate } from "../lib/format";
import { useStore, useT } from "../lib/store";
import { RELEASES, SITE } from "../lib/links";
import type { Settings, UpdateInfo, UpdateSource } from "../lib/types";

type Check = "idle" | "checking" | "latest" | "found" | "error";

/** Settings → Updates: the version, a check, how often to look, ask or install by itself. */
export function UpdatesSection() {
  const t = useT();
  const lang = useStore((s) => s.lang);
  const settings = useStore((s) => s.settings);
  const updateSettings = useStore((s) => s.updateSettings);
  const found = useStore((s) => s.update);
  const [source, setSource] = useState<UpdateSource | null>(null);
  const [check, setCheck] = useState<Check>(found ? "found" : "idle");
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<[number, number | null] | null>(null);

  const refresh = () => void api.updateSource().then(setSource);
  useEffect(() => {
    refresh();
    const offs = [on<[number, number | null]>("update-progress", setProgress), on("update-ready", refresh)];
    return () => offs.forEach((p) => void p.then((off) => off()));
  }, []);

  const errorText = (e: string) =>
    e === "bad-url"
      ? t("upd.badUrl")
      : e === "https-only"
        ? t("upd.httpsOnly")
        : /signature/i.test(e)
          ? t("upd.badSignature")
          : t("upd.failed", { error: e });

  const runCheck = async () => {
    setCheck("checking");
    setError("");
    try {
      const u = await api.updateCheck();
      useStore.setState({ update: u });
      setCheck(u ? "found" : "latest");
    } catch (e) {
      setError(errorText(String(e instanceof Error ? e.message : e)));
      setCheck("error");
    }
    refresh();
  };
  const install = async () => {
    setProgress([0, null]);
    setError("");
    try {
      await api.updateInstall();
    } catch (e) {
      setProgress(null);
      setError(errorText(String(e instanceof Error ? e.message : e)));
    }
  };
  const percent = progress && progress[1] ? Math.min(100, Math.round((progress[0] / progress[1]) * 100)) : null;
  const waiting = settings.updateInstall === "auto" && found != null && source?.ready === found.version;

  const offer = (u: UpdateInfo) => (
    <div className="upd-offer">
      <div>
        <b>{t("upd.available", { version: u.version })}</b>
        {u.date != null && <span className="dim"> · {fullDate(u.date, lang)}</span>}
      </div>
      {u.notes && <pre className="upd-notes">{u.notes}</pre>}
      {progress ? (
        <div className="upd-progress">
          <div className="bar">
            <div style={{ width: `${percent ?? 5}%` }} />
          </div>
          <span className="dim">{percent != null ? t("upd.downloading", { p: percent }) : t("upd.starting")}</span>
        </div>
      ) : (
        <div className="data-btns">
          <button className={`btn ${waiting ? "outline" : "brand"}`} onClick={() => void install()}>
            <Download size={14} />
            {t(waiting ? "upd.installNow" : "upd.install")}
          </button>
          <span className="dim small-note">{t(waiting ? "upd.waiting" : "upd.installHint")}</span>
        </div>
      )}
    </div>
  );

  const link = (url: string, text: string) => (
    <span className="link" onClick={() => void api.openExternal(url)}>
      {text}
    </span>
  );

  return (
    <div className="grid">
      <label className="k">{t("upd.version")}</label>
      <div className="data-btns" style={{ marginTop: 0 }}>
        <span className="mono">{source?.current ?? "…"}</span>
        <button className="btn outline" disabled={check === "checking" || !!progress} onClick={() => void runCheck()}>
          <RefreshCw size={14} className={check === "checking" ? "spin" : ""} />
          {t(check === "checking" ? "upd.checking" : "upd.check")}
        </button>
        {check === "latest" && <span className="dim">{t("upd.latest")}</span>}
      </div>
      {source?.checked != null && (
        <>
          <span />
          <div className="dim small-note" style={{ marginTop: -4 }}>
            {t("upd.lastCheck", { date: fullDate(source.checked, lang) })}
          </div>
        </>
      )}
      {found && (check === "found" || progress || waiting) && (
        <>
          <span />
          {offer(found)}
        </>
      )}
      {error && (
        <>
          <span />
          <div className="small-note err-text">{error}</div>
        </>
      )}

      <label className="k">{t("upd.checkLabel")}</label>
      <div>
        <select
          className="select"
          value={settings.updateCheck}
          onChange={(e) => void updateSettings({ updateCheck: e.target.value as Settings["updateCheck"] })}
        >
          <option value="daily">{t("upd.daily")}</option>
          <option value="weekly">{t("upd.weekly")}</option>
          <option value="never">{t("upd.never")}</option>
        </select>
      </div>

      <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
        {t("upd.installLabel")}
      </label>
      <div className="mcp-options">
        <label className="check">
          <input
            type="radio"
            name="upd-install"
            checked={settings.updateInstall === "ask"}
            onChange={() => void updateSettings({ updateInstall: "ask" })}
          />
          {t("upd.ask")}
        </label>
        <label className="check">
          <input
            type="radio"
            name="upd-install"
            checked={settings.updateInstall === "auto"}
            onChange={() => void updateSettings({ updateInstall: "auto" })}
          />
          {t("upd.autoInstall")}
        </label>
        <div className="dim small-note">
          {t(
            settings.updateCheck === "never"
              ? "upd.neverHint"
              : settings.updateInstall === "auto"
                ? "upd.autoHint"
                : "upd.askHint",
          )}
        </div>
      </div>

      <label className="k">{t("upd.where")}</label>
      <div>
        {link(RELEASES, "github.com/vistivka/vistivka")} · {link(SITE, "vistivka.github.io")}
      </div>
    </div>
  );
}
