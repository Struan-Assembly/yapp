import { useCallback, useEffect, useRef, useState } from "react";
import {
  api,
  onModel,
  onState,
  onWindowFocus,
  type ModelStatus,
  type Permissions,
  type Phase,
  type Settings,
} from "./api";
import { AppTile, Wordmark } from "./Brand";
import { isModifier, keyGlyph, keyLabel, sortKeys } from "./keys";

function formatMB(bytes: number): string {
  return `${Math.round(bytes / 1_000_000)} MB`;
}

export function App() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [model, setModel] = useState<ModelStatus | null>(null);
  const [perms, setPerms] = useState<Permissions | null>(null);
  const [mics, setMics] = useState<string[]>([]);
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);
  const [mac, setMac] = useState(true);

  useEffect(() => {
    api.getSettings().then(setSettings);
    api.modelStatus().then(setModel);
    api.permissions().then(setPerms);
    api.listMicrophones().then(setMics);
    api.platform().then((p) => setMac(p === "macos"));
    const unState = onState((s) => {
      setPhase(s.phase);
      if (s.error) setError(s.error);
    });
    const unModel = onModel(setModel);
    // Permissions change in System Settings and microphones come and go,
    // so re-check whenever the window gains focus.
    const unFocus = onWindowFocus(() => {
      api.permissions().then(setPerms);
      api.listMicrophones().then(setMics);
    });
    return () => {
      unState.then((f) => f());
      unModel.then((f) => f());
      unFocus.then((f) => f());
    };
  }, []);

  const save = useCallback(
    (patch: Partial<Settings>) => {
      if (!settings) return;
      const next = { ...settings, ...patch };
      setSettings(next);
      api.saveSettings(next).catch((e) => {
        setError(String(e));
        api.getSettings().then(setSettings);
      });
    },
    [settings],
  );

  if (!settings || !model || !perms) {
    return <div className="titlebar" data-tauri-drag-region />;
  }

  const needsAccess = perms.needsAccessibility && !perms.accessibility;
  const setupDone = model.installed && !needsAccess;

  return (
    <>
      <div className="titlebar" data-tauri-drag-region />
      <div className="scroll">
        <main className="page">
          <header className="masthead" data-tauri-drag-region>
            <AppTile size={28} />
            <span className="wordmark">
              <Wordmark height={19} />
            </span>
          </header>

          {error && (
            <div className="banner" role="alert">
              <span className="icon">
                <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
                  <circle cx="8" cy="8" r="7" fill="currentColor" />
                  <rect x="7.1" y="3.8" width="1.8" height="5.4" rx="0.9" fill="#fff" />
                  <circle cx="8" cy="11.6" r="1.05" fill="#fff" />
                </svg>
              </span>
              <p>{error}</p>
              <button onClick={() => setError(null)}>Dismiss</button>
            </div>
          )}

          {setupDone ? (
            <Stage
              settings={settings}
              phase={phase}
              mac={mac}
              onShortcut={(shortcut) => save({ shortcut })}
            />
          ) : (
            <SetupStage model={model} perms={perms} />
          )}

          <section className="group">
            <h2>Dictation</h2>
            <div className="card">
              {!setupDone && (
                <ShortcutRow keys={settings.shortcut} mac={mac} onChange={(shortcut) => save({ shortcut })} />
              )}
              <div className="row">
                <div className="text">
                  <div className="title">Mode</div>
                  <div className="hint">
                    {settings.mode === "hold"
                      ? "Hold the shortcut while you talk. Let go to type."
                      : "Press once to start, press again to type."}
                  </div>
                </div>
                <div className="segmented" role="group" aria-label="Mode">
                  <button aria-pressed={settings.mode === "hold"} onClick={() => save({ mode: "hold" })}>
                    Hold to talk
                  </button>
                  <button aria-pressed={settings.mode === "toggle"} onClick={() => save({ mode: "toggle" })}>
                    Toggle
                  </button>
                </div>
              </div>
              <div className="row">
                <div className="text">
                  <div className="title" id="microphone-label">
                    Microphone
                  </div>
                  {settings.microphone && !mics.includes(settings.microphone) && (
                    <div className="hint">Not connected. Yapp uses the system default until it's back.</div>
                  )}
                </div>
                <select
                  id="microphone"
                  aria-labelledby="microphone-label"
                  value={settings.microphone ?? ""}
                  onChange={(e) => save({ microphone: e.target.value || null })}
                >
                  <option value="">System default</option>
                  {settings.microphone && !mics.includes(settings.microphone) && (
                    <option value={settings.microphone}>{settings.microphone} (not connected)</option>
                  )}
                  {mics.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </div>
              <div className="row">
                <div className="text">
                  <div className="title">When you finish talking</div>
                  <div className="hint">
                    {settings.output === "paste"
                      ? "The text is pasted where your cursor is, and your clipboard is put back."
                      : "The text is copied for you to paste."}
                  </div>
                </div>
                <div className="segmented" role="group" aria-label="When you finish talking">
                  <button aria-pressed={settings.output === "paste"} onClick={() => save({ output: "paste" })}>
                    Paste
                  </button>
                  <button aria-pressed={settings.output === "copy"} onClick={() => save({ output: "copy" })}>
                    Copy only
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section className="group">
            <h2>General</h2>
            <div className="card">
              <ToggleRow
                id="overlay"
                title="Show recording indicator"
                hint="A small pill at the bottom of the screen while Yapp listens."
                checked={settings.showOverlay}
                onChange={(showOverlay) => save({ showOverlay })}
              />
              <ToggleRow
                id="instant"
                title="Instant start"
                hint="Keeps the microphone open so your first word is never cut off. Your system shows the microphone as in use."
                checked={settings.instantStart}
                onChange={(instantStart) => save({ instantStart })}
              />
              <ToggleRow
                id="sound"
                title="Play a sound when listening"
                hint="A soft tone the moment Yapp starts hearing you."
                checked={settings.startSound}
                onChange={(startSound) => save({ startSound })}
              />
              <ToggleRow
                id="login"
                title="Start Yapp when you log in"
                checked={settings.startAtLogin}
                onChange={(startAtLogin) => save({ startAtLogin })}
              />
            </div>
          </section>

          <footer className="footer">
            <svg width="11" height="12" viewBox="0 0 11 12" aria-hidden="true">
              <rect x="1" y="5" width="9" height="6.2" rx="1.6" fill="currentColor" />
              <path d="M3 5V3.6a2.5 2.5 0 0 1 5 0V5" fill="none" stroke="currentColor" strokeWidth="1.4" />
            </svg>
            <span>
              Everything you say stays on this computer. Speech model: Parakeet TDT 0.6B v3 by NVIDIA, CC BY 4.0.
            </span>
          </footer>
        </main>
      </div>
    </>
  );
}

function Tick() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-label="Done">
      <path
        d="M2.5 6.3l2.3 2.3 4.7-5"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.9"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function Keycaps({ keys, mac }: { keys: string[]; mac: boolean }) {
  return (
    <span className="keys">
      {sortKeys(keys).map((k) => {
        const glyph = keyGlyph(k, mac);
        return (
          <kbd className="key" key={k}>
            {glyph && <span className="glyph">{glyph}</span>}
            {keyLabel(k, mac)}
          </kbd>
        );
      })}
    </span>
  );
}

/** Captures a new shortcut: the keys held at the widest moment, on release. */
function useShortcutCapture(onChange: (keys: string[]) => void) {
  const [capturing, setCapturing] = useState(false);
  const [held, setHeld] = useState<string[]>([]);
  const down = useRef(new Set<string>());
  const peak = useRef<string[]>([]);

  useEffect(() => {
    if (!capturing) return;
    api.setShortcutCapture(true);
    down.current.clear();
    peak.current = [];
    setHeld([]);

    const finish = (keys: string[] | null) => {
      setCapturing(false);
      setHeld([]);
      api.setShortcutCapture(false);
      if (keys && keys.length) onChange(sortKeys(keys));
    };
    const onDown = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.code === "Escape" && down.current.size === 0) return finish(null);
      down.current.add(e.code);
      if (down.current.size >= peak.current.length) peak.current = [...down.current];
      setHeld([...peak.current]);
    };
    const onUp = (e: KeyboardEvent) => {
      e.preventDefault();
      down.current.delete(e.code);
      if (down.current.size === 0) {
        const keys = peak.current;
        // A shortcut needs a modifier or a function key, so plain typing
        // can't trigger it.
        const ok = keys.some(isModifier) || keys.some((k) => /^F\d+$/.test(k));
        finish(ok ? keys : null);
      }
    };
    window.addEventListener("keydown", onDown, true);
    window.addEventListener("keyup", onUp, true);
    return () => {
      window.removeEventListener("keydown", onDown, true);
      window.removeEventListener("keyup", onUp, true);
      api.setShortcutCapture(false);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capturing]);

  return { capturing, held, toggle: () => setCapturing((c) => !c) };
}

/** The top of the page once Yapp is ready: how to dictate, and what it's doing now. */
function Stage(props: { settings: Settings; phase: Phase; mac: boolean; onShortcut: (keys: string[]) => void }) {
  const { settings, phase, mac } = props;
  const capture = useShortcutCapture(props.onShortcut);
  const hold = settings.mode === "hold";

  let chip = { cls: "ready", text: "Ready" };
  if (phase === "starting" || phase === "recording") chip = { cls: "listening", text: "Listening" };
  if (phase === "transcribing") chip = { cls: "working", text: "Transcribing" };

  return (
    <section className="stage" aria-label="Dictation shortcut">
      {!capture.capturing && (
        <span className={`chip ${chip.cls}`} role="status">
          <span className="dot" />
          {chip.text}
        </span>
      )}
      {capture.capturing ? (
        <h1 className="stage-title">
          {capture.held.length ? <Keycaps keys={capture.held} mac={mac} /> : "Press your new shortcut"}
          <span className="caret" aria-hidden="true" />
        </h1>
      ) : (
        <h1 className="stage-title">
          {hold ? "Hold" : "Press"} <Keycaps keys={settings.shortcut} mac={mac} /> {hold ? "and talk" : "to talk"}
          <span className="caret" aria-hidden="true" />
        </h1>
      )}
      <p className="stage-sub">
        {capture.capturing
          ? "Hold the keys you want, then let go. Esc cancels."
          : settings.output === "paste"
            ? "Yapp types what you say wherever your cursor is."
            : "Yapp copies what you say, ready to paste."}
      </p>
      <div className="stage-actions">
        <button className="btn on-stage" onClick={capture.toggle}>
          {capture.capturing ? "Cancel" : "Change shortcut"}
        </button>
        {!capture.capturing && (
          <span className="stage-note">
            A single key like {mac ? "Right Option" : "Right Ctrl"} is easiest to hold.
          </span>
        )}
      </div>
    </section>
  );
}

/** The top of the page until Yapp can run: the steps left to do. */
function SetupStage({ model, perms }: { model: ModelStatus; perms: Permissions }) {
  const steps = perms.needsAccessibility ? 2 : 1;
  const pct = model.total > 0 ? (model.downloaded / model.total) * 100 : 0;
  return (
    <section className="stage setup" aria-label="Get started">
      <h1 className="stage-title">
        {steps === 2 ? "Two steps, then just talk" : "One step, then just talk"}
        <span className="caret" aria-hidden="true" />
      </h1>
      <ol className="steps">
        <li className={`step ${model.installed ? "done" : "current"}`}>
          <span className="num">{model.installed ? <Tick /> : "1"}</span>
          <div className="text">
            <div className="title">Download the speech model</div>
            <div className="hint">
              {model.installed
                ? "Installed."
                : model.downloading
                  ? `${formatMB(model.downloaded)} of ${formatMB(model.total)}`
                  : model.error
                    ? `Download failed: ${model.error}`
                    : `${formatMB(model.total)}, once. After that Yapp works offline.`}
            </div>
            {model.downloading && (
              <div
                className="progress"
                role="progressbar"
                aria-label="Download progress"
                aria-valuenow={Math.round(pct)}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <span style={{ width: `${pct}%` }} />
              </div>
            )}
          </div>
          {!model.installed &&
            (model.downloading ? (
              <button className="btn on-stage" onClick={() => api.cancelDownload()}>
                Cancel
              </button>
            ) : (
              <button className="btn on-stage primary" onClick={() => api.downloadModel()}>
                {model.error ? "Try again" : "Download"}
              </button>
            ))}
        </li>
        {perms.needsAccessibility && (
          <li className={`step ${perms.accessibility ? "done" : model.installed ? "current" : ""}`}>
            <span className="num">{perms.accessibility ? <Tick /> : "2"}</span>
            <div className="text">
              <div className="title">Allow Accessibility</div>
              <div className="hint">Lets Yapp hear your shortcut in any app and paste where your cursor is.</div>
            </div>
            {!perms.accessibility && (
              <button
                className={`btn on-stage ${model.installed ? "primary" : ""}`}
                onClick={() => api.requestAccessibility()}
              >
                Open Settings
              </button>
            )}
          </li>
        )}
      </ol>
    </section>
  );
}

function ToggleRow(props: {
  id: string;
  title: string;
  hint?: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <div className="row">
      <div className="text">
        <div className="title" id={`${props.id}-label`}>
          {props.title}
        </div>
        {props.hint && <div className="hint">{props.hint}</div>}
      </div>
      <button
        id={props.id}
        className="switch"
        role="switch"
        aria-checked={props.checked}
        aria-labelledby={`${props.id}-label`}
        onClick={() => props.onChange(!props.checked)}
      />
    </div>
  );
}

/** Shortcut row for the settings list, shown while setup isn't finished. */
function ShortcutRow(props: { keys: string[]; mac: boolean; onChange: (keys: string[]) => void }) {
  const capture = useShortcutCapture(props.onChange);
  return (
    <div className="row">
      <div className="text">
        <div className="title">Shortcut</div>
        <div className="hint">
          {capture.capturing ? "Hold the keys you want, then let go. Esc cancels." : "The key you hold to talk."}
        </div>
      </div>
      {capture.capturing ? (
        capture.held.length ? (
          <Keycaps keys={capture.held} mac={props.mac} />
        ) : (
          <span className="capture">Press keys</span>
        )
      ) : (
        <Keycaps keys={props.keys} mac={props.mac} />
      )}
      <button className="btn" onClick={capture.toggle}>
        {capture.capturing ? "Cancel" : "Change"}
      </button>
    </div>
  );
}
