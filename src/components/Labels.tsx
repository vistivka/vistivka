import { useState } from "react";
import { Check, Plus, Tag, Trash2 } from "lucide-react";
import { api } from "../lib/api";
import { useStore, useT } from "../lib/store";
import type { Label, MessageSummary } from "../lib/types";
import type { MenuItem } from "./ContextMenu";

export const LABEL_COLORS = [
  "#ef4444",
  "#f97316",
  "#eab308",
  "#22c55e",
  "#14b8a6",
  "#3b82f6",
  "#8b5cf6",
  "#ec4899",
  "#64748b",
];

export function LabelDot({ color, size = 9 }: { color: string; size?: number }) {
  return <span className="label-dot" style={{ background: color, width: size, height: size }} />;
}

/** The labels of a message, as small coloured chips. */
export function LabelChips({ ids, max = 3 }: { ids: string[]; max?: number }) {
  const labels = useStore((s) => s.settings.labels);
  const on = ids.map((id) => labels.find((l) => l.id === id)).filter((l): l is Label => !!l);
  if (!on.length) return null;
  return (
    <span className="label-chips">
      {on.slice(0, max).map((l) => (
        <span key={l.id} className="label-chip" style={{ "--lc": l.color } as React.CSSProperties} title={l.name}>
          {l.name}
        </span>
      ))}
      {on.length > max && <span className="label-chip more">+{on.length - max}</span>}
    </span>
  );
}

/** Put a label on messages or take it off, showing it at once. */
export async function toggleLabel(ids: number[], label: string, on: boolean) {
  const s = useStore.getState();
  const patch = (m: MessageSummary) =>
    ids.includes(m.id)
      ? { ...m, labels: on ? [...m.labels.filter((x) => x !== label), label] : m.labels.filter((x) => x !== label) }
      : m;
  useStore.setState({
    messages: s.messages.map(patch),
    current: s.current && ids.includes(s.current.id) ? { ...s.current, ...patch(s.current) } : s.current,
  });
  try {
    await api.labelsSet(ids, label, on);
  } catch (e) {
    s.showToast((e as Error).message, "error");
    void s.loadList();
  }
}

/** Context-menu lines: each label with a tick where all the messages have it. */
export function labelMenuItems(msgs: MessageSummary[]): MenuItem[] {
  const s = useStore.getState();
  const t = s.t;
  const ids = msgs.map((m) => m.id);
  const items: MenuItem[] = s.settings.labels.map((l, i) => {
    const all = msgs.every((m) => m.labels.includes(l.id));
    return {
      icon: all ? <Check size={16} style={{ color: l.color }} /> : <LabelDot color={l.color} size={10} />,
      label: l.name,
      separated: i === 0,
      action: () => void toggleLabel(ids, l.id, !all),
    };
  });
  items.push({
    icon: <Tag size={16} />,
    label: s.settings.labels.length ? t("lbl.manage") : t("lbl.create"),
    separated: s.settings.labels.length === 0,
    action: () => s.openDialog("settings", "labels"),
  });
  return items;
}

/** Settings: the labels themselves (names and colours). */
export function LabelsSection() {
  const t = useT();
  const labels = useStore((s) => s.settings.labels);
  const counts = useStore((s) => s.labelCounts);
  const { updateSettings } = useStore.getState();
  const [name, setName] = useState("");
  const [confirm, setConfirm] = useState<string | null>(null);
  const [colorFor, setColorFor] = useState<string | null>(null);

  const save = (next: Label[]) => void updateSettings({ labels: next });
  const add = () => {
    const n = name.trim();
    if (!n) return;
    const color = LABEL_COLORS[labels.length % LABEL_COLORS.length];
    save([...labels, { id: `l${Date.now().toString(36)}`, name: n, color }]);
    setName("");
  };
  return (
    <div className="grid">
      <span />
      <div className="label-list">
        {labels.length === 0 && <div className="dim">{t("lbl.none")}</div>}
        {labels.map((l) => (
          <div key={l.id} className="label-row">
            <button
              className="label-color"
              title={t("lbl.color")}
              onClick={() => setColorFor(colorFor === l.id ? null : l.id)}
            >
              <LabelDot color={l.color} size={14} />
            </button>
            <input
              className="input"
              value={l.name}
              onChange={(e) => save(labels.map((x) => (x.id === l.id ? { ...x, name: e.target.value } : x)))}
            />
            <span className="dim count-note">{t("lbl.count", { n: counts[l.id]?.total ?? 0 })}</span>
            <button
              className={`btn ${confirm === l.id ? "danger" : "icon"}`}
              title={t("lbl.delete")}
              onBlur={() => setConfirm(null)}
              onClick={() => {
                if (confirm !== l.id) return setConfirm(l.id);
                save(labels.filter((x) => x.id !== l.id));
                setConfirm(null);
              }}
            >
              <Trash2 size={15} />
              {confirm === l.id && t("lbl.deleteConfirm")}
            </button>
            {colorFor === l.id && (
              <div className="label-palette">
                {LABEL_COLORS.map((c) => (
                  <button
                    key={c}
                    className={c === l.color ? "on" : ""}
                    onClick={() => {
                      save(labels.map((x) => (x.id === l.id ? { ...x, color: c } : x)));
                      setColorFor(null);
                    }}
                  >
                    <LabelDot color={c} size={16} />
                  </button>
                ))}
              </div>
            )}
          </div>
        ))}
      </div>
      <span />
      <div className="data-btns" style={{ marginTop: 0 }}>
        <input
          className="input"
          style={{ flex: 1 }}
          placeholder={t("lbl.namePlaceholder")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && add()}
        />
        <button className="btn outline" disabled={!name.trim()} onClick={add}>
          <Plus size={15} />
          {t("lbl.add")}
        </button>
      </div>
      <span />
      <div className="hint" style={{ margin: 0 }}>
        {t("lbl.hint")}
      </div>
    </div>
  );
}
