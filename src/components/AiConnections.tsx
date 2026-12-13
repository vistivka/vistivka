import { useEffect, useRef, useState } from "react";
import { GripVertical, Loader2, Plus, RefreshCw, Save, Trash2 } from "lucide-react";
import type { Key } from "../i18n";
import { api } from "../lib/api";
import { useReorder } from "../lib/reorder";
import { useStore, useT } from "../lib/store";
import type { AiApi, AiConnection, AiModel, RelayStatus } from "../lib/types";
import { failed, inboxes, ScopeTree, StatusLine } from "./Notifications";

type Preset = "anthropic" | "openai" | "openrouter" | "ollama" | "custom";
/** Each service: its API, address, default model and the name a new connection gets ("" : the label). */
const PRESETS: Record<Preset, { api: AiApi; url: string; model: string; models: string[]; name: string }> = {
  anthropic: {
    api: "anthropic",
    url: "https://api.anthropic.com",
    model: "claude-opus-5-5",
    models: ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-fable-5-2"],
    name: "Claude",
  },
  openai: { api: "openai", url: "https://api.openai.com/v1", model: "", models: [], name: "ChatGPT" },
  openrouter: { api: "openai", url: "https://openrouter.ai/api/v1", model: "", models: [], name: "OpenRouter" },
  ollama: { api: "openai", url: "http://localhost:11434/v1", model: "", models: [], name: "Ollama" },
  custom: { api: "openai", url: "", model: "", models: [], name: "" },
};

function presetOf(c: AiConnection): Preset {
  const url = c.url.trim().replace(/\/+$/, "");
  for (const p of ["anthropic", "openai", "openrouter", "ollama"] as Preset[]) {
    if (PRESETS[p].api === c.api && PRESETS[p].url === url) return p;
  }
  return c.api === "anthropic" ? "anthropic" : "custom";
}

function newId(): string {
  return typeof crypto.randomUUID === "function" ? crypto.randomUUID() : Math.random().toString(36).slice(2);
}

const aiKey = (id: string) => `ai:${id}`;
/** A found list belongs to this connection at this address. */
const listKey = (a: AiConnection) => `${a.id}|${a.api}|${a.url.trim()}`;
/** The list's last entry: a model of one's own, typed in. */
const OWN = "__own__";
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
/** The backend's "… is not set" for the form's own fields, in the user's language. */
const formError = (e: unknown, t: ReturnType<typeof useT>) => {
  const m = message(e);
  return m === "API key is not set" ? t("aic.needKey") : m === "address is not set" ? t("aic.needUrl") : m;
};

/** Where a connection is picked to go first: channels, rules, summaries. */
function usePicks(id: string): string[] {
  const t = useT();
  const st = useStore((s) => s.settings);
  return [
    ...st.channels.filter((c) => c.ai === id).map((c) => c.name),
    ...st.aiRules.filter((r) => r.enabled && r.ai === id).map((r) => `«${r.name}»`),
    ...st.digests.filter((d) => d.enabled && d.ai === id).map((d) => `«${d.name || t("digest.unnamed")}»`),
  ];
}

type Note = { kind: "ok" | "err" | "busy"; text: string } | null;

/** Settings → AI connections: the services Vistivka's own AI features talk to. */
export function AiConnectionsSection({ go }: { go: (section: "aiAccess") => void }) {
  const t = useT();
  const ais = useStore((st) => st.settings.ai);
  const { updateSettings } = useStore.getState();
  const [sel, setSel] = useState<string | null>(ais[0]?.id ?? null);
  const [draft, setDraft] = useState<AiConnection | null>(ais[0] ? structuredClone(ais[0]) : null);
  const [secret, setSecret] = useState("");
  const [known, setKnown] = useState<Set<string>>(new Set());
  const [status, setStatus] = useState<Record<string, RelayStatus>>({});
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [note, setNote] = useState<Note>(null);
  const [models, setModels] = useState<{ key: string; list: AiModel[] } | null>(null);
  const [own, setOwn] = useState(false);
  const [modelsBusy, setModelsBusy] = useState(false);
  const [modelsErr, setModelsErr] = useState("");
  const picks = usePicks(draft?.id ?? "");
  const list = useRef<HTMLDivElement>(null);
  const reorder = useReorder(
    ais.map((a) => a.id),
    (ids) => {
      const byId = new Map(useStore.getState().settings.ai.map((a) => [a.id, a]));
      void updateSettings({ ai: ids.flatMap((id) => byId.get(id) ?? []) });
    },
    list,
  );

  const saved = draft ? ais.find((a) => a.id === draft.id) : undefined;
  const place = draft ? ais.findIndex((a) => a.id === draft.id) : -1;
  const dirty = draft != null && (secret.trim() !== "" || JSON.stringify(draft) !== JSON.stringify(saved));

  const refreshKnown = () =>
    void api.secretsKnown(useStore.getState().settings.ai.map((a) => aiKey(a.id))).then((k) => setKnown(new Set(k)));
  const refreshStatus = () => void api.relayStatus().then(setStatus);
  useEffect(() => {
    refreshKnown();
    refreshStatus();
    const iv = window.setInterval(refreshStatus, 5000);
    return () => window.clearInterval(iv);
  }, []);

  /** Write the draft (and a newly typed key) in its place in the list. */
  const saveDraft = async (d: AiConnection, typed: string) => {
    const s = useStore.getState().settings;
    await updateSettings({ ai: s.ai.map((a) => (a.id === d.id ? d : a)) });
    if (typed.trim()) {
      try {
        await api.secretSet(aiKey(d.id), typed.trim());
      } catch (e) {
        useStore.getState().showToast(message(e), "error");
      }
    }
  };
  // Another section or closing the window keeps what was typed.
  const latest = useRef({ draft, secret, dirty });
  latest.current = { draft, secret, dirty };
  useEffect(
    () => () => {
      const l = latest.current;
      if (l.dirty && l.draft) void saveDraft(l.draft, l.secret);
    },
    [],
  );

  const save = async () => {
    if (!draft) return;
    await saveDraft(draft, secret);
    setSecret("");
    refreshKnown();
  };

  const pick = async (id: string | null) => {
    if (dirty) await save();
    const item = useStore.getState().settings.ai.find((a) => a.id === id);
    setSel(item?.id ?? null);
    setDraft(item ? structuredClone(item) : null);
    setSecret("");
    setConfirmDelete(false);
    setNote(null);
    setOwn(false);
    setModelsErr("");
  };

  const add = async () => {
    if (dirty) await save();
    const p = PRESETS.anthropic;
    const conn: AiConnection = { id: newId(), name: p.name, api: p.api, url: p.url, model: p.model };
    const s = useStore.getState().settings;
    // The first connection may read the inboxes on its own, as before; later ones change nothing.
    const first = !s.ai.length && !Object.keys(s.aiScope).length;
    await updateSettings({ ai: [...s.ai, conn], ...(first ? { aiScope: inboxes() } : {}) });
    await pick(conn.id);
  };

  const remove = async () => {
    if (!draft) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    const s = useStore.getState().settings;
    // What picked it goes on with the rest, in their order.
    const left = s.ai.filter((a) => a.id !== draft.id);
    await updateSettings({
      ai: left,
      channels: s.channels.map((c) => (c.ai === draft.id ? { ...c, ai: left.length ? "*" : "" } : c)),
      aiRules: s.aiRules.map((r) => (r.ai === draft.id ? { ...r, ai: "" } : r)),
      digests: s.digests.map((d) => (d.ai === draft.id ? { ...d, ai: "" } : d)),
    });
    setDraft(null);
    const next = useStore.getState().settings.ai[0] ?? null;
    setSel(next?.id ?? null);
    setDraft(next ? structuredClone(next) : null);
    setSecret("");
    setConfirmDelete(false);
    setNote(null);
  };

  const test = async () => {
    if (!draft) return;
    setNote({ kind: "busy", text: "" });
    try {
      const answer = await api.aiTest(draft, secret.trim() || null);
      setNote({ kind: "ok", text: t("aic.testOk", { answer: answer.trim() }) });
    } catch (e) {
      setNote({ kind: "err", text: formError(e, t) });
    }
    refreshStatus();
  };

  /** Ask the service which models the address and key give; an empty model takes the first. */
  const findModels = async (a: AiConnection) => {
    setModelsBusy(true);
    setModelsErr("");
    try {
      const list = await api.aiModels(a, secret.trim() || null);
      setModels({ key: listKey(a), list });
      setOwn(false);
      if (!list.length) setModelsErr(t("aic.modelsNone"));
      else setDraft((d) => (d && d.id === a.id && !d.model.trim() ? { ...d, model: list[0].id } : d));
    } catch (e) {
      setModelsErr(t("aic.modelsFailed", { error: formError(e, t) }));
    }
    setModelsBusy(false);
  };

  const form = (a: AiConnection) => {
    const set = (patch: Partial<AiConnection>) => setDraft({ ...a, ...patch });
    const preset = presetOf(a);
    const hasKey = known.has(aiKey(a.id));
    const listed = models && models.key === listKey(a) && models.list.length ? models.list : null;
    // Typing one's own: chosen so, or the model is not among those found.
    const typed = !!listed && (own || !listed.some((m) => m.id === a.model));
    return (
      <div className="tpl-edit rule-edit">
        <input
          className="input"
          placeholder={t("int.name")}
          value={a.name}
          onChange={(e) => set({ name: e.target.value })}
        />
        <label className="k">{t("int.aiService")}</label>
        <select
          className="select"
          value={preset}
          onChange={(e) => {
            const next = e.target.value as Preset;
            const p = PRESETS[next];
            // A name that only said which service it was follows the service.
            const named =
              !a.name.trim() || a.name === t(`int.preset.${preset}` as Key) || a.name === PRESETS[preset].name;
            set({
              api: p.api,
              url: p.url,
              model: p.model || (p.api === a.api ? a.model : ""),
              name: named ? p.name || t(`int.preset.${next}` as Key) : a.name,
            });
          }}
        >
          {(Object.keys(PRESETS) as Preset[]).map((p) => (
            <option key={p} value={p}>
              {t(`int.preset.${p}` as Key)}
            </option>
          ))}
        </select>
        <label className="k">{t("int.url")}</label>
        <input
          className="input"
          spellCheck={false}
          value={a.url}
          placeholder="https://…/v1"
          onChange={(e) => set({ url: e.target.value })}
        />
        <label className="k">{t("int.apiKey")}</label>
        <input
          className="input"
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={secret}
          placeholder={hasKey ? t("int.secretKept") : preset === "ollama" ? t("int.apiKeyNone") : ""}
          onChange={(e) => setSecret(e.target.value)}
        />
        <label className="k">{t("int.model")}</label>
        <div className="data-btns">
          {listed ? (
            <select
              className="select"
              style={{ flex: 1, minWidth: 0 }}
              value={typed ? OWN : a.model}
              onChange={(e) => {
                setOwn(e.target.value === OWN);
                if (e.target.value !== OWN) set({ model: e.target.value });
              }}
            >
              {listed.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
              <option value={OWN}>{t("aic.ownModel")}</option>
            </select>
          ) : (
            <input
              className="input"
              style={{ flex: 1, minWidth: 0 }}
              spellCheck={false}
              list="ai-models"
              value={a.model}
              onChange={(e) => set({ model: e.target.value })}
            />
          )}
          <button
            className="btn outline"
            disabled={modelsBusy}
            title={t("aic.findModelsHint")}
            onClick={() => void findModels(a)}
          >
            {modelsBusy ? <Loader2 size={14} className="spin" /> : <RefreshCw size={14} />}
            {t("aic.findModels")}
          </button>
        </div>
        {listed && typed && (
          <input
            className="input"
            spellCheck={false}
            placeholder={t("aic.ownPlaceholder")}
            value={a.model}
            onChange={(e) => set({ model: e.target.value })}
          />
        )}
        {modelsErr ? (
          <div className="small-note err-text" style={{ marginTop: 0 }}>
            {modelsErr}
          </div>
        ) : (
          listed && (
            <div className="dim small-note" style={{ marginTop: 0 }}>
              {t("aic.modelsFound", { n: listed.length })}
            </div>
          )
        )}
        <datalist id="ai-models">
          {PRESETS[preset].models.map((m) => (
            <option key={m} value={m} />
          ))}
        </datalist>
        <div className="dim small-note">
          {place <= 0 ? t("aic.placeFirst") : t("aic.placeSpare", { n: place + 1 })}
          {picks.length > 0 && ` ${t("aic.pickedIn", { names: picks.join(", ") })}`}
        </div>
        <div className="dim small-note">
          {t("aic.readsHint")}{" "}
          <span className="link" onClick={() => go("aiAccess")}>
            {t("set.aiAccess")}
          </span>
        </div>
        <StatusLine status={status[a.id]} ai />
        {note && note.kind !== "busy" && <div className={`hint ${note.kind}`}>{note.text}</div>}
        {confirmDelete && (
          <div className="notice">
            <span style={{ flex: 1 }}>{t("int.deleteConfirm", { name: a.name })}</span>
            <span className="link" style={{ color: "var(--danger)" }} onClick={() => void remove()}>
              {t("int.delete")}
            </span>
            <span className="link" onClick={() => setConfirmDelete(false)}>
              ✕
            </span>
          </div>
        )}
        <div className="data-btns">
          <button className="btn outline" onClick={() => void remove()}>
            <Trash2 size={15} />
            {t("int.delete")}
          </button>
          <span style={{ flex: 1 }} />
          <button className="btn outline" disabled={note?.kind === "busy"} onClick={() => void test()}>
            {note?.kind === "busy" && <Loader2 size={14} className="spin" />}
            {t("int.aiTest")}
          </button>
          <button className="btn primary" disabled={!dirty} onClick={() => void save()}>
            <Save size={15} />
            {t("int.save")}
          </button>
        </div>
      </div>
    );
  };

  return (
    <div className="tpl-layout">
      <div className="tpl-list" ref={list}>
        {ais.map((a, i) => {
          const shown = a.id === sel && draft ? draft : a;
          const row = reorder("ai", a.id);
          return (
            <div
              key={a.id}
              className={`item ai-item ${a.id === sel ? "on" : ""} ${row.className}`}
              data-drop={row.drop}
              onPointerDown={row.onPointerDown}
              onClick={() => void pick(a.id)}
              title={ais.length > 1 ? t("aic.dragHint") : undefined}
            >
              {ais.length > 1 && <GripVertical size={14} className="grip" />}
              <span className="ai-item-name">
                {ais.length > 1 && <span className="dim">{i + 1}. </span>}
                {shown.name || shown.model || "…"}
              </span>
              {failed(status[a.id]) && <span className="err-dot" />}
            </div>
          );
        })}
        <button className="btn outline" style={{ marginTop: 6 }} onClick={() => void add()}>
          <Plus size={15} />
          {t("int.add")}
        </button>
        {ais.length > 1 && <div className="dim small-note">{t("aic.orderHint")}</div>}
      </div>
      {draft ? (
        form(draft)
      ) : (
        <div className="dim" style={{ alignSelf: "center", justifySelf: "center", textAlign: "center", maxWidth: 360 }}>
          {t("int.aiEmpty")}
        </div>
      )}
    </div>
  );
}

/** Settings → AI access: which mail the AI connections may read on their own. */
export function AiAccessSection({ go }: { go: (section: "ai") => void }) {
  const t = useT();
  const none = useStore((st) => st.settings.ai.length === 0);
  const scope = useStore((st) => st.settings.aiScope);
  return (
    <div className="grid">
      {none && (
        <>
          <span />
          <div className="dim">
            {t("aic.none")}{" "}
            <span className="link" onClick={() => go("ai")}>
              {t("set.ai")}
            </span>
          </div>
        </>
      )}
      <label className="k" style={{ alignSelf: "start", paddingTop: 2 }}>
        {t("int.aiScope")}
      </label>
      <div style={{ minWidth: 0 }}>
        <ScopeTree
          scope={scope}
          onChange={(aiScope) => void useStore.getState().updateSettings({ aiScope })}
          emptyText={t("aic.scopeEmpty")}
        />
      </div>
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("int.aiScopeHint")}
      </div>
    </div>
  );
}
