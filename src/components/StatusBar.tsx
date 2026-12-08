import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { TIERS, type AdminStatus, type ProviderId, type ProviderStatus, type QuickBoxStatus, type SafetyTier } from "../lib/api";
import { BrandMark } from "./Icons";

interface Props {
  admin: AdminStatus | null;
  providers: ProviderStatus[];
  loggingIn: Set<ProviderId>;
  active: ProviderId;
  tier: SafetyTier;
  onSelect: (id: ProviderId) => void;
  onAction: (p: ProviderStatus) => void;
  onRefresh: () => void;
  onSettings: () => void;
  onSelfTest: () => void;
  onTier: (tier: SafetyTier) => void;
  quick: QuickBoxStatus | null;
  onToggleQuickbar: () => void;
}

const ACTION_LABEL = { signIn: "Sign in", install: "Install", start: "Start", configure: "Configure" } as const;

export function StatusBar(props: Props) {
  const { admin, providers, loggingIn, active, tier } = props;
  const [confirmAuto, setConfirmAuto] = useState(false);
  const [version, setVersion] = useState<string | null>(null);

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  return (
    <header className="statusbar">
      <div className="brand" title={version ? `Sovereign AI ${version}` : "Sovereign AI"}>
        <BrandMark />
        <span className="brand-name">
          Sovereign <span className="brand-ai">AI</span>
        </span>
        {version && <span className="brand-version">{`// v${version}-CORE`}</span>}
      </div>

      <nav className="providers" aria-label="AI providers">
        {providers.map((p) => {
          const waiting = loggingIn.has(p.id);
          // Keep pills short; the full detail is in the tooltip.
          const label = p.ready ? (p.account ?? "Ready") : waiting ? "Waiting…" : p.action ? "" : "Not set up";
          return (
            <div
              key={p.id}
              className={`pill${p.id === active ? " active" : ""}${p.ready ? " ready" : ""}`}
              title={`${p.name}: ${p.detail}`}
            >
              <button className="pill-main" onClick={() => props.onSelect(p.id)}>
                <span className={`dot ${p.ready ? "ok" : waiting ? "wait" : "off"}`} />
                <span className="pill-name">{p.name}</span>
                {label && <span className="pill-detail">{label}</span>}
              </button>
              {!p.ready && p.action && (
                <button
                  className="pill-action"
                  disabled={waiting}
                  onClick={() => (p.action === "configure" ? props.onSettings() : props.onAction(p))}
                >
                  {waiting ? "…" : ACTION_LABEL[p.action]}
                </button>
              )}
            </div>
          );
        })}
        <button className="icon-btn" title="Re-check providers" aria-label="Re-check providers" onClick={props.onRefresh}>
          ⟳
        </button>
        <button className="icon-btn" title="Provider settings" aria-label="Provider settings" onClick={props.onSettings}>
          ⚙
        </button>
        <button className="icon-btn selftest-btn" title="Run the self-test" onClick={props.onSelfTest}>
          Self-test
        </button>
        <button
          className={`icon-btn quickbar-btn${props.quick?.docked ? " on" : ""}`}
          aria-pressed={!!props.quick?.docked}
          title={
            (props.quick?.hotkey ? `Quick Box: press ${props.quick.hotkey} anywhere. ` : props.quick?.hotkeyError ? `${props.quick.hotkeyError}. ` : "") +
            (props.quick?.docked ? "Click to undock the quick bar." : "Click to dock the quick bar above the taskbar.")
          }
          onClick={props.onToggleQuickbar}
        >
          Quick bar{props.quick?.hotkey ? <kbd>{props.quick.hotkey}</kbd> : null}
        </button>
      </nav>

      <div className="tier" role="radiogroup" aria-label="Safety tier">
        {TIERS.map((t) => (
          <button
            key={t.id}
            role="radio"
            aria-checked={tier === t.id}
            className={`tier-btn t-${t.id}${tier === t.id ? " on" : ""}`}
            title={t.help}
            onClick={() => (t.id === "autonomous" && tier !== t.id ? setConfirmAuto(true) : props.onTier(t.id))}
          >
            <span className="tier-n">{t.n}</span>
            {t.label}
          </button>
        ))}
        {confirmAuto && (
          <div className="popover" role="dialog" aria-label="Enable autonomous tier">
            <p>
              <strong>Tier 3 runs AI commands without asking.</strong> Before each system-changing command
              Sovereign tries a System Restore point and saves .reg backups, but changes still happen
              immediately.
            </p>
            <div className="popover-actions">
              <button className="ghost" onClick={() => setConfirmAuto(false)}>
                Cancel
              </button>
              <button
                className="danger"
                onClick={() => {
                  setConfirmAuto(false);
                  props.onTier("autonomous");
                }}
              >
                Enable Tier 3
              </button>
            </div>
          </div>
        )}
      </div>

      <div
        className={`admin ${admin === null ? "pending" : admin.isElevated ? "ok" : "bad"}`}
        title={admin ? `${admin.computer}\\${admin.user} · PID ${admin.pid}` : "Checking…"}
      >
        <span className="dot" />
        {admin === null ? "…" : admin.isElevated ? "ADMINISTRATOR ACTIVE" : "NOT ELEVATED"}
      </div>
    </header>
  );
}
