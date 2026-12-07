//! Any OpenAI-compatible `/chat/completions` endpoint with server-sent-event streaming:
//! xAI (Grok, `https://api.x.ai/v1`), OpenAI itself, local Ollama (`http://localhost:11434/v1`), LM Studio, vLLM, and others.

use std::time::Duration;

use serde_json::{Value, json};

use super::sse::SseBuffer;
use super::{AiProvider, BoxFuture, ChatRequest, ProviderId, Role, TextSink};

pub struct OpenAiCompatible {
    pub id: ProviderId,
    /// Ends in `/v1` (or the provider's equivalent); `/chat/completions` is appended.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: Option<String>,
}

impl AiProvider for OpenAiCompatible {
    fn id(&self) -> ProviderId {
        self.id
    }

    fn stream_chat<'a>(
        &'a self,
        request: &'a ChatRequest,
        on_text: TextSink<'a>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let model = self.model.as_deref().ok_or(match self.id {
                ProviderId::Ollama => "Choose an Ollama model first (pull one with `ollama pull <model>`).",
                _ => "Set a model for this endpoint in Provider settings.",
            })?;
            if self.id == ProviderId::Xai && self.api_key.is_none() {
                return Err("Add your xAI API key in Provider settings (or set XAI_API_KEY) to chat with Grok.".into());
            }
            if self.base_url.is_empty() {
                return Err("Set an endpoint URL in Provider settings.".into());
            }

            let mut messages = vec![json!({ "role": "system", "content": request.system })];
            for m in &request.messages {
                let (role, content) = match m.role {
                    Role::User => ("user", m.content.clone()),
                    Role::Assistant => ("assistant", m.content.clone()),
                    Role::Tool => ("user", format!("[Command results]\n{}", m.content)),
                };
                messages.push(json!({ "role": role, "content": content }));
            }
            let body = json!({ "model": model, "messages": messages, "stream": true });

            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .map_err(|e| e.to_string())?;
            let mut req = client.post(format!("{}/chat/completions", self.base_url)).json(&body);
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            let mut resp = req.send().await.map_err(|e| format!("Could not reach {}: {e}", self.base_url))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                return Err(format!("{status}: {}", api_error(&text)));
            }

            let mut sse = SseBuffer::default();
            let mut text = String::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                for data in sse.push(&chunk) {
                    if data == "[DONE]" {
                        return Ok(text);
                    }
                    let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
                    if v.get("error").is_some() {
                        return Err(api_error(&data));
                    }
                    if let Some(t) = v["choices"][0]["delta"]["content"].as_str() {
                        text.push_str(t);
                        on_text(t);
                    }
                }
            }
            Ok(text)
        })
    }
}

pub(super) fn api_error(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().or_else(|| v["error"].as_str()).map(str::to_string))
        .unwrap_or_else(|| body.chars().take(300).collect())
}
