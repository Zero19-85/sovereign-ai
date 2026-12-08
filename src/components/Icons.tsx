// Sovereign's own vector marks. Colors come from the theme through CSS classes (App.css),
// so every icon follows the active theme and glows with it.
import { useId, type ReactNode } from "react";
import type { DeckId } from "../lib/decks";

/** The Sovereign crown: three crown points as network nodes around a neural core. */
export function BrandMark({ className = "brand-mark" }: { className?: string }) {
  const id = useId().replace(/:/g, "");
  const grad = `bm-${id}`;
  return (
    <svg className={className} viewBox="0 0 32 32" aria-hidden focusable="false">
      <defs>
        <linearGradient id={grad} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" className="bm-stop-a" />
          <stop offset="1" className="bm-stop-b" />
        </linearGradient>
      </defs>
      <g fill="none" stroke={`url(#${grad})`} strokeWidth="1.8" strokeLinejoin="miter" strokeLinecap="square">
        <path d="M6 24 4 11l7 5.5L16 6l5 10.5 7-5.5-2 13Z" />
        <path d="M7 28h18" />
        <path d="M16 19.5v-5M16 19.5l-4.5 2.5M16 19.5l4.5 2.5" strokeWidth="1.3" />
      </g>
      <g fill={`url(#${grad})`}>
        <circle cx="4" cy="11" r="2.1" />
        <circle cx="16" cy="6" r="2.1" />
        <circle cx="28" cy="11" r="2.1" />
        <circle cx="16" cy="19.5" r="2.2" />
        <circle cx="11.5" cy="22" r="1.1" />
        <circle cx="20.5" cy="22" r="1.1" />
        <circle cx="16" cy="14.5" r="1.1" />
      </g>
    </svg>
  );
}

const DECK_PATHS: Record<DeckId, ReactNode> = {
  gaming: (
    <>
      <path d="M6.5 8.5h11a4.2 4.2 0 0 1 4.1 5.1l-.9 4a2.3 2.3 0 0 1-3.9 1L15 16.5H9l-1.8 2.1a2.3 2.3 0 0 1-3.9-1l-.9-4a4.2 4.2 0 0 1 4.1-5.1Z" />
      <path d="M7.5 11.2v3.6M5.7 13h3.6" />
      <circle cx="16" cy="12" r=".6" className="fill" />
      <circle cx="18" cy="14" r=".6" className="fill" />
    </>
  ),
  devops: (
    <>
      <rect x="3.5" y="4" width="17" height="6.5" rx="1.5" />
      <rect x="3.5" y="13.5" width="17" height="6.5" rx="1.5" />
      <path d="M11 7.25h6M11 16.75h6" />
      <circle cx="7" cy="7.25" r=".9" className="fill" />
      <circle cx="7" cy="16.75" r=".9" className="fill" />
    </>
  ),
  studio: (
    <>
      <rect x="3.5" y="5" width="17" height="15" rx="1.5" />
      <path d="M3.5 9h17M7.5 5l2 4M12.5 5l2 4M17.5 5l2 4" />
      <path d="M10.5 12v5.5l4.5-2.75Z" />
    </>
  ),
  health: <path d="M2.5 12.5h4l2-5 4 10 2.3-6 1.2 1h5.5" />,
};

/** Line icon for a workload deck. */
export function DeckIcon({ id, className = "deck-svg" }: { id: DeckId; className?: string }) {
  return (
    <svg className={className} viewBox="0 0 24 24" aria-hidden focusable="false">
      <g fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
        {DECK_PATHS[id]}
      </g>
    </svg>
  );
}
