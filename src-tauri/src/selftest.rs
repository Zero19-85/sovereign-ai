//! Quick, non-destructive self-test, runnable from the UI (Self-test button) or the command
//! line (`sovereign-ai.exe --self-test`, or `npm run self-test`).
//!
//! Nothing here changes the system: the PowerShell check only prints a line, and the safety
//! checks only *parse* commands and ask the tier gate what it would do.

use std::time::Instant;

use serde::Serialize;
use tauri::State;

use crate::auth::detect_all;
use crate::db::{self, Db};
use crate::hardware;
use crate::secrets;
use crate::settings::{ProviderSettings, SettingsState, default_path};
use crate::sysadmin::safety::{GateDecision, SafetyTier, analyze_command, decide};
use crate::sysadmin::{StreamKind, is_process_elevated, stream_powershell};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfTestReport {
    pub passed: bool,
    pub checks: Vec<Check>,
    pub duration_ms: u64,
}

#[tauri::command]
pub async fn run_self_test(settings: State<'_, SettingsState>) -> Result<SelfTestReport, String> {
    Ok(run(&settings.get()).await)
}

pub async fn run(settings: &ProviderSettings) -> SelfTestReport {
    let started = Instant::now();
    let mut checks = Vec::new();

    let t = Instant::now();
    let elevated = is_process_elevated();
    checks.push(check(
        "Administrator elevation",
        elevated,
        if elevated { "Process token is elevated." } else { "NOT elevated: run Sovereign as administrator." },
        t,
    ));

    let t = Instant::now();
    let lines = std::sync::Mutex::new(Vec::new());
    let ps = stream_powershell("Write-Output 'sovereign-self-test'", tokio::sync::oneshot::channel().1, |k, l| {
        if k == StreamKind::Stdout {
            lines.lock().unwrap_or_else(|e| e.into_inner()).push(l);
        }
    })
    .await;
    let ok = matches!(&ps, Ok(o) if o.success) && lines.into_inner().unwrap_or_default().iter().any(|l| l == "sovereign-self-test");
    checks.push(check(
        "PowerShell engine",
        ok,
        match &ps {
            Ok(o) if ok => format!("Streamed output, exit {} in {} ms.", o.exit_code.unwrap_or(0), o.duration_ms),
            Ok(o) => format!("Unexpected result (exit {:?}).", o.exit_code),
            Err(e) => format!("Could not start PowerShell: {e}"),
        },
        t,
    ));

    checks.push(gate_check(
        "Safety gate: read-only command",
        "Get-Process | Sort-Object CPU -Descending | Select-Object -First 3",
        true,
        [GateDecision::Run, GateDecision::Run, GateDecision::Run],
    )
    .await);
    checks.push(gate_check(
        "Safety gate: system-changing command",
        "Stop-Service -Name Spooler -Force",
        false,
        [GateDecision::Block, GateDecision::AskUser, GateDecision::RunWithCheckpoint],
    )
    .await);
    checks.push(gate_check(
        "Safety gate: disguised method call",
        "Get-Process notepad | ForEach-Object Kill",
        false,
        [GateDecision::Block, GateDecision::AskUser, GateDecision::RunWithCheckpoint],
    )
    .await);

    let t = Instant::now();
    let sample = "sovereign-dpapi-check-✓";
    let dpapi = secrets::protect(sample).and_then(|sealed| {
        if sealed.contains("sovereign-dpapi") {
            return Err("ciphertext contains the plaintext".into());
        }
        secrets::unprotect(&sealed)
    });
    checks.push(check(
        "DPAPI key encryption",
        matches!(&dpapi, Ok(v) if v == sample),
        match &dpapi {
            Ok(v) if v == sample => "Encrypt/decrypt round trip OK for this Windows user.".to_string(),
            Ok(_) => "Round trip returned different data.".to_string(),
            Err(e) => e.clone(),
        },
        t,
    ));

    let t = Instant::now();
    let path = default_path();
    let (ok, detail) = match std::fs::read_to_string(&path) {
        Err(_) => (true, "No settings saved yet.".to_string()),
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(v) if ["openaiApiKey", "geminiApiKey", "xaiApiKey"].iter().any(|k| v.get(*k).is_some()) => {
                (false, format!("Plain-text API key found in {}", path.display()))
            }
            Ok(_) => (true, "No plain-text API keys on disk.".to_string()),
            Err(e) => (false, format!("{} is not valid JSON: {e}", path.display())),
        },
    };
    checks.push(check("Saved settings", ok, detail, t));

    let t = Instant::now();
    let path = db::default_path();
    let health = tokio::task::spawn_blocking(move || Db::open(&path).and_then(|db| db.health()))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    checks.push(check(
        "Chat history database",
        health.is_ok(),
        match &health {
            Ok((threads, messages, audit)) => format!(
                "{} OK · {threads} chats, {messages} messages, {audit} audit entries.",
                db::default_path().display()
            ),
            Err(e) => e.clone(),
        },
        t,
    ));

    let t = Instant::now();
    let (hw_ok, hw_detail) = match hardware::probe_async().await {
        Ok(p) if p.cpu.threads > 0 && p.memory.total_bytes > 0 => {
            let gpus = if p.gpus.is_empty() {
                "no GPU reported".to_string()
            } else {
                p.gpus.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")
            };
            let disks = p.disks.iter().map(|d| d.kind.as_str()).collect::<Vec<_>>().join("/");
            let mut d = format!(
                "{} ({}C/{}T) · {} · {:.0} GB RAM · disks: {} · {} ms",
                p.cpu.name,
                p.cpu.cores,
                p.cpu.threads,
                gpus,
                p.memory.total_bytes as f64 / 1_073_741_824.0,
                if disks.is_empty() { "none reported" } else { &disks },
                p.probe_ms
            );
            if !p.errors.is_empty() {
                d.push_str(&format!(" · partial: {}", p.errors.join("; ")));
            }
            (true, d)
        }
        Ok(p) => (false, format!("Probe returned no CPU/memory data: {}", p.errors.join("; "))),
        Err(e) => (false, e),
    };
    checks.push(check("Hardware telemetry (DXGI/WMI)", hw_ok, hw_detail, t));

    let t = Instant::now();
    let providers = detect_all(settings).await;
    let summary = providers
        .iter()
        .map(|p| format!("{}: {}", p.name, if p.ready { p.account.clone().unwrap_or_else(|| "ready".into()) } else { p.detail.clone() }))
        .collect::<Vec<_>>()
        .join(" · ");
    let ready = providers.iter().filter(|p| p.ready).count();
    // Detection itself is what is tested; a provider that is not set up is not a failure.
    checks.push(check(
        "Provider detection",
        true,
        format!("{ready} of {} ready. {summary}", providers.len()),
        t,
    ));

    SelfTestReport {
        passed: checks.iter().all(|c| c.passed),
        checks,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

async fn gate_check(name: &str, command: &str, expect_read_only: bool, expect: [GateDecision; 3]) -> Check {
    let t = Instant::now();
    let analysis = analyze_command(command).await;
    let tiers = [SafetyTier::ReadOnly, SafetyTier::Confirm, SafetyTier::Autonomous];
    let got: Vec<GateDecision> = tiers.iter().map(|&tier| decide(tier, analysis.read_only)).collect();
    let passed = analysis.read_only == expect_read_only && got == expect;
    let detail = format!(
        "`{command}` → {} · Tier 1 {:?}, Tier 2 {:?}, Tier 3 {:?}{}",
        if analysis.read_only { "read-only" } else { "changes system" },
        got[0],
        got[1],
        got[2],
        analysis.reasons.first().map(|r| format!(" ({r})")).unwrap_or_default()
    );
    check(name, passed, detail, t)
}

fn check(name: &str, passed: bool, detail: impl Into<String>, started: Instant) -> Check {
    Check { name: name.into(), passed, detail: detail.into(), duration_ms: started.elapsed().as_millis() as u64 }
}

/// `--self-test`: runs the checks without opening a window, prints a report, writes it to
/// `%LOCALAPPDATA%\SovereignAI\self-test.json`, and returns the process exit code.
pub fn run_cli() -> i32 {
    attach_parent_console();
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("self-test: could not start the async runtime: {e}");
            return 2;
        }
    };
    let settings = SettingsState::load_default().get();
    let report = runtime.block_on(run(&settings));

    println!("Sovereign AI self-test");
    for c in &report.checks {
        println!("  [{}] {} ({} ms)\n         {}", if c.passed { "PASS" } else { "FAIL" }, c.name, c.duration_ms, c.detail);
    }
    println!("{} in {} ms", if report.passed { "ALL CHECKS PASSED" } else { "SELF-TEST FAILED" }, report.duration_ms);

    if let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("SovereignAI")) {
        let file = dir.join("self-test.json");
        if std::fs::create_dir_all(&dir).is_ok()
            && serde_json::to_string_pretty(&report).is_ok_and(|json| std::fs::write(&file, json).is_ok())
        {
            println!("Report: {}", file.display());
        }
    }
    if report.passed { 0 } else { 1 }
}

/// A release build has no console of its own; borrow the launching terminal's so the
/// report is visible there. Harmless when a console already exists.
fn attach_parent_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: plain Win32 call with a constant argument; failure is ignored.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
