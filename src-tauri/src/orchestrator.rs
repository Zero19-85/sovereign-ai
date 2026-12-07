//! The chat loop: provider replies stream to the UI on `ai://stream`, and any commands the
//! AI proposes run through the safety gate, with their results fed back to the AI.
//!
//! The AI proposes a command by writing a fenced block tagged `sovereign-exec`. This works
//! the same with every provider, including ones without native tool calling. After each
//! reply that contains commands, the commands run one by one under the active safety tier;
//! their reports go back to the AI as the next turn, until it replies without commands or
//! [`MAX_TURNS`] is reached.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::providers::{ChatMessage, ChatRequest, ProviderId, Role, build_provider};
use crate::settings::SettingsState;
use crate::sysadmin::safety::{ProposalStatus, SafetyState, SafetyTier, execute_gated};

pub const STREAM_EVENT: &str = "ai://stream";

/// Replies (and so rounds of commands) per user message.
const MAX_TURNS: u32 = 8;
const MAX_COMMANDS_PER_TURN: usize = 5;
const EXEC_TAG: &str = "sovereign-exec";

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StreamPayload {
    /// A new assistant reply begins.
    TurnStart { request_id: String, turn: u32 },
    Delta { request_id: String, turn: u32, text: String },
    /// The reply is complete; `text` is all of it.
    TurnEnd { request_id: String, turn: u32, text: String },
    /// A proposed command finished (or was blocked or rejected). `report` is what the AI sees.
    CommandResult { request_id: String, turn: u32, proposal_id: String, status: ProposalStatus, report: String },
    Done { request_id: String, note: Option<String> },
    Error { request_id: String, message: String },
    Cancelled { request_id: String },
}

/// Running chats, so they can be cancelled.
#[derive(Default)]
pub struct ChatState(Mutex<HashMap<String, tauri::async_runtime::JoinHandle<()>>>);

#[tauri::command]
pub fn chat_send(
    app: AppHandle,
    chats: State<'_, ChatState>,
    request_id: String,
    provider: ProviderId,
    model: Option<String>,
    messages: Vec<ChatMessage>,
) -> Result<(), String> {
    if messages.last().is_none_or(|m| m.role != Role::User) {
        return Err("The conversation must end with a user message.".into());
    }
    let mut running = chats.0.lock().map_err(|_| "chat state poisoned")?;
    if running.contains_key(&request_id) {
        return Err("This request is already running.".into());
    }
    // Spawned while the lock is held, so the task's own removal always comes after insertion.
    let task_app = app.clone();
    let id = request_id.clone();
    let handle = tauri::async_runtime::spawn(async move {
        run_chat(&task_app, &id, provider, model, messages).await;
        if let Ok(mut running) = task_app.state::<ChatState>().0.lock() {
            running.remove(&id);
        }
    });
    running.insert(request_id, handle);
    Ok(())
}

/// Stops a chat: the provider process and any command it is running are killed.
#[tauri::command]
pub fn chat_cancel(app: AppHandle, chats: State<'_, ChatState>, request_id: String) -> bool {
    let handle = chats.0.lock().ok().and_then(|mut r| r.remove(&request_id));
    match handle {
        Some(h) => {
            h.abort();
            let _ = app.emit(STREAM_EVENT, StreamPayload::Cancelled { request_id });
            true
        }
        None => false,
    }
}

async fn run_chat(
    app: &AppHandle,
    request_id: &str,
    provider_id: ProviderId,
    model: Option<String>,
    mut messages: Vec<ChatMessage>,
) {
    let emit = |p: StreamPayload| {
        let _ = app.emit(STREAM_EVENT, p);
    };
    let settings = app.state::<SettingsState>().get();
    let workdir = app
        .path()
        .app_local_data_dir()
        .map(|d| d.join("ai-workspace"))
        .unwrap_or_else(|_| std::env::temp_dir().join("sovereign-ai-workspace"));
    let provider = build_provider(provider_id, &settings, model, workdir);
    let source = format!("chat:{request_id}");

    for turn in 0..MAX_TURNS {
        let tier = app.state::<SafetyState>().tier();
        let request = ChatRequest {
            system: system_prompt(tier, provider.capabilities().web_search),
            messages: messages.clone(),
        };

        emit(StreamPayload::TurnStart { request_id: request_id.into(), turn });
        let on_text = |t: &str| {
            emit(StreamPayload::Delta { request_id: request_id.into(), turn, text: t.into() });
        };
        let reply = match provider.stream_chat(&request, &on_text).await {
            Ok(r) => r,
            Err(message) => {
                emit(StreamPayload::Error { request_id: request_id.into(), message });
                return;
            }
        };
        emit(StreamPayload::TurnEnd { request_id: request_id.into(), turn, text: reply.clone() });

        let commands = extract_commands(&reply);
        if commands.is_empty() {
            emit(StreamPayload::Done { request_id: request_id.into(), note: None });
            return;
        }
        messages.push(ChatMessage { role: Role::Assistant, content: reply });

        let mut reports = Vec::new();
        let mut stopped = false;
        for (i, command) in commands.iter().enumerate() {
            if stopped {
                reports.push(format!("Command {}: SKIPPED because an earlier command did not complete.", i + 1));
                continue;
            }
            if i >= MAX_COMMANDS_PER_TURN {
                reports.push(format!("Command {}: SKIPPED (at most {MAX_COMMANDS_PER_TURN} commands per reply).", i + 1));
                continue;
            }
            let result = execute_gated(app, command.clone(), &source).await;
            let report = result.report_for_ai();
            emit(StreamPayload::CommandResult {
                request_id: request_id.into(),
                turn,
                proposal_id: result.id.clone(),
                status: result.status,
                report: report.clone(),
            });
            reports.push(report);
            stopped = result.status != ProposalStatus::Completed;
        }
        messages.push(ChatMessage { role: Role::Tool, content: reports.join("\n\n") });
    }

    emit(StreamPayload::Done {
        request_id: request_id.into(),
        note: Some(format!("Stopped after {MAX_TURNS} replies. Send a message to continue.")),
    });
}

/// Bodies of complete ```` ```sovereign-exec ```` blocks. An unterminated block is ignored,
/// so a reply cut off mid-command never runs half a command.
pub fn extract_commands(reply: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in reply.lines() {
        let trimmed = line.trim();
        match current.as_mut() {
            None => {
                if let Some(tag) = trimmed.strip_prefix("```") {
                    if tag.trim().eq_ignore_ascii_case(EXEC_TAG) {
                        current = Some(Vec::new());
                    }
                }
            }
            Some(body) => {
                if trimmed == "```" {
                    let command = body.join("\n").trim().to_string();
                    if !command.is_empty() {
                        commands.push(command);
                    }
                    current = None;
                } else {
                    body.push(line);
                }
            }
        }
    }
    commands
}

fn system_prompt(tier: SafetyTier, web_search: bool) -> String {
    let tier_text = match tier {
        SafetyTier::ReadOnly => {
            "Tier 1 (Read-only): only read-only commands run. Anything that could change the system is blocked; \
             explain to the user what you would run and suggest they switch tiers if they want it done."
        }
        SafetyTier::Confirm => {
            "Tier 2 (Confirm): read-only commands run immediately; the user must approve each command that could \
             change the system. Explain why a change is needed before proposing it."
        }
        SafetyTier::Autonomous => {
            "Tier 3 (Autonomous): commands run without asking. Before any system-changing command, Sovereign \
             tries to create a System Restore point and exports affected registry keys to .reg backups. Still \
             prefer the least invasive fix."
        }
    };
    let search = if web_search {
        "\nYou can search the web with Google Search for current information (driver versions, error codes, \
         known issues). Cite what you found."
    } else {
        ""
    };
    format!(
        r#"You are Sovereign AI, a system companion running on the user's Windows 11 PC with administrator rights.
You help with gaming performance, servers and DevOps, media work, and everyday maintenance.

To run a PowerShell command on this PC, put it in a fenced code block tagged {EXEC_TAG}:

```{EXEC_TAG}
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, FreePhysicalMemory
```

Rules:
- Only blocks tagged {EXEC_TAG} run. Use ```powershell for examples the user should not run.
- Commands run in Windows PowerShell 5.1, elevated and non-interactive: no prompts, no GUI. Add -Confirm:$false only when the user asked for the change.
- Inspect before you change: gather facts with read-only commands (Get-*, Test-*) first.
- At most {MAX_COMMANDS_PER_TURN} commands per reply. After they run you receive their output as [Command results]; continue from there, and give a short summary when you are done.
- Never claim a change was made unless the command output confirms it. If a command was blocked or rejected, respect that and do not try to get around it.
- Keep output small: use Select-Object, -First, Format-Table -AutoSize.

Safety tier now active: {tier_text}{search}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_exec_blocks_are_extracted() {
        let reply = "Let me check.\n\n```powershell\nRemove-Item C:\\x\n```\n\n```sovereign-exec\nGet-Process |\n  Select-Object -First 3\n```\nand\n```Sovereign-Exec \nGet-Date\n```\n```sovereign-exec\nStop-Computer";
        assert_eq!(
            extract_commands(reply),
            vec!["Get-Process |\n  Select-Object -First 3".to_string(), "Get-Date".to_string()]
        );
    }

    #[test]
    fn system_prompt_names_the_active_tier() {
        assert!(system_prompt(SafetyTier::ReadOnly, false).contains("Tier 1 (Read-only)"));
        assert!(system_prompt(SafetyTier::Autonomous, true).contains("Google Search"));
    }
}
