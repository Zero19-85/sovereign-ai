// Typed bridge to the Rust backend (src-tauri/src). Keep in sync with the serde types there.
import { invoke } from "@tauri-apps/api/core";

export const EVENTS = {
  output: "sysadmin://output",
  proposal: "sysadmin://proposal",
  stream: "ai://stream",
  auth: "auth://status",
  quickSubmit: "quickbox://submit",
  quickState: "quickbox://state",
} as const;

/** Events only the Quick Box window listens to. */
export const QUICKBOX_EVENTS = { focus: "quickbox://focus", state: "quickbox://state" } as const;

export type ProviderId = "claude" | "gemini" | "xai" | "ollama" | "openai";
export type SafetyTier = "readOnly" | "confirm" | "autonomous";
export type Role = "user" | "assistant" | "tool";

export interface AdminStatus {
  isElevated: boolean;
  user: string;
  computer: string;
  pid: number;
}

export interface ProviderStatus {
  id: ProviderId;
  name: string;
  installed: boolean;
  ready: boolean;
  account: string | null;
  detail: string;
  models: string[];
  action: "signIn" | "install" | "start" | "configure" | null;
}

export interface LoginProgress {
  provider: ProviderId;
  phase: "waiting" | "done" | "timedOut";
  status: ProviderStatus;
}

export interface OutputLine {
  runId: string;
  stream: "stdout" | "stderr";
  line: string;
}

export interface RunOutcome {
  exitCode: number | null;
  success: boolean;
  cancelled: boolean;
  durationMs: number;
}

export type ProposalStatus =
  | "analyzing"
  | "blocked"
  | "awaitingApproval"
  | "rejected"
  | "expired"
  | "backingUp"
  | "running"
  | "completed"
  | "failed";

export interface Proposal {
  id: string;
  source: string;
  command: string;
  tier: SafetyTier;
  status: ProposalStatus;
  readOnly: boolean | null;
  reasons: string[];
  notes: string[];
  outcome: RunOutcome | null;
}

export type StreamPayload =
  | { kind: "turnStart"; requestId: string; turn: number }
  | { kind: "delta"; requestId: string; turn: number; text: string }
  | { kind: "turnEnd"; requestId: string; turn: number; text: string }
  | {
      kind: "commandResult";
      requestId: string;
      turn: number;
      proposalId: string;
      status: ProposalStatus;
      report: string;
      command: string;
    }
  | { kind: "done"; requestId: string; note: string | null }
  | { kind: "error"; requestId: string; message: string }
  | { kind: "cancelled"; requestId: string };

export interface ProviderSettings {
  claudeModel: string;
  geminiModel: string;
  geminiApiKeySet: boolean;
  ollamaBaseUrl: string;
  ollamaModel: string;
  openaiBaseUrl: string;
  openaiModel: string;
  openaiApiKeySet: boolean;
  xaiModel: string;
  xaiApiKeySet: boolean;
  xaiEnvKey: boolean;
  geminiEnvKey: boolean;
}

type ReadOnlySettings = "openaiApiKeySet" | "geminiApiKeySet" | "xaiApiKeySet" | "xaiEnvKey" | "geminiEnvKey";

export type ProviderSettingsPatch = Partial<Omit<ProviderSettings, ReadOnlySettings>> & {
  openaiApiKey?: string;
  geminiApiKey?: string;
  xaiApiKey?: string;
};

/** The settings field holding each provider's saved model ("" = Default). */
export const MODEL_FIELD = {
  claude: "claudeModel",
  gemini: "geminiModel",
  xai: "xaiModel",
  ollama: "ollamaModel",
  openai: "openaiModel",
} as const satisfies Record<ProviderId, keyof ProviderSettings>;

export interface ModelOption {
  id: string;
  label: string;
  group: string;
}

export interface ModelCatalog {
  provider: ProviderId;
  defaultLabel: string;
  defaultResolvesTo: string | null;
  models: ModelOption[];
  source: "live" | "builtin";
  note: string | null;
}

export interface GpuInfo {
  name: string;
  vendor: string;
  vendorId: number;
  dedicatedVramBytes: number;
  sharedMemoryBytes: number;
  driverVersion: string | null;
  driverDate: string | null;
  integrated: boolean;
}

export interface DiskInfo {
  number: number;
  model: string;
  kind: string;
  bus: string;
  sizeBytes: number;
  health: string;
}

export interface VolumeInfo {
  letter: string;
  label: string;
  filesystem: string;
  totalBytes: number;
  freeBytes: number;
  removable: boolean;
  diskNumber: number | null;
}

export interface HardwareProfile {
  machine: { manufacturer: string; model: string; isPortable: boolean };
  os: { caption: string; version: string; build: string };
  cpu: { name: string; vendor: string; sockets: number; cores: number; threads: number; maxClockMhz: number };
  gpus: GpuInfo[];
  memory: { totalBytes: number; modules: number; speedMhz: number | null };
  disks: DiskInfo[];
  volumes: VolumeInfo[];
  errors: string[];
  probeMs: number;
}

export interface LiveMetrics {
  cpuPercent: number;
  /** Busiest GPU engine (3D, video encode, …), as Task Manager shows it; null if unavailable. */
  gpuPercent: number | null;
  memoryLoadPercent: number;
  memoryUsedBytes: number;
  memoryTotalBytes: number;
  volumes: VolumeInfo[];
}

export interface ThreadSummary {
  id: string;
  title: string;
  provider: string;
  model: string;
  createdAt: number;
  updatedAt: number;
  messageCount: number;
}

export interface StoredMessage {
  id: number;
  role: "user" | "assistant" | "tool" | "error" | "note";
  content: string;
  provider: string | null;
  model: string | null;
  meta: unknown;
  createdAt: number;
}

export interface AuditEntry {
  id: number;
  ts: number;
  runId: string;
  source: string;
  command: string;
  tier: SafetyTier | null;
  readOnly: boolean | null;
  status: string;
  exitCode: number | null;
  durationMs: number | null;
  reasons: string[];
  notes: string[];
}

export interface QuickBoxStatus {
  docked: boolean;
  hotkey: string | null;
  hotkeyError: string | null;
  /** The hotkey is one the user picked, not a default. */
  hotkeyCustom: boolean;
  visible: boolean;
}

export type GpuMode = "default" | "power_saving" | "software";

export interface GraphicsStatus {
  /** Saved mode; applies at next start. */
  mode: GpuMode;
  /** The mode this session's windows were started with. */
  activeMode: GpuMode;
  restartRequired: boolean;
  /** An integrated / power-saving GPU distinct from the high-performance one, if any. */
  powerSavingGpu: string | null;
  highPerformanceGpu: string | null;
  activeAdapter: string | null;
  /** Sovereign's UserGpuPreferences registry value, e.g. "GpuPreference=1;". */
  userGpuPreference: string | null;
  closeToTray: boolean;
  /** The "\Sovereign AI" sign-in task. */
  autostart: AutostartStatus;
}

export interface AutostartStatus {
  enabled: boolean;
  /** The program the task starts. */
  command: string | null;
  /** The task starts a different copy of Sovereign from this one. */
  otherCopy: boolean;
}

export interface QuickSubmit {
  text: string | null;
  deck: string | null;
}

export interface SelfTestCheck {
  name: string;
  passed: boolean;
  detail: string;
  durationMs: number;
}

export interface SelfTestReport {
  passed: boolean;
  checks: SelfTestCheck[];
  durationMs: number;
}

export const api = {
  adminStatus: () => invoke<AdminStatus>("check_admin_status"),

  runPowerShell: (runId: string, command: string) =>
    invoke<RunOutcome>("run_powershell_stream", { runId, command }),
  cancelRun: (runId: string) => invoke<boolean>("cancel_powershell", { runId }),

  getTier: () => invoke<SafetyTier>("get_safety_tier"),
  setTier: (tier: SafetyTier) => invoke<SafetyTier>("set_safety_tier", { tier }),
  resolveProposal: (id: string, approved: boolean) =>
    invoke<boolean>("resolve_proposal", { id, approved }),

  providerStatuses: () => invoke<ProviderStatus[]>("get_provider_statuses"),
  login: (provider: ProviderId) => invoke<string>("trigger_provider_login", { provider }),
  getSettings: () => invoke<ProviderSettings>("get_provider_settings"),
  saveSettings: (patch: ProviderSettingsPatch) =>
    invoke<ProviderSettings>("save_provider_settings", { patch }),

  modelCatalog: (provider: ProviderId, refresh = false) =>
    invoke<ModelCatalog>("get_model_catalog", { provider, refresh }),

  /** `model`: "" is Default (Auto); the backend then passes no model to the CLI. */
  chatSend: (
    requestId: string,
    provider: ProviderId,
    model: string,
    messages: { role: Role; content: string }[],
    threadId: string,
    /** Every system-changing command in this chat waits for approval, even in Tier 3. */
    alwaysConfirm = false,
  ) => invoke<void>("chat_send", { requestId, provider, model, messages, threadId, alwaysConfirm }),
  chatCancel: (requestId: string) => invoke<boolean>("chat_cancel", { requestId }),

  selfTest: () => invoke<SelfTestReport>("run_self_test"),

  hardware: (refresh = false) => invoke<HardwareProfile>("get_hardware_profile", { refresh }),
  liveMetrics: () => invoke<LiveMetrics>("get_live_metrics"),

  historyList: (query?: string) => invoke<ThreadSummary[]>("history_list", { query: query || null }),
  historyLoad: (id: string) => invoke<{ thread: ThreadSummary; messages: StoredMessage[] }>("history_load", { id }),
  historyRename: (id: string, title: string) => invoke<boolean>("history_rename", { id, title }),
  historyDelete: (id: string) => invoke<boolean>("history_delete", { id }),
  auditList: (limit = 200) => invoke<AuditEntry[]>("audit_list", { limit }),
  getPrefs: () => invoke<Record<string, string>>("get_prefs"),
  setPref: (key: string, value: string) => invoke<void>("set_pref", { key, value }),

  quickStatus: () => invoke<QuickBoxStatus>("quickbox_status"),
  quickToggle: () => invoke<void>("quickbox_toggle"),
  quickHide: () => invoke<void>("quickbox_hide"),
  quickSubmit: (text: string | null, deck: string | null = null) => invoke<void>("quickbox_submit", { text, deck }),
  setQuickbarDocked: (docked: boolean) => invoke<QuickBoxStatus>("set_quickbar_docked", { docked }),
  /** "Ctrl+Alt+K"-style text; null goes back to the default. Rejects with a readable reason. */
  setQuickboxHotkey: (hotkey: string | null) => invoke<QuickBoxStatus>("set_quickbox_hotkey", { hotkey }),

  graphicsStatus: () => invoke<GraphicsStatus>("graphics_status"),
  setGraphicsMode: (mode: GpuMode) => invoke<GraphicsStatus>("set_graphics_mode", { mode }),
  setCloseToTray: (enabled: boolean) => invoke<GraphicsStatus>("set_close_to_tray", { enabled }),
  setAutostart: (enabled: boolean) => invoke<GraphicsStatus>("set_autostart", { enabled }),
  restartApp: () => invoke<void>("restart_app"),
};

export const TIERS: { id: SafetyTier; n: number; label: string; help: string }[] = [
  {
    id: "readOnly",
    n: 1,
    label: "Read-only",
    help: "AI may only inspect. Commands that could change the system are blocked.",
  },
  {
    id: "confirm",
    n: 2,
    label: "Confirm",
    help: "Read-only commands run; you approve every command that could change the system.",
  },
  {
    id: "autonomous",
    n: 3,
    label: "Autonomous",
    help: "Commands run without asking, after a System Restore point and .reg backups.",
  },
];

export const STATUS_LABEL: Record<ProposalStatus, string> = {
  analyzing: "Checking",
  blocked: "Blocked",
  awaitingApproval: "Needs approval",
  rejected: "Rejected",
  expired: "Expired",
  backingUp: "Backing up",
  running: "Running",
  completed: "Done",
  failed: "Failed",
};

