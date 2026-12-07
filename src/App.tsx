import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  EVENTS,
  api,
  type AdminStatus,
  type LoginProgress,
  type OutputLine,
  type Proposal,
  type ProposalStatus,
  type ProviderId,
  type ProviderStatus,
  type Role,
  type SafetyTier,
  type StreamPayload,
} from "./lib/api";
import { StatusBar } from "./components/StatusBar";
import { ChatPanel } from "./components/ChatPanel";
import { CommandDrawer } from "./components/CommandDrawer";
import { SettingsDialog } from "./components/SettingsDialog";
import { SelfTestDialog } from "./components/SelfTestDialog";
import "./App.css";

export interface ConsoleLine {
  kind: "stdout" | "stderr";
  text: string;
}

export interface ChatItem {
  id: string;
  role: Role | "error" | "note";
  content: string;
  requestId?: string;
  turn?: number;
  streaming?: boolean;
  results?: { proposalId: string; status: ProposalStatus; report: string }[];
}

const MAX_LINES_PER_RUN = 2000;
const uid = () => crypto.randomUUID();

function stored<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

export default function App() {
  const [admin, setAdmin] = useState<AdminStatus | null>(null);
  const [tier, setTier] = useState<SafetyTier>("confirm");
  const [providers, setProviders] = useState<ProviderStatus[]>([]);
  const [loggingIn, setLoggingIn] = useState<Set<ProviderId>>(new Set());
  const [provider, setProvider] = useState<ProviderId>(() => stored("sovereign.provider", "claude"));
  const [models, setModels] = useState<Record<string, string>>(() => stored("sovereign.models", {}));
  const [items, setItems] = useState<ChatItem[]>([]);
  const [activeRequest, setActiveRequest] = useState<string | null>(null);
  const [proposals, setProposals] = useState<Record<string, Proposal>>({});
  const [order, setOrder] = useState<string[]>([]);
  const [outputs, setOutputs] = useState<Record<string, ConsoleLine[]>>({});
  const [drawerOpen, setDrawerOpen] = useState(true);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [selfTestOpen, setSelfTestOpen] = useState(false);
  const [notice, setNotice] = useState<{ text: string; bad?: boolean } | null>(null);

  const itemsRef = useRef(items);
  itemsRef.current = items;

  // Output lines and text deltas arrive fast; apply them once per animation frame.
  const pendingLines = useRef<Record<string, ConsoleLine[]>>({});
  const pendingDeltas = useRef<Record<string, { requestId: string; turn: number; text: string }>>({});
  const frame = useRef<number | null>(null);

  const flush = useCallback(() => {
    frame.current = null;
    const lines = pendingLines.current;
    const deltas = pendingDeltas.current;
    pendingLines.current = {};
    pendingDeltas.current = {};
    if (Object.keys(lines).length) {
      setOutputs((prev) => {
        const next = { ...prev };
        for (const [id, add] of Object.entries(lines)) {
          const all = (next[id] ?? []).concat(add);
          next[id] = all.length > MAX_LINES_PER_RUN ? all.slice(-MAX_LINES_PER_RUN) : all;
        }
        return next;
      });
    }
    const ds = Object.values(deltas);
    if (ds.length) {
      setItems((prev) =>
        prev.map((it) => {
          const d = ds.find((x) => it.role === "assistant" && it.requestId === x.requestId && it.turn === x.turn);
          return d ? { ...it, content: it.content + d.text } : it;
        }),
      );
    }
  }, []);

  const schedule = useCallback(() => {
    if (frame.current === null) frame.current = requestAnimationFrame(flush);
  }, [flush]);

  const say = useCallback((text: string, bad = false) => setNotice({ text, bad }), []);

  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(() => setNotice(null), 7000);
    return () => clearTimeout(t);
  }, [notice]);

  const refreshProviders = useCallback(() => {
    api
      .providerStatuses()
      .then(setProviders)
      .catch((e) => say(`Could not check providers: ${e}`, true));
  }, [say]);

  // Initial state and event subscriptions.
  useEffect(() => {
    api.adminStatus().then(setAdmin).catch(() => setAdmin(null));
    api.getTier().then(setTier).catch(() => {});
    refreshProviders();

    const subs = [
      listen<OutputLine>(EVENTS.output, ({ payload }) => {
        (pendingLines.current[payload.runId] ??= []).push({ kind: payload.stream, text: payload.line });
        schedule();
      }),

      listen<Proposal>(EVENTS.proposal, ({ payload: p }) => {
        setProposals((prev) => ({ ...prev, [p.id]: p }));
        setOrder((prev) => (prev.includes(p.id) ? prev : [...prev, p.id]));
        if (p.status === "awaitingApproval") {
          setDrawerOpen(true);
          setFocusId(p.id);
        }
      }),

      listen<LoginProgress>(EVENTS.auth, ({ payload }) => {
        setProviders((prev) => prev.map((s) => (s.id === payload.provider ? payload.status : s)));
        if (payload.phase !== "waiting") {
          setLoggingIn((prev) => {
            const next = new Set(prev);
            next.delete(payload.provider);
            return next;
          });
          say(
            payload.phase === "done"
              ? `${payload.status.name} is ready.`
              : `${payload.status.name} sign-in timed out. Try again when you're ready.`,
            payload.phase !== "done",
          );
        }
      }),

      listen<StreamPayload>(EVENTS.stream, ({ payload: e }) => {
        const key = "turn" in e ? `${e.requestId}#${e.turn}` : "";
        switch (e.kind) {
          case "turnStart":
            setItems((prev) =>
              prev.some((it) => it.role === "assistant" && it.requestId === e.requestId && it.turn === e.turn)
                ? prev
                : [...prev, { id: uid(), role: "assistant", content: "", requestId: e.requestId, turn: e.turn, streaming: true }],
            );
            break;
          case "delta": {
            const d = (pendingDeltas.current[key] ??= { requestId: e.requestId, turn: e.turn, text: "" });
            d.text += e.text;
            schedule();
            break;
          }
          case "turnEnd":
            delete pendingDeltas.current[key];
            setItems((prev) =>
              prev.map((it) =>
                it.role === "assistant" && it.requestId === e.requestId && it.turn === e.turn
                  ? { ...it, content: e.text, streaming: false }
                  : it,
              ),
            );
            break;
          case "commandResult": {
            const result = { proposalId: e.proposalId, status: e.status, report: e.report };
            setItems((prev) => {
              const i = prev.findIndex((it) => it.role === "tool" && it.requestId === e.requestId && it.turn === e.turn);
              if (i < 0) {
                return [...prev, { id: uid(), role: "tool", content: e.report, requestId: e.requestId, turn: e.turn, results: [result] }];
              }
              const it = prev[i];
              const next = [...prev];
              next[i] = { ...it, content: `${it.content}\n\n${e.report}`, results: [...(it.results ?? []), result] };
              return next;
            });
            break;
          }
          case "done":
            finishRequest(e.requestId, e.note ? { role: "note", content: e.note } : null);
            break;
          case "error":
            finishRequest(e.requestId, { role: "error", content: e.message });
            break;
          case "cancelled":
            finishRequest(e.requestId, { role: "note", content: "Stopped." });
            break;
        }
      }),
    ];
    return () => {
      subs.forEach((s) => s.then((off) => off()));
      if (frame.current !== null) cancelAnimationFrame(frame.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** Ends a request: drops empty placeholders, stops spinners, and adds a closing message. */
  function finishRequest(requestId: string, closing: { role: "error" | "note"; content: string } | null) {
    setActiveRequest((cur) => (cur === requestId ? null : cur));
    setItems((prev) => {
      const kept = prev
        .filter((it) => !(it.role === "assistant" && it.requestId === requestId && it.streaming && !it.content))
        .map((it) => (it.requestId === requestId && it.streaming ? { ...it, streaming: false } : it));
      return closing ? [...kept, { id: uid(), ...closing }] : kept;
    });
  }

  const send = async (text: string) => {
    if (activeRequest) return;
    const requestId = uid();
    const user: ChatItem = { id: uid(), role: "user", content: text };
    const history = [...itemsRef.current, user]
      .filter((i) => (i.role === "user" || i.role === "assistant" || i.role === "tool") && i.content.trim())
      .map((i) => ({ role: i.role as Role, content: i.content }));

    setItems((prev) => [
      ...prev,
      user,
      { id: uid(), role: "assistant", content: "", requestId, turn: 0, streaming: true },
    ]);
    setActiveRequest(requestId);
    try {
      await api.chatSend(requestId, provider, models[provider]?.trim() || null, history);
    } catch (e) {
      finishRequest(requestId, { role: "error", content: String(e) });
    }
  };

  const stop = async () => {
    if (!activeRequest) return;
    const id = activeRequest;
    await api.chatCancel(id);
    // The chat task is gone; commands it left waiting can no longer be approved.
    setProposals((prev) => {
      const next = { ...prev };
      for (const p of Object.values(prev)) {
        if (p.source === `chat:${id}` && (p.status === "awaitingApproval" || p.status === "analyzing")) {
          next[p.id] = { ...p, status: "expired" };
        }
      }
      return next;
    });
  };

  const selectProvider = (id: ProviderId) => {
    setProvider(id);
    localStorage.setItem("sovereign.provider", JSON.stringify(id));
  };

  const setModel = (m: string) => {
    setModels((prev) => {
      const next = { ...prev, [provider]: m };
      localStorage.setItem("sovereign.models", JSON.stringify(next));
      return next;
    });
  };

  const changeTier = async (t: SafetyTier) => {
    try {
      setTier(await api.setTier(t));
    } catch (e) {
      say(`Could not change tier: ${e}`, true);
    }
  };

  const providerAction = async (p: ProviderStatus) => {
    setLoggingIn((prev) => new Set(prev).add(p.id));
    try {
      say(await api.login(p.id));
    } catch (e) {
      say(String(e), true);
      setLoggingIn((prev) => {
        const next = new Set(prev);
        next.delete(p.id);
        return next;
      });
    }
  };

  const pendingApprovals = order.filter((id) => proposals[id]?.status === "awaitingApproval").length;

  return (
    <div className="app">
      <StatusBar
        admin={admin}
        providers={providers}
        loggingIn={loggingIn}
        active={provider}
        tier={tier}
        onSelect={selectProvider}
        onAction={providerAction}
        onRefresh={refreshProviders}
        onSettings={() => setSettingsOpen(true)}
        onSelfTest={() => setSelfTestOpen(true)}
        onTier={changeTier}
      />
      {notice && (
        <div className={`notice${notice.bad ? " bad" : ""}`} role="status">
          {notice.text}
          <button className="icon-btn" onClick={() => setNotice(null)} aria-label="Dismiss">
            ✕
          </button>
        </div>
      )}
      <main className={`workspace${drawerOpen ? " with-drawer" : ""}`}>
        <ChatPanel
          items={items}
          busy={activeRequest !== null}
          provider={provider}
          model={models[provider] ?? ""}
          providers={providers}
          proposals={proposals}
          tier={tier}
          onSend={send}
          onStop={stop}
          onProvider={selectProvider}
          onModel={setModel}
          onOpenProposal={(id) => {
            setDrawerOpen(true);
            setFocusId(id);
          }}
          onClear={() => setItems([])}
        />
        {drawerOpen ? (
          <CommandDrawer
            proposals={order.map((id) => proposals[id]).filter(Boolean)}
            outputs={outputs}
            focusId={focusId}
            onClose={() => setDrawerOpen(false)}
            onClearOutput={(id) => setOutputs(({ [id]: _, ...rest }) => rest)}
          />
        ) : (
          <button className="drawer-tab" onClick={() => setDrawerOpen(true)}>
            Commands
            {pendingApprovals > 0 && <span className="count warn">{pendingApprovals}</span>}
          </button>
        )}
      </main>
      {settingsOpen && <SettingsDialog onClose={() => setSettingsOpen(false)} onSaved={refreshProviders} />}
      {selfTestOpen && <SelfTestDialog onClose={() => setSelfTestOpen(false)} />}
    </div>
  );
}
