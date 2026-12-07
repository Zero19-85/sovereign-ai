//! Gemini, two ways, both with Google Search grounding:
//!
//! 1. **Google Antigravity CLI (`agy`)**, signed in with a personal Google account. Runs
//!    headless: `agy -p <prompt> --output-format stream-json --mode plan`. `plan` mode is
//!    read-only, so agy never edits files or runs commands itself; commands it proposes
//!    come back in the reply and go through Sovereign's safety gate like any other
//!    provider's. (Without `--mode`, recent agy versions default `-p` runs to `auto`.)
//! 2. **Gemini API** with an API key (saved in settings or `GEMINI_API_KEY`), used when agy
//!    is not installed or not signed in: `streamGenerateContent` with the `google_search` tool.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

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
        let prompt = format!(
            "<sovereign_instructions>\n{}\n</sovereign_instructions>\n\n{}",
            request.system,
            render_transcript_within(&request.messages, AGY_PROMPT_BUDGET - request.system.len().min(12_000))
        );
        let mut cmd = agy.command();
        cmd.args(["-p", &prompt, "--output-format", "stream-json", "--mode", "plan", "--disable-slash-commands"]);
        if let Some(model) = &self.model {
            cmd.args(["--model", model]);
        }
        std::fs::create_dir_all(&self.workdir).ok();
        cmd.current_dir(&self.workdir);

        let mut parser = AgyStream::default();
        let out = run_streaming(cmd, "", |line| parser.feed(line, on_text)).await?;
        parser.finish(out.success, &out.stderr, on_text)
    }

    async fn via_api(&self, key: &str, request: &ChatRequest, on_text: TextSink<'_>) -> Result<String, String> {
        let model = self.model.as_deref().unwrap_or(DEFAULT_API_MODEL);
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

/// Collects a reply from `agy --output-format stream-json`: `step_update` events with
/// `step_type: "agent_response"` carry `text_delta`; one `result` event ends the turn.
#[derive(Default)]
struct AgyStream {
    text: String,
    response: Option<String>,
    error: Option<String>,
}

impl AgyStream {
    /// Returns false once the final `result` arrives (nothing more is needed).
    fn feed(&mut self, line: &str, on_text: TextSink<'_>) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return true };
        match v["event"].as_str() {
            Some("step_update") => {
                let step = if v["step_update"].is_object() { &v["step_update"] } else { &v };
                if step["step_type"] == "agent_response" {
                    if let Some(t) = step["text_delta"].as_str().filter(|t| !t.is_empty()) {
                        self.text.push_str(t);
                        on_text(t);
                    }
                }
                true
            }
            Some("result") => {
                let r = if v["result"].is_object() { &v["result"] } else { &v };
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

    fn finish(self, success: bool, stderr: &str, on_text: TextSink<'_>) -> Result<String, String> {
        if let Some(e) = self.error {
            return Err(friendly_agy_error(&e));
        }
        if !self.text.is_empty() {
            return Ok(self.text);
        }
        if let Some(r) = self.response.filter(|r| !r.is_empty()) {
            on_text(&r);
            return Ok(r);
        }
        if !success || !stderr.is_empty() {
            return Err(friendly_agy_error(stderr));
        }
        Err("Antigravity returned an empty reply.".into())
    }
}

fn friendly_agy_error(raw: &str) -> String {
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
            if let (Some(uri), title) = (chunk["web"]["uri"].as_str(), chunk["web"]["title"].as_str()) {
                if !self.sources.iter().any(|(u, _)| u == uri) {
                    self.sources.push((uri.to_string(), title.unwrap_or(uri).to_string()));
                }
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
        let e = p.finish(false, "Error: authentication required", &sink).unwrap_err();
        assert!(e.contains("Sign in"), "{e}");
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
}
