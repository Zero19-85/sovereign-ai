//! Start Sovereign, elevated and in the tray, when anyone signs in to Windows.
//!
//! Sovereign's manifest requires administrator rights, and Windows never elevates entries in
//! the registry `Run` keys (it skips them instead of prompting), so sign-in start uses one
//! Task Scheduler task, `\Sovereign AI`:
//!
//! - **Trigger:** at log on of any user (a `LogonTrigger` with no `UserId`), 10 s after sign-in
//!   so the taskbar's notification area exists for the tray icon.
//! - **Principal:** the `BUILTIN\Users` group with `RunLevel = HighestAvailable`, so it runs in
//!   the signing-in user's own session and with their full token. For an administrator that is
//!   elevated with no UAC prompt. A standard user has no higher token, so the task can't start
//!   an app that requires administrator rights: it fails quietly instead of prompting, and it
//!   never grants rights the account doesn't have.
//! - **Settings:** instances run in parallel (one per signed-in user, for fast user switching);
//!   no time limit (the Task Scheduler default stops a task after 72 hours); normal process
//!   priority (the default, 7, runs it below normal); runs on battery.
//! - **Action:** `sovereign-ai.exe --autostart`, which starts with the main window hidden in
//!   the tray.
//!
//! The installer registers the task (`--register-autostart`) and the uninstaller deletes it.
//! Settings › App & graphics turns it on and off.

use std::path::Path;
use std::process::Command;

use serde::Serialize;

pub const TASK_NAME: &str = "Sovereign AI";
/// Passed by the task: start hidden in the tray.
pub const ARG_AUTOSTART: &str = "--autostart";
/// Installer hooks: register or delete the task, then exit.
pub const ARG_REGISTER: &str = "--register-autostart";
pub const ARG_UNREGISTER: &str = "--unregister-autostart";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub enabled: bool,
    /// The program the task starts.
    pub command: Option<String>,
    /// The task starts a different copy of Sovereign from this one (e.g. after a move).
    pub other_copy: bool,
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// The task definition for `exe`.
pub fn task_xml(exe: &Path) -> String {
    let command = xml_escape(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts Sovereign AI in the tray when anyone signs in. Administrators get it elevated with no UAC prompt; it can't start for standard users.</Description>
    <URI>\{TASK_NAME}</URI>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <Delay>PT10S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Users">
      <GroupId>S-1-5-32-545</GroupId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Users">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{ARG_AUTOSTART}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The `<Command>` of a task's XML.
fn command_of(xml: &str) -> Option<String> {
    let start = xml.find("<Command>")? + "<Command>".len();
    let end = start + xml[start..].find("</Command>")?;
    Some(xml_unescape(xml[start..end].trim()))
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("schtasks.exe");
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::sysadmin::CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("Couldn't run schtasks: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if msg.is_empty() { format!("schtasks failed ({})", out.status) } else { msg })
    }
}

fn same_path(a: &str, b: &Path) -> bool {
    a.eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn status() -> AutostartStatus {
    let command = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"]).ok().and_then(|x| command_of(&x));
    let this = std::env::current_exe().ok();
    let other_copy = match (&command, &this) {
        (Some(c), Some(p)) => !same_path(c, p),
        _ => false,
    };
    AutostartStatus { enabled: command.is_some(), command, other_copy }
}

/// Registers (or replaces) the task so it starts `exe`.
pub fn register(exe: &Path) -> Result<(), String> {
    // schtasks reads the file as UTF-16 (with a BOM), as its declaration says.
    let file = std::env::temp_dir().join(format!("sovereign-autostart-{}.xml", std::process::id()));
    let bytes: Vec<u8> = std::iter::once(0xFEFFu16)
        .chain(task_xml(exe).encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(&file, bytes).map_err(|e| format!("Couldn't write the task file: {e}"))?;
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    result.map(|_| ())
}

pub fn unregister() -> Result<(), String> {
    if status().enabled {
        schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
    }
    Ok(())
}

/// `--register-autostart` / `--unregister-autostart`, for the installer. Returns an exit code.
pub fn run_cli(register_it: bool) -> i32 {
    let result = if register_it {
        std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| register(&exe))
    } else {
        unregister()
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Sovereign: {e}");
            1
        }
    }
}

/// Settings › "Start when anyone signs in".
pub fn set_enabled(enabled: bool) -> Result<AutostartStatus, String> {
    if enabled {
        // A dev build loads its UI from the Vite dev server, which isn't running at sign-in.
        if cfg!(debug_assertions) {
            return Err("Turn this on from the installed Sovereign: this is a development build, which can't start without the dev server.".into());
        }
        register(&std::env::current_exe().map_err(|e| e.to_string())?)?;
    } else {
        unregister()?;
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_runs_for_any_user_at_highest_level_without_limits() {
        let xml = task_xml(Path::new(r"C:\Program Files\sovereign-ai\sovereign-ai.exe"));
        // Any user: a logon trigger with no UserId, and the Users group as principal.
        assert!(xml.contains("<LogonTrigger>") && !xml.contains("<UserId>"));
        assert!(xml.contains("<GroupId>S-1-5-32-545</GroupId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Arguments>--autostart</Arguments>"));
        assert_eq!(command_of(&xml).as_deref(), Some(r"C:\Program Files\sovereign-ai\sovereign-ai.exe"));
    }

    #[test]
    fn command_path_is_escaped_and_read_back() {
        let exe = Path::new(r"C:\Apps & Tools\<odd>\sovereign-ai.exe");
        let xml = task_xml(exe);
        assert!(xml.contains(r"C:\Apps &amp; Tools\&lt;odd&gt;\sovereign-ai.exe"));
        assert_eq!(command_of(&xml).as_deref(), Some(r"C:\Apps & Tools\<odd>\sovereign-ai.exe"));
    }

    /// Registers, reads back and deletes the real task (needs an elevated shell).
    #[test]
    #[ignore]
    fn live_register_and_unregister() {
        let exe = Path::new(r"C:\Program Files\sovereign-ai\sovereign-ai.exe");
        let before = status();
        register(exe).unwrap();
        let s = status();
        assert!(s.enabled);
        assert_eq!(s.command.as_deref(), Some(exe.to_string_lossy().as_ref()));
        if !before.enabled {
            unregister().unwrap();
            assert!(!status().enabled);
        }
    }
}
