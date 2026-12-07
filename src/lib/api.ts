// Typed bridge to the Rust backend (src-tauri/src). Keep in sync with the serde types there.
import { invoke } from "@tauri-apps/api/core";

export const EVENTS = {
  output: "sysadmin://output",
  proposal: "sysadmin://proposal",
  stream: "ai://stream",
  auth: "auth://status",
} as const;

export type ProviderId = "claude" | "gemini" | "ollama" | "openai";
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
  action: "signIn" | "install" | "start" | null;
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
}

export type ProviderSettingsPatch = Partial<Omit<ProviderSettings, "openaiApiKeySet" | "geminiApiKeySet">> & {
  openaiApiKey?: string;
  geminiApiKey?: string;
};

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

  chatSend: (
    requestId: string,
    provider: ProviderId,
    model: string | null,
    messages: { role: Role; content: string }[],
  ) => invoke<void>("chat_send", { requestId, provider, model, messages }),
  chatCancel: (requestId: string) => invoke<boolean>("chat_cancel", { requestId }),

  selfTest: () => invoke<SelfTestReport>("run_self_test"),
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

export const MODEL_SUGGESTIONS: Record<ProviderId, string[]> = {
  claude: ["sonnet", "opus", "haiku"],
  gemini: ["gemini-2.5-pro", "gemini-2.5-flash"],
  ollama: [],
  openai: [],
};
