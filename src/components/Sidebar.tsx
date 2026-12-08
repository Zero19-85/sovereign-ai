import { useState } from "react";
import type { ThreadSummary } from "../lib/api";
import { DECKS, type DeckId } from "../lib/decks";
import { ago } from "../lib/format";
import { DeckIcon } from "./Icons";

interface Props {
  open: boolean;
  threads: ThreadSummary[];
  activeThread: string;
  activeDeck: DeckId | null;
  busy: boolean;
  query: string;
  onToggle: () => void;
  onNewChat: () => void;
  onDeck: (id: DeckId) => void;
  onOpenThread: (id: string) => void;
  onRename: (id: string, title: string) => void;
  onDelete: (id: string) => void;
  onQuery: (q: string) => void;
}

const PROVIDER_NAME: Record<string, string> = {
  claude: "Claude",
  gemini: "Gemini",
  xai: "Grok",
  ollama: "Ollama",
  openai: "Custom",
};

export function Sidebar(props: Props) {
  const { open, threads, activeThread, activeDeck, busy } = props;

  if (!open) {
    return (
      <nav className="sidebar collapsed" aria-label="Sidebar">
        <button className="icon-btn" title="Show chats and workloads" aria-label="Expand sidebar" onClick={props.onToggle}>
          ☰
        </button>
        <button className="icon-btn" title="New session" aria-label="New session" onClick={props.onNewChat} disabled={busy}>
          ＋
        </button>
        {DECKS.map((d) => (
          <button
            key={d.id}
            className={`icon-btn deck-icon${activeDeck === d.id ? " on" : ""}`}
            title={d.name}
            aria-label={`${d.name} deck`}
            onClick={() => props.onDeck(d.id)}
          >
            <DeckIcon id={d.id} />
          </button>
        ))}
      </nav>
    );
  }

  return (
    <nav className="sidebar" aria-label="Sidebar">
      <div className="side-head">
        <button className="icon-btn" title="Collapse sidebar" aria-label="Collapse sidebar" onClick={props.onToggle}>
          ☰
        </button>
        <button className="primary new-chat" onClick={props.onNewChat} disabled={busy}>
          <span aria-hidden>＋</span> New session
        </button>
      </div>

      <div className="side-section">
        <h3>Workloads</h3>
        {DECKS.map((d) => (
          <button
            key={d.id}
            className={`deck-link${activeDeck === d.id ? " on" : ""}`}
            aria-current={activeDeck === d.id ? "page" : undefined}
            onClick={() => props.onDeck(d.id)}
          >
            <span className="deck-glyph">
              <DeckIcon id={d.id} />
            </span>
            {d.name}
          </button>
        ))}
      </div>

      <div className="side-section history">
        <h3>Chats</h3>
        <input
          className="history-search"
          type="search"
          placeholder="Search chats…"
          aria-label="Search chats"
          value={props.query}
          onChange={(e) => props.onQuery(e.currentTarget.value)}
        />
        <ul className="thread-list" aria-label="Saved chats">
          {threads.length === 0 && (
            <li className="muted small empty">{props.query ? "No chats match." : "Your chats are saved here."}</li>
          )}
          {threads.map((t) => (
            <ThreadRow
              key={t.id}
              t={t}
              active={t.id === activeThread && !activeDeck}
              busy={busy}
              onOpen={() => props.onOpenThread(t.id)}
              onRename={(title) => props.onRename(t.id, title)}
              onDelete={() => props.onDelete(t.id)}
            />
          ))}
        </ul>
      </div>
    </nav>
  );
}

function ThreadRow(props: {
  t: ThreadSummary;
  active: boolean;
  busy: boolean;
  onOpen: () => void;
  onRename: (title: string) => void;
  onDelete: () => void;
}) {
  const { t, active, busy } = props;
  const [editing, setEditing] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);

  if (editing !== null) {
    const commit = () => {
      if (editing.trim() && editing.trim() !== t.title) props.onRename(editing.trim());
      setEditing(null);
    };
    return (
      <li className="thread editing">
        <input
          autoFocus
          aria-label="Chat title"
          value={editing}
          onChange={(e) => setEditing(e.currentTarget.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") commit();
            if (e.key === "Escape") setEditing(null);
          }}
        />
      </li>
    );
  }

  return (
    <li className={`thread${active ? " on" : ""}`}>
      <button className="thread-main" onClick={props.onOpen} disabled={busy && !active} title={t.title}>
        <span className="thread-title">{t.title}</span>
        <span className="thread-meta">
          {PROVIDER_NAME[t.provider] ?? t.provider} · {ago(t.updatedAt)}
        </span>
      </button>
      {confirm ? (
        <span className="thread-confirm">
          <button className="danger small-btn" onClick={props.onDelete}>
            Delete
          </button>
          <button className="ghost small-btn" onClick={() => setConfirm(false)}>
            Keep
          </button>
        </span>
      ) : (
        <span className="thread-actions">
          <button className="icon-btn" title="Rename" aria-label={`Rename ${t.title}`} onClick={() => setEditing(t.title)}>
            ✎
          </button>
          <button
            className="icon-btn"
            title="Delete"
            aria-label={`Delete ${t.title}`}
            onClick={() => setConfirm(true)}
            disabled={busy && active}
          >
            🗑
          </button>
        </span>
      )}
    </li>
  );
}
