//! Phase 1: elevation status and the elevated PowerShell engine.
//!
//! Scripts are run by a fixed bootstrap passed as `-EncodedCommand`; the script itself is
//! written to PowerShell's stdin, so its size is not limited by the command line, quoting
//! never matters, and nothing is written to a temp file that another process could swap.
//! Every stdout/stderr line is emitted as a `sysadmin://output` event while the process
//! runs; the command resolves with the exit status once both streams are drained. Runs
//! are keyed by a caller-supplied `run_id` so the UI can match events to the run that
//! produced them, and `cancel_powershell` kills a run's whole process tree.
//!
//! [`safety`] gates commands proposed by an AI behind the active safety tier.

pub mod safety;

use std::collections::HashMap;
use std::io;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Instant;

use base64::Engine as _;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;

/// Event carrying one line of output from a running PowerShell command.
pub const OUTPUT_EVENT: &str = "sysadmin://output";

/// Hide the console window that would otherwise flash up for each child process.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Passed as `-EncodedCommand`. Sets UTF-8 output (so non-ASCII text survives the pipe),
/// hides progress records (Windows PowerShell writes them to stderr as CLIXML when
/// redirected), then reads the real script from stdin as UTF-8 and runs it at top level.
const BOOTSTRAP: &str = "$ProgressPreference = 'SilentlyContinue'\n\
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n\
$OutputEncoding = [System.Text.Encoding]::UTF8\n\
$__sovereignIn = New-Object System.IO.MemoryStream\n\
[Console]::OpenStandardInput().CopyTo($__sovereignIn)\n\
$__sovereignScript = [System.Text.Encoding]::UTF8.GetString($__sovereignIn.ToArray())\n\
Remove-Variable __sovereignIn\n\
. ([scriptblock]::Create($__sovereignScript))\n";

// ---------------------------------------------------------------------------------------
// Elevation status
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatus {
    /// True when this process holds an elevated (full administrator) token.
    pub is_elevated: bool,
    pub user: String,
    pub computer: String,
    pub pid: u32,
}

#[tauri::command]
pub fn check_admin_status() -> AdminStatus {
    AdminStatus {
        is_elevated: is_process_elevated(),
        user: std::env::var("USERNAME").unwrap_or_default(),
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
        pid: std::process::id(),
    }
}

/// Reads `TokenElevation` from this process's own access token.
#[cfg(windows)]
pub fn is_process_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: the token handle is checked before use and closed exactly once; the output
    // buffer is a correctly sized TOKEN_ELEVATION owned by this frame.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_process_elevated() -> bool {
    false
}

// ---------------------------------------------------------------------------------------
// Streaming PowerShell engine
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputLine {
    pub run_id: String,
    pub stream: StreamKind,
    pub line: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOutcome {
    /// Process exit code; `None` when the process was killed.
    pub exit_code: Option<i32>,
    pub success: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
}

/// Cancel handles for the runs that are still in flight, keyed by run id.
#[derive(Default)]
pub struct RunRegistry(Mutex<HashMap<String, oneshot::Sender<()>>>);

/// Removes a run from the registry however its future ends.
struct RegistryGuard<'a> {
    registry: &'a RunRegistry,
    run_id: String,
}

impl Drop for RegistryGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut runs) = self.registry.0.lock() {
            runs.remove(&self.run_id);
        }
    }
}

/// Runs a command typed by the user in the console. AI-proposed commands go through
/// [`safety::execute_gated`] instead.
#[tauri::command]
pub async fn run_powershell_stream(
    app: AppHandle,
    run_id: String,
    command: String,
) -> Result<RunOutcome, String> {
    let result = run_tracked(&app, &run_id, &command, None).await;
    if let Some(db) = app.try_state::<crate::db::Db>() {
        let (status, exit_code, duration_ms) = match &result {
            Ok(o) if o.cancelled => ("cancelled", o.exit_code, Some(o.duration_ms)),
            Ok(o) => (if o.success { "completed" } else { "failed" }, o.exit_code, Some(o.duration_ms)),
            Err(_) => ("failed", None, None),
        };
        let entry = crate::db::AuditEntry {
            run_id,
            source: "console".into(),
            command,
            status: status.into(),
            exit_code,
            duration_ms,
            notes: result.as_ref().err().cloned().into_iter().collect(),
            ..Default::default()
        };
        if let Err(e) = db.log_audit(&entry) {
            eprintln!("Sovereign: could not write the audit log: {e}");
        }
    }
    result
}

/// Signals a running command to stop. Returns false if no such run is active.
#[tauri::command]
pub fn cancel_powershell(registry: State<'_, RunRegistry>, run_id: String) -> bool {
    let sender = registry.0.lock().ok().and_then(|mut runs| runs.remove(&run_id));
    match sender {
        Some(tx) => tx.send(()).is_ok(),
        None => false,
    }
}

/// Runs `command` as a cancellable run: registers it under `run_id`, emits every line on
/// [`OUTPUT_EVENT`], and also hands each line to `tap` when given.
pub(crate) async fn run_tracked(
    app: &AppHandle,
    run_id: &str,
    command: &str,
    tap: Option<&(dyn Fn(StreamKind, &str) + Sync)>,
) -> Result<RunOutcome, String> {
    if command.trim().is_empty() {
        return Err("Command is empty.".into());
    }

    let registry = app.state::<RunRegistry>();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    {
        let mut runs = registry.0.lock().map_err(|_| "Run registry is poisoned.")?;
        if runs.contains_key(run_id) {
            return Err(format!("A run with id '{run_id}' is already active."));
        }
        runs.insert(run_id.to_string(), cancel_tx);
    }
    let _guard = RegistryGuard { registry: &registry, run_id: run_id.to_string() };

    stream_powershell(command, cancel_rx, |stream, line| {
        if let Some(tap) = tap {
            tap(stream, &line);
        }
        // A failed emit means the window is gone; keep draining so the process can exit.
        let _ = app.emit(OUTPUT_EVENT, OutputLine { run_id: run_id.to_string(), stream, line });
    })
    .await
    .map_err(|e| format!("Failed to run PowerShell: {e}"))
}

/// Runs `script` in Windows PowerShell, calling `on_line` for every output line as it
/// arrives. Resolves after the process exits and both pipes are fully drained, so every
/// line has been delivered before the outcome is returned.
pub async fn stream_powershell<F>(
    script: &str,
    mut cancel: oneshot::Receiver<()>,
    on_line: F,
) -> io::Result<RunOutcome>
where
    F: Fn(StreamKind, String),
{
    let started = Instant::now();
    let mut child = powershell_command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    let pid = child.id();
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let feed = async move {
        // Dropping stdin afterwards closes it, which ends the bootstrap's read.
        let _ = stdin.write_all(script.as_bytes()).await;
        let _ = stdin.shutdown().await;
    };

    let wait = async {
        tokio::select! {
            status = child.wait() => (status, false),
            // Only an explicit cancel matches; a dropped sender disables this branch.
            Ok(()) = &mut cancel => {
                if let Some(pid) = pid {
                    kill_process_tree(pid).await;
                }
                let _ = child.start_kill();
                (child.wait().await, true)
            }
        }
    };

    let ((), (status, cancelled), (), ()) = tokio::join!(
        feed,
        wait,
        pump_lines(stdout, |l| on_line(StreamKind::Stdout, l)),
        pump_lines(stderr, |l| on_line(StreamKind::Stderr, l)),
    );
    let status = status?;

    Ok(RunOutcome {
        exit_code: if cancelled { None } else { status.code() },
        success: !cancelled && status.success(),
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn powershell_command() -> Command {
    let utf16le: Vec<u8> = BOOTSTRAP.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16le);

    let mut cmd = Command::new(system32_exe(r"WindowsPowerShell\v1.0\powershell.exe"));
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-OutputFormat",
        "Text",
        "-EncodedCommand",
        &encoded,
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Kills `pid` and all of its descendants. Killing only powershell.exe would leave child
/// programs (ping, robocopy, ...) running and holding the output pipes open.
async fn kill_process_tree(pid: u32) {
    let mut cmd = Command::new(system32_exe("taskkill.exe"));
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.status().await;
}

/// Absolute path under System32. An elevated process should not resolve system tools
/// through PATH, where a writable directory could shadow them.
pub(crate) fn system32_exe(relative: &str) -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::path::Path::new(&root).join("System32").join(relative)
}

/// Reads `reader` line by line. Bytes that are not valid UTF-8 are replaced rather than
/// ending the stream, and CR/LF terminators are stripped.
pub(crate) async fn pump_lines<R: AsyncRead + Unpin>(reader: R, mut on_line: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::with_capacity(256);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                on_line(String::from_utf8_lossy(&buf).into_owned());
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    #[tokio::test]
    async fn streams_stdout_and_stderr_with_exit_code() {
        let lines = StdMutex::new(Vec::new());
        let script = r#"Write-Output "hello 'quoted' ""double"" é✓"; [Console]::Error.WriteLine('oops'); exit 3"#;
        let outcome = stream_powershell(script, oneshot::channel().1, |k, l| {
            lines.lock().unwrap().push((k, l))
        })
        .await
        .unwrap();

        let lines = lines.into_inner().unwrap();
        assert_eq!(outcome.exit_code, Some(3));
        assert!(!outcome.success && !outcome.cancelled);
        assert!(lines.contains(&(StreamKind::Stdout, r#"hello 'quoted' "double" é✓"#.into())), "{lines:?}");
        assert!(lines.contains(&(StreamKind::Stderr, "oops".into())), "{lines:?}");
        assert!(!lines.iter().any(|(_, l)| l.contains("CLIXML")), "{lines:?}");
    }

    #[tokio::test]
    async fn large_multiline_scripts_run_intact() {
        // ~60 KB: far past the ~32K-character command-line limit.
        let mut script = String::from("$total = 0\n");
        for i in 0..3000 {
            script.push_str(&format!("$total += {i} # padding padding\n"));
        }
        script.push_str("if ($true) {\n  \"total=$total\"\n}\n");
        let lines = StdMutex::new(Vec::new());
        let outcome = stream_powershell(&script, oneshot::channel().1, |_, l| lines.lock().unwrap().push(l))
            .await
            .unwrap();
        assert!(outcome.success);
        assert_eq!(lines.into_inner().unwrap(), vec!["total=4498500".to_string()]);
    }

    #[tokio::test]
    async fn lines_arrive_before_process_exits() {
        let first_line_at = StdMutex::new(None);
        let started = Instant::now();
        let outcome = stream_powershell(
            "Write-Output first; Start-Sleep -Seconds 2; Write-Output second",
            oneshot::channel().1,
            |_, l| {
                if l == "first" {
                    *first_line_at.lock().unwrap() = Some(started.elapsed());
                }
            },
        )
        .await
        .unwrap();

        let first = first_line_at.into_inner().unwrap().expect("first line seen");
        assert!(outcome.success);
        assert!(
            first + Duration::from_millis(1500) < Duration::from_millis(outcome.duration_ms),
            "first line at {first:?}, run took {}ms",
            outcome.duration_ms
        );
    }

    #[tokio::test]
    async fn cancel_kills_process_tree() {
        let (tx, rx) = oneshot::channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tx.send(());
        });
        // ping.exe is a grandchild: if only powershell.exe died, the pipes would stay open.
        let outcome = tokio::time::timeout(
            Duration::from_secs(15),
            stream_powershell("ping -n 60 127.0.0.1", rx, |_, _| {}),
        )
        .await
        .expect("cancel should end the run promptly")
        .unwrap();

        assert!(outcome.cancelled);
        assert_eq!(outcome.exit_code, None);
        assert!(outcome.duration_ms < 10_000);
    }
}
