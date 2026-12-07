//! Saved provider configuration: `%APPDATA%\com.sovereign.ai\providers.json`.
//!
//! API keys are stored only as DPAPI ciphertext ([`crate::secrets`]); the decrypted values
//! live in memory and are never sent to the UI. Model fields hold the provider's model id;
//! an empty model means **Default (Auto / Latest Flagship)**. A plain-text `openaiApiKey` written by an
//! earlier version is encrypted and removed from the file the first time it is loaded.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::secrets;

/// Must match `identifier` in tauri.conf.json (Tauri's app config folder name).
const APP_IDENTIFIER: &str = "com.sovereign.ai";

/// In-memory settings, with keys decrypted. Deliberately not `Serialize`/`Debug`.
#[derive(Clone)]
pub struct ProviderSettings {
    pub claude_model: String,
    pub gemini_model: String,
    pub gemini_api_key: String,
    pub ollama_base_url: String,
    pub ollama_model: String,
    pub openai_base_url: String,
    pub openai_model: String,
    pub openai_api_key: String,
    pub xai_model: String,
    pub xai_api_key: String,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            claude_model: String::new(),
            gemini_model: String::new(),
            gemini_api_key: String::new(),
            ollama_base_url: "http://localhost:11434".into(),
            ollama_model: String::new(),
            openai_base_url: "https://api.openai.com/v1".into(),
            openai_model: String::new(),
            openai_api_key: String::new(),
            xai_model: String::new(),
            xai_api_key: String::new(),
        }
    }
}

impl ProviderSettings {
    /// The Gemini API key to fall back on: the saved one, else `GEMINI_API_KEY` / `GOOGLE_API_KEY`.
    pub fn gemini_key(&self) -> Option<String> {
        Some(self.gemini_api_key.clone())
            .filter(|k| !k.is_empty())
            .or_else(|| std::env::var("GEMINI_API_KEY").ok().filter(|k| !k.is_empty()))
            .or_else(|| std::env::var("GOOGLE_API_KEY").ok().filter(|k| !k.is_empty()))
    }

    /// The xAI key: the saved one, else `XAI_API_KEY`.
    pub fn xai_key(&self) -> Option<String> {
        Some(self.xai_api_key.clone())
            .filter(|k| !k.is_empty())
            .or_else(|| std::env::var("XAI_API_KEY").ok().filter(|k| !k.is_empty()))
    }
}

/// The file format. Keys appear only as `*Protected` (DPAPI, base64).
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DiskSettings {
    claude_model: String,
    gemini_model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    gemini_api_key_protected: String,
    ollama_base_url: String,
    ollama_model: String,
    openai_base_url: String,
    openai_model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    openai_api_key_protected: String,
    xai_model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    xai_api_key_protected: String,
    /// Plain-text key from an earlier version: read for migration, never written.
    #[serde(skip_serializing)]
    openai_api_key: String,
}

pub struct SettingsState {
    inner: Mutex<ProviderSettings>,
    path: PathBuf,
}

impl SettingsState {
    pub fn load_default() -> Self {
        Self::load(default_path())
    }

    pub fn load(path: PathBuf) -> Self {
        let disk: DiskSettings = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let (settings, migrate) = from_disk(disk);
        let state = Self { inner: Mutex::new(settings), path };
        if migrate
            && let Err(e) = state.save() {
                eprintln!("Sovereign: could not encrypt the saved API key: {e}");
            }
        state
    }

    pub fn get(&self) -> ProviderSettings {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn save(&self) -> Result<(), String> {
        let disk = to_disk(&self.get())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&disk).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, json).map_err(|e| format!("could not save settings: {e}"))
    }
}

pub fn default_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join(APP_IDENTIFIER).join("providers.json")
}

fn decrypt(field: &str, what: &str) -> String {
    if field.is_empty() {
        return String::new();
    }
    secrets::unprotect(field).unwrap_or_else(|e| {
        eprintln!("Sovereign: {what} key ignored: {e}");
        String::new()
    })
}

/// Returns the settings and whether the file still holds a plain-text key to migrate.
fn from_disk(d: DiskSettings) -> (ProviderSettings, bool) {
    let defaults = ProviderSettings::default();
    let or_default = |v: String, def: &str| if v.trim().is_empty() { def.to_string() } else { v };
    let mut openai_api_key = decrypt(&d.openai_api_key_protected, "OpenAI");
    let migrate = !d.openai_api_key.is_empty();
    if migrate && openai_api_key.is_empty() {
        openai_api_key = d.openai_api_key;
    }
    let s = ProviderSettings {
        claude_model: d.claude_model,
        gemini_model: d.gemini_model,
        gemini_api_key: decrypt(&d.gemini_api_key_protected, "Gemini"),
        ollama_base_url: or_default(d.ollama_base_url, &defaults.ollama_base_url),
        ollama_model: d.ollama_model,
        openai_base_url: or_default(d.openai_base_url, &defaults.openai_base_url),
        openai_model: d.openai_model,
        openai_api_key,
        xai_model: d.xai_model,
        xai_api_key: decrypt(&d.xai_api_key_protected, "xAI"),
    };
    (s, migrate)
}

fn to_disk(s: &ProviderSettings) -> Result<DiskSettings, String> {
    let seal = |k: &str| if k.is_empty() { Ok(String::new()) } else { secrets::protect(k) };
    Ok(DiskSettings {
        claude_model: s.claude_model.clone(),
        gemini_model: s.gemini_model.clone(),
        gemini_api_key_protected: seal(&s.gemini_api_key)?,
        ollama_base_url: s.ollama_base_url.clone(),
        ollama_model: s.ollama_model.clone(),
        openai_base_url: s.openai_base_url.clone(),
        openai_model: s.openai_model.clone(),
        openai_api_key_protected: seal(&s.openai_api_key)?,
        openai_api_key: String::new(),
        xai_model: s.xai_model.clone(),
        xai_api_key_protected: seal(&s.xai_api_key)?,
    })
}

/// What the UI sees: everything except the keys themselves.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSettingsView {
    pub claude_model: String,
    pub gemini_model: String,
    pub gemini_api_key_set: bool,
    pub ollama_base_url: String,
    pub ollama_model: String,
    pub openai_base_url: String,
    pub openai_model: String,
    pub openai_api_key_set: bool,
    pub xai_model: String,
    pub xai_api_key_set: bool,
    /// `XAI_API_KEY` is set in the environment (used when no key is saved).
    pub xai_env_key: bool,
    pub gemini_env_key: bool,
}

/// Fields left out are unchanged; an empty key string removes that key.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderSettingsPatch {
    pub claude_model: Option<String>,
    pub gemini_model: Option<String>,
    pub gemini_api_key: Option<String>,
    pub ollama_base_url: Option<String>,
    pub ollama_model: Option<String>,
    pub openai_base_url: Option<String>,
    pub openai_model: Option<String>,
    pub openai_api_key: Option<String>,
    pub xai_model: Option<String>,
    pub xai_api_key: Option<String>,
}

fn view(s: &ProviderSettings) -> ProviderSettingsView {
    ProviderSettingsView {
        claude_model: s.claude_model.clone(),
        gemini_model: s.gemini_model.clone(),
        gemini_api_key_set: !s.gemini_api_key.is_empty(),
        ollama_base_url: s.ollama_base_url.clone(),
        ollama_model: s.ollama_model.clone(),
        openai_base_url: s.openai_base_url.clone(),
        openai_model: s.openai_model.clone(),
        openai_api_key_set: !s.openai_api_key.is_empty(),
        xai_model: s.xai_model.clone(),
        xai_api_key_set: !s.xai_api_key.is_empty(),
        xai_env_key: std::env::var("XAI_API_KEY").is_ok_and(|k| !k.is_empty()),
        gemini_env_key: ["GEMINI_API_KEY", "GOOGLE_API_KEY"].iter().any(|v| std::env::var(v).is_ok_and(|k| !k.is_empty())),
    }
}

#[tauri::command]
pub fn get_provider_settings(settings: State<'_, SettingsState>) -> ProviderSettingsView {
    view(&settings.get())
}

#[tauri::command]
pub fn save_provider_settings(
    settings: State<'_, SettingsState>,
    patch: ProviderSettingsPatch,
) -> Result<ProviderSettingsView, String> {
    let previous = settings.get();
    {
        let mut s = settings.inner.lock().map_err(|_| "settings lock poisoned")?;
        let set = |field: &mut String, value: Option<String>| {
            if let Some(v) = value {
                *field = v.trim().to_string();
            }
        };
        set(&mut s.claude_model, patch.claude_model);
        set(&mut s.gemini_model, patch.gemini_model);
        set(&mut s.gemini_api_key, patch.gemini_api_key);
        set(&mut s.ollama_base_url, patch.ollama_base_url);
        set(&mut s.ollama_model, patch.ollama_model);
        set(&mut s.openai_base_url, patch.openai_base_url);
        set(&mut s.openai_model, patch.openai_model);
        set(&mut s.openai_api_key, patch.openai_api_key);
        set(&mut s.xai_model, patch.xai_model);
        set(&mut s.xai_api_key, patch.xai_api_key);
    }
    if let Err(e) = settings.save() {
        // Keep memory and disk in step: undo the change if it could not be saved.
        *settings.inner.lock().unwrap_or_else(|e| e.into_inner()) = previous;
        return Err(e);
    }
    Ok(view(&settings.get()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sovereign-settings-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("providers.json")
    }

    #[test]
    fn keys_are_encrypted_on_disk_and_round_trip() {
        let path = temp_file("roundtrip");
        let state = SettingsState::load(path.clone());
        {
            let mut s = state.inner.lock().unwrap();
            s.openai_api_key = "sk-live-abc123".into();
            s.gemini_api_key = "AIza-test-456".into();
            s.xai_api_key = "xai-test-789".into();
            s.xai_model = "grok-4.3".into();
        }
        state.save().unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-live-abc123") && !raw.contains("AIza-test-456") && !raw.contains("xai-test-789"), "{raw}");
        assert!(raw.contains("openaiApiKeyProtected") && raw.contains("geminiApiKeyProtected") && raw.contains("xaiApiKeyProtected"));

        let reloaded = SettingsState::load(path.clone()).get();
        assert_eq!(reloaded.openai_api_key, "sk-live-abc123");
        assert_eq!(reloaded.gemini_api_key, "AIza-test-456");
        assert_eq!(reloaded.xai_api_key, "xai-test-789");
        assert_eq!(reloaded.xai_model, "grok-4.3");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn plain_text_keys_from_older_versions_are_migrated() {
        let path = temp_file("migrate");
        std::fs::write(&path, r#"{"openaiModel":"gpt-x","openaiApiKey":"sk-old-plain"}"#).unwrap();

        let state = SettingsState::load(path.clone());
        assert_eq!(state.get().openai_api_key, "sk-old-plain");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-old-plain"), "plain-text key left on disk: {raw}");
        assert!(raw.contains("openaiApiKeyProtected") && raw.contains("gpt-x"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
