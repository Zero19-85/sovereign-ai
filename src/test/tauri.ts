// In-memory stand-in for the Tauri bridge: `invoke` answers from per-command handlers and
// `listen` registers real handlers that tests drive with `tauri.emit(...)`.
import { vi } from "vitest";
import type {
  AdminStatus,
  AuditEntry,
  GpuMode,
  GraphicsStatus,
  HardwareProfile,
  LiveMetrics,
  ModelCatalog,
  ProviderId,
  ProviderSettings,
  ProviderStatus,
  QuickBoxStatus,
  RunOutcome,
  SafetyTier,
  SelfTestReport,
  StoredMessage,
  ThreadSummary,
} from "../lib/api";

type Handler = (event: { event: string; id: number; payload: unknown }) => void;
type Responder = (args: Record<string, unknown>) => unknown;

export const PROVIDERS: ProviderStatus[] = [
  { id: "claude", name: "Claude", installed: true, ready: true, account: "Claude Pro", detail: "Signed in with Claude Code", models: [], action: null },
  { id: "gemini", name: "Gemini", installed: true, ready: true, account: "Google account", detail: "Signed in with Google (Antigravity)", models: [], action: null },
  { id: "xai", name: "xAI Grok", installed: true, ready: false, account: null, detail: "Add an xAI API key", models: [], action: "configure" },
  { id: "ollama", name: "Ollama", installed: false, ready: false, account: null, detail: "Not installed", models: [], action: "install" },
  { id: "openai", name: "OpenAI / Custom", installed: true, ready: false, account: null, detail: "Add an endpoint", models: [], action: "configure" },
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
  xaiModel: "",
  xaiApiKeySet: false,
  xaiEnvKey: false,
  geminiEnvKey: false,
};

const AGY: [string, string, string][] = [
  ["gemini-4-neon-high", "Gemini 4 Neon (High)", "Gemini 4 Neon"],
  ["gemini-4-neon-xhigh", "Gemini 4 Neon (XHigh)", "Gemini 4 Neon"],
  ["gemini-4-carbon-high", "Gemini 4 Carbon (High)", "Gemini 4 Carbon"],
  ["gemini-pro-orchestrator-neon", "Orchestrator (Neon)", "Orchestrator"],
  ["claude-opus-5-5-high", "Claude Opus 5.5 (High)", "Claude Opus 5.5"],
];

const DEFAULT = "Default (Auto / Latest Flagship)";

export const CATALOGS: Record<ProviderId, ModelCatalog> = {
  claude: {
    provider: "claude",
    defaultLabel: DEFAULT,
    defaultResolvesTo: null,
    models: [
      { id: "claude-opus-5-5", label: "Claude Opus 5.5", group: "" },
      { id: "claude-sonnet-5-5", label: "Claude Sonnet 5.5", group: "" },
    ],
    source: "builtin",
    note: null,
  },
  gemini: {
    provider: "gemini",
    defaultLabel: DEFAULT,
    defaultResolvesTo: null,
    models: AGY.map(([id, label, group]) => ({ id, label, group })),
    source: "live",
    note: "From `agy models`.",
  },
  xai: {
    provider: "xai",
    defaultLabel: DEFAULT,
    defaultResolvesTo: "grok-4.7",
    models: [
      { id: "grok-4.7", label: "Grok 4.7", group: "" },
      { id: "grok-4.3", label: "Grok 4.3", group: "" },
      { id: "grok-4.1-fast", label: "Grok 4.1 Fast", group: "" },
    ],
    source: "builtin",
    note: null,
  },
  ollama: { provider: "ollama", defaultLabel: DEFAULT, defaultResolvesTo: null, models: [], source: "builtin", note: "Ollama isn't running." },
  openai: { provider: "openai", defaultLabel: "Default (the model saved in Provider settings)", defaultResolvesTo: null, models: [], source: "builtin", note: null },
};

const GIB = 1024 ** 3;
export const HARDWARE: HardwareProfile = {
  machine: { manufacturer: "Contoso", model: "Desktop", isPortable: false },
  os: { caption: "Microsoft Windows 11 Home", version: "10.0.26320", build: "26320" },
  cpu: { name: "AMD Ryzen 7 9800X3D 8-Core Processor", vendor: "AMD", sockets: 1, cores: 8, threads: 16, maxClockMhz: 4700 },
  gpus: [
    {
      name: "NVIDIA GeForce RTX 5070",
      vendor: "NVIDIA",
      vendorId: 0x10de,
      dedicatedVramBytes: 12 * GIB,
      sharedMemoryBytes: 16 * GIB,
      driverVersion: "32.0.16.2147",
      driverDate: "2026-11-20",
      integrated: false,
    },
  ],
  memory: { totalBytes: 32 * GIB, modules: 2, speedMhz: 6000 },
  disks: [
    { number: 0, model: "ST4000VN006", kind: "HDD", bus: "SATA", sizeBytes: 3726 * GIB, health: "Healthy" },
    { number: 1, model: "ADATA LEGEND 860", kind: "NVMe SSD", bus: "NVMe", sizeBytes: 1863 * GIB, health: "Healthy" },
  ],
  volumes: [{ letter: "C:", label: "", filesystem: "NTFS", totalBytes: 1862 * GIB, freeBytes: 1170 * GIB, removable: false, diskNumber: 1 }],
  errors: [],
  probeMs: 74,
};
const LIVE: LiveMetrics = {
  cpuPercent: 12.5,
  gpuPercent: 37,
  memoryLoadPercent: 41,
  memoryUsedBytes: 13 * GIB,
  memoryTotalBytes: 32 * GIB,
  volumes: HARDWARE.volumes,
};

export const SELF_TEST: SelfTestReport = {
  passed: true,
  durationMs: 2400,
  checks: [
    { name: "Administrator elevation", passed: true, detail: "Process token is elevated.", durationMs: 0 },
    { name: "DPAPI key encryption", passed: true, detail: "Round trip OK.", durationMs: 1 },
  ],
};

/** A tiny in-memory chat history, so sidebar tests exercise real list/load/delete flows. */
export const history = {
  threads: [] as ThreadSummary[],
  messages: {} as Record<string, StoredMessage[]>,
  add(t: Partial<ThreadSummary> & { id: string; title: string }, messages: Omit<StoredMessage, "id" | "createdAt">[] = []) {
    const now = Date.now();
    this.threads.unshift({ provider: "claude", model: "", createdAt: now, updatedAt: now, messageCount: messages.length, ...t });
    this.messages[t.id] = messages.map((m, i) => ({ id: i + 1, createdAt: now, ...m }));
  },
};

function defaults(): Record<string, Responder> {
  let tier: SafetyTier = "confirm";
  let settings: ProviderSettings = { ...SETTINGS };
  const prefs: Record<string, string> = {};
  let quick: QuickBoxStatus = { docked: false, hotkey: "Alt+Space", hotkeyError: null, hotkeyCustom: false, visible: false };
  const audit: AuditEntry[] = [];
  // Like this dev PC: one GPU, so no separate power-saving adapter.
  let graphics: GraphicsStatus = {
    mode: "default",
    activeMode: "default",
    restartRequired: false,
    powerSavingGpu: null,
    highPerformanceGpu: "NVIDIA GeForce RTX 5070",
    activeAdapter: null,
    userGpuPreference: null,
    closeToTray: true,
    autostart: { enabled: false, command: null, otherCopy: false },
  };
  history.threads = [];
  history.messages = {};
  return {
    check_admin_status: () => ADMIN,
    "plugin:app|version": () => "0.1.0",
    get_safety_tier: () => tier,
    set_safety_tier: (a) => (tier = a.tier as SafetyTier),
    get_provider_statuses: () => PROVIDERS,
    get_provider_settings: () => settings,
    save_provider_settings: (a) => {
      const patch = { ...(a.patch as Record<string, unknown>) };
      for (const k of ["geminiApiKey", "openaiApiKey", "xaiApiKey"]) delete patch[k];
      settings = { ...settings, ...(patch as Partial<ProviderSettings>) };
      return settings;
    },
    get_model_catalog: (a) => CATALOGS[a.provider as ProviderId],
    trigger_provider_login: () => "A sign-in window opened.",
    resolve_proposal: () => true,
    cancel_powershell: () => true,
    run_powershell_stream: () => OUTCOME,
    chat_send: (a) => {
      const id = a.threadId as string;
      if (!history.threads.some((t) => t.id === id)) {
        const msgs = a.messages as { content: string }[];
        history.add({ id, title: msgs[0].content, provider: a.provider as string });
      }
      return undefined;
    },
    chat_cancel: () => true,
    run_self_test: () => SELF_TEST,
    get_hardware_profile: () => HARDWARE,
    get_live_metrics: () => LIVE,
    history_list: (a) => {
      const q = ((a.query as string | null) ?? "").toLowerCase();
      return history.threads.filter((t) => !q || t.title.toLowerCase().includes(q));
    },
    history_load: (a) => {
      const thread = history.threads.find((t) => t.id === a.id);
      if (!thread) throw new Error("That chat no longer exists.");
      return { thread, messages: history.messages[thread.id] ?? [] };
    },
    history_rename: (a) => {
      const t = history.threads.find((x) => x.id === a.id);
      if (t) t.title = a.title as string;
      return !!t;
    },
    history_delete: (a) => {
      const before = history.threads.length;
      history.threads = history.threads.filter((t) => t.id !== a.id);
      return history.threads.length < before;
    },
    audit_list: () => audit,
    get_prefs: () => prefs,
    set_pref: (a) => {
      prefs[a.key as string] = a.value as string;
    },
    quickbox_status: () => quick,
    quickbox_hide: () => undefined,
    quickbox_toggle: () => undefined,
    quickbox_submit: () => undefined,
    set_quickbar_docked: (a) => (quick = { ...quick, docked: a.docked as boolean }),
    // Like the backend: Ctrl + a letter is refused, null resets to the default.
    set_quickbox_hotkey: (a) => {
      const hotkey = a.hotkey as string | null;
      if (hotkey && /^Ctrl\+[A-Z0-9]$/.test(hotkey)) throw new Error(`${hotkey} would take that shortcut away from every app.`);
      return (quick = { ...quick, hotkey: hotkey ?? "Alt+Space", hotkeyCustom: hotkey !== null });
    },
    graphics_status: () => graphics,
    set_graphics_mode: (a) => {
      const mode = a.mode as GpuMode;
      graphics = {
        ...graphics,
        mode,
        restartRequired: mode !== graphics.activeMode,
        userGpuPreference: mode === "power_saving" ? "GpuPreference=1;" : null,
      };
      return graphics;
    },
    set_close_to_tray: (a) => (graphics = { ...graphics, closeToTray: a.enabled as boolean }),
    set_autostart: (a) =>
      (graphics = {
        ...graphics,
        autostart: a.enabled
          ? { enabled: true, command: "C:\\Program Files\\sovereign-ai\\sovereign-ai.exe", otherCopy: false }
          : { enabled: false, command: null, otherCopy: false },
      }),
    restart_app: () => undefined,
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
