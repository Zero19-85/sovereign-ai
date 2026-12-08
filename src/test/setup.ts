// Runs before every test file: mocks the Tauri bridge, fills jsdom gaps the way WebView2
// behaves, and fails any test that logs a console error/warning or throws unhandled.
import { afterEach, beforeEach, expect, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import { tauri } from "./tauri";

vi.mock("@tauri-apps/api/core", async () => {
  const { tauri } = await import("./tauri");
  return { invoke: (cmd: string, args?: Record<string, unknown>) => tauri.invoke(cmd, args) };
});
vi.mock("@tauri-apps/api/app", async () => {
  const { tauri } = await import("./tauri");
  return { getVersion: () => tauri.invoke("plugin:app|version") };
});
vi.mock("@tauri-apps/api/event", async () => {
  const { tauri } = await import("./tauri");
  return {
    listen: (event: string, handler: (e: { event: string; id: number; payload: unknown }) => void) =>
      tauri.listen(event, handler),
  };
});

// Chromium (WebView2) returns a Promise from scrollIntoView; jsdom has no scrollIntoView at
// all. Mirroring Chromium keeps effects that leak its return value failing in tests.
Element.prototype.scrollIntoView = function scrollIntoView() {
  return Promise.resolve() as unknown as void;
};
if (!globalThis.requestAnimationFrame) {
  globalThis.requestAnimationFrame = (cb) => setTimeout(() => cb(performance.now()), 16) as unknown as number;
  globalThis.cancelAnimationFrame = (id) => clearTimeout(id);
}
if (!globalThis.crypto?.randomUUID) {
  let n = 0;
  Object.defineProperty(globalThis.crypto, "randomUUID", {
    value: () => `00000000-0000-4000-8000-${String(++n).padStart(12, "0")}`,
  });
}

const problems: string[] = [];
const onError = (e: ErrorEvent) => problems.push(`uncaught: ${e.message}`);
const onRejection = (e: PromiseRejectionEvent) => problems.push(`unhandled rejection: ${String(e.reason)}`);

beforeEach(() => {
  problems.length = 0;
  tauri.reset();
  localStorage.clear();
  const record = (kind: string) => (...args: unknown[]) => {
    problems.push(`${kind}: ${args.map((a) => (a instanceof Error ? a.message : String(a))).join(" ")}`);
  };
  vi.spyOn(console, "error").mockImplementation(record("console.error"));
  vi.spyOn(console, "warn").mockImplementation(record("console.warn"));
  window.addEventListener("error", onError);
  window.addEventListener("unhandledrejection", onRejection);
});

afterEach(() => {
  cleanup();
  window.removeEventListener("error", onError);
  window.removeEventListener("unhandledrejection", onRejection);
  expect(problems, "console errors/warnings or unhandled errors during the test").toEqual([]);
});
