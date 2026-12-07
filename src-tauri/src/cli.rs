//! Locating and running the AI command-line tools (Claude Code, Antigravity, Ollama).
//!
//! npm installs a CLI as a `.cmd` shim. Spawning the shim puts `cmd.exe` in the middle,
//! which mangles multi-line arguments and leaves the real program running when the shim
//! is killed, so [`resolve_cli`] reads the shim and runs its target directly.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::sysadmin::{pump_lines, system32_exe};

#[cfg(windows)]
use crate::sysadmin::CREATE_NO_WINDOW;

/// A program plus the arguments that must precede the caller's own (e.g. a node script).
#[derive(Debug, Clone)]
pub struct CliProgram {
    pub program: PathBuf,
    pub leading_args: Vec<OsString>,
}

impl CliProgram {
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.leading_args);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}

pub fn find_on_path(file: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(file)).find(|p| p.is_file())
}

/// Finds `name` as an `.exe` on PATH, or as an npm `.cmd` shim whose target it runs directly.
pub fn resolve_cli(name: &str) -> Option<CliProgram> {
    if let Some(exe) = find_on_path(&format!("{name}.exe")) {
        return Some(CliProgram { program: exe, leading_args: Vec::new() });
    }
    let shim = find_on_path(&format!("{name}.cmd"))?;
    resolve_npm_shim(&shim)
}

/// The Google Antigravity CLI. Its installer puts `agy.exe` in `%LOCALAPPDATA%\agy\bin`
/// without adding it to PATH, so that folder is checked too.
pub fn resolve_agy() -> Option<CliProgram> {
    resolve_cli("agy").or_else(|| {
        let exe = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("agy").join("bin").join("agy.exe");
        exe.is_file().then(|| CliProgram { program: exe, leading_args: Vec::new() })
    })
}

/// npm's cmd-shim names its target as `"%dp0%\node_modules\...\bin\x.exe"` (native) or
/// `"%dp0%\node_modules\...\cli.js"` (run with node).
fn resolve_npm_shim(shim: &Path) -> Option<CliProgram> {
    let text = std::fs::read_to_string(shim).ok()?;
    let dir = shim.parent()?;
    let targets: Vec<PathBuf> = text
        .split('"')
        .filter_map(|s| s.strip_prefix("%dp0%\\"))
        .map(|rel| dir.join(rel))
        .filter(|p| p.is_file())
        .collect();
    let ext = |p: &Path| p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let is_node = |p: &Path| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case("node.exe"));

    if let Some(exe) = targets.iter().find(|p| ext(p) == "exe" && !is_node(p)) {
        return Some(CliProgram { program: exe.clone(), leading_args: Vec::new() });
    }
    let script = targets.iter().find(|p| matches!(ext(p).as_str(), "js" | "cjs" | "mjs"))?;
    let node = Some(dir.join("node.exe"))
        .filter(|p| p.is_file())
        .or_else(|| find_on_path("node.exe"))?;
    Some(CliProgram { program: node, leading_args: vec![script.clone().into_os_string()] })
}

/// Kills a process and all its descendants when dropped, unless disarmed. Used so that
/// cancelling a chat (which drops its future) never leaves a CLI running.
pub struct KillTreeOnDrop(Option<u32>);

impl KillTreeOnDrop {
    pub fn new(pid: Option<u32>) -> Self {
        Self(pid)
    }
    pub fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for KillTreeOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            kill_tree_blocking(pid);
        }
    }
}

fn kill_tree_blocking(pid: u32) {
    let mut cmd = std::process::Command::new(system32_exe("taskkill.exe"));
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
    let _ = cmd.status();
}

/// How a [`run_streaming`] call ended.
#[derive(Debug)]
pub struct CliOutcome {
    /// Exited with code 0, or was stopped by the line callback (which had what it needed).
    pub success: bool,
    /// The tail of stderr, for error messages.
    pub stderr: String,
}

/// Runs `cmd` with `input` on stdin, calling `on_line` for each stdout line as it arrives.
/// When `on_line` returns `false` the process tree is killed and the run counts as a
/// success: the caller already has its answer (e.g. a CLI that lingers after its result).
pub async fn run_streaming(
    mut cmd: Command,
    input: &str,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<CliOutcome, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", cmd.as_std().get_program().to_string_lossy()))?;
    let pid = child.id();
    let mut guard = KillTreeOnDrop::new(pid);

    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let feed = async move {
        let _ = stdin.write_all(input.as_bytes()).await;
        let _ = stdin.shutdown().await;
    };
    let run = async {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::with_capacity(512);
        let mut stopped = false;
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    if !on_line(&String::from_utf8_lossy(&buf)) {
                        stopped = true;
                        break;
                    }
                }
            }
        }
        if stopped {
            if let Some(pid) = pid {
                kill_tree_blocking(pid);
            }
            let _ = child.start_kill();
        }
        (child.wait().await, stopped)
    };
    let mut err_tail = String::new();
    let ((status, stopped), (), ()) = tokio::join!(
        run,
        feed,
        pump_lines(stderr, |l| {
            err_tail.push_str(&l);
            err_tail.push('\n');
            if err_tail.len() > 4000 {
                let cut = err_tail.len() - 3000;
                let cut = (cut..err_tail.len()).find(|&i| err_tail.is_char_boundary(i)).unwrap_or(0);
                err_tail.drain(..cut);
            }
        }),
    );
    guard.disarm();
    let status = status.map_err(|e| e.to_string())?;
    Ok(CliOutcome { success: stopped || status.success(), stderr: err_tail.trim().to_string() })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn npm_shims_resolve_to_their_target() {
        let dir = std::env::temp_dir().join(format!("sovereign-shim-{}", std::process::id()));
        let bin = dir.join(r"node_modules\pkg\bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("tool.exe"), b"").unwrap();
        std::fs::write(bin.join("cli.js"), b"").unwrap();
        std::fs::write(dir.join("node.exe"), b"").unwrap();

        let native = dir.join("native.cmd");
        std::fs::write(&native, "@ECHO off\r\n\"%dp0%\\node_modules\\pkg\\bin\\tool.exe\"   %*\r\n").unwrap();
        let p = resolve_npm_shim(&native).unwrap();
        assert!(p.program.ends_with(r"bin\tool.exe") && p.leading_args.is_empty());

        let js = dir.join("js.cmd");
        std::fs::write(
            &js,
            "IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n)\r\n\"%_prog%\"  \"%dp0%\\node_modules\\pkg\\bin\\cli.js\" %*\r\n",
        )
        .unwrap();
        let p = resolve_npm_shim(&js).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(p.program.ends_with("node.exe"));
        assert!(PathBuf::from(&p.leading_args[0]).ends_with(r"bin\cli.js"));
    }

    #[tokio::test]
    async fn stopping_early_kills_a_lingering_process() {
        // `ping -n 30` keeps running for ~30 s; the callback stops after the first line.
        let mut cmd = Command::new(system32_exe("PING.EXE"));
        cmd.args(["-n", "30", "127.0.0.1"]);
        let started = std::time::Instant::now();
        let mut seen = 0;
        let out = run_streaming(cmd, "", |l| {
            if !l.trim().is_empty() {
                seen += 1;
            }
            seen < 1
        })
        .await
        .unwrap();
        assert!(out.success);
        assert!(started.elapsed().as_secs() < 10, "took {:?}", started.elapsed());
    }
}
