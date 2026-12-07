//! 3-tier safety gate for AI-triggered PowerShell commands.
//!
//! Every command an AI proposes goes through [`execute_gated`]:
//!
//! 1. **Analysis.** The script is parsed with PowerShell's own parser (nothing is executed)
//!    and classified as read-only only if every command in it is on a conservative
//!    allowlist and it contains no .NET method calls, file redirections or property writes.
//! 2. **Tier decision.** Read-only commands run in every tier. A command that may change
//!    the system is
//!    - Tier 1 (Read-Only): blocked;
//!    - Tier 2 (Confirm): held until the user approves or rejects it in the UI;
//!    - Tier 3 (Autonomous): run without asking, after a System Restore checkpoint.
//! 3. **Backup.** Before any system-changing command runs (Tier 2 after approval, Tier 3),
//!    every registry key it names is exported to a `.reg` file under
//!    `%LOCALAPPDATA%\SovereignAI\backups`.
//!
//! Each step is published as a `sysadmin://proposal` event so the UI can show the command's
//! state, and its output streams on `sysadmin://output` under the proposal id.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::process::Command;
use tokio::sync::oneshot;

use super::{RunOutcome, StreamKind, run_tracked, stream_powershell, system32_exe};

/// Event carrying the current state of an AI-proposed command.
pub const PROPOSAL_EVENT: &str = "sysadmin://proposal";

/// How long a Tier 2 command waits for the user before it is treated as rejected.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Tier 3 reuses a restore point attempt made within this window instead of making another.
const RESTORE_POINT_REUSE: Duration = Duration::from_secs(20 * 60);
const RESTORE_POINT_TIMEOUT: Duration = Duration::from_secs(180);
/// Output returned to the AI is cut to this many bytes; the UI still sees all of it.
const AI_OUTPUT_LIMIT: usize = 12_000;

// ---------------------------------------------------------------------------------------
// Tier and state
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SafetyTier {
    /// Tier 1: only read-only commands run.
    ReadOnly,
    /// Tier 2: system-changing commands need the user's approval.
    #[default]
    Confirm,
    /// Tier 3: system-changing commands run after a restore point and registry backup.
    Autonomous,
}

pub struct SafetyState {
    tier: Mutex<SafetyTier>,
    pending: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    last_restore_point: tokio::sync::Mutex<Option<(Instant, String)>>,
    next_id: AtomicU64,
}

impl Default for SafetyState {
    fn default() -> Self {
        Self {
            tier: Mutex::new(SafetyTier::default()),
            pending: Mutex::new(HashMap::new()),
            last_restore_point: tokio::sync::Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }
}

impl SafetyState {
    pub fn tier(&self) -> SafetyTier {
        *self.tier.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn new_id(&self) -> String {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        format!("cmd-{}-{n}", unix_secs())
    }
}

#[tauri::command]
pub fn get_safety_tier(safety: State<'_, SafetyState>) -> SafetyTier {
    safety.tier()
}

#[tauri::command]
pub fn set_safety_tier(safety: State<'_, SafetyState>, tier: SafetyTier) -> SafetyTier {
    *safety.tier.lock().unwrap_or_else(|e| e.into_inner()) = tier;
    tier
}

/// Approves or rejects a command waiting in Tier 2. Returns false if nothing was waiting.
#[tauri::command]
pub fn resolve_proposal(safety: State<'_, SafetyState>, id: String, approved: bool) -> bool {
    let sender = safety.pending.lock().ok().and_then(|mut p| p.remove(&id));
    sender.is_some_and(|tx| tx.send(approved).is_ok())
}

#[tauri::command]
pub async fn analyze_powershell_command(command: String) -> CommandAnalysis {
    analyze_command(&command).await
}

/// Sends a command through the same gate the AI uses (handy for testing the tiers by hand).
#[tauri::command]
pub async fn submit_gated_command(app: AppHandle, command: String) -> GatedResult {
    execute_gated(&app, command, "manual").await
}

// ---------------------------------------------------------------------------------------
// Gate
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProposalStatus {
    Analyzing,
    Blocked,
    AwaitingApproval,
    Rejected,
    Expired,
    BackingUp,
    Running,
    Completed,
    Failed,
}

/// The state of one gated command, emitted on every change and returned at the end.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatedResult {
    pub id: String,
    pub source: String,
    pub command: String,
    pub tier: SafetyTier,
    pub status: ProposalStatus,
    pub read_only: Option<bool>,
    /// Why the command was not classified as read-only.
    pub reasons: Vec<String>,
    /// Restore point and backup results.
    pub notes: Vec<String>,
    pub outcome: Option<RunOutcome>,
    /// Captured output (truncated); not sent with progress events.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
}

impl GatedResult {
    /// A plain-text report of what happened, written for the AI that proposed the command.
    pub fn report_for_ai(&self) -> String {
        let mut s = format!("Command `{}`: ", self.id);
        s.push_str(match self.status {
            ProposalStatus::Blocked => "BLOCKED by safety tier 1 (read-only). It was not run.",
            ProposalStatus::Rejected => "REJECTED by the user. It was not run.",
            ProposalStatus::Expired => "NOT RUN: the user did not approve it in time.",
            ProposalStatus::Completed => "completed successfully.",
            ProposalStatus::Failed => "failed.",
            _ => "did not finish.",
        });
        if !self.reasons.is_empty() && self.status == ProposalStatus::Blocked {
            s.push_str(&format!("\nReasons: {}", self.reasons.join("; ")));
        }
        if let Some(o) = &self.outcome {
            match (o.cancelled, o.exit_code) {
                (true, _) => s.push_str("\nThe user cancelled it while it was running."),
                (false, Some(code)) => s.push_str(&format!("\nExit code: {code}")),
                (false, None) => {}
            }
        }
        for note in &self.notes {
            s.push_str(&format!("\nNote: {note}"));
        }
        if !self.output.is_empty() {
            s.push_str(&format!("\nOutput:\n{}", self.output));
        } else if self.outcome.is_some() {
            s.push_str("\n(no output)");
        }
        s
    }
}

/// Runs an AI-proposed command under the active safety tier. Never panics or errors:
/// every outcome, including "blocked" or "rejected", is described in the result.
pub async fn execute_gated(app: &AppHandle, command: String, source: &str) -> GatedResult {
    let safety = app.state::<SafetyState>();
    let mut r = GatedResult {
        id: safety.new_id(),
        source: source.to_string(),
        command,
        tier: safety.tier(),
        status: ProposalStatus::Analyzing,
        read_only: None,
        reasons: Vec::new(),
        notes: Vec::new(),
        outcome: None,
        output: String::new(),
    };
    publish(app, &r);

    let analysis = analyze_command(&r.command).await;
    r.read_only = Some(analysis.read_only);
    r.reasons = analysis.reasons.clone();

    let decision = decide(r.tier, analysis.read_only);
    match decision {
        GateDecision::Run => {}
        GateDecision::Block => return finish(app, r, ProposalStatus::Blocked),
        GateDecision::AskUser => {
            r.status = ProposalStatus::AwaitingApproval;
            publish(app, &r);
            match wait_for_approval(&safety, &r.id).await {
                Some(true) => {}
                Some(false) => return finish(app, r, ProposalStatus::Rejected),
                None => return finish(app, r, ProposalStatus::Expired),
            }
        }
        GateDecision::RunWithCheckpoint => {
            r.status = ProposalStatus::BackingUp;
            publish(app, &r);
            r.notes.push(ensure_restore_point(&safety).await);
        }
    }
    if decision != GateDecision::Run {
        r.status = ProposalStatus::BackingUp;
        publish(app, &r);
        r.notes.extend(backup_registry_keys(&analysis.registry_keys, &r.id).await);
    }

    r.status = ProposalStatus::Running;
    publish(app, &r);

    let captured = Mutex::new(String::new());
    let tap = |stream: StreamKind, line: &str| {
        let mut out = captured.lock().unwrap_or_else(|e| e.into_inner());
        if out.len() < AI_OUTPUT_LIMIT {
            if stream == StreamKind::Stderr {
                out.push_str("[stderr] ");
            }
            out.push_str(line);
            out.push('\n');
            if out.len() >= AI_OUTPUT_LIMIT {
                truncate_at_char_boundary(&mut out, AI_OUTPUT_LIMIT);
                out.push_str("\n[output truncated]");
            }
        }
    };
    let result = run_tracked(app, &r.id, &r.command, Some(&tap)).await;
    r.output = captured.into_inner().unwrap_or_else(|e| e.into_inner());

    match result {
        Ok(outcome) => {
            let status =
                if outcome.success { ProposalStatus::Completed } else { ProposalStatus::Failed };
            r.outcome = Some(outcome);
            finish(app, r, status)
        }
        Err(e) => {
            r.notes.push(e);
            finish(app, r, ProposalStatus::Failed)
        }
    }
}

/// What the gate does with a command, before anything runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GateDecision {
    /// Read-only: runs in every tier.
    Run,
    /// Tier 1, system-changing.
    Block,
    /// Tier 2, system-changing: wait for the user, then back up the registry keys it names.
    AskUser,
    /// Tier 3, system-changing: restore point and registry backup, then run.
    RunWithCheckpoint,
}

pub fn decide(tier: SafetyTier, read_only: bool) -> GateDecision {
    match (read_only, tier) {
        (true, _) => GateDecision::Run,
        (false, SafetyTier::ReadOnly) => GateDecision::Block,
        (false, SafetyTier::Confirm) => GateDecision::AskUser,
        (false, SafetyTier::Autonomous) => GateDecision::RunWithCheckpoint,
    }
}

fn finish(app: &AppHandle, mut r: GatedResult, status: ProposalStatus) -> GatedResult {
    r.status = status;
    publish(app, &r);
    r
}

fn publish(app: &AppHandle, r: &GatedResult) {
    // Progress events leave the captured output out; the UI gets it line by line.
    let mut update = r.clone();
    update.output.clear();
    let _ = app.emit(PROPOSAL_EVENT, update);
}

/// `Some(approved)` from the user, or `None` if the wait timed out or was abandoned.
async fn wait_for_approval(safety: &SafetyState, id: &str) -> Option<bool> {
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = safety.pending.lock() {
        pending.insert(id.to_string(), tx);
    }
    let decision = tokio::time::timeout(APPROVAL_TIMEOUT, rx).await;
    if let Ok(mut pending) = safety.pending.lock() {
        pending.remove(id);
    }
    match decision {
        Ok(Ok(approved)) => Some(approved),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------
// Read-only analysis
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandAnalysis {
    pub read_only: bool,
    pub reasons: Vec<String>,
    /// Registry keys named anywhere in the script, normalized for `reg.exe`.
    pub registry_keys: Vec<String>,
}

/// What the PowerShell parser found in a script.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AstReport {
    commands: Vec<AstCommand>,
    method_calls: Vec<String>,
    file_redirections: Vec<String>,
    assignments: Vec<String>,
    registry_paths: Vec<String>,
    parse_errors: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AstCommand {
    /// `None` when the command name is computed at run time (`& $x`).
    name: Option<String>,
    /// Lower-cased parameter names, without the dash.
    params: Vec<String>,
    /// Source text of the non-parameter arguments.
    args: Vec<String>,
    args_all_script_blocks: bool,
}

/// Parses (never runs) the script. The script travels base64-encoded inside the analysis
/// program, so nothing in it can escape into the analyzer's own code.
const ANALYZER: &str = r#"
$src = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__SCRIPT__'))
$tokens = $null; $errs = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($src, [ref]$tokens, [ref]$errs)
function Find($type) { @($ast.FindAll({ param($n) $n -is $type }.GetNewClosure(), $true)) }
function Short($node) { $t = $node.Extent.Text; if ($t.Length -gt 80) { $t.Substring(0, 80) + '...' } else { $t } }
$ns = 'System.Management.Automation.Language'
$commands = @(foreach ($c in (Find ([type]"$ns.CommandAst"))) {
  $els = @($c.CommandElements | Select-Object -Skip 1)
  $params = @($els | Where-Object { $_ -is [type]"$ns.CommandParameterAst" })
  $vals = @($els | Where-Object { $_ -isnot [type]"$ns.CommandParameterAst" })
  [pscustomobject]@{
    name = $c.GetCommandName()
    params = @($params | ForEach-Object { $_.ParameterName.ToLowerInvariant() })
    args = @($vals | ForEach-Object { $_.Extent.Text })
    argsAllScriptBlocks = (@($vals | Where-Object { $_ -isnot [type]"$ns.ScriptBlockExpressionAst" }).Count -eq 0)
  }
})
$redirects = @(Find ([type]"$ns.FileRedirectionAst") | Where-Object {
  -not ($_.Location -is [type]"$ns.VariableExpressionAst" -and $_.Location.VariablePath.UserPath -eq 'null')
} | ForEach-Object { Short $_ })
$assignments = @(Find ([type]"$ns.AssignmentStatementAst") | Where-Object {
  $l = $_.Left; while ($l -is [type]"$ns.ConvertExpressionAst" -or $l -is [type]"$ns.AttributedExpressionAst") { $l = $l.Child }
  ($l -is [type]"$ns.MemberExpressionAst") -or
  ($l -is [type]"$ns.VariableExpressionAst" -and $l.VariablePath.IsDriveQualified -and $l.VariablePath.DriveName -notin @('env', 'variable'))
} | ForEach-Object { Short $_ })
$regex = '^(?i)(registry::)?(HKLM|HKCU|HKCR|HKU|HKCC|HKEY_LOCAL_MACHINE|HKEY_CURRENT_USER|HKEY_CLASSES_ROOT|HKEY_USERS|HKEY_CURRENT_CONFIG):?(\\|$)'
$registry = @(@(Find ([type]"$ns.StringConstantExpressionAst")) + @(Find ([type]"$ns.ExpandableStringExpressionAst")) |
  ForEach-Object { $_.Value } | Where-Object { $_ -match $regex } | Select-Object -Unique)
[pscustomobject]@{
  commands = $commands
  methodCalls = @(Find ([type]"$ns.InvokeMemberExpressionAst") | ForEach-Object { Short $_ })
  fileRedirections = $redirects
  assignments = $assignments
  registryPaths = $registry
  parseErrors = @($errs | ForEach-Object { $_.Message })
} | ConvertTo-Json -Depth 6 -Compress
"#;

pub async fn analyze_command(command: &str) -> CommandAnalysis {
    let encoded = base64::engine::general_purpose::STANDARD.encode(command.as_bytes());
    let analyzer = ANALYZER.replace("__SCRIPT__", &encoded);

    let stdout = Mutex::new(String::new());
    let run = stream_powershell(&analyzer, oneshot::channel().1, |stream, line| {
        if stream == StreamKind::Stdout {
            stdout.lock().unwrap_or_else(|e| e.into_inner()).push_str(&line);
        }
    })
    .await;

    let report = match run {
        Ok(_) => serde_json::from_str::<AstReport>(&stdout.into_inner().unwrap_or_default())
            .map_err(|e| format!("could not read the parser's report: {e}")),
        Err(e) => Err(format!("could not start the PowerShell parser: {e}")),
    };
    match report {
        Ok(report) => classify(&report),
        Err(e) => CommandAnalysis {
            read_only: false,
            reasons: vec![format!("Safety analysis failed ({e}); treating as system-changing.")],
            registry_keys: Vec::new(),
        },
    }
}

/// Read-only cmdlets and functions (lower case). Verb prefixes are deliberately narrow:
/// `get-` and `test-` only. `Format-Volume` is why `format-` is not a prefix.
const READ_ONLY_PREFIXES: &[&str] = &["get-", "test-"];
const READ_ONLY_COMMANDS: &[&str] = &[
    "where-object", "select-object", "select-string", "select-xml", "sort-object",
    "group-object", "measure-object", "measure-command", "compare-object", "format-table",
    "format-list", "format-wide", "format-custom", "format-hex", "out-string", "out-host",
    "out-null", "write-output", "write-host", "write-verbose", "write-warning",
    "write-information", "write-error", "convertto-json", "convertto-csv", "convertto-html",
    "convertto-xml", "convertfrom-json", "convertfrom-csv", "convertfrom-stringdata",
    "resolve-path", "split-path", "join-path", "start-sleep", "clear-host",
    "foreach-object",
];
/// Parameters that turn an otherwise read-only cmdlet into a write (`Test-ComputerSecureChannel -Repair`).
const WRITE_PARAMS: &[&str] = &["repair"];
/// Native programs that only report information. `ipconfig` is limited further below.
const READ_ONLY_NATIVE: &[&str] = &[
    "whoami", "hostname", "systeminfo", "tasklist", "ping", "tracert", "pathping",
    "nslookup", "netstat", "driverquery", "getmac", "findstr", "ipconfig",
];
const ALIASES: &[(&str, &str)] = &[
    ("ls", "get-childitem"), ("dir", "get-childitem"), ("gci", "get-childitem"),
    ("cat", "get-content"), ("gc", "get-content"), ("type", "get-content"),
    ("ps", "get-process"), ("gps", "get-process"), ("gsv", "get-service"),
    ("gwmi", "get-wmiobject"), ("gcim", "get-ciminstance"), ("gi", "get-item"),
    ("gp", "get-itemproperty"), ("gpv", "get-itempropertyvalue"), ("gl", "get-location"),
    ("pwd", "get-location"), ("gm", "get-member"), ("gcm", "get-command"),
    ("gal", "get-alias"), ("gdr", "get-psdrive"), ("gv", "get-variable"),
    ("h", "get-history"), ("history", "get-history"), ("ghy", "get-history"),
    ("echo", "write-output"), ("write", "write-output"), ("select", "select-object"),
    ("sls", "select-string"), ("sort", "sort-object"), ("?", "where-object"),
    ("where", "where-object"), ("%", "foreach-object"), ("foreach", "foreach-object"),
    ("ft", "format-table"), ("fl", "format-list"), ("fw", "format-wide"),
    ("fc", "format-custom"), ("measure", "measure-object"), ("group", "group-object"),
    ("compare", "compare-object"), ("diff", "compare-object"), ("sleep", "start-sleep"),
    ("rvpa", "resolve-path"), ("cls", "clear-host"), ("clear", "clear-host"),
];

fn classify(report: &AstReport) -> CommandAnalysis {
    let mut reasons = BTreeSet::new();

    for err in &report.parse_errors {
        reasons.insert(format!("Parse error: {err}"));
    }
    for cmd in &report.commands {
        if let Some(reason) = command_reason(cmd) {
            reasons.insert(reason);
        }
    }
    for call in &report.method_calls {
        reasons.insert(format!("Calls a .NET method: {call}"));
    }
    for redirect in &report.file_redirections {
        reasons.insert(format!("Redirects output to a file: {redirect}"));
    }
    for assignment in &report.assignments {
        reasons.insert(format!("Writes a property or provider item: {assignment}"));
    }

    let mut registry_keys: Vec<String> =
        report.registry_paths.iter().filter_map(|p| normalize_registry_key(p)).collect();
    registry_keys.sort();
    registry_keys.dedup();

    CommandAnalysis { read_only: reasons.is_empty(), reasons: reasons.into_iter().collect(), registry_keys }
}

/// Why this command is not read-only, or `None` if it is.
fn command_reason(cmd: &AstCommand) -> Option<String> {
    let Some(raw) = cmd.name.as_deref() else {
        return Some("Invokes a command whose name is computed at run time.".into());
    };
    let lower = raw.to_ascii_lowercase();
    let name = ALIASES.iter().find(|(a, _)| *a == lower).map_or(lower.as_str(), |(_, c)| c);

    // Bare native program names only; a path could point anywhere.
    let native = name.strip_suffix(".exe").unwrap_or(name);
    if READ_ONLY_NATIVE.contains(&native) && !name.contains(['\\', '/']) {
        if native == "ipconfig"
            && !cmd.args.iter().all(|a| {
                let a = a.to_ascii_lowercase();
                a == "/all" || a == "/displaydns"
            })
        {
            return Some(format!("`{raw}` with these arguments changes network settings."));
        }
        if native == "ipconfig" && !cmd.params.is_empty() {
            return Some(format!("`{raw}` with these arguments changes network settings."));
        }
        return None;
    }

    let allowed = READ_ONLY_PREFIXES.iter().any(|p| name.starts_with(p))
        || READ_ONLY_COMMANDS.contains(&name);
    if !allowed {
        return Some(format!("`{raw}` is not on the read-only allowlist."));
    }
    if let Some(p) = cmd.params.iter().find(|p| WRITE_PARAMS.contains(&p.as_str())) {
        return Some(format!("`{raw} -{p}` changes the system."));
    }
    // `ForEach-Object Kill` calls a method on every input object; only script blocks
    // (whose contents are checked separately) are safe.
    if name == "foreach-object"
        && (!cmd.args_all_script_blocks
            || cmd.params.iter().any(|p| !matches!(p.as_str(), "begin" | "process" | "end")))
    {
        return Some(format!("`{raw}` without a script block can call methods on its input."));
    }
    None
}

/// `HKLM:\Software\X`, `Registry::HKEY_LOCAL_MACHINE\Software\X` or `HKLM\Software\X`
/// become `HKLM\Software\X`. Wildcard paths are skipped.
fn normalize_registry_key(path: &str) -> Option<String> {
    let mut p = path.trim();
    if p.len() >= 10 && p[..10].eq_ignore_ascii_case("registry::") {
        p = &p[10..];
    }
    if p.contains(['*', '?']) {
        return None;
    }
    let split = p.find([':', '\\']).unwrap_or(p.len());
    let (root, rest) = p.split_at(split);
    let root = match root.to_ascii_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKLM",
        "HKCU" | "HKEY_CURRENT_USER" => "HKCU",
        "HKCR" | "HKEY_CLASSES_ROOT" => "HKCR",
        "HKU" | "HKEY_USERS" => "HKU",
        "HKCC" | "HKEY_CURRENT_CONFIG" => "HKCC",
        _ => return None,
    };
    let rest = rest.trim_start_matches(':').trim_matches('\\');
    Some(if rest.is_empty() { root.to_string() } else { format!("{root}\\{rest}") })
}

// ---------------------------------------------------------------------------------------
// Restore points and registry backups
// ---------------------------------------------------------------------------------------

const RESTORE_POINT_SCRIPT: &str = r#"
try {
  Checkpoint-Computer -Description 'Sovereign AI autonomous action' -RestorePointType 'MODIFY_SETTINGS' `
    -WarningVariable w -WarningAction SilentlyContinue -ErrorAction Stop
  if ($w) { "SKIPPED: $($w -join ' ')" } else { 'CREATED' }
} catch { "FAILED: $($_.Exception.Message)" }
"#;

/// Creates a System Restore point, or reuses a recent attempt. Returns a note for the log.
async fn ensure_restore_point(safety: &SafetyState) -> String {
    let mut last = safety.last_restore_point.lock().await;
    if let Some((at, status)) = last.as_ref() {
        if at.elapsed() < RESTORE_POINT_REUSE {
            let mins = at.elapsed().as_secs() / 60;
            return format!("Restore point: using the checkpoint attempt from {mins} min ago ({status}).");
        }
    }

    let output = Mutex::new(String::new());
    let run = tokio::time::timeout(
        RESTORE_POINT_TIMEOUT,
        stream_powershell(RESTORE_POINT_SCRIPT, oneshot::channel().1, |_, line| {
            output.lock().unwrap_or_else(|e| e.into_inner()).push_str(line.trim());
        }),
    )
    .await;
    let text = output.into_inner().unwrap_or_default();

    let status = match run {
        Err(_) => "FAILED: timed out".to_string(),
        Ok(Err(e)) => format!("FAILED: {e}"),
        Ok(Ok(_)) if text.is_empty() => "FAILED: no response from Checkpoint-Computer".into(),
        Ok(Ok(_)) => text,
    };
    *last = Some((Instant::now(), status.clone()));

    if status == "CREATED" {
        "Restore point created (System Restore: 'Sovereign AI autonomous action').".into()
    } else if let Some(why) = status.strip_prefix("SKIPPED: ") {
        format!("Restore point skipped by Windows: {why}")
    } else {
        format!(
            "Restore point could NOT be created ({}). Continuing with registry backups only; \
             System Restore may be turned off for the system drive.",
            status.trim_start_matches("FAILED: ")
        )
    }
}

fn backup_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("SovereignAI").join("backups")
}

/// Exports each key to a `.reg` file. When a key does not exist yet (the command is about
/// to create it), its parent is exported instead, unless the parent is a top-level hive key.
async fn backup_registry_keys(keys: &[String], id: &str) -> Vec<String> {
    if keys.is_empty() {
        return vec!["No registry paths found in the command; no .reg backup needed.".into()];
    }
    let dir = backup_root().join(id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return vec![format!("Registry backup FAILED: cannot create {}: {e}", dir.display())];
    }

    let mut notes = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        let file = dir.join(format!("{}.reg", i + 1));
        let mut candidate = key.as_str();
        let exported = loop {
            if reg_export(candidate, &file).await {
                break Some(candidate);
            }
            match candidate.rsplit_once('\\') {
                Some((parent, _)) if parent.matches('\\').count() >= 2 => candidate = parent,
                _ => break None,
            }
        };
        notes.push(match exported {
            Some(k) if k == key => format!("Registry backup: {k} -> {}", file.display()),
            Some(k) => format!("Registry backup: {key} does not exist yet; saved parent {k} -> {}", file.display()),
            None => format!("Registry backup: {key} does not exist; nothing to save."),
        });
    }
    notes
}

async fn reg_export(key: &str, file: &std::path::Path) -> bool {
    let mut cmd = Command::new(system32_exe("reg.exe"));
    cmd.arg("export").arg(key).arg(file).arg("/y");
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(super::CREATE_NO_WINDOW);
    matches!(cmd.status().await, Ok(s) if s.success())
}

fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn truncate_at_char_boundary(s: &mut String, max: usize) {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn tiers_gate_system_changing_commands() {
        for tier in [SafetyTier::ReadOnly, SafetyTier::Confirm, SafetyTier::Autonomous] {
            assert_eq!(decide(tier, true), GateDecision::Run);
        }
        assert_eq!(decide(SafetyTier::ReadOnly, false), GateDecision::Block);
        assert_eq!(decide(SafetyTier::Confirm, false), GateDecision::AskUser);
        assert_eq!(decide(SafetyTier::Autonomous, false), GateDecision::RunWithCheckpoint);
    }

    #[test]
    fn registry_paths_normalize_for_reg_exe() {
        let n = normalize_registry_key;
        assert_eq!(n(r"HKLM:\SOFTWARE\Foo\"), Some(r"HKLM\SOFTWARE\Foo".into()));
        assert_eq!(n(r"Registry::HKEY_CURRENT_USER\Software\Bar"), Some(r"HKCU\Software\Bar".into()));
        assert_eq!(n(r"hkcu\Software\Baz"), Some(r"HKCU\Software\Baz".into()));
        assert_eq!(n(r"HKLM:\SOFTWARE\*"), None);
        assert_eq!(n(r"C:\Windows"), None);
    }

    async fn check(command: &str, expect_read_only: bool) -> CommandAnalysis {
        let a = analyze_command(command).await;
        assert_eq!(a.read_only, expect_read_only, "{command}: {:?}", a.reasons);
        assert!(!a.reasons.iter().any(|r| r.contains("analysis failed")), "{command}: {:?}", a.reasons);
        a
    }

    #[tokio::test]
    async fn read_only_commands_pass() {
        for cmd in [
            "Get-Process | Sort-Object CPU -Descending | Select-Object -First 5",
            "ls C:\\ | ? { $_.Length -gt 0 } | % { $_.Name }",
            "Get-Content C:\\Windows\\win.ini 2>$null",
            "ipconfig /all",
            "whoami /groups",
            "$x = Get-Service; $x.Count",
            "Get-ItemProperty HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion | Format-List",
        ] {
            check(cmd, true).await;
        }
    }

    #[tokio::test]
    async fn system_changing_commands_are_caught() {
        for cmd in [
            "Get-Process notepad | Stop-Process",
            "Get-Process | ForEach-Object Kill",
            "Get-ChildItem C:\\tmp | ForEach-Object { $_.Delete() }",
            "[IO.File]::Delete('C:\\tmp\\x')",
            "Get-Process > C:\\tmp\\out.txt",
            "(Get-Item C:\\tmp\\x).Attributes = 'Hidden'",
            "${C:\\tmp\\x.txt} = 'data'",
            "& $cmd",
            "Format-Volume -DriveLetter Z",
            "ipconfig /release",
            "Invoke-Expression 'Get-Process'",
            "Get-Process | Out-File C:\\tmp\\p.txt",
            "Test-ComputerSecureChannel -Repair",
            "Get-Thing @(",
        ] {
            check(cmd, false).await;
        }
    }

    #[tokio::test]
    async fn registry_keys_are_collected() {
        let a = check(
            r#"Set-ItemProperty -Path 'HKCU:\Software\SovereignTest' -Name A -Value 1; reg add HKLM\SOFTWARE\SovereignTest /v B /d 2 /f"#,
            false,
        )
        .await;
        assert_eq!(a.registry_keys, vec![r"HKCU\Software\SovereignTest", r"HKLM\SOFTWARE\SovereignTest"]);
    }

    #[tokio::test]
    async fn backup_falls_back_to_existing_parent() {
        let id = format!("test-{}", unix_secs());
        let missing = r"HKCU\Control Panel\Desktop\SovereignDoesNotExist".to_string();
        let notes = backup_registry_keys(&[missing], &id).await;
        let dir = backup_root().join(&id);
        let saved = dir.join("1.reg").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(saved, "{notes:?}");
        assert!(notes[0].contains(r"saved parent HKCU\Control Panel\Desktop"), "{notes:?}");
    }
}
