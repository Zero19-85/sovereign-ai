//! Gemini, two ways, both with Google Search grounding:
//!
//! 1. **Google Antigravity CLI (`agy`)**, signed in with a personal Google account. Runs
//!    headless as a text-only agent:
//!    `agy -p <prompt> --agent sovereign --settings <deny rules> --output-format stream-json`.
//!    agy has its own tools (`run_command`, `write_to_file`, a browser…). Headless runs
//!    cannot ask for approval, so a tool call is soft-denied and the turn ends empty
//!    ("jetski: no output produced"). Sovereign therefore
//!    - installs a workspace agent (`.agents/agents/sovereign.md`) whose system prompt says
//!      it cannot run anything itself and must write PowerShell in `sovereign-exec` blocks,
//!      and whose only tool is web search;
//!    - passes session permission rules that deny commands, file access, URL execution and
//!      MCP outright, so agy never runs anything even if the model tries;
//!    - retries once with a reminder when the model still tried a tool and wrote nothing.
//!
//!    Commands come back in the reply and go through Sovereign's 3-tier safety gate like
//!    any other provider's. (`--mode plan` is not used: agy ignores it while slash
//!    commands are disabled.)
//!
//!    The model is an id from `agy models` (e.g. `gemini-4-neon-high`); none means Default,
//!    and no `--model` is passed, so Antigravity picks its current flagship.
//! 2. **Gemini API** with an API key (saved in settings or `GEMINI_API_KEY`), used when agy
//!    is not installed or not signed in: `streamGenerateContent` with the `google_search` tool.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::catalog::{friendly_invalid_model, is_agy_model};
use super::openai_compat::api_error;
use super::sse::SseBuffer;
use super::{
    AiProvider, BoxFuture, Capabilities, ChatMessage, ChatRequest, ProviderId, Role, TextSink,
    render_transcript_within,
};
use crate::cli::{resolve_agy, run_streaming};

/// The prompt goes on agy's command line (its documented headless input); stay well
/// inside Windows' 32,767-character command-line limit.
const AGY_PROMPT_BUDGET: usize = 24_000;
const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const DEFAULT_API_MODEL: &str = "gemini-flash-latest";

/// The workspace agent agy runs as (`--agent sovereign`).
const AGY_AGENT: &str = "sovereign";
const AGY_AGENT_FILE: &str = "---
name: sovereign
description: Text-only Windows system companion. Answers in text and proposes PowerShell in sovereign-exec blocks; never runs tools itself.
tools: [search_web]
mainAgent: true
subagent: false
commandExecutionPolicy: off
---
# System Prompt
You are running inside Sovereign AI, a Windows 11 system companion. You cannot run commands, \
read or write files, or open a browser yourself: those tools are disabled, and calling one \
ends your turn with no answer. You may search the web.

To run PowerShell on the user's PC, write it in a fenced code block tagged sovereign-exec. \
Sovereign shows it to the user, runs it through its safety gate as Administrator, and sends \
you the output in the next message. Follow the <sovereign_instructions> in each prompt.
";
/// Session-only permission rules: deny everything that touches the PC. Deny beats any
/// allow rule in the user's own agy settings.
const AGY_DENY_SETTINGS: &str =
    r#"{"permissions":{"deny":["command(*)","write_file(*)","read_file(*)","execute_url(*)","mcp(*)"]}}"#;
/// Appended when a first attempt only tried to use a tool.
const AGY_TOOL_REMINDER: &str = "\n\n<sovereign_reminder>\nYour previous attempt tried to use one of \
your own tools, which Sovereign blocks, so nothing was produced. Do not call tools. Answer in text, \
and put any PowerShell you need run in a ```sovereign-exec block; Sovereign will run it and send \
you the output.\n</sovereign_reminder>";

pub struct Gemini {
    pub model: Option<String>,
    pub workdir: PathBuf,
    /// Fallback when agy is unavailable or not signed in.
    pub api_key: Option<String>,
}

impl AiProvider for Gemini {
    fn id(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { web_search: true }
    }

    fn stream_chat<'a>(
        &'a self,
        request: &'a ChatRequest,
        on_text: TextSink<'a>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            if resolve_agy().is_some() {
                // Track whether agy streamed anything, so a fallback never duplicates text.
                let streamed = std::sync::atomic::AtomicBool::new(false);
                let sink = |t: &str| {
                    streamed.store(true, std::sync::atomic::Ordering::Relaxed);
                    on_text(t);
                };
                match self.via_agy(request, &sink).await {
                    Ok(reply) => return Ok(reply),
                    Err(e) if self.api_key.is_none() || streamed.into_inner() => return Err(e),
                    Err(_) => {} // fall through to the API key
                }
            }
            match &self.api_key {
                Some(key) => self.via_api(key, request, on_text).await,
                None => Err("Gemini isn't set up. Click Gemini › Sign in to sign in with Google \
                             (installs the Antigravity CLI), or add a Gemini API key in Provider settings."
                    .into()),
            }
        })
    }
}

impl Gemini {
    async fn via_agy(&self, request: &ChatRequest, on_text: TextSink<'_>) -> Result<String, String> {
        let agy = resolve_agy().ok_or("Antigravity CLI not found")?;
        install_agy_agent(&self.workdir)?;
        let prompt = format!(
            "<sovereign_instructions>\n{}\n</sovereign_instructions>\n\n{}",
            request.system,
            render_transcript_within(
                &request.messages,
                AGY_PROMPT_BUDGET - AGY_TOOL_REMINDER.len() - request.system.len().min(12_000)
            )
        );

        let mut denied = Vec::new();
        for attempt in 0..2 {
            let prompt = if attempt == 0 { prompt.clone() } else { format!("{prompt}{AGY_TOOL_REMINDER}") };
            let mut cmd = agy.command();
            cmd.args(agy_args(&prompt, self.model.as_deref()));
            cmd.current_dir(&self.workdir);

            let mut parser = AgyStream::default();
            let out = run_streaming(cmd, "", |line| parser.feed(line, on_text)).await?;
            match parser.finish(out.success, &out.stderr, on_text) {
                Err(AgyError::ToolOnly(actions)) => denied = actions,
                Err(AgyError::Failed(e)) => return Err(e),
                Ok(reply) => return Ok(reply),
            }
        }
        Err(format!(
            "Gemini tried to use Antigravity's own {} tool instead of answering, and Sovereign blocks \
             that so every command goes through its safety gate. Ask again, or pick another model.",
            if denied.is_empty() { "command".to_string() } else { denied.join(" / ") }
        ))
    }

    async fn via_api(&self, key: &str, request: &ChatRequest, on_text: TextSink<'_>) -> Result<String, String> {
        // Antigravity model ids mean nothing to the REST API.
        let model = self.model.as_deref().filter(|m| !is_agy_model(m)).unwrap_or(DEFAULT_API_MODEL);
        let body = json!({
            "systemInstruction": { "parts": [{ "text": request.system }] },
            "contents": api_contents(&request.messages),
            "tools": [{ "google_search": {} }],
        });
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let mut resp = client
            .post(format!("{API_BASE}/{model}:streamGenerateContent?alt=sse"))
            .header("x-goog-api-key", key)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Could not reach the Gemini API: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("Gemini API {status}: {}", api_error(&text)));
        }

        let mut sse = SseBuffer::default();
        let mut reply = ApiReply::default();
        while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
            for data in sse.push(&chunk) {
                reply.feed(&data, on_text)?;
            }
        }
        reply.finish(on_text)
    }
}

/// Gemini API turns must alternate user/model; consecutive same-role messages are merged.
fn api_contents(messages: &[ChatMessage]) -> Vec<Value> {
    let mut contents: Vec<(&str, Vec<String>)> = Vec::new();
    for m in messages {
        let (role, text) = match m.role {
            Role::User => ("user", m.content.clone()),
            Role::Tool => ("user", format!("[Command results]\n{}", m.content)),
            Role::Assistant => ("model", m.content.clone()),
        };
        match contents.last_mut() {
            Some((r, parts)) if *r == role => parts.push(text),
            _ => contents.push((role, vec![text])),
        }
    }
    contents
        .into_iter()
        .map(|(role, parts)| {
            json!({ "role": role, "parts": parts.into_iter().map(|t| json!({ "text": t })).collect::<Vec<_>>() })
        })
        .collect()
}

/// agy's command line: the text-only agent, the deny rules, stream-json output, and
/// `--model` only for a chosen model (none means Default).
fn agy_args<'a>(prompt: &'a str, model: Option<&'a str>) -> Vec<&'a str> {
    let mut args = vec![
        "-p",
        prompt,
        "--agent",
        AGY_AGENT,
        "--settings",
        AGY_DENY_SETTINGS,
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
    ];
    if let Some(model) = model {
        args.extend(["--model", model]);
    }
    args
}

/// Writes the workspace agent agy loads for `--agent sovereign` (only when it changed).
fn install_agy_agent(workdir: &std::path::Path) -> Result<(), String> {
    let dir = workdir.join(".agents").join("agents");
    let file = dir.join(format!("{AGY_AGENT}.md"));
    if std::fs::read_to_string(&file).is_ok_and(|s| s == AGY_AGENT_FILE) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&file, AGY_AGENT_FILE))
        .map_err(|e| format!("Couldn't set up the Antigravity agent in {}: {e}", dir.display()))
}

#[derive(Debug)]
enum AgyError {
    /// The model only tried to use agy's own tools (denied), and wrote nothing.
    ToolOnly(Vec<String>),
    Failed(String),
}

/// Collects a reply from `agy --output-format stream-json`: `step_update` events with
/// `step_type: "agent_response"` carry `text_delta`; one `result` event ends the turn,
/// listing in `denied_actions` any tool use headless mode refused.
#[derive(Default)]
struct AgyStream {
    text: String,
    response: Option<String>,
    error: Option<String>,
    denied: Vec<String>,
}

impl AgyStream {
    /// Returns false once the final `result` arrives (nothing more is needed).
    fn feed(&mut self, line: &str, on_text: TextSink<'_>) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return true };
        match v["event"].as_str() {
            Some("step_update") => {
                let step = if v["step_update"].is_object() { &v["step_update"] } else { &v };
                if step["step_type"] == "agent_response"
                    && let Some(t) = step["text_delta"].as_str().filter(|t| !t.is_empty()) {
                        self.text.push_str(t);
                        on_text(t);
                    }
                true
            }
            Some("result") => {
                let r = if v["result"].is_object() { &v["result"] } else { &v };
                for d in r["denied_actions"].as_array().into_iter().flatten() {
                    let action = d["action"].as_str().or(d.as_str()).unwrap_or("tool").to_string();
                    if !self.denied.contains(&action) {
                        self.denied.push(action);
                    }
                }
                if r["status"] == "SUCCESS" {
                    self.response = r["response"].as_str().map(str::to_string);
                } else {
                    let status = r["status"].as_str().unwrap_or("ERROR");
                    let msg = r["error"].as_str().filter(|e| !e.is_empty()).unwrap_or(status);
                    self.error = Some(msg.to_string());
                }
                false
            }
            _ => true,
        }
    }

    fn finish(self, success: bool, stderr: &str, on_text: TextSink<'_>) -> Result<String, AgyError> {
        if let Some(e) = self.error {
            return Err(AgyError::Failed(friendly_agy_error(&e)));
        }
        if !self.text.is_empty() {
            return Ok(self.text);
        }
        if let Some(r) = self.response.filter(|r| !r.is_empty()) {
            on_text(&r);
            return Ok(r);
        }
        let lower = stderr.to_ascii_lowercase();
        if !self.denied.is_empty() || lower.contains("no output produced") || lower.contains("required the") {
            return Err(AgyError::ToolOnly(self.denied));
        }
        if !success || !stderr.is_empty() {
            return Err(AgyError::Failed(friendly_agy_error(stderr)));
        }
        Err(AgyError::Failed("Antigravity returned an empty reply.".into()))
    }
}

fn friendly_agy_error(raw: &str) -> String {
    if let Some(msg) = friendly_invalid_model(raw) {
        return msg;
    }
    if raw.to_ascii_lowercase().contains("authentication") || raw.to_ascii_lowercase().contains("sign in") {
        "Antigravity is not signed in. Click Gemini › Sign in to sign in with Google.".into()
    } else if raw.trim().is_empty() {
        "Antigravity exited without a reply.".into()
    } else {
        format!("Antigravity: {}", raw.trim())
    }
}

/// Collects a reply from the Gemini API's SSE stream, and the web sources it cited.
#[derive(Default)]
struct ApiReply {
    text: String,
    sources: Vec<(String, String)>,
}

impl ApiReply {
    fn feed(&mut self, data: &str, on_text: TextSink<'_>) -> Result<(), String> {
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        if v.get("error").is_some() {
            return Err(format!("Gemini API: {}", api_error(data)));
        }
        let candidate = &v["candidates"][0];
        for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
            if part["thought"].as_bool() == Some(true) {
                continue;
            }
            if let Some(t) = part["text"].as_str() {
                self.text.push_str(t);
                on_text(t);
            }
        }
        for chunk in candidate["groundingMetadata"]["groundingChunks"].as_array().into_iter().flatten() {
            if let (Some(uri), title) = (chunk["web"]["uri"].as_str(), chunk["web"]["title"].as_str())
                && !self.sources.iter().any(|(u, _)| u == uri) {
                    self.sources.push((uri.to_string(), title.unwrap_or(uri).to_string()));
                }
        }
        Ok(())
    }

    fn finish(mut self, on_text: TextSink<'_>) -> Result<String, String> {
        if self.text.trim().is_empty() {
            return Err("Gemini returned an empty reply.".into());
        }
        if !self.sources.is_empty() {
            let mut list = String::from("\n\nSources (Google Search):");
            for (uri, title) in &self.sources {
                list.push_str(&format!("\n- {title}: {uri}"));
            }
            self.text.push_str(&list);
            on_text(&list);
        }
        Ok(self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_stream_json_deltas_and_result() {
        let sink = |_: &str| {};
        let mut p = AgyStream::default();
        let lines = [
            r#"{"event":"init","conversation_id":"c1","init":{"cwd":"x","tools":[],"permission_mode":"request-review"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"user_input"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"app"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"google_search"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"le"}}"#,
        ];
        for l in lines {
            assert!(p.feed(l, &sink));
        }
        assert!(!p.feed(r#"{"event":"result","result":{"status":"SUCCESS","response":"apple"}}"#, &sink));
        assert_eq!(p.finish(true, "", &sink).unwrap(), "apple");
    }

    #[test]
    fn agy_result_without_deltas_is_used_whole() {
        let sink = |_: &str| {};
        let mut p = AgyStream::default();
        p.feed(r#"{"event":"result","result":{"status":"SUCCESS","response":"hello"}}"#, &sink);
        assert_eq!(p.finish(true, "", &sink).unwrap(), "hello");
    }

    #[test]
    fn agy_auth_errors_point_to_sign_in() {
        let sink = |_: &str| {};
        let p = AgyStream::default();
        let Err(AgyError::Failed(e)) = p.finish(false, "Error: authentication required", &sink) else { panic!() };
        assert!(e.contains("Sign in"), "{e}");
    }

    /// The reported bug: the model called `run_command`, headless mode denied it, and the
    /// turn ended empty. That is recognized (so via_agy retries with a reminder).
    #[test]
    fn agy_denied_tool_with_no_text_is_tool_only() {
        let sink = |_: &str| {};
        let mut p = AgyStream::default();
        p.feed(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","target":"Get-CimInstance Win32_VideoController"}]}}"#,
            &sink,
        );
        let Err(AgyError::ToolOnly(actions)) = p.finish(true, "", &sink) else { panic!() };
        assert_eq!(actions, ["command"]);

        let p = AgyStream::default();
        let stderr = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for";
        assert!(matches!(p.finish(false, stderr, &sink), Err(AgyError::ToolOnly(_))));
    }

    #[test]
    fn agy_denied_tool_after_text_keeps_the_text() {
        let sink = |_: &str| {};
        let mut p = AgyStream::default();
        p.feed(r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"Run this:"}}"#, &sink);
        p.feed(r#"{"event":"result","result":{"status":"SUCCESS","denied_actions":[{"action":"command"}]}}"#, &sink);
        assert_eq!(p.finish(true, "", &sink).unwrap(), "Run this:");
    }

    #[test]
    fn agy_runs_as_the_text_only_agent_with_deny_rules() {
        let args = agy_args("hi", None);
        let at = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
        assert_eq!(at("--agent"), "sovereign");
        let settings: Value = serde_json::from_str(at("--settings")).unwrap();
        let deny: Vec<&str> = settings["permissions"]["deny"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for rule in ["command(*)", "write_file(*)", "read_file(*)", "mcp(*)"] {
            assert!(deny.contains(&rule), "{rule}");
        }
        assert!(!args.contains(&"--mode") && !args.contains(&"--model"));
        assert_eq!(agy_args("hi", Some("gemini-4-neon-high")).last(), Some(&"gemini-4-neon-high"));

        let dir = std::env::temp_dir().join(format!("sovereign-agy-agent-{}", std::process::id()));
        install_agy_agent(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(".agents/agents/sovereign.md")).unwrap();
        assert!(text.starts_with("---\nname: sovereign\n") && text.contains("sovereign-exec"));
        assert!(text.contains("commandExecutionPolicy: off"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn api_stream_text_and_grounding_sources() {
        let sink = |_: &str| {};
        let mut r = ApiReply::default();
        r.feed(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Driver 566"}]}}]}"#, &sink).unwrap();
        r.feed(
            r#"{"candidates":[{"content":{"parts":[{"text":".12 is current."}]},"groundingMetadata":{"groundingChunks":[{"web":{"uri":"https://example.com/d","title":"example.com"}}]}}]}"#,
            &sink,
        )
        .unwrap();
        let text = r.finish(&sink).unwrap();
        assert!(text.starts_with("Driver 566.12 is current."));
        assert!(text.contains("- example.com: https://example.com/d"));
    }

    #[test]
    fn api_errors_surface() {
        let sink = |_: &str| {};
        let mut r = ApiReply::default();
        let e = r.feed(r#"{"error":{"code":400,"message":"API key not valid"}}"#, &sink).unwrap_err();
        assert!(e.contains("API key not valid"));
    }

    #[test]
    fn api_turns_alternate() {
        let m = vec![
            ChatMessage { role: Role::User, content: "a".into() },
            ChatMessage { role: Role::Assistant, content: "b".into() },
            ChatMessage { role: Role::Tool, content: "c".into() },
            ChatMessage { role: Role::User, content: "d".into() },
        ];
        let c = api_contents(&m);
        assert_eq!(c.len(), 3);
        assert_eq!(c[2]["role"], "user");
        assert_eq!(c[2]["parts"].as_array().unwrap().len(), 2);
    }

    /// Real Antigravity round trips, with a chosen model and with Default (no `--model`):
    /// `cargo test -- --ignored live_agy`.
    #[tokio::test]
    #[ignore]
    async fn live_agy_round_trip() {
        for model in [Some("gemini-4-neon-high".to_string()), None] {
            let g = Gemini { model: model.clone(), workdir: std::env::temp_dir().join("sovereign-agy-test"), api_key: None };
            let request = ChatRequest {
                system: "Answer in one word.".into(),
                messages: vec![ChatMessage { role: Role::User, content: "Reply with exactly: pong".into() }],
            };
            let streamed = std::sync::Mutex::new(String::new());
            let sink = |t: &str| streamed.lock().unwrap().push_str(t);
            let reply = g.via_agy(&request, &sink).await.unwrap_or_else(|e| panic!("{model:?}: {e}"));
            println!("{model:?} → {reply:?}");
            assert!(reply.to_ascii_lowercase().contains("pong"), "{model:?}: {reply}");
            assert_eq!(*streamed.lock().unwrap(), reply);
        }
    }

    /// The reported bug, live: a hardware question used to make agy call `run_command` and
    /// return nothing. Now it answers with a sovereign-exec block.
    #[tokio::test]
    #[ignore]
    async fn live_agy_hardware_question_proposes_sovereign_exec() {
        let g = Gemini { model: None, workdir: std::env::temp_dir().join("sovereign-agy-test"), api_key: None };
        let request = ChatRequest {
            system: crate::orchestrator::system_prompt(crate::sysadmin::safety::SafetyTier::Confirm, true, None),
            messages: vec![ChatMessage { role: Role::User, content: "What GPU do I have and which driver version is it on?".into() }],
        };
        let reply = g.via_agy(&request, &|_| {}).await.unwrap_or_else(|e| panic!("{e}"));
        println!("{reply}");
        assert!(reply.contains("```sovereign-exec"), "{reply}");
    }

    #[tokio::test]
    #[ignore]
    async fn live_agy_invalid_model_is_explained() {
        let g = Gemini { model: Some("gemini-2.5-pro".into()), workdir: std::env::temp_dir().join("sovereign-agy-test"), api_key: None };
        let request = ChatRequest { system: String::new(), messages: vec![ChatMessage { role: Role::User, content: "hi".into() }] };
        let e = g.via_agy(&request, &|_| {}).await.unwrap_err();
        println!("{e}");
        assert!(e.contains("doesn't recognize") && e.contains("Default (Auto / Latest Flagship)"), "{e}");
    }
}
