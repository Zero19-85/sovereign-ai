//! Pluggable AI providers.
//!
//! Every backend implements [`AiProvider`]: it receives a system prompt plus the
//! conversation, streams text chunks through a callback as they arrive, and returns the
//! complete reply. Providers never execute anything themselves; commands in a reply are
//! extracted and run by the orchestrator through the safety gate.
//!
//! - [`claude::ClaudeCode`]: the Claude Code CLI, signed in with the user's Claude account.
//! - [`gemini::Gemini`]: Google Antigravity (`agy`) signed in with a Google account, or the
//!   Gemini API with an API key, both with Google Search grounding.
//! - [`openai_compat::OpenAiCompatible`]: any `/v1/chat/completions` endpoint: xAI (Grok),
//!   OpenAI, local Ollama, LM Studio, vLLM, and so on.
//!
//! [`catalog`] builds each provider's model menu.

pub mod catalog;
pub mod claude;
pub mod gemini;
pub mod openai_compat;
mod sse;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

use crate::settings::ProviderSettings;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Receives each chunk of streamed text.
pub type TextSink<'a> = &'a (dyn Fn(&str) + Send + Sync);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Claude,
    Gemini,
    Xai,
    Ollama,
    Openai,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Claude => "claude",
            ProviderId::Gemini => "gemini",
            ProviderId::Xai => "xai",
            ProviderId::Ollama => "ollama",
            ProviderId::Openai => "openai",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    /// Results of commands the assistant asked to run, sent back as the next user turn.
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub system: String,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// The model can search the web on its own (Gemini's Google Search grounding).
    pub web_search: bool,
}

pub trait AiProvider: Send + Sync {
    fn id(&self) -> ProviderId;

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    /// Streams the reply to `on_text` chunk by chunk and resolves with the whole reply.
    fn stream_chat<'a>(
        &'a self,
        request: &'a ChatRequest,
        on_text: TextSink<'a>,
    ) -> BoxFuture<'a, Result<String, String>>;
}

/// The model a chat should use. `requested`: `None` means "the saved choice";
/// `Some("")` means Default (Auto), even if a specific model is saved. Returns `None` for
/// Default, so CLIs get no `--model` at all.
pub fn resolve_model(requested: Option<&str>, saved: &str) -> Option<String> {
    let m = requested.unwrap_or(saved).trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// Builds the provider for one chat; see [`resolve_model`] for `model`.
pub fn build_provider(
    id: ProviderId,
    settings: &ProviderSettings,
    model: Option<String>,
    workdir: PathBuf,
) -> Box<dyn AiProvider> {
    let pick = |saved: &str| resolve_model(model.as_deref(), saved);
    match id {
        ProviderId::Claude => Box::new(claude::ClaudeCode { model: pick(&settings.claude_model), workdir }),
        ProviderId::Gemini => Box::new(gemini::Gemini {
            model: pick(&settings.gemini_model),
            workdir,
            api_key: settings.gemini_key(),
        }),
        ProviderId::Xai => Box::new(openai_compat::OpenAiCompatible {
            id,
            base_url: catalog::XAI_BASE_URL.into(),
            api_key: settings.xai_key(),
            // The API needs a model: Default means the newest flagship Grok.
            model: pick(&settings.xai_model).or_else(|| Some(catalog::xai_auto_model())),
        }),
        ProviderId::Ollama => Box::new(openai_compat::OpenAiCompatible {
            id,
            base_url: format!("{}/v1", settings.ollama_base_url.trim_end_matches('/')),
            api_key: None,
            model: pick(&settings.ollama_model),
        }),
        ProviderId::Openai => Box::new(openai_compat::OpenAiCompatible {
            id,
            base_url: settings.openai_base_url.trim_end_matches('/').to_string(),
            api_key: Some(settings.openai_api_key.clone()).filter(|k| !k.is_empty()),
            model: pick(&settings.openai_model),
        }),
    }
}

/// Flattens a conversation into one prompt, for CLIs that take a single message.
pub fn render_transcript(messages: &[ChatMessage]) -> String {
    if let [only] = messages
        && only.role == Role::User {
            return only.content.clone();
        }
    let mut out = String::from("Conversation so far:\n\n");
    for m in messages {
        out.push_str(label(m.role));
        out.push_str(m.content.trim());
        out.push_str("\n\n");
    }
    out.push_str("Write the Assistant's next reply.");
    out
}

/// Like [`render_transcript`], but drops the oldest turns so the result fits in
/// `max_chars` (for CLIs that take the prompt as a command-line argument).
pub fn render_transcript_within(messages: &[ChatMessage], max_chars: usize) -> String {
    let full = render_transcript(messages);
    if full.chars().count() <= max_chars {
        return full;
    }
    for start in 1..messages.len() {
        let mut out = String::from("Conversation so far (earlier turns omitted):\n\n");
        for m in &messages[start..] {
            out.push_str(label(m.role));
            out.push_str(m.content.trim());
            out.push_str("\n\n");
        }
        out.push_str("Write the Assistant's next reply.");
        if out.chars().count() <= max_chars {
            return out;
        }
    }
    // Even the last message alone is too long: keep its end, where the question usually is.
    let last = messages.last().map(|m| m.content.as_str()).unwrap_or("");
    let tail: String = last.chars().rev().take(max_chars.saturating_sub(40)).collect::<Vec<_>>().into_iter().rev().collect();
    format!("[message truncated]\n{tail}")
}

fn label(role: Role) -> &'static str {
    match role {
        Role::User => "[User]\n",
        Role::Assistant => "[Assistant]\n",
        Role::Tool => "[Command results]\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: Role, content: &str) -> ChatMessage {
        ChatMessage { role, content: content.into() }
    }

    #[test]
    fn default_auto_overrides_a_saved_model_and_sends_none() {
        assert_eq!(resolve_model(Some(""), "gemini-4-neon-high"), None);
        assert_eq!(resolve_model(Some("  "), "claude-opus-5-5"), None);
        assert_eq!(resolve_model(None, "gemini-4-neon-high").as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(resolve_model(None, ""), None);
        assert_eq!(resolve_model(Some("grok-4.3"), "").as_deref(), Some("grok-4.3"));
    }

    #[test]
    fn xai_default_is_a_concrete_flagship_model() {
        let p = build_provider(ProviderId::Xai, &ProviderSettings::default(), Some(String::new()), PathBuf::new());
        assert_eq!(p.id(), ProviderId::Xai);
    }

    #[test]
    fn single_user_message_is_sent_as_is() {
        assert_eq!(render_transcript(&[msg(Role::User, "hi")]), "hi");
    }

    #[test]
    fn transcript_labels_every_turn() {
        let t = render_transcript(&[
            msg(Role::User, "check disk"),
            msg(Role::Assistant, "running"),
            msg(Role::Tool, "C: 40% free"),
        ]);
        assert!(t.contains("[User]\ncheck disk") && t.contains("[Command results]\nC: 40% free"));
        assert!(t.ends_with("Write the Assistant's next reply."));
    }

    #[test]
    fn long_transcripts_drop_the_oldest_turns_first() {
        let big = "x".repeat(5000);
        let m = vec![msg(Role::User, &big), msg(Role::Assistant, &big), msg(Role::User, "latest question")];
        let t = render_transcript_within(&m, 6000);
        assert!(t.chars().count() <= 6000);
        assert!(t.contains("earlier turns omitted") && t.contains("latest question"));
    }
}
