import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { onLevel, onState, type Phase } from "./api";
import "./styles.css";

const BAR_WEIGHTS = [0.55, 0.85, 1, 0.75, 0.5];

function Overlay() {
  const [phase, setPhase] = useState<Phase>("idle");
  const [enabled, setEnabled] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reason, setReason] = useState<string | null>(null);
  const [level, setLevel] = useState(0);
  const errorTimer = useRef<number>();

  useEffect(() => {
    const unState = onState((s) => {
      setPhase(s.phase);
      setEnabled(s.showOverlay);
      if (s.error && s.phase === "idle") {
        setError(s.error);
        setReason(s.problem);
        window.clearTimeout(errorTimer.current);
        errorTimer.current = window.setTimeout(() => setError(null), 3500);
      } else if (s.phase !== "idle") {
        setError(null);
      }
    });
    const unLevel = onLevel((l) => setLevel((prev) => prev * 0.4 + l * 0.6));
    return () => {
      unState.then((f) => f());
      unLevel.then((f) => f());
    };
  }, []);

  const visible = enabled && (phase !== "idle" || error !== null);
  const kind = error && phase === "idle" ? "error" : phase;

  return (
    <div className="pill-wrap">
      <div className={`pill ${kind} ${visible ? "visible" : ""}`} role="status" aria-live="polite">
        <span className="caret" />
        {(kind === "recording" || kind === "starting") && (
          <>
            <span className="bars" aria-hidden="true">
              {BAR_WEIGHTS.map((w, i) => (
                <span
                  key={i}
                  style={{ height: `${4 + (kind === "recording" ? Math.min(1, level * 1.6) : 0) * w * 14}px` }}
                />
              ))}
            </span>
            <span>Listening</span>
            {kind === "recording" && <span className="hint">Esc to cancel</span>}
          </>
        )}
        {kind === "transcribing" && (
          <>
            <span className="dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </span>
            <span>Transcribing</span>
          </>
        )}
        {kind === "error" && <span>{reason ?? "Problem. Open Yapp for details"}</span>}
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Overlay />);
