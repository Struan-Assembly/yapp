import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { api, onLevel, onPreview, onState, type Phase, type PreviewPayload, type StatePayload } from "./api";
import "./styles.css";

const BAR_WEIGHTS = [0.55, 0.85, 1, 0.75, 0.5];
const NO_PREVIEW: PreviewPayload = { settled: "", tail: "" };

function Overlay() {
  const [phase, setPhase] = useState<Phase>("idle");
  const [enabled, setEnabled] = useState(true);
  /** What the pill says after a dictation: a failure, or a plain notice. */
  const [message, setMessage] = useState<{ kind: "error" | "notice"; text: string } | null>(null);
  const [level, setLevel] = useState(0);
  /** The words heard so far; kept while transcribing, cleared at idle. */
  const [preview, setPreview] = useState<PreviewPayload>(NO_PREVIEW);
  const [overflowing, setOverflowing] = useState(false);
  const messageTimer = useRef<number>();
  const pill = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const apply = (s: StatePayload) => {
      setPhase(s.phase);
      setEnabled(s.showOverlay);
      if (s.phase === "idle" || s.phase === "starting") setPreview(NO_PREVIEW);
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
    };
    // Each state is answered, so Yapp can tell this page still runs and
    // reload it when it does not.
    const unState = onState((s) => {
      apply(s);
      api.overlaySeen().catch(() => {});
    });
    // A page that loads mid-dictation (after a reload) starts from the
    // current state instead of waiting for the next change.
    unState.then(() => api.overlaySeen().then(apply).catch(() => {}));
    const unLevel = onLevel((l) => setLevel((prev) => prev * 0.4 + l * 0.6));
    const unPreview = onPreview(setPreview);
    return () => {
      unState.then((f) => f());
      unLevel.then((f) => f());
      unPreview.then((f) => f());
    };
  }, []);

  const visible = enabled && (phase !== "idle" || message !== null);
  const kind = message && phase === "idle" ? message.kind : phase;
  const hasWords = preview.settled.trim() !== "" || preview.tail.trim() !== "";
  const expanded = hasWords && (kind === "recording" || kind === "starting" || kind === "transcribing");

  // The card grows from the pill's own width: an auto width cannot be
  // animated, so the transition starts from the width last measured.
  const compactWidth = useRef(0);
  const wasExpanded = useRef(false);
  useLayoutEffect(() => {
    const el = pill.current;
    if (!el) return;
    if (!expanded) {
      compactWidth.current = el.getBoundingClientRect().width;
    } else if (!wasExpanded.current && compactWidth.current > 0) {
      el.style.width = `${compactWidth.current}px`;
      void el.offsetWidth;
      el.style.width = "";
    }
    wasExpanded.current = expanded;
  });

  // Newest words stay in view; older lines scroll up under the top fade.
  useLayoutEffect(() => {
    const el = text.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    setOverflowing(el.scrollHeight > el.clientHeight + 1);
  }, [preview, expanded]);

  return (
    <div className="pill-wrap">
      <div ref={pill} className={`pill ${kind} ${visible ? "visible" : ""} ${expanded ? "expanded" : ""}`}>
        <div className="preview" aria-hidden={!expanded}>
          <div ref={text} className={`preview-text ${overflowing ? "faded" : ""}`}>
            <span className="settled">{preview.settled}</span>
            {preview.settled && preview.tail ? " " : ""}
            <span className="tail">{preview.tail}</span>
          </div>
        </div>
        <div className="status" role="status" aria-live="polite">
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
              {/* The microphone can take a second to wake; speech counts from "Listening". */}
              <span>{kind === "starting" ? "Starting mic" : "Listening"}</span>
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
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Overlay />);
