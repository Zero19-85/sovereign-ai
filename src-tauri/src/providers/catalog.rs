//! Model menus. Every provider's menu starts with **Default (Auto / Latest Flagship)**,
//! stored as an empty model: Sovereign then sends no `--model` to agy or claude (each CLI
//! picks its own current flagship) and, for xAI, uses the newest flagship Grok it knows of.
//!
//! Lists are live where the provider can report them, with a built-in list as fallback:
//! - Antigravity: `agy models` (one `id<TAB>Display name` per line).
//! - xAI and OpenAI-compatible endpoints: `GET {base}/models`.
//! - Ollama: the installed models (`/api/tags`).
//! - Claude Code has no command that lists models, so its menu is the built-in list.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::State;

use super::ProviderId;
use crate::cli::{resolve_agy, run_streaming};
use crate::settings::{ProviderSettings, SettingsState};

pub const DEFAULT_LABEL: &str = "Default (Auto / Latest Flagship)";
pub const XAI_BASE_URL: &str = "https://api.x.ai/v1";
/// Used for Default when no live xAI model list has been fetched yet.
pub const XAI_FALLBACK_MODEL: &str = "grok-4.7";

/// What `agy models` printed on Antigravity 1.5.25; used until a live list is fetched.
const AGY_BUILTIN: &[(&str, &str)] = &[
    ("gemini-4-neon-high", "Gemini 4 Neon (High)"),
    ("gemini-4-neon-xhigh", "Gemini 4 Neon (XHigh)"),
    ("gemini-4-neon-medium", "Gemini 4 Neon (Medium)"),
    ("gemini-4-neon-low", "Gemini 4 Neon (Low)"),
    ("gemini-4-carbon-high", "Gemini 4 Carbon (High)"),
    ("gemini-4-carbon-medium", "Gemini 4 Carbon (Medium)"),
    ("gemini-4-carbon-low", "Gemini 4 Carbon (Low)"),
    ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)"),
    ("gemini-4-hydrogen-xhigh", "Gemini 4 Hydrogen (XHigh)"),
    ("gemini-4-hydrogen-medium", "Gemini 4 Hydrogen (Medium)"),
    ("gemini-4-hydrogen-low", "Gemini 4 Hydrogen (Low)"),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
    ("gemini-pro-orchestrator", "Orchestrator (Carbon)"),
    ("gemini-pro-orchestrator-argon", "Orchestrator (Argon)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
    ("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
    ("claude-opus-5-5-low", "Claude Opus 5.5 (Low)"),
    ("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)"),
    ("claude-sonnet-5-5-medium", "Claude Sonnet 5.5 (Medium)"),
    ("claude-sonnet-5-5-low", "Claude Sonnet 5.5 (Low)"),
];

const CLAUDE_BUILTIN: &[(&str, &str)] = &[
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-haiku-5-5", "Claude Haiku 5.5"),
];

const XAI_BUILTIN: &[(&str, &str)] = &[
    ("grok-4.7", "Grok 4.7"),
    ("grok-4.3", "Grok 4.3"),
    ("grok-4.1-fast", "Grok 4.1 Fast"),
];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    /// Sent as `--model` / `"model"`.
    pub id: String,
    pub label: String,
    /// Menu section, e.g. "Gemini 4 Neon"; empty for a flat list.
    pub group: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub provider: ProviderId,
    pub default_label: String,
    /// What Default resolves to, when Sovereign (not the CLI) makes that choice.
    pub default_resolves_to: Option<String>,
    pub models: Vec<ModelOption>,
    /// "live" (reported by the provider just now) or "builtin".
    pub source: &'static str,
    pub note: Option<String>,
}

static CACHE: LazyLock<Mutex<HashMap<ProviderId, ModelCatalog>>> = LazyLock::new(Default::default);

fn cached(provider: ProviderId) -> Option<ModelCatalog> {
    CACHE.lock().ok()?.get(&provider).cloned()
}

fn remember(c: &ModelCatalog) {
    if let Ok(mut m) = CACHE.lock() {
        m.insert(c.provider, c.clone());
    }
}

#[tauri::command]
pub async fn get_model_catalog(
    settings: State<'_, SettingsState>,
    provider: ProviderId,
    refresh: Option<bool>,
) -> Result<ModelCatalog, String> {
    if !refresh.unwrap_or(false)
        && let Some(c) = cached(provider) {
            return Ok(c);
        }
    let catalog = fetch(provider, &settings.get()).await;
    remember(&catalog);
    Ok(catalog)
}

async fn fetch(provider: ProviderId, s: &ProviderSettings) -> ModelCatalog {
    let mut c = ModelCatalog {
        provider,
        default_label: DEFAULT_LABEL.into(),
        default_resolves_to: None,
        models: Vec::new(),
        source: "builtin",
        note: None,
    };
    match provider {
        ProviderId::Claude => {
            c.models = options(CLAUDE_BUILTIN, false);
            c.note = Some("Default lets Claude Code pick the current flagship for your plan.".into());
        }
        ProviderId::Gemini => match agy_models().await {
            Ok(models) if !models.is_empty() => {
                c.models = models;
                c.source = "live";
                c.note = Some("From `agy models`. Default lets Antigravity choose.".into());
            }
            other => {
                c.models = options(AGY_BUILTIN, true);
                c.note = Some(match other {
                    Err(e) => format!("Built-in list ({e})."),
                    Ok(_) => "Built-in list.".into(),
                });
            }
        },
        ProviderId::Xai => {
            c.models = options(XAI_BUILTIN, false);
            if let Some(key) = s.xai_key() {
                match fetch_model_ids(XAI_BASE_URL, Some(&key)).await {
                    Ok(ids) => {
                        c.models = xai_options(&ids);
                        c.source = "live";
                    }
                    Err(e) => c.note = Some(format!("Built-in list (could not list models: {e}).")),
                }
            } else {
                c.note = Some("Add an xAI API key in Provider settings to use Grok.".into());
            }
            c.default_resolves_to = Some(xai_flagship(c.models.iter().map(|m| m.id.as_str())));
        }
        ProviderId::Openai => {
            let key = Some(s.openai_api_key.as_str()).filter(|k| !k.is_empty());
            match fetch_model_ids(&s.openai_base_url, key).await {
                Ok(ids) => {
                    c.models = ids.into_iter().map(|id| ModelOption { label: id.clone(), id, group: String::new() }).collect();
                    c.source = "live";
                }
                Err(e) => c.note = Some(format!("Type a model id (could not list models: {e}).")),
            }
            c.default_label = "Default (the model saved in Provider settings)".into();
        }
        ProviderId::Ollama => match ollama_models(&s.ollama_base_url).await {
            Ok(names) => {
                c.default_resolves_to = names.first().cloned();
                c.models = names.into_iter().map(|id| ModelOption { label: id.clone(), id, group: String::new() }).collect();
                c.source = "live";
            }
            Err(e) => c.note = Some(e),
        },
    }
    c
}

fn options(list: &[(&str, &str)], grouped: bool) -> Vec<ModelOption> {
    let mut v: Vec<ModelOption> = list
        .iter()
        .map(|(id, label)| ModelOption {
            id: (*id).into(),
            label: (*label).into(),
            group: if grouped { family(label) } else { String::new() },
        })
        .collect();
    if grouped {
        sort_by_family(&mut v);
    }
    v
}

/// "Gemini 4 Neon (High)" → "Gemini 4 Neon"; "Orchestrator (Neon)" → "Orchestrator".
fn family(label: &str) -> String {
    label.split(" (").next().unwrap_or(label).trim().to_string()
}

/// Keeps families in first-seen order; within one, High, XHigh, Medium, Low.
fn sort_by_family(models: &mut [ModelOption]) {
    let mut order: Vec<String> = Vec::new();
    for m in models.iter() {
        if !order.contains(&m.group) {
            order.push(m.group.clone());
        }
    }
    let rank = |label: &str| {
        let l = label.to_ascii_lowercase();
        if l.ends_with("(high)") {
            0
        } else if l.ends_with("(xhigh)") {
            1
        } else if l.ends_with("(medium)") {
            2
        } else if l.ends_with("(low)") {
            3
        } else {
            4
        }
    };
    models.sort_by_key(|m| (order.iter().position(|g| *g == m.group).unwrap_or(usize::MAX), rank(&m.label)));
}

/// Parses `agy models`: `id<TAB>Display name` per line; other lines are ignored.
pub fn parse_agy_models(out: &str) -> Vec<ModelOption> {
    let mut v: Vec<ModelOption> = out
        .lines()
        .filter_map(|line| {
            let (id, label) = line.split_once('\t')?;
            let (id, label) = (id.trim(), label.trim());
            (!id.is_empty() && !id.contains(' ') && !label.is_empty()).then(|| ModelOption {
                id: id.into(),
                label: label.into(),
                group: family(label),
            })
        })
        .collect();
    sort_by_family(&mut v);
    v
}

async fn agy_models() -> Result<Vec<ModelOption>, String> {
    let agy = resolve_agy().ok_or("Antigravity CLI not installed")?;
    let mut cmd = agy.command();
    cmd.arg("models");
    let mut out = String::new();
    let run = tokio::time::timeout(
        Duration::from_secs(30),
        run_streaming(cmd, "", |l| {
            out.push_str(l);
            out.push('\n');
            true
        }),
    )
    .await
    .map_err(|_| "agy models timed out".to_string())??;
    if !run.success && out.trim().is_empty() {
        return Err(first_line(&run.stderr));
    }
    let models = parse_agy_models(&out);
    if models.is_empty() {
        return Err(first_line(if run.stderr.trim().is_empty() { &out } else { &run.stderr }));
    }
    Ok(models)
}

/// True for model ids that only Antigravity understands (so the Gemini API fallback must
/// not be sent them).
pub fn is_agy_model(id: &str) -> bool {
    AGY_BUILTIN.iter().any(|(m, _)| *m == id)
        || cached(ProviderId::Gemini).is_some_and(|c| c.source == "live" && c.models.iter().any(|m| m.id == id))
}

/// The newest flagship Grok among `ids`: the highest `grok-N` or `grok-N.M` with no suffix
/// (so `grok-4.1-fast` and `grok-code-…` never count). Falls back to [`XAI_FALLBACK_MODEL`].
pub fn xai_flagship<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    ids.into_iter()
        .filter_map(|id| {
            let ver = id.strip_prefix("grok-")?;
            let mut parts = ver.split('.');
            let major: u32 = parts.next()?.parse().ok()?;
            let minor: u32 = match parts.next() {
                Some(m) => m.parse().ok()?,
                None => 0,
            };
            parts.next().is_none().then_some(((major, minor), id))
        })
        .max_by_key(|(v, _)| *v)
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| XAI_FALLBACK_MODEL.to_string())
}

/// What Default means for xAI right now.
pub fn xai_auto_model() -> String {
    cached(ProviderId::Xai)
        .and_then(|c| c.default_resolves_to)
        .unwrap_or_else(|| XAI_FALLBACK_MODEL.to_string())
}

/// Chat models from xAI's `/models` (image and video models left out), newest first.
fn xai_options(ids: &[String]) -> Vec<ModelOption> {
    let mut v: Vec<ModelOption> = ids
        .iter()
        .filter(|id| id.starts_with("grok") && !["image", "imagine", "video"].iter().any(|x| id.contains(x)))
        .map(|id| ModelOption { id: id.clone(), label: pretty_grok(id), group: String::new() })
        .collect();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    if v.is_empty() {
        return options(XAI_BUILTIN, false);
    }
    v
}

/// `grok-4.1-fast` → `Grok 4.1 Fast`.
fn pretty_grok(id: &str) -> String {
    id.split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `GET {base}/models` on an OpenAI-compatible API; returns the model ids.
pub async fn fetch_model_ids(base_url: &str, key: Option<&str>) -> Result<Vec<String>, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("no endpoint URL".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(format!("{base}/models"));
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|e| format!("could not reach {base}: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let v: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut ids: Vec<String> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect();
    ids.sort();
    ids.dedup();
    ids.truncate(300);
    Ok(ids)
}

async fn ollama_models(base_url: &str) -> Result<Vec<String>, String> {
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder().timeout(Duration::from_secs(2)).build().map_err(|e| e.to_string())?;
    let v: Value = client
        .get(&url)
        .send()
        .await
        .map_err(|_| "Ollama isn't running.".to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(v["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
}

/// Records a live xAI list fetched elsewhere (the status check), so Default and the menu
/// agree without a second request.
pub fn remember_xai(ids: &[String]) {
    let models = xai_options(ids);
    let flagship = xai_flagship(models.iter().map(|m| m.id.as_str()));
    remember(&ModelCatalog {
        provider: ProviderId::Xai,
        default_label: DEFAULT_LABEL.into(),
        default_resolves_to: Some(flagship),
        models,
        source: "live",
        note: None,
    });
}

/// Antigravity's "invalid model selection" error lists the valid names; keep a few.
pub fn friendly_invalid_model(raw: &str) -> Option<String> {
    if !raw.contains("invalid model selection") && !raw.contains("not recognized as a known model") {
        return None;
    }
    let bad = raw.split("--model \"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("that model");
    let available: Vec<&str> = raw
        .split("Available models:")
        .nth(1)
        .map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).take(6).collect())
        .unwrap_or_default();
    let mut msg = format!(
        "Antigravity doesn't recognize the model \"{bad}\". Pick one from the model menu, or choose {DEFAULT_LABEL}."
    );
    if !available.is_empty() {
        msg.push_str(&format!(" Available: {}…", available.join(", ")));
    }
    Some(msg)
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no output").chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGY_OUTPUT: &str = "Fetching available models...\n\
gemini-4-neon-high\tGemini 4 Neon (High)\n\
gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
gemini-4-neon-medium\tGemini 4 Neon (Medium)\n\
gemini-4-neon-low\tGemini 4 Neon (Low)\n\
gemini-4-carbon-medium\tGemini 4 Carbon (Medium)\n\
gemini-4-carbon-high\tGemini 4 Carbon (High)\n\
gemini-4-carbon-low\tGemini 4 Carbon (Low)\n\
gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
gemini-pro-orchestrator\tOrchestrator (Carbon)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
gemini-5-ultra-high\tGemini 5 Ultra (High)\n";

    #[test]
    fn parses_agy_models_grouped_and_ordered() {
        let m = parse_agy_models(AGY_OUTPUT);
        assert_eq!(m.len(), 12, "the 'Fetching' line is skipped");
        assert_eq!(m[0].id, "gemini-4-neon-high");
        let carbon: Vec<_> = m.iter().filter(|o| o.group == "Gemini 4 Carbon").map(|o| o.label.as_str()).collect();
        assert_eq!(carbon, ["Gemini 4 Carbon (High)", "Gemini 4 Carbon (Medium)", "Gemini 4 Carbon (Low)"]);
        assert!(m.iter().any(|o| o.group == "Orchestrator" && o.id == "gemini-pro-orchestrator"));
        assert_eq!(m.iter().find(|o| o.group == "Claude Opus 5.5").unwrap().id, "claude-opus-5-5-high");
        // A model added in a later agy release shows up without a code change.
        assert!(m.iter().any(|o| o.id == "gemini-5-ultra-high" && o.group == "Gemini 5 Ultra"));
    }

    #[test]
    fn builtin_agy_list_matches_the_names_agy_accepts() {
        let ids: Vec<_> = options(AGY_BUILTIN, true).into_iter().map(|o| o.id).collect();
        for want in ["gemini-4-neon-high", "gemini-4-hydrogen-xhigh", "gemini-pro-orchestrator-argon", "claude-sonnet-5-5-high"] {
            assert!(ids.iter().any(|i| i == want), "{want}");
        }
        assert!(!ids.iter().any(|i| i.contains("2.5")), "no stale gemini-2.5 ids");
        assert!(is_agy_model("gemini-4-neon-high") && !is_agy_model("gemini-flash-latest"));
    }

    #[test]
    fn xai_flagship_is_the_newest_plain_grok() {
        assert_eq!(xai_flagship(["grok-4.1-fast", "grok-4.3", "grok-4.7", "grok-code-fast-1"]), "grok-4.7");
        assert_eq!(xai_flagship(["grok-4.7", "grok-5", "grok-5-mini"]), "grok-5");
        assert_eq!(xai_flagship(["grok-4.10", "grok-4.9"]), "grok-4.10");
        assert_eq!(xai_flagship(Vec::<&str>::new()), XAI_FALLBACK_MODEL);
        let opts = xai_options(&["grok-imagine-image".into(), "grok-4.3".into(), "grok-4.7".into()]);
        assert_eq!(opts.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["grok-4.7", "grok-4.3"]);
        assert_eq!(pretty_grok("grok-4.1-fast"), "Grok 4.1 Fast");
    }

    #[test]
    fn invalid_model_errors_name_the_model_and_the_reset() {
        let raw = "invalid model selection (--model \"gemini-2.5-pro\" --effort \"\"): model gemini-2.5-pro is not recognized\nAvailable models:\n  Gemini 4 Neon (High)\n  Gemini 4 Neon (XHigh)\n";
        let msg = friendly_invalid_model(raw).unwrap();
        assert!(msg.contains("\"gemini-2.5-pro\"") && msg.contains(DEFAULT_LABEL) && msg.contains("Gemini 4 Neon (High)"), "{msg}");
        assert!(friendly_invalid_model("network down").is_none());
    }
}
