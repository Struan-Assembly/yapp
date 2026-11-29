import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { onLevel, onState, type Phase } from "./api";
import "./styles.css";

const BAR_WEIGHTS = [0.55, 0.85, 1, 0.75, 0.5];

function Overlay() {
  const [phase, setPhase] = useState<Phase>("idle");
  const [enabled, setEnabled] = useState(true);
  /** What the pill says after a dictation: a failure, or a plain notice. */
  const [message, setMessage] = useState<{ kind: "error" | "notice"; text: string } | null>(null);
  const [level, setLevel] = useState(0);
  const messageTimer = useRef<number>();

  useEffect(() => {
    const unState = onState((s) => {
      setPhase(s.phase);
      setEnabled(s.showOverlay);
      if ((s.error || s.notice) && s.phase === "idle") {
        setMessage(
          s.error
            ? { kind: "error", text: s.problem ?? "Problem. Open Yapp for details" }
            : { kind: "notice", text: s.notice! },
        );
        window.clearTimeout(messageTimer.current);
        messageTimer.current = window.setTimeout(() => setMessage(null), 3500);
      } else if (s.phase !== "idle") {
        setMessage(null);
      }
    });
    const unLevel = onLevel((l) => setLevel((prev) => prev * 0.4 + l * 0.6));
    return () => {
      unState.then((f) => f());
      unLevel.then((f) => f());
    };
  }, []);

  const visible = enabled && (phase !== "idle" || message !== null);
  const kind = message && phase === "idle" ? message.kind : phase;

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
        {(kind === "error" || kind === "notice") && <span>{message?.text}</span>}
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Overlay />);
