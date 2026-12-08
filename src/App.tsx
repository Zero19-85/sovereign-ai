import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  EVENTS,
  MODEL_FIELD,
  api,
  type AdminStatus,
  type HardwareProfile,
  type LiveMetrics,
  type LoginProgress,
  type ModelCatalog,
  type OutputLine,
  type Proposal,
  type ProposalStatus,
  type ProviderId,
  type ProviderSettings,
  type ProviderStatus,
  type QuickBoxStatus,
  type QuickSubmit,
  type Role,
  type SafetyTier,
  type StoredMessage,
  type StreamPayload,
  type ThreadSummary,
} from "./lib/api";
import { DECKS, isDeckId, type DeckId } from "./lib/decks";
import { StatusBar } from "./components/StatusBar";
import { ChatPanel } from "./components/ChatPanel";
import { CommandDrawer } from "./components/CommandDrawer";
import { SettingsDialog } from "./components/SettingsDialog";
import { SelfTestDialog } from "./components/SelfTestDialog";
import { Sidebar } from "./components/Sidebar";
import { DeckPanel } from "./components/DeckPanel";
import { SystemPanel } from "./components/SystemPanel";
import {
  PREF_DEEP_BLACK,
  PREF_THEME,
  appearanceFromPrefs,
  applyAppearance,
  cachedAppearance,
  type Appearance,
} from "./lib/theme";
import "./App.css";

export interface ConsoleLine {
  kind: "stdout" | "stderr";
  text: string;
}

export interface CommandResultItem {
  proposalId: string;
  status: ProposalStatus;
  report: string;
  command?: string;
}

export interface ChatItem {
  id: string;
  role: Role | "error" | "note";
  content: string;
  requestId?: string;
  turn?: number;
  streaming?: boolean;
  results?: CommandResultItem[];
}

const MAX_LINES_PER_RUN = 2000;
const LIVE_POLL_MS = 3000;
const PROVIDER_IDS: ProviderId[] = ["claude", "gemini", "xai", "ollama", "openai"];
const uid = () => crypto.randomUUID();

/** Rebuilds chat items from saved history rows. */
export function itemsFromHistory(messages: StoredMessage[]): ChatItem[] {
  return messages.map((m) => {
    const item: ChatItem = { id: `db-${m.id}`, role: m.role, content: m.content };
    if (m.role === "tool" && Array.isArray(m.meta)) {
      item.results = (m.meta as CommandResultItem[]).filter((r) => r && typeof r.proposalId === "string");
    }
    return item;
  });
}

export default function App() {
  const [admin, setAdmin] = useState<AdminStatus | null>(null);
  const [tier, setTier] = useState<SafetyTier>("confirm");
  const [providers, setProviders] = useState<ProviderStatus[]>([]);
  const [loggingIn, setLoggingIn] = useState<Set<ProviderId>>(new Set());
  const [provider, setProvider] = useState<ProviderId>("claude");
  const [settings, setSettings] = useState<ProviderSettings | null>(null);
  const [catalogs, setCatalogs] = useState<Partial<Record<ProviderId, ModelCatalog>>>({});
  const [items, setItems] = useState<ChatItem[]>([]);
  const [threadId, setThreadId] = useState<string>(uid);
  const [threads, setThreads] = useState<ThreadSummary[]>([]);
  const [query, setQuery] = useState("");
  const [deck, setDeck] = useState<DeckId | null>(null);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [hardware, setHardware] = useState<HardwareProfile | null>(null);
  const [hardwareError, setHardwareError] = useState<string | null>(null);
  const [live, setLive] = useState<LiveMetrics | null>(null);
  const [quick, setQuick] = useState<QuickBoxStatus | null>(null);
  const [expanding, setExpanding] = useState(false);
  const [activeRequest, setActiveRequest] = useState<string | null>(null);
  const [proposals, setProposals] = useState<Record<string, Proposal>>({});
  const [order, setOrder] = useState<string[]>([]);
  const [outputs, setOutputs] = useState<Record<string, ConsoleLine[]>>({});
  const [drawerOpen, setDrawerOpen] = useState(true);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [selfTestOpen, setSelfTestOpen] = useState(false);
  const [notice, setNotice] = useState<{ text: string; bad?: boolean } | null>(null);
  const [appearance, setAppearance] = useState<Appearance>(cachedAppearance);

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

  const refreshThreads = useCallback((q = "") => {
    api
      .historyList(q)
      .then(setThreads)
      .catch(() => {});
  }, []);

  const loadCatalog = useCallback((id: ProviderId, refresh = false) => {
    api
      .modelCatalog(id, refresh)
      .then((c) => setCatalogs((prev) => ({ ...prev, [id]: c })))
      .catch(() => {});
  }, []);

  const loadHardware = useCallback((refresh = false) => {
    setHardwareError(null);
    api
      .hardware(refresh)
      .then(setHardware)
      .catch((e) => setHardwareError(String(e)));
  }, []);

  // Initial state and event subscriptions.
  useEffect(() => {
    api.adminStatus().then(setAdmin).catch(() => setAdmin(null));
    api.getTier().then(setTier).catch(() => {});
    api.getSettings().then(setSettings).catch(() => {});
    api.quickStatus().then(setQuick).catch(() => {});
    api
      .getPrefs()
      .then((p) => {
        if (PROVIDER_IDS.includes(p.activeProvider as ProviderId)) setProvider(p.activeProvider as ProviderId);
        if (p["sidebar.open"] === "false") setSidebarOpen(false);
        const a = appearanceFromPrefs(p);
        setAppearance(a);
        applyAppearance(a);
      })
      .catch(() => {});
    refreshProviders();
    refreshThreads();
    loadHardware();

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
          if (payload.phase === "done") loadCatalog(payload.provider, true);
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
            const result = { proposalId: e.proposalId, status: e.status, report: e.report, command: e.command };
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

      listen<QuickBoxStatus>(EVENTS.quickState, ({ payload }) => setQuick(payload)),

      listen<QuickSubmit>(EVENTS.quickSubmit, ({ payload }) => {
        setExpanding(true);
        setTimeout(() => setExpanding(false), 400);
        quickRef.current(payload);
      }),
    ];
    return () => {
      subs.forEach((s) => s.then((off) => off()));
      if (frame.current !== null) cancelAnimationFrame(frame.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The model menu for the active provider.
  useEffect(() => {
    if (!catalogs[provider]) loadCatalog(provider);
  }, [provider, catalogs, loadCatalog]);

  // Live CPU / memory / disk gauges while a deck is open.
  useEffect(() => {
    if (!deck) return;
    let stopped = false;
    const tick = () =>
      api
        .liveMetrics()
        .then((m) => !stopped && setLive(m))
        .catch(() => {});
    tick();
    const t = setInterval(tick, LIVE_POLL_MS);
    return () => {
      stopped = true;
      clearInterval(t);
    };
  }, [deck]);

  // Search saved chats as the user types (debounced).
  useEffect(() => {
    const t = setTimeout(() => refreshThreads(query), 200);
    return () => clearTimeout(t);
  }, [query, refreshThreads]);

  /** Ends a request: drops empty placeholders, stops spinners, and adds a closing message. */
  function finishRequest(requestId: string, closing: { role: "error" | "note"; content: string } | null) {
    setActiveRequest((cur) => (cur === requestId ? null : cur));
    setItems((prev) => {
      const kept = prev
        .filter((it) => !(it.role === "assistant" && it.requestId === requestId && it.streaming && !it.content))
        .map((it) => (it.requestId === requestId && it.streaming ? { ...it, streaming: false } : it));
      return closing ? [...kept, { id: uid(), ...closing }] : kept;
    });
    refreshThreadsRef.current();
  }

  const model = settings ? settings[MODEL_FIELD[provider]] : "";

  const send = async (text: string, opts: { fresh?: boolean; alwaysConfirm?: boolean } = {}) => {
    if (activeRequest) {
      say("Wait for the current reply to finish, or press Stop.", true);
      return;
    }
    const fresh = opts.fresh ?? false;
    const thread = fresh ? uid() : threadId;
    const requestId = uid();
    const user: ChatItem = { id: uid(), role: "user", content: text };
    const base = fresh ? [] : itemsRef.current;
    const history = [...base, user]
      .filter((i) => (i.role === "user" || i.role === "assistant" || i.role === "tool") && i.content.trim())
      .map((i) => ({ role: i.role as Role, content: i.content }));

    if (fresh) setThreadId(thread);
    setDeck(null);
    setItems([...base, user, { id: uid(), role: "assistant", content: "", requestId, turn: 0, streaming: true }]);
    setActiveRequest(requestId);
    try {
      await api.chatSend(requestId, provider, model, history, thread, opts.alwaysConfirm ?? false);
      refreshThreads(query);
    } catch (e) {
      finishRequest(requestId, { role: "error", content: String(e) });
    }
  };

  // Listeners registered once call the latest versions of these.
  const refreshThreadsRef = useRef(() => {});
  refreshThreadsRef.current = () => refreshThreads(query);
  const quickRef = useRef<(p: QuickSubmit) => void>(() => {});
  quickRef.current = (p: QuickSubmit) => {
    if (p.text) {
      send(p.text, { fresh: true });
    } else if (p.deck && isDeckId(p.deck)) {
      setDeck(p.deck);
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

  const newChat = () => {
    if (activeRequest) return;
    setItems([]);
    setThreadId(uid());
    setDeck(null);
  };

  const openThread = async (id: string) => {
    if (activeRequest) return;
    try {
      const { thread, messages } = await api.historyLoad(id);
      setItems(itemsFromHistory(messages));
      setThreadId(thread.id);
      setDeck(null);
      if (PROVIDER_IDS.includes(thread.provider as ProviderId)) selectProvider(thread.provider as ProviderId);
    } catch (e) {
      say(String(e), true);
      refreshThreads(query);
    }
  };

  const renameThread = async (id: string, title: string) => {
    try {
      await api.historyRename(id, title);
    } catch (e) {
      say(String(e), true);
    }
    refreshThreads(query);
  };

  const deleteThread = async (id: string) => {
    try {
      await api.historyDelete(id);
      if (id === threadId) newChat();
    } catch (e) {
      say(String(e), true);
    }
    refreshThreads(query);
  };

  const selectProvider = (id: ProviderId) => {
    setProvider(id);
    api.setPref("activeProvider", id).catch(() => {});
  };

  /** Saves the model choice; "" is Default (Auto / Latest Flagship). */
  const setModel = async (m: string) => {
    const field = MODEL_FIELD[provider];
    setSettings((prev) => (prev ? { ...prev, [field]: m } : prev));
    try {
      setSettings(await api.saveSettings({ [field]: m }));
    } catch (e) {
      say(`Could not save the model choice: ${e}`, true);
    }
  };

  const changeAppearance = (a: Appearance) => {
    setAppearance(a);
    applyAppearance(a);
    Promise.all([api.setPref(PREF_THEME, a.theme), api.setPref(PREF_DEEP_BLACK, String(a.deepBlack))]).catch((e) =>
      say(`Could not save the theme: ${e}`, true),
    );
  };

  const toggleSidebar = () => {
    setSidebarOpen((open) => {
      api.setPref("sidebar.open", String(!open)).catch(() => {});
      return !open;
    });
  };

  const toggleQuickbar = async () => {
    try {
      setQuick(await api.setQuickbarDocked(!quick?.docked));
    } catch (e) {
      say(`Quick bar: ${e}`, true);
    }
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
  const activeDeck = deck ? DECKS.find((d) => d.id === deck) : undefined;

  return (
    <div className={`app${expanding ? " expanding" : ""}`}>
      <StatusBar
        admin={admin}
        providers={providers}
        loggingIn={loggingIn}
        active={provider}
        tier={tier}
        onSelect={selectProvider}
        onAction={providerAction}
        onRefresh={() => {
          refreshProviders();
          loadCatalog(provider, true);
        }}
        onSettings={() => setSettingsOpen(true)}
        onSelfTest={() => setSelfTestOpen(true)}
        onTier={changeTier}
        quick={quick}
        onToggleQuickbar={toggleQuickbar}
      />
      {notice && (
        <div className={`notice${notice.bad ? " bad" : ""}`} role="status">
          {notice.text}
          <button className="icon-btn" onClick={() => setNotice(null)} aria-label="Dismiss">
            ✕
          </button>
        </div>
      )}
      <div className="shell">
        <Sidebar
          open={sidebarOpen}
          threads={threads}
          activeThread={threadId}
          activeDeck={deck}
          busy={activeRequest !== null}
          query={query}
          onToggle={toggleSidebar}
          onNewChat={newChat}
          onDeck={setDeck}
          onOpenThread={openThread}
          onRename={renameThread}
          onDelete={deleteThread}
          onQuery={setQuery}
        />
        <main className={`workspace${drawerOpen ? " with-drawer" : ""}`}>
          {activeDeck ? (
            <DeckPanel
              deck={activeDeck}
              profile={hardware}
              live={live}
              hardwareError={hardwareError}
              busy={activeRequest !== null}
              onAction={(prompt) => send(prompt, { fresh: true })}
              onWorkflow={(w) => send(w.prompt, { fresh: true, alwaysConfirm: w.alwaysConfirm })}
              onRefresh={() => loadHardware(true)}
            />
          ) : (
            <ChatPanel
              items={items}
              busy={activeRequest !== null}
              provider={provider}
              model={model}
              catalog={catalogs[provider] ?? null}
              providers={providers}
              proposals={proposals}
              tier={tier}
              onSend={(t) => send(t)}
              onStop={stop}
              onProvider={selectProvider}
              onModel={setModel}
              onRefreshModels={() => loadCatalog(provider, true)}
              onOpenProposal={(id) => {
                setDrawerOpen(true);
                setFocusId(id);
              }}
              onClear={newChat}
            />
          )}
          {drawerOpen ? (
            <CommandDrawer
              proposals={order.map((id) => proposals[id]).filter(Boolean)}
              outputs={outputs}
              focusId={focusId}
              onClose={() => setDrawerOpen(false)}
              onClearOutput={(id) => setOutputs(({ [id]: _, ...rest }) => rest)}
              system={
                <SystemPanel
                  appearance={appearance}
                  onAppearance={changeAppearance}
                  quick={quick}
                  onQuick={setQuick}
                  hardware={hardware}
                  provider={providers.find((p) => p.id === provider)}
                  model={model}
                  catalog={catalogs[provider] ?? null}
                  tier={tier}
                  onModel={setModel}
                  onRefreshModels={() => loadCatalog(provider, true)}
                  onProviderSettings={() => setSettingsOpen(true)}
                />
              }
            />
          ) : (
            <button className="drawer-tab" onClick={() => setDrawerOpen(true)}>
              Commands
              {pendingApprovals > 0 && <span className="count warn">{pendingApprovals}</span>}
            </button>
          )}
        </main>
      </div>
      {settingsOpen && (
        <SettingsDialog
          onClose={() => setSettingsOpen(false)}
          onSaved={(s) => {
            setSettings(s);
            refreshProviders();
            // Menus that depend on a key or URL may have changed.
            for (const id of ["xai", "openai", "ollama"] as const) loadCatalog(id, true);
          }}
        />
      )}
      {selfTestOpen && <SelfTestDialog onClose={() => setSelfTestOpen(false)} />}
    </div>
  );
}
