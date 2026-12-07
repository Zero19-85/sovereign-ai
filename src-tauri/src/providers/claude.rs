//! Claude through the Claude Code CLI, using the account it is signed in with.
//!
//! Runs `claude -p --output-format stream-json --include-partial-messages` with every
//! built-in tool, MCP server and settings file turned off (`--tools ""`), so Claude can only
//! answer in text. Commands it wants to run come back in the reply and go through the
//! safety gate like any other provider's.

use std::path::PathBuf;

use serde_json::Value;

use super::{AiProvider, BoxFuture, ChatRequest, ProviderId, TextSink, render_transcript};
use crate::cli::{resolve_cli, run_streaming};

pub struct ClaudeCode {
    pub model: Option<String>,
    /// Neutral working directory, so no project CLAUDE.md is picked up.
    pub workdir: PathBuf,
}

impl AiProvider for ClaudeCode {
    fn id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn stream_chat<'a>(
        &'a self,
        request: &'a ChatRequest,
        on_text: TextSink<'a>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let cli = resolve_cli("claude").ok_or(
                "Claude Code CLI not found. Use the Claude sign-in button to install it.",
            )?;
            let mut cmd = cli.command();
            cmd.args([
                "-p",
                "--output-format",
                "stream-json",
                "--include-partial-messages",
                "--verbose",
                "--tools",
                "",
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--system-prompt",
                &request.system,
            ]);
            if let Some(model) = &self.model {
                cmd.args(["--model", model]);
            }
            std::fs::create_dir_all(&self.workdir).ok();
            cmd.current_dir(&self.workdir);

            let mut parser = StreamJson::default();
            let prompt = render_transcript(&request.messages);
            let out = run_streaming(cmd, &prompt, |line| {
                parser.feed(line, on_text);
                true
            })
            .await?;
            parser.finish(out.success, &out.stderr, on_text)
        })
    }
}

/// Collects the reply from Claude Code's `stream-json` events.
#[derive(Default)]
struct StreamJson {
    text: String,
    result: Option<String>,
    error: Option<String>,
}

impl StreamJson {
    fn feed(&mut self, line: &str, on_text: TextSink<'_>) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        match v["type"].as_str() {
            Some("stream_event") => {
                let event = &v["event"];
                if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta" {
                    if let Some(t) = event["delta"]["text"].as_str() {
                        self.text.push_str(t);
                        on_text(t);
                    }
                }
            }
            Some("result") => {
                let message = v["result"].as_str().map(str::to_string);
                if v["is_error"].as_bool() == Some(true) {
                    self.error = message.or_else(|| Some(v["subtype"].to_string()));
                } else {
                    self.result = message;
                }
            }
            _ => {}
        }
    }

    fn finish(self, success: bool, stderr: &str, on_text: TextSink<'_>) -> Result<String, String> {
        if let Some(e) = self.error {
            return Err(format!("Claude: {e}"));
        }
        if !self.text.is_empty() {
            return Ok(self.text);
        }
        // No partial messages arrived (older CLI): use the final result whole.
        if let Some(r) = self.result.filter(|r| !r.is_empty()) {
            on_text(&r);
            return Ok(r);
        }
        if !success {
            return Err(format!("Claude Code exited with an error. {stderr}").trim().to_string());
        }
        Err("Claude returned an empty reply.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn text_deltas_stream_and_thinking_is_ignored() {
        let seen = Mutex::new(String::new());
        let sink = |t: &str| seen.lock().unwrap().push_str(t);
        let mut p = StreamJson::default();
        for line in [
            r#"{"type":"system","subtype":"init","tools":[]}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"p"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ong"}}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"pong"}"#,
        ] {
            p.feed(line, &sink);
        }
        assert_eq!(p.finish(true, "", &sink).unwrap(), "pong");
        assert_eq!(*seen.lock().unwrap(), "pong");
    }

    /// Live call through the signed-in Claude Code CLI: `cargo test -- --ignored live_`.
    #[tokio::test]
    #[ignore]
    async fn live_claude_round_trip() {
        let provider = ClaudeCode {
            model: Some("haiku".into()),
            workdir: std::env::temp_dir().join("sovereign-live-test"),
        };
        let request = ChatRequest {
            system: "You are a test responder.\nFollow the user's formatting exactly.".into(),
            messages: vec![super::super::ChatMessage {
                role: super::super::Role::User,
                content: "Reply with exactly this block and nothing else:\n```sovereign-exec\nGet-Date\n```".into(),
            }],
        };
        let chunks = Mutex::new(0);
        let sink = |_: &str| *chunks.lock().unwrap() += 1;
        let reply = provider.stream_chat(&request, &sink).await.unwrap();
        assert_eq!(crate::orchestrator::extract_commands(&reply), vec!["Get-Date".to_string()], "{reply}");
        assert!(*chunks.lock().unwrap() >= 1);
    }

    #[test]
    fn error_results_become_errors() {
        let sink = |_: &str| {};
        let mut p = StreamJson::default();
        p.feed(r#"{"type":"result","subtype":"error","is_error":true,"result":"Not logged in"}"#, &sink);
        assert_eq!(p.finish(false, "", &sink).unwrap_err(), "Claude: Not logged in");
    }
}
