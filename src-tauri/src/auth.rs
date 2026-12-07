//! Provider sign-in: detecting existing sessions and one-click browser logins.
//!
//! - Claude: `claude auth status --json` (Claude Code keeps its session in `~/.claude/`).
//! - Gemini: the Google Antigravity CLI (`agy`) signed in with a Google account, checked with
//!   `agy usage` (agy keeps its tokens in the OS keyring and has no status command), or a
//!   Gemini API key (saved in settings, or `GEMINI_API_KEY`) as the fallback.
//! - xAI (Grok): an API key (saved, DPAPI-encrypted, or `XAI_API_KEY`), checked against
//!   `https://api.x.ai/v1/models`, which also fills the Grok model menu.
//! - Ollama: a running local server at the configured URL.
//! - OpenAI-compatible: an endpoint configured in Provider settings.
//!
//! `trigger_provider_login` opens the provider's own sign-in in a visible console window,
//! installing the CLI first if needed, then polls until the session appears. The console is
//! started through Explorer so it runs **without** administrator rights: the installer, the
//! browser it opens, and the CLI that receives the OAuth callback should not inherit
//! Sovereign's elevation.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cli::{find_on_path, home_dir, resolve_agy, resolve_cli, run_streaming};
use crate::providers::ProviderId;
use crate::providers::catalog::{self, XAI_BASE_URL};
use crate::settings::{ProviderSettings, SettingsState};

/// Emitted while a sign-in is in progress and when it ends.
pub const AUTH_EVENT: &str = "auth://status";

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const CLI_STATUS_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub id: ProviderId,
    pub name: &'static str,
    pub installed: bool,
    /// Ready to chat.
    pub ready: bool,
    /// Short account or plan label, e.g. "Claude Pro".
    pub account: Option<String>,
    pub detail: String,
    /// Models the provider reports (Ollama).
    pub models: Vec<String>,
    /// What the one-click button does, if anything: "signIn", "install", "start", or
    /// "configure" (open Provider settings to add a key or endpoint).
    pub action: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginProgress {
    pub provider: ProviderId,
    /// "waiting", "done" or "timedOut".
    pub phase: &'static str,
    pub status: ProviderStatus,
}

/// Providers with a sign-in poll in progress.
#[derive(Default)]
pub struct LoginState(Mutex<HashSet<ProviderId>>);

#[tauri::command]
pub async fn get_provider_statuses(settings: State<'_, SettingsState>) -> Result<Vec<ProviderStatus>, String> {
    Ok(detect_all(&settings.get()).await)
}

/// Checks every provider concurrently. Never fails: problems end up in each `detail`.
pub async fn detect_all(s: &ProviderSettings) -> Vec<ProviderStatus> {
    let (claude, gemini, xai, ollama) =
        tokio::join!(claude_status(), gemini_status(s), xai_status(s), ollama_status(&s.ollama_base_url));
    vec![claude, gemini, xai, ollama, openai_status(&s.openai_base_url, &s.openai_api_key, &s.openai_model)]
}

#[tauri::command]
pub async fn trigger_provider_login(app: AppHandle, provider: ProviderId) -> Result<String, String> {
    let script = match provider {
        ProviderId::Claude => CLAUDE_LOGIN,
        ProviderId::Gemini => GEMINI_LOGIN,
        ProviderId::Ollama => {
            if ollama_exe().is_some() { OLLAMA_START } else { OLLAMA_INSTALL }
        }
        ProviderId::Openai => {
            return Err("OpenAI-compatible endpoints need no sign-in: add the URL, model and key in Provider settings.".into());
        }
        ProviderId::Xai => {
            return Err("xAI uses an API key: add it in Provider settings (it's encrypted with DPAPI), or set XAI_API_KEY.".into());
        }
    };

    let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("signin-{}.cmd", provider_slug(provider)));
    std::fs::write(&file, script.replace('\n', "\r\n")).map_err(|e| e.to_string())?;
    launch_unelevated(&file)?;

    // One poll per provider; a second click just reopens the console.
    let first = app.state::<LoginState>().0.lock().map(|mut s| s.insert(provider)).unwrap_or(false);
    if first {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            poll_until_ready(&app, provider).await;
            if let Ok(mut s) = app.state::<LoginState>().0.lock() {
                s.remove(&provider);
            }
        });
    }
    Ok("A sign-in window opened. Finish there; this updates automatically.".into())
}

async fn poll_until_ready(app: &AppHandle, provider: ProviderId) {
    let started = Instant::now();
    loop {
        let status = status_of(app, provider).await;
        let phase = if status.ready {
            "done"
        } else if started.elapsed() > LOGIN_TIMEOUT {
            "timedOut"
        } else {
            "waiting"
        };
        let _ = app.emit(AUTH_EVENT, LoginProgress { provider, phase, status });
        if phase != "waiting" {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn status_of(app: &AppHandle, provider: ProviderId) -> ProviderStatus {
    let s = app.state::<SettingsState>().get();
    match provider {
        ProviderId::Claude => claude_status().await,
        ProviderId::Gemini => gemini_status(&s).await,
        ProviderId::Xai => xai_status(&s).await,
        ProviderId::Ollama => ollama_status(&s.ollama_base_url).await,
        ProviderId::Openai => openai_status(&s.openai_base_url, &s.openai_api_key, &s.openai_model),
    }
}

fn provider_slug(p: ProviderId) -> &'static str {
    p.as_str()
}

/// Explorer opens the script with the signed-in user's normal (non-elevated) token.
fn launch_unelevated(script: &std::path::Path) -> Result<(), String> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::process::Command::new(PathBuf::from(root).join("explorer.exe"))
        .arg(script)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open the sign-in window: {e}"))
}

const CLAUDE_LOGIN: &str = r#"@echo off
title Sovereign AI - Claude sign-in
where claude >nul 2>nul || (
  echo Claude Code CLI is not installed. Installing it with npm...
  call npm install -g @anthropic-ai/claude-code || goto failed
)
echo Opening your browser to sign in to Claude...
call claude auth login || goto failed
echo.
echo Signed in. You can close this window.
pause >nul
exit /b 0
:failed
echo.
echo Sign-in did not finish. Check the messages above, then try again from Sovereign.
pause >nul
"#;

/// Installs agy with Google's official installer if it is missing (it needs no admin
/// rights and installs to %LOCALAPPDATA%\agy\bin), then starts agy, whose first run opens
/// the browser for Google sign-in.
const GEMINI_LOGIN: &str = r#"@echo off
title Sovereign AI - Google sign-in (Antigravity)
set "AGY=%LOCALAPPDATA%\agy\bin\agy.exe"
if exist "%AGY%" goto signin
for /f "delims=" %%i in ('where agy 2^>nul') do set "AGY=%%i"
if exist "%AGY%" goto signin
echo The Google Antigravity CLI is not installed. Installing it with Google's installer:
echo   irm https://antigravity.google/cli/install.ps1 ^| iex
echo.
powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://antigravity.google/cli/install.ps1 | iex"
set "AGY=%LOCALAPPDATA%\agy\bin\agy.exe"
if not exist "%AGY%" goto failed
:signin
echo.
echo Starting Antigravity. Sign in with your Google account in the browser window it opens.
echo Sovereign notices the sign-in automatically; after that you can close this window.
echo.
"%AGY%"
exit /b 0
:failed
echo.
echo The Antigravity CLI could not be installed. Check the messages above, then try again.
pause >nul
"#;

const OLLAMA_START: &str = r#"@echo off
title Sovereign AI - Ollama
echo Starting the Ollama server. Keep this window open while you use Ollama.
echo If no model is installed yet, open another terminal and run:  ollama pull llama3.2
ollama serve
pause >nul
"#;

const OLLAMA_INSTALL: &str = r#"@echo off
title Sovereign AI - Install Ollama
echo Installing Ollama with winget...
winget install --id Ollama.Ollama -e --accept-package-agreements --accept-source-agreements || goto failed
echo.
echo Installed. Ollama starts in the system tray. Pull a model with:  ollama pull llama3.2
pause >nul
exit /b 0
:failed
echo.
echo Install did not finish. You can also download Ollama from https://ollama.com/download
pause >nul
"#;

// ---------------------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------------------

async fn claude_status() -> ProviderStatus {
    let mut st = ProviderStatus {
        id: ProviderId::Claude,
        name: "Claude",
        installed: false,
        ready: false,
        account: None,
        detail: "Claude Code CLI not installed".into(),
        models: Vec::new(),
        action: Some("install"),
    };
    let Some(cli) = resolve_cli("claude") else { return st };
    st.installed = true;
    st.action = Some("signIn");

    let mut cmd = cli.command();
    cmd.args(["auth", "status", "--json"]);
    let mut out = String::new();
    let run = tokio::time::timeout(
        CLI_STATUS_TIMEOUT,
        run_streaming(cmd, "", |l| {
            out.push_str(l);
            true
        }),
    )
    .await;

    match run.ok().and_then(|r| r.ok()).and_then(|_| serde_json::from_str::<Value>(&out).ok()) {
        Some(v) if v["loggedIn"].as_bool() == Some(true) => {
            st.ready = true;
            st.action = None;
            st.account = Some(match v["subscriptionType"].as_str() {
                Some(plan) if !plan.is_empty() => format!("Claude {}", capitalize(plan)),
                _ => v["authMethod"].as_str().unwrap_or("signed in").to_string(),
            });
            st.detail = "Signed in with Claude Code".into();
        }
        Some(_) => st.detail = "Not signed in".into(),
        // Status command unavailable: fall back to the credentials file.
        None if home_dir().join(".claude").join(".credentials.json").is_file() => {
            st.ready = true;
            st.action = None;
            st.detail = "Claude Code credentials found".into();
        }
        None => st.detail = "Could not read Claude Code's sign-in status".into(),
    }
    st
}

/// agy keeps its Google tokens in the OS keyring and has no status command. `agy usage`
/// (quota, no interactive UI) succeeds only with a valid sign-in.
async fn agy_signed_in() -> Option<Result<(), String>> {
    let agy = resolve_agy()?;
    let mut cmd = agy.command();
    cmd.arg("usage");
    let run = tokio::time::timeout(CLI_STATUS_TIMEOUT, run_streaming(cmd, "", |_| true)).await;
    Some(match run {
        Ok(Ok(out)) if out.success => Ok(()),
        Ok(Ok(out)) => Err(out.stderr),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("agy did not answer in time".into()),
    })
}

async fn gemini_status(s: &ProviderSettings) -> ProviderStatus {
    let api_key = s.gemini_key().is_some();
    let agy = agy_signed_in().await;
    let installed = agy.is_some();
    let signed_in = matches!(agy, Some(Ok(())));

    let detail = match (&agy, api_key) {
        (Some(Ok(())), _) => "Signed in with Google (Antigravity) · Search grounding on".to_string(),
        (Some(Err(_)), true) => "Antigravity not signed in · using Gemini API key".to_string(),
        (None, true) => "Using Gemini API key · Search grounding on".to_string(),
        (Some(Err(e)), false) if e.to_ascii_lowercase().contains("auth") || e.trim().is_empty() => {
            "Antigravity installed · not signed in".to_string()
        }
        (Some(Err(e)), false) => format!("Antigravity installed · sign-in not confirmed ({})", first_line(e)),
        (None, false) => "Antigravity CLI not installed".to_string(),
    };
    let ready = signed_in || api_key;
    ProviderStatus {
        id: ProviderId::Gemini,
        name: "Gemini",
        installed: installed || api_key,
        ready,
        account: ready.then(|| if signed_in { "Google account" } else { "API key" }.to_string()),
        detail,
        models: Vec::new(),
        action: if signed_in { None } else if installed { Some("signIn") } else { Some("install") },
    }
}

fn ollama_exe() -> Option<PathBuf> {
    find_on_path("ollama.exe").or_else(|| {
        let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Ollama\ollama.exe");
        p.is_file().then_some(p)
    })
}

async fn ollama_status(base_url: &str) -> ProviderStatus {
    let installed = ollama_exe().is_some();
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder().timeout(Duration::from_millis(1500)).build();
    let tags = match client {
        Ok(c) => match c.get(&url).send().await {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
            _ => None,
        },
        Err(_) => None,
    };

    let running = tags.is_some();
    let models: Vec<String> = tags
        .as_ref()
        .and_then(|v| v["models"].as_array())
        .map(|a| a.iter().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let detail = match (running, models.len()) {
        (true, 0) => "Running · no models yet (ollama pull <model>)".to_string(),
        (true, n) => format!("Running · {n} model{}", if n == 1 { "" } else { "s" }),
        (false, _) if installed => "Installed · not running".to_string(),
        (false, _) => "Not installed".to_string(),
    };
    ProviderStatus {
        id: ProviderId::Ollama,
        name: "Ollama",
        // A reachable server counts even if the exe is somewhere unusual.
        installed: installed || running,
        ready: running && !models.is_empty(),
        account: running.then(|| "Local".to_string()),
        detail,
        models,
        action: if running { None } else if installed { Some("start") } else { Some("install") },
    }
}

async fn xai_status(s: &ProviderSettings) -> ProviderStatus {
    let mut st = ProviderStatus {
        id: ProviderId::Xai,
        name: "xAI Grok",
        installed: true,
        ready: false,
        account: None,
        detail: "Add an xAI API key in Provider settings (or set XAI_API_KEY)".into(),
        models: Vec::new(),
        action: Some("configure"),
    };
    let Some(key) = s.xai_key() else { return st };
    let source = if s.xai_api_key.is_empty() { "XAI_API_KEY" } else { "API key" };
    match catalog::fetch_model_ids(XAI_BASE_URL, Some(&key)).await {
        Ok(ids) => {
            catalog::remember_xai(&ids);
            st.ready = true;
            st.action = None;
            st.account = Some(source.into());
            st.detail = format!("api.x.ai · {} models · Default = {}", ids.len(), catalog::xai_auto_model());
        }
        Err(e) if e.contains("401") || e.contains("403") => {
            st.detail = format!("xAI rejected the API key ({e}). Update it in Provider settings.");
        }
        Err(e) => {
            // Key present but api.x.ai unreachable right now: let the user try anyway.
            st.ready = true;
            st.action = None;
            st.account = Some(source.into());
            st.detail = format!("Key saved · couldn't reach api.x.ai ({e})");
        }
    }
    st
}

fn openai_status(base_url: &str, api_key: &str, model: &str) -> ProviderStatus {
    let local = base_url.contains("localhost") || base_url.contains("127.0.0.1");
    let configured = !base_url.is_empty() && !model.is_empty() && (local || !api_key.is_empty());
    ProviderStatus {
        id: ProviderId::Openai,
        name: "OpenAI / Custom",
        installed: true,
        ready: configured,
        account: configured.then(|| model.to_string()),
        detail: if configured {
            format!("{base_url} · {model}")
        } else {
            "Add an endpoint, model and API key in Provider settings".into()
        },
        models: Vec::new(),
        action: (!configured).then_some("configure"),
    }
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(120).collect()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads this machine's real sign-in state: `cargo test -- --ignored live_`.
    #[tokio::test]
    #[ignore]
    async fn live_detection() {
        let all = detect_all(&ProviderSettings::default()).await;
        for s in &all {
            println!("{:?}: ready={} detail={}", s.id, s.ready, s.detail);
        }
        assert!(all[0].installed);
    }

    #[test]
    fn gemini_login_script_installs_with_the_official_command_unelevated() {
        assert!(GEMINI_LOGIN.contains(r#"-Command "irm https://antigravity.google/cli/install.ps1 | iex""#));
        assert!(GEMINI_LOGIN.contains(r"%LOCALAPPDATA%\agy\bin\agy.exe"));
        // The installer must not be asked to elevate.
        assert!(!GEMINI_LOGIN.to_ascii_lowercase().contains("runas"));
    }
}
