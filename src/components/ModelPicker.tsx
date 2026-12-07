import { useState } from "react";
import type { ModelCatalog, ModelOption } from "../lib/api";

const CUSTOM = "__custom__";
export const DEFAULT_LABEL = "Default (Auto / Latest Flagship)";

interface Props {
  /** Saved model id; "" is Default (Auto). */
  value: string;
  catalog: ModelCatalog | null;
  onChange: (id: string) => void;
  onRefresh?: () => void;
  disabled?: boolean;
  label?: string;
}

/**
 * A real menu (not a filtered datalist), so every option, including Default at the top,
 * is always one click away whatever is selected now.
 */
export function ModelPicker({ value, catalog, onChange, onRefresh, disabled, label = "Model" }: Props) {
  const [custom, setCustom] = useState<string | null>(null);
  const models = catalog?.models ?? [];
  const known = value === "" || models.some((m) => m.id === value);
  const defaultLabel = catalog?.defaultLabel ?? DEFAULT_LABEL;
  const resolves = catalog?.defaultResolvesTo;

  if (custom !== null) {
    const commit = () => {
      onChange(custom.trim());
      setCustom(null);
    };
    return (
      <span className="model-picker editing">
        <input
          autoFocus
          value={custom}
          spellCheck={false}
          placeholder="model id"
          aria-label={`Custom ${label.toLowerCase()} id`}
          onChange={(e) => setCustom(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            } else if (e.key === "Escape") {
              e.stopPropagation();
              setCustom(null);
            }
          }}
        />
        <button className="ghost small-btn" onClick={commit}>
          Use
        </button>
        <button className="icon-btn" title="Cancel" aria-label="Cancel custom model" onClick={() => setCustom(null)}>
          ✕
        </button>
      </span>
    );
  }

  const groups: { name: string; items: ModelOption[] }[] = [];
  for (const m of models) {
    const g = groups.find((x) => x.name === m.group);
    if (g) g.items.push(m);
    else groups.push({ name: m.group, items: [m] });
  }

  return (
    <span className="model-picker">
      <select
        aria-label={label}
        value={value}
        disabled={disabled}
        title={catalog?.note ?? undefined}
        onChange={(e) => {
          const v = e.currentTarget.value;
          if (v === CUSTOM) setCustom(known ? "" : value);
          else onChange(v);
        }}
      >
        <option value="">
          {defaultLabel}
          {resolves ? ` → ${resolves}` : ""}
        </option>
        {!known && <option value={value}>Custom: {value}</option>}
        {groups.map((g) =>
          g.name ? (
            <optgroup key={g.name} label={g.name}>
              {g.items.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
            </optgroup>
          ) : (
            g.items.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))
          ),
        )}
        <option value={CUSTOM}>Custom model id…</option>
      </select>
      {onRefresh && (
        <button className="icon-btn" title="Refresh the model list from the provider" aria-label="Refresh models" onClick={onRefresh} disabled={disabled}>
          ⟳
        </button>
      )}
    </span>
  );
}
