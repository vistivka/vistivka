import { useEffect, useRef, useState } from "react";
import { FlaskConical, Loader2, Play, Plus, Trash2, X } from "lucide-react";
import type { Key } from "../i18n";
import { api, on } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { AiRule, LogEntry, RuleOutcome, RuleTest } from "../lib/types";
import { aiErrorText, useAiConnections } from "./AiTools";
import { actionText } from "./Journal";
import { inboxes, ScopeTree } from "./Notifications";

const blankOutcome = (answer = ""): RuleOutcome => ({
  answer,
  label: "",
  folder: "",
  read: false,
  flag: false,
  notify: false,
  channel: "",
});

/** The connection asked first; "" = the list's order. The others follow if it fails. */
export function ConnSelect({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const t = useT();
  const conns = useAiConnections();
  return (
    <select className="select" value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">{t("ai.inOrder", { name: conns[0]?.name ?? "—" })}</option>
      {conns.map((c) => (
        <option key={c.id} value={c.id}>
          {c.name}
        </option>
      ))}
    </select>
  );
}

/** What a rule would do, in words, for its test. */
function plannedText(a: string, t: (k: Key, v?: Record<string, string | number>) => string): string {
  const s = useStore.getState().settings;
  if (a.startsWith("label:")) return `${t("rule.label")}: ${s.labels.find((l) => l.id === a.slice(6))?.name ?? "?"}`;
  if (a.startsWith("channel:")) return `→ ${s.channels.find((c) => c.id === a.slice(8))?.name ?? "?"}`;
  if (a.startsWith("folder:")) {
    const f = a.slice(7);
    return `→ ${f.startsWith("name:") ? f.slice(5) : t(`rule.to.${f}` as Key)}`;
  }
  return t(`rule.act.${a}` as Key);
}

function OutcomeRow(props: {
  o: RuleOutcome;
  other: boolean;
  onChange: (o: RuleOutcome) => void;
  onRemove: () => void;
}) {
  const t = useT();
  const { o } = props;
  const labels = useStore((s) => s.settings.labels);
  const channels = useStore((s) => s.settings.channels);
  const custom = o.folder.startsWith("name:");
  const set = (patch: Partial<RuleOutcome>) => props.onChange({ ...o, ...patch });
  return (
    <div className="outcome">
      <div className="outcome-head">
        {props.other ? (
          <span className="dim outcome-other">{t("rule.otherAnswer")}</span>
        ) : (
          <input
            className="input"
            placeholder={t("rule.answerPlaceholder")}
            value={o.answer}
            onChange={(e) => set({ answer: e.target.value })}
          />
        )}
        <button className="btn icon" title={t("rule.removeAnswer")} onClick={props.onRemove}>
          <X size={15} />
        </button>
      </div>
      <div className="outcome-acts">
        <select className="select" value={o.label} onChange={(e) => set({ label: e.target.value })}>
          <option value="">{t("rule.noLabel")}</option>
          {labels.map((l) => (
            <option key={l.id} value={l.id}>
              {t("rule.label")}: {l.name}
            </option>
          ))}
        </select>
        <select
          className="select"
          value={custom ? "name:" : o.folder}
          onChange={(e) => set({ folder: e.target.value === "name:" ? "name:" : e.target.value })}
        >
          <option value="">{t("rule.stay")}</option>
          <option value="archive">→ {t("rule.to.archive")}</option>
          <option value="junk">→ {t("rule.to.junk")}</option>
          <option value="trash">→ {t("rule.to.trash")}</option>
          <option value="name:">→ {t("rule.to.named")}</option>
        </select>
        {custom && (
          <input
            className="input"
            placeholder={t("rule.folderName")}
            value={o.folder.slice(5)}
            onChange={(e) => set({ folder: `name:${e.target.value}` })}
          />
        )}
        <label className="check">
          <input type="checkbox" checked={o.read} onChange={(e) => set({ read: e.target.checked })} />
          {t("rule.act.read")}
        </label>
        <label className="check">
          <input type="checkbox" checked={o.flag} onChange={(e) => set({ flag: e.target.checked })} />
          {t("rule.act.flag")}
        </label>
        <label className="check">
          <input type="checkbox" checked={o.notify} onChange={(e) => set({ notify: e.target.checked })} />
          {t("rule.act.notify")}
        </label>
        {channels.length > 0 && (
          <select className="select" value={o.channel} onChange={(e) => set({ channel: e.target.value })}>
            <option value="">{t("rule.noChannel")}</option>
            {channels.map((c) => (
              <option key={c.id} value={c.id}>
                → {c.name}
              </option>
            ))}
          </select>
        )}
      </div>
      {labels.length === 0 && (
        <div className="hint" style={{ margin: 0 }}>
          {t("rule.labelsHint")}{" "}
          <span className="link" onClick={() => useStore.getState().openDialog("settings", "labels")}>
            {t("lbl.create")}
          </span>
        </div>
      )}
    </div>
  );
}

/** Settings → AI rules: a question about each new letter, and what to do with the answer. */
export function RulesSection() {
  const t = useT();
  const rules = useStore((s) => s.settings.aiRules);
  const conns = useAiConnections();
  const aiScope = useStore((s) => s.settings.aiScope);
  const current = useStore((s) => s.current);
  const { updateSettings } = useStore.getState();
  const [selId, setSelId] = useState<string | null>(rules[0]?.id ?? null);
  const [confirm, setConfirm] = useState(false);
  const [test, setTest] = useState<RuleTest | "busy" | { error: string } | null>(null);
  const [runNote, setRunNote] = useState<string | null>(null);
  const [log, setLog] = useState<LogEntry[]>([]);
  const rule = rules.find((r) => r.id === selId) ?? null;
  // Typing is saved a moment later, all at once.
  const [draft, setDraft] = useState<AiRule | null>(rule);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const pending = useRef<AiRule | null>(null);
  const flush = () => {
    clearTimeout(timer.current);
    const r = pending.current;
    pending.current = null;
    if (r) void updateSettings({ aiRules: useStore.getState().settings.aiRules.map((x) => (x.id === r.id ? r : x)) });
  };
  useEffect(() => flush, []);
  useEffect(() => {
    if (!selId) return setLog([]);
    const load = () => void api.aiLogList({ who: selId, limit: 8 }).then(setLog, () => {});
    load();
    const un = on<LogEntry>("ai-log", (e) => e.who === selId && load());
    return () => void un.then((f) => f());
  }, [selId]);

  const pick = (id: string | null) => {
    flush();
    setSelId(id);
    setDraft(useStore.getState().settings.aiRules.find((r) => r.id === id) ?? null);
    setConfirm(false);
    setTest(null);
    setRunNote(null);
  };
  const change = (patch: Partial<AiRule>) => {
    if (!draft) return;
    const next = { ...draft, ...patch };
    setDraft(next);
    pending.current = next;
    clearTimeout(timer.current);
    timer.current = setTimeout(flush, 500);
    setTest(null);
  };
  const add = async () => {
    flush();
    const r: AiRule = {
      id: `r${Date.now().toString(36)}`,
      name: t("rule.newName"),
      enabled: true,
      ai: "",
      scope: inboxes(),
      question: t("rule.exampleQuestion"),
      outcomes: [{ ...blankOutcome(t("rule.exampleAnswer")), read: true, folder: "archive" }, blankOutcome("*")],
    };
    await updateSettings({ aiRules: [...useStore.getState().settings.aiRules, r] });
    setSelId(r.id);
    setDraft(r);
  };
  const remove = async () => {
    if (!draft) return;
    if (!confirm) return setConfirm(true);
    clearTimeout(timer.current);
    pending.current = null;
    const rest = useStore.getState().settings.aiRules.filter((r) => r.id !== draft.id);
    await updateSettings({ aiRules: rest });
    pick(rest[0]?.id ?? null);
  };
  const runTest = async () => {
    if (!draft || !current) return;
    setTest("busy");
    try {
      setTest(await api.aiRuleTest(draft, current.id));
    } catch (e) {
      setTest({ error: aiErrorText(e, t) });
    }
  };
  const runNow = async () => {
    if (!draft) return;
    flush();
    setRunNote(t("rule.running"));
    try {
      const n = await api.aiRuleRun(draft.id, 20);
      setRunNote(t("rule.ranOn", { n }));
    } catch (e) {
      setRunNote(aiErrorText(e, t));
    }
  };

  const other = draft?.outcomes.findIndex((o) => o.answer.trim() === "*") ?? -1;
  const setOutcome = (i: number, o: RuleOutcome) =>
    draft && change({ outcomes: draft.outcomes.map((x, j) => (j === i ? o : x)) });
  const outside =
    draft && conns.length
      ? Object.entries(draft.scope).flatMap(([a, fs]) => fs.filter((f) => !(aiScope[a] ?? []).includes(f)))
      : [];
  const ruleLog = log;

  return (
    <div className="tpl-layout">
      <div className="tpl-list">
        {rules.map((r) => (
          <div
            key={r.id}
            className={`item ${r.id === selId ? "on" : ""} ${r.enabled ? "" : "off"}`}
            onClick={() => pick(r.id)}
          >
            {r.id === selId && draft ? draft.name || "…" : r.name}
          </div>
        ))}
        <button className="btn outline" style={{ marginTop: 6 }} onClick={() => void add()}>
          <Plus size={15} />
          {t("rule.add")}
        </button>
      </div>
      {draft ? (
        <div className="tpl-edit rule-edit">
          <div className="row-fields">
            <input className="input" value={draft.name} onChange={(e) => change({ name: e.target.value })} />
            <label className="check">
              <input type="checkbox" checked={draft.enabled} onChange={(e) => change({ enabled: e.target.checked })} />
              {t("rule.enabled")}
            </label>
          </div>
          {conns.length === 0 && <div className="notice">{t("ai.err.none")}</div>}
          <label className="k">{t("rule.question")}</label>
          <textarea
            className="textarea"
            rows={3}
            placeholder={t("rule.questionPlaceholder")}
            value={draft.question}
            onChange={(e) => change({ question: e.target.value })}
          />
          <label className="k">{t("rule.answers")}</label>
          {draft.outcomes.map((o, i) => (
            <OutcomeRow
              key={i}
              o={o}
              other={o.answer.trim() === "*"}
              onChange={(x) => setOutcome(i, x)}
              onRemove={() => change({ outcomes: draft.outcomes.filter((_, j) => j !== i) })}
            />
          ))}
          <div className="data-btns" style={{ marginTop: 0 }}>
            <button
              className="btn outline sm"
              onClick={() => {
                const list = [...draft.outcomes];
                list.splice(other >= 0 ? other : list.length, 0, blankOutcome());
                change({ outcomes: list });
              }}
            >
              <Plus size={14} />
              {t("rule.addAnswer")}
            </button>
            {other < 0 && (
              <button
                className="btn outline sm"
                onClick={() => change({ outcomes: [...draft.outcomes, blankOutcome("*")] })}
              >
                <Plus size={14} />
                {t("rule.addOther")}
              </button>
            )}
          </div>
          <label className="k">{t("rule.where")}</label>
          <ScopeTree scope={draft.scope} onChange={(scope) => change({ scope })} emptyText={t("rule.scopeEmpty")} />
          {outside.length > 0 && <div className="warn-text">{t("rule.outside")}</div>}
          <label className="k">{t("rule.connection")}</label>
          <ConnSelect value={draft.ai} onChange={(ai) => change({ ai })} />
          <div className="data-btns wrap">
            <button
              className="btn outline"
              disabled={!current || test === "busy"}
              onClick={() => void runTest()}
              title={t("rule.testHint")}
            >
              {test === "busy" ? <Loader2 size={15} className="spin" /> : <FlaskConical size={15} />}
              {t("rule.test")}
            </button>
            <button className="btn outline" onClick={() => void runNow()} title={t("rule.runHint")}>
              <Play size={15} />
              {t("rule.run")}
            </button>
            <span style={{ flex: 1 }} />
            <button
              className={`btn ${confirm ? "danger" : "outline"}`}
              onClick={() => void remove()}
              onBlur={() => setConfirm(false)}
            >
              <Trash2 size={15} />
              {confirm ? t("tpl.deleteConfirm") : t("rule.delete")}
            </button>
          </div>
          {!current && (
            <div className="hint" style={{ margin: 0 }}>
              {t("rule.testNeedsMessage")}
            </div>
          )}
          {test && test !== "busy" && (
            <div className={`notice ${"error" in test ? "error" : "subtle"}`}>
              {"error" in test
                ? test.error
                : `${t("rule.testAnswer", { answer: test.answer })} ${
                    test.outcome == null
                      ? t("rule.testNothing")
                      : t("rule.testWould", {
                          what:
                            [
                              draft.outcomes[test.outcome].label && "label:" + draft.outcomes[test.outcome].label,
                              draft.outcomes[test.outcome].folder && "folder:" + draft.outcomes[test.outcome].folder,
                              draft.outcomes[test.outcome].read && "read",
                              draft.outcomes[test.outcome].flag && "flag",
                              draft.outcomes[test.outcome].notify && "notify",
                              draft.outcomes[test.outcome].channel && "channel:" + draft.outcomes[test.outcome].channel,
                            ]
                              .filter((x): x is string => !!x)
                              .map((a) => plannedText(a, t))
                              .join(", ") || t("rule.testNothing"),
                        })
                  }`}
            </div>
          )}
          {runNote && (
            <div className="hint" style={{ margin: 0 }}>
              {runNote}
            </div>
          )}
          {ruleLog.length > 0 && (
            <>
              <label className="k">{t("rule.log")}</label>
              <div className="rule-log">
                {ruleLog.map((e) => (
                  <div
                    key={e.id}
                    className="rule-ev"
                    title={t("log.openJournal")}
                    onClick={() => useStore.getState().showJournal(e.id)}
                  >
                    <span className="subj">{e.subject || t("list.noSubject")}</span>
                    <span className="dim">
                      {e.answer && `«${e.answer.slice(0, 40)}» `}
                      {e.actions.map((a) => actionText(a, e.accountId, t)).join(", ")}
                      {e.error && <span className="warn-text"> {e.error}</span>}
                    </span>
                  </div>
                ))}
              </div>
              <span className="link" onClick={() => useStore.getState().showJournal()}>
                {t("log.openJournal")}
              </span>
            </>
          )}
        </div>
      ) : (
        <div className="dim" style={{ alignSelf: "center", justifySelf: "center", textAlign: "center", maxWidth: 380 }}>
          {t("rule.empty")}
        </div>
      )}
    </div>
  );
}
