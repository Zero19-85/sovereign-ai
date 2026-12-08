import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { QuickBox } from "./components/QuickBox";
import { applyAppearance, cachedAppearance } from "./lib/theme";

// One bundle, two windows: the workspace ("main") and the floating Quick Box ("quickbox").
function windowLabel(): string {
  try {
    return getCurrentWindow().label;
  } catch {
    return "main";
  }
}

const quick = windowLabel() === "quickbox";
if (quick) document.documentElement.classList.add("qb-window");
// Paint the last-used theme before the first frame; the saved prefs confirm it once loaded.
applyAppearance(cachedAppearance());

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>{quick ? <QuickBox /> : <App />}</ErrorBoundary>
  </React.StrictMode>,
);
