// Color themes. A theme is only a data-theme attribute on <html>; every color lives in App.css
// as CSS variables, so switching is instant, needs no inline styles (strict CSP), and both
// windows (workspace and Quick Box) follow the same saved choice.

export type ThemeId = "neon-blue" | "neon-red" | "toxic-green" | "cyber-purple" | "deep-amber" | "synapse" | "fluent";

export interface ThemeInfo {
  id: ThemeId;
  name: string;
  tagline: string;
}

export const THEMES: ThemeInfo[] = [
  { id: "neon-blue", name: "Neon Blue", tagline: "Cyber cyan and electric blue" },
  { id: "neon-red", name: "Neon Red", tagline: "Crimson rebel, cyberpunk red" },
  { id: "toxic-green", name: "Toxic Green", tagline: "Matrix and synth green" },
  { id: "cyber-purple", name: "Cyber Purple", tagline: "Synthwave violet" },
  { id: "deep-amber", name: "Deep Amber", tagline: "Tactical warm amber" },
  { id: "synapse", name: "Synapse", tagline: "Ice cyan is you, magenta is the AI" },
  { id: "fluent", name: "Fluent", tagline: "Calm Windows 11 dark, no glow" },
];

export const DEFAULT_THEME: ThemeId = "neon-blue";

export interface Appearance {
  theme: ThemeId;
  /** Near-black (#030307) surfaces instead of the softer obsidian greys. */
  deepBlack: boolean;
}

export const DEFAULT_APPEARANCE: Appearance = { theme: DEFAULT_THEME, deepBlack: true };

/** Saved in the app's prefs table (sovereign.db), the source of truth. */
export const PREF_THEME = "ui.theme";
export const PREF_DEEP_BLACK = "ui.deepBlack";

/** Mirror in localStorage so a window paints in the right colors before prefs load. */
export const CACHE_KEY = "sovereign.appearance";

export const isThemeId = (v: unknown): v is ThemeId => THEMES.some((t) => t.id === v);

export function appearanceFromPrefs(prefs: Record<string, string>): Appearance {
  return {
    theme: isThemeId(prefs[PREF_THEME]) ? prefs[PREF_THEME] : DEFAULT_APPEARANCE.theme,
    deepBlack: prefs[PREF_DEEP_BLACK] === undefined ? DEFAULT_APPEARANCE.deepBlack : prefs[PREF_DEEP_BLACK] === "true",
  };
}

export function cachedAppearance(): Appearance {
  try {
    const raw = JSON.parse(localStorage.getItem(CACHE_KEY) ?? "null");
    if (raw && isThemeId(raw.theme) && typeof raw.deepBlack === "boolean") return { theme: raw.theme, deepBlack: raw.deepBlack };
  } catch {
    // A damaged cache just means default colors until prefs load.
  }
  return DEFAULT_APPEARANCE;
}

/** Paints the document in `a` and updates the cache the other window listens to. */
export function applyAppearance(a: Appearance) {
  const root = document.documentElement;
  root.dataset.theme = a.theme;
  root.dataset.depth = a.deepBlack ? "deep" : "obsidian";
  try {
    const next = JSON.stringify(a);
    if (localStorage.getItem(CACHE_KEY) !== next) localStorage.setItem(CACHE_KEY, next);
  } catch {
    // Storage can be unavailable; the attribute above is what matters.
  }
}
