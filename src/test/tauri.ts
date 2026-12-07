// In-memory stand-in for the Tauri bridge: `invoke` answers from per-command handlers and
// `listen` registers real handlers that tests drive with `tauri.emit(...)`.
import { vi } from "vitest";
import type {
  AdminStatus,
  ProviderSettings,
  ProviderStatus,
  RunOutcome,
  SafetyTier,
  SelfTestReport,
} from "../lib/api";

type Handler = (event: { event: string; id: number; payload: unknown }) => void;
type Responder = (args: Record<string, unknown>) => unknown;

export const PROVIDERS: ProviderStatus[] = [
  { id: "claude", name: "Claude", installed: true, ready: true, account: "Claude Pro", detail: "Signed in with Claude Code", models: [], action: null },
  { id: "gemini", name: "Gemini", installed: false, ready: false, account: null, detail: "Antigravity CLI not installed", models: [], action: "install" },
  { id: "ollama", name: "Ollama", installed: false, ready: false, account: null, detail: "Not installed", models: [], action: "install" },
  { id: "openai", name: "OpenAI / Custom", installed: true, ready: false, account: null, detail: "Add an endpoint", models: [], action: null },
];

const ADMIN: AdminStatus = { isElevated: true, user: "tester", computer: "TESTPC", pid: 4242 };
const OUTCOME: RunOutcome = { exitCode: 0, success: true, cancelled: false, durationMs: 12 };
const SETTINGS: ProviderSettings = {
  claudeModel: "",
  geminiModel: "",
  geminiApiKeySet: false,
  ollamaBaseUrl: "http://localhost:11434",
  ollamaModel: "",
  openaiBaseUrl: "https://api.openai.com/v1",
  openaiModel: "",
  openaiApiKeySet: true,
};
export const SELF_TEST: SelfTestReport = {
  passed: true,
  durationMs: 2400,
  checks: [
    { name: "Administrator elevation", passed: true, detail: "Process token is elevated.", durationMs: 0 },
    { name: "DPAPI key encryption", passed: true, detail: "Round trip OK.", durationMs: 1 },
  ],
};

function defaults(): Record<string, Responder> {
  let tier: SafetyTier = "confirm";
  return {
    check_admin_status: () => ADMIN,
    get_safety_tier: () => tier,
    set_safety_tier: (a) => (tier = a.tier as SafetyTier),
    get_provider_statuses: () => PROVIDERS,
    get_provider_settings: () => SETTINGS,
    save_provider_settings: () => SETTINGS,
    trigger_provider_login: () => "A sign-in window opened.",
    resolve_proposal: () => true,
    cancel_powershell: () => true,
    run_powershell_stream: () => OUTCOME,
    chat_send: () => undefined,
    chat_cancel: () => true,
    run_self_test: () => SELF_TEST,
  };
}

const listeners = new Map<string, Set<Handler>>();
let responders = defaults();

/** Every invoke call, as (command, args). */
export const invokeSpy = vi.fn<(cmd: string, args?: Record<string, unknown>) => void>();

export const tauri = {
  async invoke(cmd: string, args?: Record<string, unknown>) {
    invokeSpy(cmd, args);
    const respond = responders[cmd];
    if (!respond) throw new Error(`test: no mock for invoke("${cmd}")`);
    return respond(args ?? {});
  },

  async listen(event: string, handler: Handler) {
    let set = listeners.get(event);
    if (!set) listeners.set(event, (set = new Set()));
    set.add(handler);
    return () => {
      set.delete(handler);
    };
  },

  emit(event: string, payload: unknown) {
    for (const h of listeners.get(event) ?? []) h({ event, id: 0, payload });
  },

  listenerCount(event: string) {
    return listeners.get(event)?.size ?? 0;
  },

  respond(cmd: string, responder: Responder) {
    responders[cmd] = responder;
  },

  reset() {
    listeners.clear();
    responders = defaults();
    invokeSpy.mockReset();
  },
};
