// UI polish: color themes (saved and restored), the System drawer tab, PowerShell syntax
// colors, markdown tables, runtime badges and the version tag. Same harness as the others.
import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { MessageText } from "./components/MessageText";
import { comboFromKey } from "./components/SystemPanel";
import { EVENTS, type Proposal } from "./lib/api";
import { tableRoles, tokenizePowerShell, type TokenKind } from "./lib/highlight";
import { CACHE_KEY, appearanceFromPrefs, cachedAppearance } from "./lib/theme";
import { invokeSpy, tauri } from "./test/tauri";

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

const prefCalls = () =>
  invokeSpy.mock.calls.filter(([c]) => c === "set_pref").map(([, a]) => a as { key: string; value: string });

const html = document.documentElement;

beforeEach(() => {
  delete html.dataset.theme;
  delete html.dataset.depth;
});

describe("Themes", () => {
  it("switches theme and deep black from the System tab, and saves both", async () => {
    await mountApp();
    await waitFor(() => expect(html.dataset.theme).toBe("neon-blue"));
    expect(html.dataset.depth).toBe("deep");

    fireEvent.click(screen.getByRole("tab", { name: /System/ }));
    const themes = screen.getByRole("radiogroup", { name: "Color theme" });
    expect(within(themes).getAllByRole("radio")).toHaveLength(7);
    expect(within(themes).getByRole("radio", { name: /Neon Blue/ }).getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      fireEvent.click(within(themes).getByRole("radio", { name: /Synapse/ }));
    });
    expect(html.dataset.theme).toBe("synapse");
    expect(within(themes).getByRole("radio", { name: /Synapse/ }).getAttribute("aria-checked")).toBe("true");
    expect(prefCalls()).toContainEqual({ key: "ui.theme", value: "synapse" });

    await act(async () => {
      fireEvent.click(screen.getByRole("switch", { name: /Deep black/ }));
    });
    expect(html.dataset.depth).toBe("obsidian");
    expect(prefCalls()).toContainEqual({ key: "ui.deepBlack", value: "false" });
    // The Quick Box window follows through this cache.
    expect(JSON.parse(localStorage.getItem(CACHE_KEY) ?? "{}")).toEqual({ theme: "synapse", deepBlack: false });
  });

  it("restores the saved theme at startup", async () => {
    tauri.respond("get_prefs", () => ({ "ui.theme": "deep-amber", "ui.deepBlack": "false" }));
    await mountApp();
    await waitFor(() => expect(html.dataset.theme).toBe("deep-amber"));
    expect(html.dataset.depth).toBe("obsidian");
  });

  it("ignores unknown or damaged saved values", () => {
    expect(appearanceFromPrefs({ "ui.theme": "hotdog-stand" })).toEqual({ theme: "neon-blue", deepBlack: true });
    localStorage.setItem(CACHE_KEY, "{not json");
    expect(cachedAppearance()).toEqual({ theme: "neon-blue", deepBlack: true });
  });

  it("keeps provider keys in their dialog and startup settings in the System tab", async () => {
    await mountApp();
    fireEvent.click(screen.getByTitle("Provider settings"));
    const dialog = await screen.findByRole("dialog", { name: "Provider settings" });
    await within(dialog).findByText("Claude");
    expect(within(dialog).queryByRole("region", { name: "App and graphics" })).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));

    fireEvent.click(screen.getByRole("tab", { name: /System/ }));
    expect(await screen.findByRole("region", { name: "App and graphics" })).toBeTruthy();
    expect(within(screen.getByRole("region", { name: "Startup and system" })).getByText("Alt+Space")).toBeTruthy();
    expect(await screen.findByRole("meter", { name: "CPU load" })).toBeTruthy();
    expect(screen.getByText(/NVIDIA GeForce RTX 5070/)).toBeTruthy();
  });

  it("records a new Quick Box hotkey, explains a refusal, and resets to the default", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("tab", { name: /System/ }));
    const region = await screen.findByRole("region", { name: "Startup and system" });
    const hotkeyCalls = () => invokeSpy.mock.calls.filter(([c]) => c === "set_quickbox_hotkey").map(([, a]) => a);
    expect(within(region).queryByRole("button", { name: "Reset to default" })).toBeNull();

    // Escape cancels without saving.
    fireEvent.click(within(region).getByRole("button", { name: "Change hotkey…" }));
    fireEvent.keyDown(within(region).getByRole("button", { name: /Press the new hotkey/ }), { code: "Escape", key: "Escape" });
    expect(within(region).getByText("Alt+Space")).toBeTruthy();
    expect(hotkeyCalls()).toEqual([]);

    // Modifiers alone only preview; Ctrl + a letter is refused and the old hotkey stays.
    fireEvent.click(within(region).getByRole("button", { name: "Change hotkey…" }));
    const rec = within(region).getByRole("button", { name: /Press the new hotkey/ });
    fireEvent.keyDown(rec, { code: "ControlLeft", key: "Control", ctrlKey: true });
    expect(rec.textContent).toBe("Ctrl+…");
    fireEvent.keyDown(rec, { code: "KeyC", key: "c", ctrlKey: true });
    expect((await within(region).findByRole("alert")).textContent).toMatch(/every app/);

    // A good combination is saved and shown.
    fireEvent.keyDown(rec, { code: "KeyK", key: "K", ctrlKey: true, shiftKey: true });
    expect(await within(region).findByText("Ctrl+Shift+K")).toBeTruthy();
    expect(within(region).queryByRole("alert")).toBeNull();
    expect(hotkeyCalls().slice(-1)[0]).toEqual({ hotkey: "Ctrl+Shift+K" });

    fireEvent.click(within(region).getByRole("button", { name: "Reset to default" }));
    expect(await within(region).findByText("Alt+Space")).toBeTruthy();
    expect(hotkeyCalls().slice(-1)[0]).toEqual({ hotkey: null });
    expect(within(region).queryByRole("button", { name: "Reset to default" })).toBeNull();
  });
});

describe("Hotkey recorder", () => {
  const key = (code: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) =>
    comboFromKey({ code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

  it("names keys the way the backend reads them", () => {
    expect(key("KeyK", { ctrlKey: true, shiftKey: true })).toEqual({ text: "Ctrl+Shift+K", complete: true });
    expect(key("Digit1", { altKey: true, ctrlKey: true })).toEqual({ text: "Ctrl+Alt+1", complete: true });
    expect(key("Space", { metaKey: true, altKey: true })).toEqual({ text: "Alt+Win+Space", complete: true });
    expect(key("F13")).toEqual({ text: "F13", complete: true });
    expect(key("Numpad1", { ctrlKey: true })).toEqual({ text: "Ctrl+Numpad1", complete: true });
    expect(key("AltLeft", { altKey: true })).toEqual({ text: "Alt+…", complete: false });
    expect(key("MetaRight", { metaKey: true })).toEqual({ text: "Win+…", complete: false });
    // No physical code (macro tools): fall back to the character.
    expect(comboFromKey({ code: "", key: "k", ctrlKey: true, altKey: true, shiftKey: false, metaKey: false })).toEqual({
      text: "Ctrl+Alt+K",
      complete: true,
    });
    expect(comboFromKey({ code: "", key: "Control", ctrlKey: true, altKey: false, shiftKey: false, metaKey: false }).complete).toBe(false);
  });
});

describe("GPU load", () => {
  it("shows GPU load in the System tab and on the deck's GPU card", async () => {
    await mountApp();
    fireEvent.click(screen.getByRole("tab", { name: /System/ }));
    const gpu = (await screen.findByRole("meter", { name: "GPU load" })) as HTMLMeterElement;
    expect(gpu.value).toBe(37);
    expect(within(screen.getByRole("region", { name: "Live telemetry" })).getByText("37%")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /Gaming/ }));
    const deck = await screen.findByRole("region", { name: "Gaming deck" });
    await waitFor(() => expect(within(deck).getAllByRole("meter", { name: "Load" })).toHaveLength(2));
  });

  it("leaves the GPU bar out when Windows has no GPU counters", async () => {
    tauri.respond("get_live_metrics", () => ({
      cpuPercent: 10,
      gpuPercent: null,
      memoryLoadPercent: 40,
      memoryUsedBytes: 1,
      memoryTotalBytes: 2,
      volumes: [],
    }));
    await mountApp();
    fireEvent.click(screen.getByRole("tab", { name: /System/ }));
    await screen.findByRole("meter", { name: "CPU load" });
    expect(screen.queryByRole("meter", { name: "GPU load" })).toBeNull();
  });
});

describe("Header", () => {
  it("shows the app's real version", async () => {
    await mountApp();
    expect(await screen.findByText("// v0.1.0-CORE")).toBeTruthy();
  });
});

describe("PowerShell highlighting", () => {
  const kinds = (src: string) => tokenizePowerShell(src).filter((t) => t.kind !== "plain").map((t) => [t.kind, t.text] as [TokenKind, string]);

  it("types cmdlets, parameters, operators, variables, numbers, strings and comments", () => {
    expect(kinds(`Get-Volume | Where-Object { $_.SizeRemaining -gt 10GB } # low space`)).toEqual([
      ["cmdlet", "Get-Volume"],
      ["punct", "|"],
      ["cmdlet", "Where-Object"],
      ["punct", "{"],
      ["variable", "$_"],
      ["operator", "-gt"],
      ["number", "10GB"],
      ["punct", "}"],
      ["comment", "# low space"],
    ]);
    expect(kinds(`Stop-Service -Name 'Spooler' -Force`)).toEqual([
      ["cmdlet", "Stop-Service"],
      ["param", "-Name"],
      ["string", "'Spooler'"],
      ["param", "-Force"],
    ]);
    expect(kinds(`foreach ($p in [System.IO.Path]::GetTempPath()) { "x $p" }`).map(([k]) => k)).toEqual([
      "keyword",
      "punct",
      "variable",
      "keyword",
      "type",
      "punct",
      "punct",
      "punct",
      "punct",
      "string",
      "punct",
    ]);
  });

  it("never loses or reorders text", () => {
    const src = `Get-CimInstance Win32_OperatingSystem | Select-Object Caption, "Version" <# block\ncomment #> -f $env:PATH 'it''s'`;
    expect(
      tokenizePowerShell(src)
        .map((t) => t.text)
        .join(""),
    ).toBe(src);
  });

  it("finds PowerShell table headers and rules in output", () => {
    expect(tableRoles(["", "Name   Status", "----   ------", "Spooler Running", "", "---"])).toEqual([null, "th", "rule", "tr", null, "rule"]);
  });

  it("colors PowerShell code blocks in replies, leaves other languages plain", () => {
    const { container } = render(<MessageText text={"```powershell\nGet-Process -Name explorer\n```\n```json\n{\"a\": 1}\n```"} />);
    const blocks = container.querySelectorAll("pre");
    expect(blocks[0].querySelector(".tk-cmdlet")?.textContent).toBe("Get-Process");
    expect(blocks[0].textContent).toBe("Get-Process -Name explorer");
    expect(blocks[1].querySelector("span")).toBeNull();
  });
});

describe("Markdown tables", () => {
  it("renders a GitHub-style table with alignment", () => {
    render(<MessageText text={"Drives:\n\n| Drive | Free |\n|:-|--:|\n| C: | **120 GB** |\n| D: | 2 TB |\n\nDone."} />);
    const table = screen.getByRole("table");
    expect(within(table).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Drive", "Free"]);
    const cells = within(table).getAllByRole("cell");
    expect(cells.map((c) => c.textContent)).toEqual(["C:", "120 GB", "D:", "2 TB"]);
    expect(cells[1].className).toBe("al-right");
    expect(cells[1].querySelector("strong")).toBeTruthy();
    expect(screen.getByText("Drives:")).toBeTruthy();
    expect(screen.getByText("Done.")).toBeTruthy();
  });

  it("leaves pipes that aren't a table alone", () => {
    render(<MessageText text={"Run Get-Process | Sort-Object CPU to see it.\n| not | a table |"} />);
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("Execution chips", () => {
  it("shows how long a finished command took in the chat", async () => {
    await mountApp();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "list processes" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Send" }));
    });
    const id = (invokeSpy.mock.calls.find(([c]) => c === "chat_send")?.[1] as { requestId: string }).requestId;
    const p: Proposal = {
      id: "cmd-t",
      source: `chat:${id}`,
      command: "Get-Process",
      tier: "confirm",
      readOnly: true,
      status: "completed",
      reasons: [],
      notes: [],
      outcome: { exitCode: 0, success: true, cancelled: false, durationMs: 700 },
    };
    await act(async () => {
      tauri.emit(EVENTS.proposal, p);
      tauri.emit(EVENTS.stream, { kind: "commandResult", requestId: id, turn: 0, proposalId: "cmd-t", status: "completed", report: "ok", command: "Get-Process" });
    });
    const row = await screen.findByRole("button", { name: /Get-Process/ });
    expect(within(row).getByText("0.7s")).toBeTruthy();
    expect(within(row).getByText("Done")).toBeTruthy();
  });
});
