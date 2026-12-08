// Smoke tests for the main window. The Tauri bridge is mocked (src/test/tauri.ts); every
// test also fails on any console error/warning or unhandled error (src/test/setup.ts).
import { StrictMode } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { EVENTS, type Proposal, type StreamPayload } from "./lib/api";
import { invokeSpy, tauri } from "./test/tauri";
import { command } from "./test/match";

async function mountApp() {
  render(
    <StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </StrictMode>,
  );
  await screen.findByText("ADMINISTRATOR ACTIVE");
  await screen.findByText("Claude Pro");
}

const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

/** Delivers a backend event and lets batched (per-frame) UI updates land. */
async function emit(event: string, payload: unknown) {
  await act(async () => {
    tauri.emit(event, payload);
    await nextFrame();
  });
}

function proposal(over: Partial<Proposal> = {}): Proposal {
  return {
    id: "cmd-1",
    source: "chat:r1",
    command: "Stop-Service -Name Spooler -Force",
    tier: "confirm",
    status: "awaitingApproval",
    readOnly: false,
    reasons: ["`Stop-Service` is not on the read-only allowlist."],
    notes: [],
    outcome: null,
    ...over,
  };
}

const tab = (name: RegExp) => screen.getByRole("tab", { name });

describe("App", () => {
  it("mounts with admin status, providers, the active tier and all event listeners", async () => {
    await mountApp();
    expect(screen.getByRole("radio", { name: /Confirm/ }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getAllByText("Gemini").length).toBeGreaterThan(0);
    expect(screen.getByText("xAI Grok")).toBeTruthy();
    for (const event of Object.values(EVENTS)) {
      expect(tauri.listenerCount(event), event).toBeGreaterThan(0);
    }
  });

  it("closes, reopens and switches drawer tabs without errors", async () => {
    await mountApp();
    expect(tab(/AI commands/).getAttribute("aria-selected")).toBe("true");

    fireEvent.click(tab(/Console/));
    expect(screen.getByPlaceholderText(/PowerShell command/)).toBeTruthy();
    fireEvent.click(tab(/AI commands/));
    expect(screen.getByText(/Commands the AI proposes appear here/)).toBeTruthy();

    // Close from each tab, reopen each time.
    for (const which of [/AI commands/, /Console/]) {
      fireEvent.click(tab(which));
      fireEvent.click(screen.getByTitle("Hide drawer"));
      expect(screen.queryByRole("tab")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: /^Commands/ }));
      expect(tab(/AI commands/)).toBeTruthy();
    }
  });

  it("unmounts a focused proposal list cleanly (scrollIntoView regression)", async () => {
    await mountApp();
    await emit(EVENTS.proposal, proposal());
    expect(await screen.findByText(command("Stop-Service -Name Spooler -Force"))).toBeTruthy();

    fireEvent.click(tab(/Console/));
    fireEvent.click(tab(/AI commands/));
    fireEvent.click(screen.getByTitle("Hide drawer"));
    fireEvent.click(screen.getByRole("button", { name: /^Commands/ }));
    expect(screen.getByText(command("Stop-Service -Name Spooler -Force"))).toBeTruthy();
  });

  it("renders a Tier 2 approval card and approves it, then shows live output", async () => {
    await mountApp();
    await emit(EVENTS.proposal, proposal());

    const card = (await screen.findByText("Needs approval")).closest(".card") as HTMLElement;
    expect(within(card).getByText("changes system")).toBeTruthy();
    expect(within(card).getByText(/not on the read-only allowlist/)).toBeTruthy();
    expect(screen.getByRole("tab", { name: /AI commands/ }).textContent).toContain("1");

    await act(async () => {
      fireEvent.click(within(card).getByRole("button", { name: "Approve & run" }));
    });
    expect(invokeSpy).toHaveBeenCalledWith("resolve_proposal", { id: "cmd-1", approved: true });

    await emit(EVENTS.proposal, proposal({ status: "running" }));
    await emit(EVENTS.output, { runId: "cmd-1", stream: "stdout", line: "Spooler stopped" });
    await emit(EVENTS.proposal, proposal({ status: "completed", outcome: { exitCode: 0, success: true, cancelled: false, durationMs: 900 } }));
    expect(screen.getByText("Spooler stopped")).toBeTruthy();
    expect(screen.getByText("Done")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Approve & run" })).toBeNull();
  });

  it("rejects a Tier 2 command", async () => {
    await mountApp();
    await emit(EVENTS.proposal, proposal({ id: "cmd-9" }));
    await act(async () => {
      fireEvent.click(await screen.findByRole("button", { name: "Reject" }));
    });
    expect(invokeSpy).toHaveBeenCalledWith("resolve_proposal", { id: "cmd-9", approved: false });
  });

  it("streams a chat reply and links its command results", async () => {
    await mountApp();
    const box = screen.getByPlaceholderText(/Ask Sovereign/);
    fireEvent.change(box, { target: { value: "What is using my CPU?" } });
    await act(async () => {
      fireEvent.keyDown(box, { key: "Enter" });
    });

    const call = invokeSpy.mock.calls.find(([cmd]) => cmd === "chat_send");
    expect(call).toBeTruthy();
    const args = call![1] as { requestId: string; provider: string; messages: { role: string; content: string }[] };
    expect(args.provider).toBe("claude");
    expect(args.messages).toEqual([{ role: "user", content: "What is using my CPU?" }]);

    const requestId = args.requestId;
    const events: StreamPayload[] = [
      { kind: "turnStart", requestId, turn: 0 },
      { kind: "delta", requestId, turn: 0, text: "Checking " },
      { kind: "delta", requestId, turn: 0, text: "now." },
    ];
    for (const e of events) await emit(EVENTS.stream, e);
    expect(screen.getByText("Checking now.")).toBeTruthy();

    await emit(EVENTS.stream, { kind: "turnEnd", requestId, turn: 0, text: "Checking now.\n\n```sovereign-exec\nGet-Process\n```" });
    expect(screen.getByText("Command · runs through the safety gate")).toBeTruthy();

    await emit(EVENTS.proposal, proposal({ id: "cmd-2", source: `chat:${requestId}`, command: "Get-Process", status: "completed", readOnly: true, reasons: [] }));
    await emit(EVENTS.stream, { kind: "commandResult", requestId, turn: 0, proposalId: "cmd-2", status: "completed", report: "ok" });
    await emit(EVENTS.stream, { kind: "turnStart", requestId, turn: 1 });
    await emit(EVENTS.stream, { kind: "turnEnd", requestId, turn: 1, text: "Chrome uses the most CPU." });
    await emit(EVENTS.stream, { kind: "done", requestId, note: null });

    expect(screen.getByText("Chrome uses the most CPU.")).toBeTruthy();
    const toolRow = screen.getByRole("button", { name: /Get-Process/ });
    expect(within(toolRow).getByText("Done")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Send" })).toBeTruthy();
  });

  it("asks before enabling Tier 3", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("radio", { name: /Autonomous/ }));
    expect(invokeSpy).not.toHaveBeenCalledWith("set_safety_tier", expect.anything());

    const dialog = screen.getByRole("dialog", { name: /autonomous/i });
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: "Enable Tier 3" }));
    });
    expect(invokeSpy).toHaveBeenCalledWith("set_safety_tier", { tier: "autonomous" });
    expect(screen.getByRole("radio", { name: /Autonomous/ }).getAttribute("aria-checked")).toBe("true");
  });

  it("runs the self-test from the UI", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("button", { name: "Self-test" }));
    expect(await screen.findByText("All checks passed", { exact: false })).toBeTruthy();
    expect(screen.getByText("DPAPI key encryption")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog", { name: "Self-test" })).toBeNull();
  });

  it("saves only the API key that was typed, and never shows saved keys", async () => {
    await mountApp();
    fireEvent.click(screen.getByTitle("Provider settings"));
    const dialog = await screen.findByRole("dialog", { name: "Provider settings" });
    expect(within(dialog).getByText("(saved, encrypted)")).toBeTruthy();

    fireEvent.change(within(dialog).getByPlaceholderText("AIza…"), { target: { value: "AIza-new" } });
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    });
    const call = invokeSpy.mock.calls.find(([cmd]) => cmd === "save_provider_settings");
    const patch = (call![1] as { patch: Record<string, unknown> }).patch;
    expect(patch.geminiApiKey).toBe("AIza-new");
    expect("openaiApiKey" in patch).toBe(false);
  });
});
