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
import { isModifier, keyLabel, sortKeys } from "./keys";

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
  const shortcutText = sortKeys(settings.shortcut)
    .map((k) => keyLabel(k, mac))
    .join(" + ");

  let statusClass = "ready";
  let statusText = `Ready · ${settings.mode === "hold" ? "hold" : "press"} ${shortcutText}`;
  if (!setupDone) {
    statusClass = "";
    statusText = "Setup needed";
  } else if (phase === "recording" || phase === "starting") {
    statusClass = "recording";
    statusText = "Listening";
  } else if (phase === "transcribing") {
    statusClass = "working";
    statusText = "Transcribing";
  }

  return (
    <>
      <div className="titlebar" data-tauri-drag-region />
      <div className="scroll">
        <main className="page">
          <header className="masthead" data-tauri-drag-region>
            <AppTile size={34} />
            <span className="wordmark">
              <Wordmark height={22} />
            </span>
            <span className={`status ${statusClass}`}>
              <span className="dot" />
              {statusText}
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

          {!setupDone && (
            <section className="group">
              <h2>Get started</h2>
              <div className="card">
                <ModelStep model={model} />
                {perms.needsAccessibility && (
                  <div
                    className={`step ${perms.accessibility ? "done" : model.installed ? "current" : ""}`}
                  >
                    <span className="num">{perms.accessibility ? <Tick /> : "2"}</span>
                    <div className="text">
                      <div className="title">Allow Accessibility</div>
                      <div className="hint">
                        Lets Yapp hear your shortcut in any app and paste the text where your cursor is.
                      </div>
                    </div>
                    {!perms.accessibility && (
                      <button className="btn primary" onClick={() => api.requestAccessibility()}>
                        Open Settings
                      </button>
                    )}
                  </div>
                )}
              </div>
            </section>
          )}

          <section className="group">
            <h2>Shortcut</h2>
            <div className="card">
              <ShortcutRow
                keys={settings.shortcut}
                mac={mac}
                onChange={(shortcut) => save({ shortcut })}
              />
              <div className="row">
                <div className="text">
                  <div className="title">Mode</div>
                  <div className="hint">
                    {settings.mode === "hold"
                      ? "Hold the shortcut while you talk. Release to type."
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
            </div>
          </section>

          <section className="group">
            <h2>Input and output</h2>
            <div className="card">
              <div className="row">
                <div className="text">
                  <div className="title">Microphone</div>
                </div>
                <select
                  id="microphone"
                  aria-label="Microphone"
                  value={settings.microphone ?? ""}
                  onChange={(e) => save({ microphone: e.target.value || null })}
                >
                  <option value="">System default</option>
                  {settings.microphone && !mics.includes(settings.microphone) && (
                    <option value={settings.microphone}>{settings.microphone} (unavailable)</option>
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
                      ? "Text is pasted where your cursor is. Your clipboard is restored after."
                      : "Text is copied to the clipboard for you to paste."}
                  </div>
                </div>
                <div className="segmented" role="group" aria-label="Output">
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
                hint="Keeps the microphone open so your first words are never cut off. Your system will show the microphone as in use."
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
            Speech recognition runs on this computer. Model: Parakeet TDT 0.6B v3 by NVIDIA, CC BY 4.0.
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
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function ModelStep({ model }: { model: ModelStatus }) {
  const pct = model.total > 0 ? (model.downloaded / model.total) * 100 : 0;
  return (
    <div className={`step ${model.installed ? "done" : "current"}`}>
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
                : `${formatMB(model.total)}, one time. After that Yapp works offline.`}
        </div>
        {model.downloading && (
          <div className="progress" aria-label="Download progress">
            <span style={{ width: `${pct}%` }} />
          </div>
        )}
      </div>
      {!model.installed &&
        (model.downloading ? (
          <button className="btn" onClick={() => api.cancelDownload()}>
            Cancel
          </button>
        ) : (
          <button className="btn primary" onClick={() => api.downloadModel()}>
            {model.error ? "Retry" : "Download"}
          </button>
        ))}
    </div>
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

function ShortcutRow(props: { keys: string[]; mac: boolean; onChange: (keys: string[]) => void }) {
  const [capturing, setCapturing] = useState(false);
  const held = useRef(new Set<string>());
  const peak = useRef<string[]>([]);

  useEffect(() => {
    if (!capturing) return;
    api.setShortcutCapture(true);
    held.current.clear();
    peak.current = [];

    const finish = (keys: string[] | null) => {
      setCapturing(false);
      api.setShortcutCapture(false);
      if (keys && keys.length) props.onChange(sortKeys(keys));
    };
    const down = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.code === "Escape" && held.current.size === 0) return finish(null);
      held.current.add(e.code);
      if (held.current.size >= peak.current.length) peak.current = [...held.current];
    };
    const up = (e: KeyboardEvent) => {
      e.preventDefault();
      held.current.delete(e.code);
      if (held.current.size === 0) {
        const keys = peak.current;
        // A shortcut needs a modifier or a function key, so plain typing
        // can't trigger it.
        const ok = keys.some(isModifier) || keys.some((k) => /^F\d+$/.test(k));
        finish(ok ? keys : null);
      }
    };
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", up, true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capturing]);

  return (
    <div className="row">
      <div className="text">
        <div className="title">Dictation shortcut</div>
        <div className="hint">
          {capturing
            ? "Press and release the keys you want. Esc cancels."
            : `A single key like ${props.mac ? "Right Option" : "Right Ctrl"} works well for holding.`}
        </div>
      </div>
      {capturing ? (
        <span className="capture">Press keys…</span>
      ) : (
        <span className="keys">
          {sortKeys(props.keys).map((k) => (
            <kbd className="key" key={k}>
              {keyLabel(k, props.mac)}
            </kbd>
          ))}
        </span>
      )}
      <button className="btn" onClick={() => setCapturing((c) => !c)}>
        {capturing ? "Cancel" : "Change"}
      </button>
    </div>
  );
}
