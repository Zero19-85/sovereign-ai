import { useEffect, useState } from "react";
import { api, type ProviderSettings, type ProviderSettingsPatch } from "../lib/api";

interface Props {
  onClose: () => void;
  onSaved: () => void;
}

type TextField = Exclude<keyof ProviderSettings, "openaiApiKeySet" | "geminiApiKeySet">;

/** A key the user may type, keep, or remove. The saved key itself is never shown. */
interface KeyDraft {
  value: string;
  remove: boolean;
}

function keyPatch(draft: KeyDraft): string | undefined {
  if (draft.remove) return "";
  return draft.value ? draft.value : undefined;
}

export function SettingsDialog({ onClose, onSaved }: Props) {
  const [s, setS] = useState<ProviderSettings | null>(null);
  const [openaiKey, setOpenaiKey] = useState<KeyDraft>({ value: "", remove: false });
  const [geminiKey, setGeminiKey] = useState<KeyDraft>({ value: "", remove: false });
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getSettings().then(setS).catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const field = (key: TextField, label: string, placeholder = "") => (
    <label className="field">
      <span>{label}</span>
      <input
        value={s ? s[key] : ""}
        placeholder={placeholder}
        spellCheck={false}
        onChange={(e) => {
          const value = e.currentTarget.value;
          setS((prev) => (prev ? { ...prev, [key]: value } : prev));
        }}
      />
    </label>
  );

  const save = async () => {
    if (!s) return;
    setSaving(true);
    setError(null);
    try {
      const patch: ProviderSettingsPatch = {
        claudeModel: s.claudeModel,
        geminiModel: s.geminiModel,
        ollamaBaseUrl: s.ollamaBaseUrl,
        ollamaModel: s.ollamaModel,
        openaiBaseUrl: s.openaiBaseUrl,
        openaiModel: s.openaiModel,
      };
      const ok = keyPatch(openaiKey);
      const gk = keyPatch(geminiKey);
      if (ok !== undefined) patch.openaiApiKey = ok;
      if (gk !== undefined) patch.geminiApiKey = gk;
      await api.saveSettings(patch);
      onSaved();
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
              {field("claudeModel", "Default model", "CLI default (e.g. sonnet)")}
            </section>
            <section>
              <h3>Gemini</h3>
              <p className="muted small">
                Sign in with Google through the Gemini button (Antigravity CLI). An API key is used when
                Antigravity isn't signed in; <code>GEMINI_API_KEY</code> works too.
              </p>
              <div className="field-row">
                {field("geminiModel", "Default model", "default")}
                <KeyField label="Gemini API key" saved={s.geminiApiKeySet} draft={geminiKey} onChange={setGeminiKey} placeholder="AIza…" />
              </div>
            </section>
            <section>
              <h3>Ollama (local)</h3>
              <div className="field-row">
                {field("ollamaBaseUrl", "Server URL", "http://localhost:11434")}
                {field("ollamaModel", "Default model", "e.g. llama3.2")}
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
