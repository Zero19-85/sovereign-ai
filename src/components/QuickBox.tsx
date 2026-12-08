import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { QUICKBOX_EVENTS, api, type QuickBoxStatus } from "../lib/api";
import { DECKS } from "../lib/decks";
import { CACHE_KEY, appearanceFromPrefs, applyAppearance, cachedAppearance } from "../lib/theme";
import { BrandMark, DeckIcon } from "./Icons";

/** The Quick Box is its own window: re-read the saved theme whenever it is summoned. */
function syncTheme() {
  api
    .getPrefs()
    .then((p) => applyAppearance(appearanceFromPrefs(p)))
    .catch(() => {});
}

/** The floating, acrylic Quick Box window (label "quickbox"). */
export function QuickBox() {
  const [text, setText] = useState("");
  const [status, setStatus] = useState<QuickBoxStatus | null>(null);
  const [expanding, setExpanding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api.quickStatus().then(setStatus).catch(() => {});
    syncTheme();
    // The workspace writes the theme cache when the user picks a theme; follow it live.
    const onStorage = (e: StorageEvent) => {
      if (e.key === CACHE_KEY) applyAppearance(cachedAppearance());
    };
    window.addEventListener("storage", onStorage);
    const subs = [
      listen(QUICKBOX_EVENTS.focus, () => {
        syncTheme();
        setExpanding(false);
        input.current?.focus();
        input.current?.select();
      }),
      listen<QuickBoxStatus>(QUICKBOX_EVENTS.state, ({ payload }) => setStatus(payload)),
    ];
    return () => {
      window.removeEventListener("storage", onStorage);
      subs.forEach((s) => s.then((off) => off()));
    };
  }, []);

  const submit = async (deck: string | null = null) => {
    const q = text.trim();
    setError(null);
    setExpanding(true);
    try {
      await api.quickSubmit(q || null, deck);
      setText("");
    } catch (e) {
      setError(String(e));
    } finally {
      // Let the expand animation play before resetting (the window may already be hidden).
      setTimeout(() => setExpanding(false), 260);
    }
  };

  const dock = async () => {
    try {
      setStatus(await api.setQuickbarDocked(!status?.docked));
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div className={`quickbox${expanding ? " expanding" : ""}${status?.docked ? " docked" : ""}`}>
      <BrandMark className="qb-mark" />
      <input
        ref={input}
        className="qb-input"
        value={text}
        placeholder={error ?? `Ask Sovereign anything…${status?.hotkey ? `  (${status.hotkey})` : ""}`}
        aria-label="Ask Sovereign"
        spellCheck={false}
        autoFocus
        onChange={(e) => setText(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            if (text.trim()) submit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            if (text) setText("");
            else api.quickHide().catch(() => {});
          }
        }}
      />
      <div className="qb-decks" role="group" aria-label="Workload decks">
        {DECKS.map((d) => (
          <button key={d.id} className="qb-btn" title={`${d.name} deck`} aria-label={`Open ${d.name} deck`} onClick={() => submit(d.id)}>
            <DeckIcon id={d.id} />
          </button>
        ))}
      </div>
      <span className="qb-sep" aria-hidden />
      <button
        className={`qb-btn${status?.docked ? " on" : ""}`}
        title={status?.docked ? "Undock (hide until the hotkey)" : "Dock above the taskbar"}
        aria-label="Dock quick bar"
        aria-pressed={!!status?.docked}
        onClick={dock}
      >
        📌
      </button>
      <button className="qb-btn" title="Open the full workspace" aria-label="Open Sovereign" onClick={() => submit()}>
        ⤢
      </button>
    </div>
  );
}
