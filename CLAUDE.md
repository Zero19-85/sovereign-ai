# Sovereign AI — Universal Windows 11 System Companion & Multi-AI Orchestrator

## 1. Mission & Product Vision
**Sovereign AI** (`sovereign.exe`) is a lightweight, native, hardware-agnostic Windows 11 AI system companion and autonomous desktop orchestrator built in **Rust + Tauri v2 + React/TypeScript**.
- **Zero-Paywall Philosophy:** Users bring their own existing AI subscriptions via one-click browser OAuth (no mandatory API key fees or Copilot subscriptions) or connect local/custom models.
- **Universal Audience:** Dynamically adapts its tools and telemetry to any Windows 11 machine—whether the user is a **gamer**, a **web server / DevOps admin**, a **multimedia creator**, or an **everyday power user**.
- **Clean-Room Redistributable:** Ships 100% original Rust/Win32 and TypeScript code. Never modifies, patches, or redistributes Microsoft binaries or Windows ISOs.

---

## 2. Build Phases & Core Architecture (`src-tauri/` + `src/`)

### Phase 1: Always-Administrator Elevation & Elevated PowerShell Engine (`src-tauri/src/sysadmin.rs`)
- Embeds a Windows application manifest (`requestedExecutionLevel level="requireAdministrator"`) via `winres` in `build.rs` so Sovereign always runs elevated.
- Executes PowerShell commands asynchronously with real-time `stdout` and `stderr` streaming to the frontend via Tauri events (`sysadmin://output`).
- **3-Tier Safety & Rollback:** Tier 1 (Inspect), Tier 2 (Confirm command/diff), Tier 3 (Autonomous with automatic Windows System Restore checkpoints and `.reg` backups).

### Phase 2: One-Click Browser Login & Universal AI Orchestrator (`src-tauri/src/auth.rs` + `providers/`)
- **Claude Provider:** Integrates with Claude Code CLI (`claude` / `claude auth login`) via browser OAuth (`~/.claude/`).
- **Gemini Provider:** Integrates with Google Antigravity unified local OAuth (`agy`) or `@google/gemini-cli` (`~/.gemini/`), plus web grounding.
- **Open Pluggable Providers:** Extensible `AiProvider` trait supporting OpenAI, local Ollama (`http://localhost:11434`), and custom OpenAI-compatible endpoints.

### Phase 3: Windows 11 Taskbar Quick-Box, Main Workspace & Hardware Telemetry
- **Taskbar-Style Quick Box:** Frameless Windows 11 Mica/Acrylic floating search pill near the Start/Search area (`Alt + Space` global hotkey) expanding into the full Sovereign workspace.
- **Hardware-Agnostic Telemetry (`hardware.rs`):** Dynamically probes any CPU, GPU (NVIDIA/AMD/Intel), RAM, and storage layout via DXGI/WMI to adapt gaming, server, media, and maintenance decks.
- **Local Persistence (`db.rs`):** SQLite chat history, provider settings, and system action audit logs.

### Phase 4 (Hold Until Last): Optional Custom Desktop Shell (`sovereign-void.exe`)
- Optional clean-room `Winlogon\Shell` mode replacing `explorer.exe` for distraction-free gaming, kiosk, or studio workstations—deferred until Phases 1–3 are complete and battle-tested, using per-user `HKCU` testing and a hardwired `Ctrl + Alt + Shift + W` failsafe back to `explorer.exe`.
