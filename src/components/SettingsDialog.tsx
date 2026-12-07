import { useEffect, useState } from "react";
import {
  api,
  type ModelCatalog,
  type ProviderId,
  type ProviderSettings,
  type ProviderSettingsPatch,
} from "../lib/api";
import { GraphicsSettings } from "./GraphicsSettings";
import { ModelPicker } from "./ModelPicker";

interface Props {
  onClose: () => void;
  onSaved: (s: ProviderSettings) => void;
}

type TextField = "ollamaBaseUrl" | "openaiBaseUrl" | "openaiModel";

/** A key the user may type, keep, or remove. The saved key itself is never shown. */
interface KeyDraft {
  value: string;
  remove: boolean;
}

const EMPTY_KEY: KeyDraft = { value: "", remove: false };

function keyPatch(draft: KeyDraft): string | undefined {
  if (draft.remove) return "";
  return draft.value ? draft.value : undefined;
}

const PICKED: ProviderId[] = ["claude", "gemini", "xai", "ollama"];

export function SettingsDialog({ onClose, onSaved }: Props) {
  const [s, setS] = useState<ProviderSettings | null>(null);
  const [openaiKey, setOpenaiKey] = useState<KeyDraft>(EMPTY_KEY);
  const [geminiKey, setGeminiKey] = useState<KeyDraft>(EMPTY_KEY);
  const [xaiKey, setXaiKey] = useState<KeyDraft>(EMPTY_KEY);
  const [catalogs, setCatalogs] = useState<Partial<Record<ProviderId, ModelCatalog>>>({});
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getSettings().then(setS).catch((e) => setError(String(e)));
    for (const id of PICKED) {
      api
        .modelCatalog(id)
        .then((c) => setCatalogs((prev) => ({ ...prev, [id]: c })))
        .catch(() => {});
    }
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const set = (patch: Partial<ProviderSettings>) => setS((prev) => (prev ? { ...prev, ...patch } : prev));

  const field = (key: TextField, label: string, placeholder = "") => (
    <label className="field">
      <span>{label}</span>
      <input
        value={s ? s[key] : ""}
        placeholder={placeholder}
        spellCheck={false}
        onChange={(e) => set({ [key]: e.currentTarget.value })}
      />
    </label>
  );

  const picker = (id: ProviderId, key: "claudeModel" | "geminiModel" | "xaiModel" | "ollamaModel", label: string) => (
    <div className="field">
      <span className="field-label-text">{label}</span>
      <ModelPicker value={s ? s[key] : ""} catalog={catalogs[id] ?? null} label={label} onChange={(v) => set({ [key]: v })} />
    </div>
  );

  const save = async () => {
    if (!s) return;
    setSaving(true);
    setError(null);
    try {
      const patch: ProviderSettingsPatch = {
        claudeModel: s.claudeModel,
        geminiModel: s.geminiModel,
        xaiModel: s.xaiModel,
        ollamaBaseUrl: s.ollamaBaseUrl,
        ollamaModel: s.ollamaModel,
        openaiBaseUrl: s.openaiBaseUrl,
        openaiModel: s.openaiModel,
      };
      const ok = keyPatch(openaiKey);
      const gk = keyPatch(geminiKey);
      const xk = keyPatch(xaiKey);
      if (ok !== undefined) patch.openaiApiKey = ok;
      if (gk !== undefined) patch.geminiApiKey = gk;
      if (xk !== undefined) patch.xaiApiKey = xk;
      onSaved(await api.saveSettings(patch));
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Provider settings">
        <h2>Provider settings</h2>
        {!s && !error && <p className="muted">Loading…</p>}
        {s && (
          <>
            <section>
              <h3>Claude</h3>
              {picker("claude", "claudeModel", "Model")}
            </section>
            <section>
              <h3>Gemini (Google Antigravity)</h3>
              <p className="muted small">
                Sign in with Google through the Gemini button (Antigravity CLI). The model list comes from{" "}
                <code>agy models</code> and includes Claude models served through Antigravity. An API key is used only
                when Antigravity isn't signed in{s.geminiEnvKey ? "; GEMINI_API_KEY is set" : ""}.
              </p>
              <div className="field-row">
                {picker("gemini", "geminiModel", "Model")}
                <KeyField label="Gemini API key (fallback)" saved={s.geminiApiKeySet} draft={geminiKey} onChange={setGeminiKey} placeholder="AIza…" />
              </div>
            </section>
            <section>
              <h3>xAI (Grok)</h3>
              <p className="muted small">
                Uses <code>https://api.x.ai/v1</code>. Default picks the newest flagship Grok
                {catalogs.xai?.defaultResolvesTo ? ` (now ${catalogs.xai.defaultResolvesTo})` : ""}
                {s.xaiEnvKey ? ". XAI_API_KEY is set and is used when no key is saved." : "."}
              </p>
              <div className="field-row">
                {picker("xai", "xaiModel", "Model")}
                <KeyField label="xAI API key" saved={s.xaiApiKeySet} draft={xaiKey} onChange={setXaiKey} placeholder="xai-…" />
              </div>
            </section>
            <section>
              <h3>Ollama (local)</h3>
              <div className="field-row">
                {field("ollamaBaseUrl", "Server URL", "http://localhost:11434")}
                {picker("ollama", "ollamaModel", "Model")}
              </div>
            </section>
            <section>
              <h3>OpenAI / OpenAI-compatible</h3>
              <p className="muted small">
                Any <code>/v1/chat/completions</code> endpoint: OpenAI, LM Studio, vLLM, OpenRouter…
              </p>
              {field("openaiBaseUrl", "Base URL", "https://api.openai.com/v1")}
              <div className="field-row">
                {field("openaiModel", "Model", "model id")}
                <KeyField label="API key" saved={s.openaiApiKeySet} draft={openaiKey} onChange={setOpenaiKey} placeholder="sk-…" />
              </div>
            </section>
            <GraphicsSettings />
            <p className="muted small">
              API keys are encrypted with Windows DPAPI for your Windows account before they are saved, and are
              never sent back to this window.
            </p>
          </>
        )}
        {error && <p className="error-text">{error}</p>}
        <div className="modal-actions">
          <button className="ghost" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" onClick={save} disabled={!s || saving}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}

function KeyField(props: {
  label: string;
  saved: boolean;
  draft: KeyDraft;
  placeholder: string;
  onChange: (d: KeyDraft) => void;
}) {
  const { label, saved, draft, placeholder, onChange } = props;
  return (
    <div className="field">
      <label className="field-label">
        <span>
          {label} {saved && !draft.remove && <em className="muted">(saved, encrypted)</em>}
        </span>
        <input
          type="password"
          value={draft.value}
          disabled={draft.remove}
          autoComplete="off"
          placeholder={saved ? "Leave blank to keep" : placeholder}
          onChange={(e) => onChange({ ...draft, value: e.currentTarget.value })}
        />
      </label>
      {saved && (
        <label className="check">
          <input type="checkbox" checked={draft.remove} onChange={(e) => onChange({ ...draft, remove: e.currentTarget.checked })} />
          Remove saved key
        </label>
      )}
    </div>
  );
}
