import { useEffect, useRef, useState } from "react";
import {
  MODEL_SUGGESTIONS,
  STATUS_LABEL,
  TIERS,
  type Proposal,
  type ProviderId,
  type ProviderStatus,
  type SafetyTier,
} from "../lib/api";
import type { ChatItem } from "../App";
import { MessageText } from "./MessageText";

interface Props {
  items: ChatItem[];
  busy: boolean;
  provider: ProviderId;
  model: string;
  providers: ProviderStatus[];
  proposals: Record<string, Proposal>;
  tier: SafetyTier;
  onSend: (text: string) => void;
  onStop: () => void;
  onProvider: (id: ProviderId) => void;
  onModel: (model: string) => void;
  onOpenProposal: (id: string) => void;
  onClear: () => void;
}

const STARTERS = [
  "What's using the most CPU and memory right now?",
  "Check my drives: health, free space, and anything worth cleaning up.",
  "Which programs are listening on network ports?",
  "Is my GPU driver current, and what GPU and driver do I have?",
];

export function ChatPanel(props: Props) {
  const { items, busy, provider, model, providers, proposals } = props;
  const [draft, setDraft] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const status = providers.find((p) => p.id === provider);
  const suggestions = provider === "ollama" ? (status?.models ?? []) : MODEL_SUGGESTIONS[provider];
  const tier = TIERS.find((t) => t.id === props.tier);

  useEffect(() => {
    const el = list.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [items]);

  const submit = (text = draft) => {
    const t = text.trim();
    if (!t || busy) return;
    props.onSend(t);
    setDraft("");
    stick.current = true;
  };

  return (
    <section className="chat" aria-label="Chat">
      <div
        className="messages"
        ref={list}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
        }}
      >
        {items.length === 0 ? (
          <div className="welcome">
            <h2>What should we look at?</h2>
            <p className="muted">
              Ask about your PC. The AI can run PowerShell to inspect it and, with your safety tier's say-so,
              fix things.
            </p>
            <div className="starters">
              {STARTERS.map((s) => (
                <button key={s} className="starter" onClick={() => submit(s)} disabled={busy}>
                  {s}
                </button>
              ))}
            </div>
          </div>
        ) : (
          items.map((item) => <Item key={item.id} item={item} proposals={proposals} onOpen={props.onOpenProposal} />)
        )}
      </div>

      <div className="composer">
        <div className="composer-bar">
          <select
            value={provider}
            onChange={(e) => props.onProvider(e.currentTarget.value as ProviderId)}
            aria-label="AI provider"
          >
            {(providers.length ? providers : [{ id: provider, name: provider, ready: false } as ProviderStatus]).map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
                {p.ready ? "" : " (not ready)"}
              </option>
            ))}
          </select>
          <input
            className="model-input"
            list="model-suggestions"
            value={model}
            placeholder="default model"
            spellCheck={false}
            aria-label="Model"
            onChange={(e) => props.onModel(e.currentTarget.value)}
          />
          <datalist id="model-suggestions">
            {suggestions.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
          <span className={`tier-hint t-${props.tier}`}>
            Tier {tier?.n} · {tier?.label}
          </span>
          {items.length > 0 && (
            <button className="link-btn" onClick={props.onClear} disabled={busy}>
              New chat
            </button>
          )}
        </div>
        {status && !status.ready && (
          <div className="composer-warn">
            {status.name} isn't ready: {status.detail}. Use the button in the top bar.
          </div>
        )}
        <div className="composer-row">
          <textarea
            value={draft}
            rows={2}
            placeholder="Ask Sovereign…  (Enter to send, Shift + Enter for a new line)"
            onChange={(e) => setDraft(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                submit();
              }
            }}
          />
          {busy ? (
            <button className="danger send" onClick={props.onStop}>
              Stop
            </button>
          ) : (
            <button className="primary send" onClick={() => submit()} disabled={!draft.trim()}>
              Send
            </button>
          )}
        </div>
      </div>
    </section>
  );
}

function Item({
  item,
  proposals,
  onOpen,
}: {
  item: ChatItem;
  proposals: Record<string, Proposal>;
  onOpen: (id: string) => void;
}) {
  switch (item.role) {
    case "user":
      return <div className="msg user">{item.content}</div>;
    case "assistant":
      return (
        <div className="msg assistant">
          {item.content ? <MessageText text={item.content} /> : item.streaming ? <span className="typing" /> : null}
        </div>
      );
    case "tool":
      return (
        <div className="msg tool">
          {(item.results ?? []).map((r) => {
            const p = proposals[r.proposalId];
            const status = p?.status ?? r.status;
            return (
              <button key={r.proposalId} className="tool-row" onClick={() => onOpen(r.proposalId)}>
                <span className={`chip s-${status}`}>{STATUS_LABEL[status]}</span>
                <code>{(p?.command ?? "").split("\n")[0]}</code>
                <span className="muted small">details ›</span>
              </button>
            );
          })}
        </div>
      );
    case "error":
      return <div className="msg error-msg">{item.content}</div>;
    case "note":
      return <div className="msg note">{item.content}</div>;
  }
}
