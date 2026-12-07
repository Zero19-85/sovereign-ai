// Phase 3 UI: model menus with a working Default reset, saved chats, workload decks, the
// Quick Box hand-off and window, and the audit log. Same harness as App.test.tsx: the Tauri
// bridge is mocked and any console error or unhandled error fails the test.
import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { QuickBox } from "./components/QuickBox";
import { EVENTS, QUICKBOX_EVENTS, type HardwareProfile } from "./lib/api";
import { deckActions, deckWorkflows } from "./lib/decks";
import { HARDWARE, history, invokeSpy, tauri } from "./test/tauri";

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

const calls = (cmd: string) => invokeSpy.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a as Record<string, unknown>);
const lastCall = (cmd: string) => {
  const all = calls(cmd);
  return all[all.length - 1];
};

async function chooseProvider(id: string) {
  await act(async () => {
    fireEvent.change(screen.getByRole("combobox", { name: "AI provider" }), { target: { value: id } });
  });
}

async function chooseModel(value: string) {
  await act(async () => {
    fireEvent.change(screen.getByRole("combobox", { name: "Model" }), { target: { value } });
  });
}

async function sendMessage(text: string) {
  const box = screen.getByPlaceholderText(/Ask Sovereign/);
  fireEvent.change(box, { target: { value: text } });
  await act(async () => {
    fireEvent.keyDown(box, { key: "Enter" });
  });
}

describe("Model menu", () => {
  it("lists Antigravity's models under Default, and Default resets a chosen model", async () => {
    await mountApp();
    await chooseProvider("gemini");
    const menu = screen.getByRole("combobox", { name: "Model" }) as HTMLSelectElement;
    await waitFor(() => expect(within(menu).getByRole("option", { name: "Gemini 4 Neon (High)" })).toBeTruthy());

    // Default is first, and the stale gemini-2.5 ids are gone.
    expect(menu.options[0].textContent).toBe("Default (Auto / Latest Flagship)");
    expect(menu.options[0].value).toBe("");
    expect([...menu.options].some((o) => o.value.includes("2.5"))).toBe(false);
    expect(within(menu).getByRole("option", { name: "Claude Opus 5.5 (High)" })).toBeTruthy();
    expect(menu.querySelector('optgroup[label="Gemini 4 Neon"]')).toBeTruthy();

    await chooseModel("gemini-4-neon-high");
    expect(lastCall("save_provider_settings")).toEqual({ patch: { geminiModel: "gemini-4-neon-high" } });
    await sendMessage("hello");
    expect(lastCall("chat_send")).toMatchObject({ provider: "gemini", model: "gemini-4-neon-high" });
    await act(async () => {
      tauri.emit(EVENTS.stream, { kind: "done", requestId: lastCall("chat_send")!.requestId, note: null });
    });

    // Back to Default: saved as "", and the next chat sends "" (the CLI then gets no --model).
    await chooseModel("");
    expect(lastCall("save_provider_settings")).toEqual({ patch: { geminiModel: "" } });
    expect((screen.getByRole("combobox", { name: "Model" }) as HTMLSelectElement).value).toBe("");
    await sendMessage("again");
    expect(lastCall("chat_send")).toMatchObject({ provider: "gemini", model: "" });
  });

  it("offers Claude Opus 5.5 / Sonnet 5.5 and a custom model id", async () => {
    await mountApp();
    const menu = screen.getByRole("combobox", { name: "Model" });
    await waitFor(() => expect(within(menu).getByRole("option", { name: "Claude Opus 5.5" })).toBeTruthy());
    expect(within(menu).getByRole("option", { name: "Claude Sonnet 5.5" })).toBeTruthy();

    await chooseModel("__custom__");
    const input = screen.getByRole("textbox", { name: "Custom model id" });
    fireEvent.change(input, { target: { value: "claude-opus-5-5[1m]" } });
    await act(async () => {
      fireEvent.keyDown(input, { key: "Enter" });
    });
    expect(lastCall("save_provider_settings")).toEqual({ patch: { claudeModel: "claude-opus-5-5[1m]" } });
    const after = screen.getByRole("combobox", { name: "Model" }) as HTMLSelectElement;
    expect(after.value).toBe("claude-opus-5-5[1m]");
    expect(after.options[0].value).toBe("");
  });

  it("shows xAI Grok models and what Default resolves to", async () => {
    await mountApp();
    await chooseProvider("xai");
    const menu = screen.getByRole("combobox", { name: "Model" }) as HTMLSelectElement;
    await waitFor(() => expect(menu.options[0].textContent).toBe("Default (Auto / Latest Flagship) → grok-4.7"));
    for (const name of ["Grok 4.7", "Grok 4.3", "Grok 4.1 Fast"]) {
      expect(within(menu).getByRole("option", { name })).toBeTruthy();
    }
  });

  it("opens settings from xAI's Configure button and saves the key encrypted (never echoed)", async () => {
    await mountApp();
    const pill = screen.getByText("xAI Grok").closest(".pill") as HTMLElement;
    fireEvent.click(within(pill).getByRole("button", { name: "Configure" }));
    const dialog = await screen.findByRole("dialog", { name: "Provider settings" });
    fireEvent.change(within(dialog).getByPlaceholderText("xai-…"), { target: { value: "xai-secret" } });
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    });
    const patch = lastCall("save_provider_settings")!.patch as Record<string, unknown>;
    expect(patch.xaiApiKey).toBe("xai-secret");
    expect(patch.xaiModel).toBe("");
    expect(screen.queryByDisplayValue("xai-secret")).toBeNull();
  });
});

describe("Saved chats", () => {
  it("lists a chat after sending, and reopens a saved chat with its commands", async () => {
    history.add({ id: "old-1", title: "Why is my GPU fan loud?", provider: "gemini" }, [
      { role: "user", content: "Why is my GPU fan loud?", provider: null, model: null, meta: null },
      { role: "assistant", content: "Let me check the GPU temperature.", provider: "gemini", model: "gemini-4-neon-high", meta: null },
      {
        role: "tool",
        content: "report",
        provider: null,
        model: null,
        meta: [{ proposalId: "cmd-7", status: "completed", report: "ok", command: "Get-CimInstance Win32_VideoController" }],
      },
    ]);
    await mountApp();
    const list = await screen.findByRole("list", { name: "Saved chats" });
    await within(list).findByText("Why is my GPU fan loud?");

    await act(async () => {
      fireEvent.click(within(list).getByText("Why is my GPU fan loud?"));
    });
    expect(await screen.findByText("Let me check the GPU temperature.")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Get-CimInstance Win32_VideoController/ })).toBeTruthy();
    // Reopening a chat switches to the provider it used.
    expect((screen.getByRole("combobox", { name: "AI provider" }) as HTMLSelectElement).value).toBe("gemini");

    // Continuing it sends the saved history and the same thread id.
    await sendMessage("Is that normal?");
    const sent = lastCall("chat_send")!;
    expect(sent.threadId).toBe("old-1");
    expect((sent.messages as unknown[]).length).toBe(4);
  });

  it("saves a new chat, then searches, renames and deletes it", async () => {
    await mountApp();
    await sendMessage("Check my drives");
    const list = screen.getByRole("list", { name: "Saved chats" });
    await within(list).findByText("Check my drives");
    // While its reply is streaming, the active chat can't be deleted.
    expect((within(list).getByRole("button", { name: "Delete Check my drives" }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => {
      tauri.emit(EVENTS.stream, { kind: "done", requestId: lastCall("chat_send")!.requestId, note: null });
    });

    fireEvent.change(screen.getByRole("searchbox", { name: "Search chats" }), { target: { value: "nothing-matches" } });
    expect(await within(list).findByText("No chats match.")).toBeTruthy();
    fireEvent.change(screen.getByRole("searchbox", { name: "Search chats" }), { target: { value: "drives" } });
    await within(list).findByText("Check my drives");

    fireEvent.click(within(list).getByRole("button", { name: "Rename Check my drives" }));
    const title = within(list).getByRole("textbox", { name: "Chat title" });
    fireEvent.change(title, { target: { value: "Drive health" } });
    await act(async () => {
      fireEvent.keyDown(title, { key: "Enter" });
    });
    expect(lastCall("history_rename")).toMatchObject({ title: "Drive health" });

    fireEvent.change(screen.getByRole("searchbox", { name: "Search chats" }), { target: { value: "" } });
    await within(list).findByText("Drive health");
    fireEvent.click(within(list).getByRole("button", { name: "Delete Drive health" }));
    await act(async () => {
      fireEvent.click(within(list).getByRole("button", { name: "Delete" }));
    });
    expect(calls("history_delete")).toHaveLength(1);
    await waitFor(() => expect(within(list).queryByText("Drive health")).toBeNull());
  });

  it("collapses the sidebar and remembers it", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
    expect(screen.queryByRole("list", { name: "Saved chats" })).toBeNull();
    expect(lastCall("set_pref")).toEqual({ key: "sidebar.open", value: "false" });
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }));
    expect(screen.getByRole("list", { name: "Saved chats" })).toBeTruthy();
  });
});

describe("Workload decks", () => {
  it("shows this PC's hardware and starts a tailored chat", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("button", { name: /Gaming/ }));
    const deck = await screen.findByRole("region", { name: "Gaming deck" });
    await within(deck).findByText("NVIDIA GeForce RTX 5070");
    expect(within(deck).getAllByText(/12\.0 GB VRAM/).length).toBeGreaterThan(0);
    const rig = within(deck).getByLabelText("This PC");
    expect(within(rig).getByText("AMD Ryzen 7 9800X3D 8-Core Processor")).toBeTruthy();
    expect(within(rig).getByText("ADATA LEGEND 860")).toBeTruthy();
    await within(deck).findByText("13.0 GB (41%)");

    // X3D CPU and an HDD + NVMe mix both shape the actions.
    expect(within(deck).getByText("X3D V-Cache readiness")).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(deck).getByRole("button", { name: /NVIDIA driver check/ }));
    });
    const sent = lastCall("chat_send")!;
    const text = (sent.messages as { content: string }[])[0].content;
    expect(text).toContain("NVIDIA GeForce RTX 5070");
    expect(text).toContain("Game Ready");
    expect(screen.queryByRole("region", { name: "Gaming deck" })).toBeNull();
  });

  it("adapts actions to other hardware", () => {
    const amdLaptop: HardwareProfile = {
      ...HARDWARE,
      machine: { ...HARDWARE.machine, isPortable: true },
      cpu: { ...HARDWARE.cpu, name: "AMD Ryzen 7 8845HS" },
      gpus: [{ ...HARDWARE.gpus[0], name: "AMD Radeon RX 7600S", vendor: "AMD", vendorId: 0x1002 }],
      disks: [{ ...HARDWARE.disks[1], health: "Warning" }],
    };
    const studio = deckActions("studio", amdLaptop).map((a) => a.title);
    expect(studio).toContain("AMD AMF/VCN encoder setup");
    const health = deckActions("health", amdLaptop).map((a) => a.title);
    expect(health).toContain("Battery health");
    expect(health).toContain("Disk 1 reports Warning");
    expect(health.some((t) => t.includes("Hard drive"))).toBe(false);
    expect(deckActions("gaming", amdLaptop).map((a) => a.title)).not.toContain("X3D V-Cache readiness");

    const igpu: HardwareProfile = { ...HARDWARE, gpus: [{ ...HARDWARE.gpus[0], name: "Intel UHD 770", vendor: "Intel", integrated: true }] };
    expect(deckActions("gaming", igpu)[0].title).toBe("Integrated graphics tuning");
    expect(deckActions("devops", null).length).toBeGreaterThan(3);
  });

  it("starts the game-config optimizer as a chat that asks before every change", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("button", { name: /Gaming/ }));
    const deck = await screen.findByRole("region", { name: "Gaming deck" });
    await within(deck).findByText("Tuned for NVIDIA GeForce RTX 5070");
    expect(within(deck).getByText("Tier 2 · asks before every change")).toBeTruthy();
    expect(within(deck).getByText(/Backs up each file automatically/)).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(deck).getByRole("button", { name: /Start: Optimize Game Configs & Trim Background Bloat/ }));
    });
    const sent = lastCall("chat_send")!;
    expect(sent.alwaysConfirm).toBe(true);
    const text = (sent.messages as { content: string }[])[0].content;
    expect(text).toContain("RTX 50 series");
    expect(text).toContain("Multi Frame Generation");
    expect(text).toContain("Reflex");
    expect(text).toContain("GameUserSettings.ini");
    expect(text).toContain("Set-Content -LiteralPath");
    expect(text).toMatch(/EasyAntiCheat/);

    // Ordinary checks don't force confirmation.
    await act(async () => {
      tauri.emit(EVENTS.stream, { kind: "done", requestId: sent.requestId, note: null });
    });
    fireEvent.click(screen.getByRole("button", { name: /Gaming/ }));
    const again = await screen.findByRole("region", { name: "Gaming deck" });
    await act(async () => {
      fireEvent.click(within(again).getByRole("button", { name: /Monitor refresh rates/ }));
    });
    expect(lastCall("chat_send")!.alwaysConfirm).toBe(false);
  });

  it("tunes the optimizer for AMD and Intel GPUs, and only on the Gaming deck", () => {
    const amd: HardwareProfile = { ...HARDWARE, gpus: [{ ...HARDWARE.gpus[0], name: "AMD Radeon RX 9070 XT", vendor: "AMD", vendorId: 0x1002 }] };
    const amdPrompt = deckWorkflows("gaming", amd)[0].prompt;
    expect(amdPrompt).toContain("FSR 4");
    expect(amdPrompt).toContain("Anti-Lag 2");
    expect(amdPrompt).not.toContain("DLSS");
    const arc: HardwareProfile = { ...HARDWARE, gpus: [{ ...HARDWARE.gpus[0], name: "Intel Arc B580", vendor: "Intel", vendorId: 0x8086 }] };
    expect(deckWorkflows("gaming", arc)[0].prompt).toContain("XeSS");
    expect(deckWorkflows("gaming", null)[0].alwaysConfirm).toBe(true);
    expect(deckWorkflows("studio", HARDWARE)).toEqual([]);
  });
});

describe("Quick Box", () => {
  it("hands a question from the Quick Box to the workspace as a new chat", async () => {
    await mountApp();
    await act(async () => {
      tauri.emit(EVENTS.quickSubmit, { text: "Why is my PC slow?", deck: null });
    });
    const sent = lastCall("chat_send")!;
    expect((sent.messages as { content: string }[])).toEqual([{ role: "user", content: "Why is my PC slow?" }]);
    expect(screen.getByText("Why is my PC slow?", { selector: ".msg.user" })).toBeTruthy();

    await act(async () => {
      tauri.emit(EVENTS.stream, { kind: "done", requestId: sent.requestId, note: null });
      tauri.emit(EVENTS.quickSubmit, { text: null, deck: "health" });
    });
    expect(await screen.findByRole("region", { name: "System Health deck" })).toBeTruthy();
  });

  it("docks the quick bar from the status bar", async () => {
    await mountApp();
    const btn = await screen.findByRole("button", { name: /Quick bar/ });
    await waitFor(() => expect(btn.textContent).toContain("Alt+Space"));
    await act(async () => {
      fireEvent.click(btn);
    });
    expect(lastCall("set_quickbar_docked")).toEqual({ docked: true });
    expect(btn.getAttribute("aria-pressed")).toBe("true");
  });

  it("the Quick Box window submits, opens decks, docks and hides", async () => {
    render(
      <StrictMode>
        <QuickBox />
      </StrictMode>,
    );
    const input = screen.getByRole("textbox", { name: "Ask Sovereign" });
    await waitFor(() => expect(input.getAttribute("placeholder")).toContain("Alt+Space"));
    expect(tauri.listenerCount(QUICKBOX_EVENTS.focus)).toBeGreaterThan(0);

    fireEvent.change(input, { target: { value: "  check my GPU  " } });
    await act(async () => {
      fireEvent.keyDown(input, { key: "Enter" });
    });
    expect(lastCall("quickbox_submit")).toEqual({ text: "check my GPU", deck: null });
    expect((input as HTMLInputElement).value).toBe("");

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Open Gaming deck" }));
    });
    expect(lastCall("quickbox_submit")).toEqual({ text: null, deck: "gaming" });

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Dock quick bar" }));
    });
    expect(lastCall("set_quickbar_docked")).toEqual({ docked: true });

    await act(async () => {
      fireEvent.keyDown(input, { key: "Escape" });
    });
    expect(calls("quickbox_hide")).toHaveLength(1);
    await act(() => new Promise((r) => setTimeout(r, 300)));
  });
});

describe("Audit log", () => {
  it("lists audited commands in the drawer", async () => {
    tauri.respond("audit_list", () => [
      {
        id: 1,
        ts: Date.now(),
        runId: "cmd-1",
        source: "chat:r1",
        command: "Stop-Service Spooler",
        tier: "confirm",
        readOnly: false,
        status: "rejected",
        exitCode: null,
        durationMs: null,
        reasons: [],
        notes: [],
      },
    ]);
    await mountApp();
    fireEvent.click(screen.getByRole("tab", { name: "Audit log" }));
    expect(await screen.findByText("Stop-Service Spooler")).toBeTruthy();
    expect(screen.getByText("Rejected")).toBeTruthy();
    expect(screen.getByText("AI")).toBeTruthy();
  });
});

describe("App & graphics settings", () => {
  async function openSettings() {
    await mountApp();
    const pill = screen.getByText("xAI Grok").closest(".pill") as HTMLElement;
    fireEvent.click(within(pill).getByRole("button", { name: "Configure" }));
    const dialog = await screen.findByRole("dialog", { name: "Provider settings" });
    return within(dialog).findByRole("region", { name: "App and graphics" });
  }

  it("turns close-to-tray off and on", async () => {
    const section = await openSettings();
    const box = within(section).getByRole("checkbox", { name: /Close to tray/ }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    await act(async () => {
      fireEvent.click(box);
    });
    expect(lastCall("set_close_to_tray")).toEqual({ enabled: false });
    expect(box.checked).toBe(false);
  });

  it("turns sign-in start on and off", async () => {
    const section = await openSettings();
    const box = within(section).getByRole("checkbox", { name: /Start when anyone signs in/ }) as HTMLInputElement;
    expect(box.checked).toBe(false);
    await act(async () => {
      fireEvent.click(box);
    });
    expect(lastCall("set_autostart")).toEqual({ enabled: true });
    expect(box.checked).toBe(true);
    await act(async () => {
      fireEvent.click(box);
    });
    expect(lastCall("set_autostart")).toEqual({ enabled: false });
    expect(box.checked).toBe(false);
  });

  it("routes Sovereign to the power-saving GPU, explains a single-GPU PC, and offers a restart", async () => {
    const section = await openSettings();
    expect((within(section).getByRole("radio", { name: "Windows default" }) as HTMLInputElement).checked).toBe(true);
    expect(within(section).queryByRole("button", { name: "Restart now" })).toBeNull();

    await act(async () => {
      fireEvent.click(within(section).getByRole("radio", { name: "Power-saving GPU" }));
    });
    expect(lastCall("set_graphics_mode")).toEqual({ mode: "power_saving" });
    expect(within(section).getByText(/no separate integrated GPU/)).toBeTruthy();
    expect(within(section).getByText("GpuPreference=1;")).toBeTruthy();

    await act(async () => {
      fireEvent.click(within(section).getByRole("radio", { name: /Software rendering/ }));
    });
    expect(within(section).getByText(/uses no dedicated GPU memory/)).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(section).getByRole("button", { name: "Restart now" }));
    });
    expect(calls("restart_app")).toHaveLength(1);
  });
});
