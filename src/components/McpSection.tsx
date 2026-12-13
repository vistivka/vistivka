import { useEffect, useState } from "react";
import { Copy, Eye, EyeOff, RefreshCw } from "lucide-react";
import type { Key } from "../i18n";
import { localeOf } from "../i18n";
import { api, on } from "../lib/api";
import { shortTime } from "../lib/format";
import { mcpDetail, useStore, useT } from "../lib/store";
import { MCP_ALL, MCP_ASKABLE, MCP_ORGANIZE, MCP_READ, MCP_SEND } from "../lib/types";
import type { McpCall, McpClient, McpGrant, McpSettings, McpStatus, Scope } from "../lib/types";
import { ScopeTree } from "./Notifications";

type Client = "desktop" | "code" | "cursor" | "other";
const CLIENTS: { key: Client; label: string | Key }[] = [
  { key: "desktop", label: "Claude Desktop" },
  { key: "code", label: "Claude Code" },
  { key: "cursor", label: "Cursor" },
  { key: "other", label: "mcp.client.other" },
];

/** Settings → MCP server: AI programs reach the mail through Vistivka over MCP. */
export function McpSection() {
  const t = useT();
  const mcp = useStore((s) => s.settings.mcp);
  const accounts = useStore((s) => s.accounts);
  const folders = useStore((s) => s.folders);
  const lang = useStore((s) => s.lang);
  const set = (patch: Partial<McpSettings>) =>
    void useStore.getState().updateSettings({ mcp: { ...useStore.getState().settings.mcp, ...patch } });
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [calls, setCalls] = useState<McpCall[]>([]);
  const [token, setToken] = useState("");
  const [show, setShow] = useState(false);
  const [client, setClient] = useState<Client>("desktop");
  const [renew, setRenew] = useState(false);
  const [port, setPort] = useState(String(mcp.port));
  const [copied, setCopied] = useState<string | null>(null);
  const [grants, setGrants] = useState<McpGrant[]>([]);
  const [programs, setPrograms] = useState<McpClient[]>([]);
  const [defaultDir, setDefaultDir] = useState("");
  const [perHour, setPerHour] = useState(String(mcp.perHour));
  const [sendPerHour, setSendPerHour] = useState(String(mcp.sendPerHour));

  useEffect(() => {
    void api.mcpStatus().then(setStatus);
    void api.mcpActivity().then(setCalls);
    void api.mcpGrants().then(setGrants);
    void api.mcpClients().then(setPrograms);
    void api.mcpSaveDir(false).then((d) => setDefaultDir(d ?? ""));
    const offs = [
      on<McpStatus>("mcp-status", setStatus),
      on<McpCall>("mcp-activity", (c) => setCalls((l) => [c, ...l].slice(0, 50))),
      on("mcp-grants", () => void api.mcpGrants().then(setGrants)),
    ];
    return () => offs.forEach((p) => void p.then((off) => off()));
  }, []);
  useEffect(() => setPerHour(String(mcp.perHour)), [mcp.perHour]);
  useEffect(() => setSendPerHour(String(mcp.sendPerHour)), [mcp.sendPerHour]);
  useEffect(() => {
    if (mcp.enabled) void api.mcpToken(false).then(setToken, () => setToken(""));
  }, [mcp.enabled]);
  useEffect(() => setPort(String(mcp.port)), [mcp.port]);

  const toast = (e: unknown) => useStore.getState().showToast(e instanceof Error ? e.message : String(e), "error");
  const copy = (what: string, text: string) =>
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(what);
      window.setTimeout(() => setCopied((c) => (c === what ? null : c)), 1500);
    }, toast);
  const savePort = () => {
    const n = Number(port);
    if (Number.isInteger(n) && n >= 1024 && n <= 65535) {
      if (n !== mcp.port) set({ port: n });
    } else setPort(String(mcp.port));
  };
  const newKey = async () => {
    try {
      setToken(await api.mcpToken(true));
      setRenew(false);
      // Programs set up with one click got the new key.
      setPrograms(await api.mcpClients());
    } catch (e) {
      toast(e);
    }
  };
  const saveLimit = (text: string, key: "perHour" | "sendPerHour") => {
    const n = Math.min(10000, Number(text || 0));
    if (Number.isInteger(n) && n !== mcp[key]) set(key === "perHour" ? { perHour: n } : { sendPerHour: n });
    else if (key === "perHour") setPerHour(String(mcp.perHour));
    else setSendPerHour(String(mcp.sendPerHour));
  };
  const connectProgram = async (key: string, on: boolean) => {
    try {
      setPrograms(await api.mcpClientConnect(key, on));
    } catch (e) {
      toast(e);
    }
  };
  const pickDir = async () => {
    try {
      const d = await api.mcpSaveDir(true);
      if (d) set({ saveDir: d });
    } catch (e) {
      toast(e);
    }
  };
  /** Choosing folders starts from every folder of the mailboxes it sees now. */
  const allFolders = (): Scope => {
    const scope: Scope = {};
    for (const a of accounts) {
      if (mcp.accounts && !mcp.accounts.includes(a.id)) continue;
      const paths = folders.filter((f) => f.accountId === a.id).map((f) => f.path);
      if (paths.length) scope[a.id] = paths;
    }
    return scope;
  };
  const boxes = mcp.folders ? "folders" : mcp.accounts ? "some" : "all";

  const url = `http://127.0.0.1:${mcp.port}/mcp`;
  const snippet = (key: string) => {
    const exe = status?.exe || "vistivka";
    switch (client) {
      case "desktop":
        return JSON.stringify(
          {
            mcpServers: {
              vistivka: { command: exe, args: ["--mcp", "--port", String(mcp.port)], env: { VISTIVKA_MCP_TOKEN: key } },
            },
          },
          null,
          2,
        );
      case "code":
        return mcp.oauth
          ? `claude mcp add --transport http --scope user vistivka ${url}`
          : `claude mcp add --transport http --scope user vistivka ${url} --header "Authorization: Bearer ${key}"`;
      case "cursor":
        return JSON.stringify(
          { mcpServers: { vistivka: { url, headers: { Authorization: `Bearer ${key}` } } } },
          null,
          2,
        );
      default:
        return [
          `URL (Streamable HTTP): ${url}`,
          `Authorization: Bearer ${key}`,
          "",
          `stdio: "${exe}" --mcp --port ${mcp.port}`,
          `VISTIVKA_MCP_TOKEN=${key}`,
        ].join("\n");
    }
  };
  const masked = token ? `${token.slice(0, 4)}${"•".repeat(16)}` : "…";

  const state = !mcp.enabled ? null : status?.error === "port-busy" ? (
    <span className="mcp-state err">{t("mcp.portBusy", { port: mcp.port })}</span>
  ) : status?.error === "locked" ? (
    <span className="mcp-state err">{t("mcp.locked")}</span>
  ) : status?.error ? (
    <span className="mcp-state err">{status.error}</span>
  ) : status?.running ? (
    <span className="mcp-state ok">
      <span className="dot" />
      {t("mcp.running")} <span className="mono">{url}</span>
    </span>
  ) : (
    <span className="mcp-state">…</span>
  );

  const errorText = (e: string) =>
    e.startsWith("The user declined")
      ? t("mcp.declined")
      : e.startsWith("The user did not answer")
        ? t("mcp.noAnswer")
        : e;
  const time = (ms: number) => new Date(ms).toLocaleTimeString(localeOf(lang), { hour: "2-digit", minute: "2-digit" });

  return (
    <div className="grid">
      <span />
      <label className="check">
        <input type="checkbox" checked={mcp.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        {t("mcp.enable")}
      </label>
      <span />
      <div className="dim" style={{ fontSize: 12.5 }}>
        {t("mcp.intro")}
      </div>
      {mcp.enabled && (
        <>
          <label className="k">{t("mcp.status")}</label>
          <div>{state}</div>
          <label className="k">{t("mcp.port")}</label>
          <div>
            <input
              className="input"
              style={{ width: 90 }}
              inputMode="numeric"
              value={port}
              onChange={(e) => setPort(e.target.value.replace(/\D/g, "").slice(0, 5))}
              onBlur={savePort}
              onKeyDown={(e) => e.key === "Enter" && savePort()}
            />
          </div>

          <div className="section">{t("mcp.secAccess")}</div>
          <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
            {t("mcp.functions")}
          </label>
          <McpFunctions mcp={mcp} set={set} />

          <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
            {t("mcp.mailboxes")}
          </label>
          <div className="mcp-options">
            <label className="check">
              <input
                type="radio"
                name="mcp-boxes"
                checked={boxes === "all"}
                onChange={() => set({ accounts: null, folders: null })}
              />
              {t("mcp.allBoxes")}
            </label>
            <label className="check">
              <input
                type="radio"
                name="mcp-boxes"
                checked={boxes === "some"}
                onChange={() => set({ accounts: accounts.map((a) => a.id), folders: null })}
              />
              {t("mcp.someBoxes")}
            </label>
            {boxes === "some" &&
              accounts.map((a) => (
                <label key={a.id} className="check" style={{ paddingLeft: 23 }}>
                  <input
                    type="checkbox"
                    checked={mcp.accounts!.includes(a.id)}
                    onChange={(e) =>
                      set({
                        accounts: e.target.checked
                          ? accounts.map((x) => x.id).filter((id) => id === a.id || mcp.accounts!.includes(id))
                          : mcp.accounts!.filter((id) => id !== a.id),
                      })
                    }
                  />
                  {a.name}
                  {a.name !== a.email && <span className="dim">{a.email}</span>}
                </label>
              ))}
            <label className="check">
              <input
                type="radio"
                name="mcp-boxes"
                checked={boxes === "folders"}
                onChange={() => set({ folders: allFolders() })}
              />
              {t("mcp.someFolders")}
            </label>
            {mcp.folders && (
              <div style={{ paddingLeft: 23 }}>
                <ScopeTree
                  scope={mcp.folders}
                  onChange={(scope) => set({ folders: scope })}
                  emptyText={t("mcp.foldersEmpty")}
                />
              </div>
            )}
          </div>

          <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
            {t("mcp.limits")}
          </label>
          <div className="mcp-options">
            <label className="mcp-limit">
              <input
                className="input"
                inputMode="numeric"
                value={perHour}
                onChange={(e) => setPerHour(e.target.value.replace(/\D/g, "").slice(0, 5))}
                onBlur={() => saveLimit(perHour, "perHour")}
                onKeyDown={(e) => e.key === "Enter" && saveLimit(perHour, "perHour")}
              />
              {t("mcp.perHour")}
            </label>
            {mcp.tools.includes("send_message") && (
              <label className="mcp-limit">
                <input
                  className="input"
                  inputMode="numeric"
                  value={sendPerHour}
                  onChange={(e) => setSendPerHour(e.target.value.replace(/\D/g, "").slice(0, 5))}
                  onBlur={() => saveLimit(sendPerHour, "sendPerHour")}
                  onKeyDown={(e) => e.key === "Enter" && saveLimit(sendPerHour, "sendPerHour")}
                />
                {t("mcp.sendPerHour")}
              </label>
            )}
            <div className="dim small-note">{t("mcp.noLimit")}</div>
          </div>

          {mcp.tools.includes("save_attachment") && (
            <>
              <label className="k">{t("mcp.saveDir")}</label>
              <div className="mcp-key">
                <input
                  className="input mono"
                  readOnly
                  value={mcp.saveDir || defaultDir}
                  title={mcp.saveDir || defaultDir}
                />
                <button className="btn outline" onClick={() => void pickDir()}>
                  {t("mcp.choose")}
                </button>
                {mcp.saveDir && (
                  <button className="btn outline" onClick={() => set({ saveDir: "" })}>
                    {t("mcp.default")}
                  </button>
                )}
              </div>
            </>
          )}

          <div className="section">{t("mcp.secPrograms")}</div>
          <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
            {t("mcp.programs")}
          </label>
          <div className="mcp-options">
            {programs.map((p) => (
              <div key={p.key} className="mcp-program" title={p.path}>
                <span className="name">{p.name}</span>
                <span className={`dim ${p.connected ? "on" : ""}`}>
                  {t(!p.installed ? "mcp.notInstalled" : p.connected ? "mcp.connected" : "mcp.notConnected")}
                </span>
                <span style={{ flex: 1 }} />
                {p.installed && (
                  <button
                    className="btn outline"
                    disabled={!token}
                    onClick={() => void connectProgram(p.key, !p.connected)}
                  >
                    {t(p.connected ? "mcp.doDisconnect" : "mcp.doConnect")}
                  </button>
                )}
              </div>
            ))}
            {programs.some((p) => p.installed) && <div className="dim small-note">{t("mcp.restartHint")}</div>}
          </div>

          <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
            {t("mcp.signIn")}
          </label>
          <div className="mcp-options">
            <label className="check">
              <input type="checkbox" checked={mcp.oauth} onChange={(e) => set({ oauth: e.target.checked })} />
              {t("mcp.oauth")}
            </label>
            {mcp.oauth && (
              <div className="mcp-grants">
                {grants.length === 0 && <span className="dim small-note">{t("mcp.grantsNone")}</span>}
                {grants.map((g) => (
                  <div key={g.id} className="mcp-program">
                    <span className="name">{g.name}</span>
                    <span className="dim">{t("mcp.grantUsed", { date: shortTime(g.used || g.created, lang) })}</span>
                    <span style={{ flex: 1 }} />
                    <button className="btn outline" onClick={() => void api.mcpRevoke(g.id).then(setGrants, toast)}>
                      {t("mcp.revoke")}
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          <label className="k">{t("mcp.key")}</label>
          <div className="mcp-key">
            <input className="input mono" readOnly value={show ? token : masked} onFocus={(e) => e.target.select()} />
            <button className="btn icon" title={t(show ? "mcp.hide" : "mcp.show")} onClick={() => setShow(!show)}>
              {show ? <EyeOff size={15} /> : <Eye size={15} />}
            </button>
            <button className="btn icon" title={t("mcp.copy")} disabled={!token} onClick={() => copy("key", token)}>
              <Copy size={15} />
            </button>
            <button className="btn outline" onClick={() => setRenew(true)}>
              <RefreshCw size={14} />
              {t("mcp.renew")}
            </button>
          </div>
          {copied === "key" && (
            <>
              <span />
              <div className="dim small-note">{t("mcp.copied")}</div>
            </>
          )}
          {renew && (
            <>
              <span />
              <div className="notice">
                <span style={{ flex: 1 }}>{t("mcp.renewConfirm")}</span>
                <span className="link" onClick={() => void newKey()}>
                  {t("mcp.renewYes")}
                </span>
                <span className="link" onClick={() => setRenew(false)}>
                  {t("set.cancel")}
                </span>
              </div>
            </>
          )}

          <label className="k" style={{ alignSelf: "start", paddingTop: 6 }}>
            {t("mcp.connect")}
          </label>
          <div style={{ minWidth: 0 }}>
            <div className="seg">
              {CLIENTS.map((c) => (
                <button
                  key={c.key}
                  className={`btn ${client === c.key ? "active" : ""}`}
                  onClick={() => setClient(c.key)}
                >
                  {c.label.includes(".") ? t(c.label as Key) : c.label}
                </button>
              ))}
            </div>
            <div className="dim small-note">
              {t(client === "code" && mcp.oauth ? "mcp.hint.codeOauth" : (`mcp.hint.${client}` as Key))}
            </div>
            <div className="mcp-code">
              <pre className="raw">{snippet(show ? token : masked)}</pre>
              <button className="btn outline" disabled={!token} onClick={() => copy("snippet", snippet(token))}>
                <Copy size={14} />
                {copied === "snippet" ? t("mcp.copied") : t("mcp.copy")}
              </button>
            </div>
          </div>

          <div className="section">{t("mcp.recent")}</div>
          <span />
          <div className="mcp-log">
            {calls.length === 0 && <span className="dim">{t("mcp.none")}</span>}
            {calls.slice(0, 8).map((c, i) => (
              <div key={`${c.at}-${i}`} className={c.error ? "err" : ""} title={c.error ?? c.detail}>
                <span className="dim">{time(c.at)}</span> {c.client} · {t(`mcp.tool.${c.tool}` as Key)}
                {c.count != null && <span className="dim"> ({c.count})</span>}
                {c.detail && <span className="dim"> — {mcpDetail(c, t)}</span>}
                {c.error && <span> — {errorText(c.error)}</span>}
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

const GROUPS: { label: Key; tools: string[] }[] = [
  { label: "mcp.groupRead", tools: MCP_READ },
  { label: "mcp.groupChange", tools: MCP_ORGANIZE },
  { label: "mcp.groupSend", tools: MCP_SEND },
];
const PRESETS: { label: Key; tools: string[] }[] = [
  { label: "mcp.presetRead", tools: MCP_READ },
  { label: "mcp.presetOrganize", tools: [...MCP_READ, ...MCP_ORGANIZE] },
  { label: "mcp.presetAll", tools: MCP_ALL },
];

/** A box for each thing AI programs may do, and for the changes, whether to ask first. */
function McpFunctions({ mcp, set }: { mcp: McpSettings; set: (patch: Partial<McpSettings>) => void }) {
  const t = useT();
  const same = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x));
  const toggle = (list: string[], tool: string, on: boolean) =>
    MCP_ALL.filter((x) => (x === tool ? on : list.includes(x)));
  return (
    <div className="mcp-funcs">
      <div className="seg">
        {PRESETS.map((p) => (
          <button
            key={p.label}
            className={`btn ${same(mcp.tools, p.tools) ? "active" : ""}`}
            onClick={() => set({ tools: p.tools })}
          >
            {t(p.label)}
          </button>
        ))}
      </div>
      <div className="mcp-table">
        {GROUPS.map((g) => (
          <div key={g.label} className="mcp-group">
            <div className="mcp-th">
              <span>{t(g.label)}</span>
              {g.tools.some((x) => MCP_ASKABLE.includes(x)) && <span>{t("mcp.askCol")}</span>}
            </div>
            {g.tools.map((tool) => {
              const on = mcp.tools.includes(tool);
              return (
                <div key={tool} className="mcp-tr">
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={on}
                      onChange={(e) => set({ tools: toggle(mcp.tools, tool, e.target.checked) })}
                    />
                    {t(`mcp.f.${tool}` as Key)}
                  </label>
                  {MCP_ASKABLE.includes(tool) && (
                    <input
                      type="checkbox"
                      className="mcp-ask-box"
                      title={t("mcp.askCol")}
                      disabled={!on}
                      checked={on && mcp.ask.includes(tool)}
                      onChange={(e) => set({ ask: toggle(mcp.ask, tool, e.target.checked) })}
                    />
                  )}
                </div>
              );
            })}
          </div>
        ))}
      </div>
      {mcp.tools.includes("send_message") && !mcp.ask.includes("send_message") && (
        <div className="small-note mcp-warn">{t("mcp.sendNoAsk")}</div>
      )}
      <div className="dim small-note">{t("mcp.askHint")}</div>
      <div className="dim small-note">{t("mcp.reconnectHint")}</div>
    </div>
  );
}
