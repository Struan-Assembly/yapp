import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  api,
  onHistory,
  onModel,
  onProblem,
  onState,
  onWindowFocus,
  type HistoryEntry,
  type ModelStatus,
  type Permissions,
  type Phase,
  type Problem,
  type Settings,
  type VocabRule,
} from "./api";
import { getVersion } from "@tauri-apps/api/app";
import { Wordmark } from "./Brand";
import { isModifier, keyGlyph, keyLabel, sortKeys } from "./keys";

function formatMB(bytes: number): string {
  return `${Math.round(bytes / 1_000_000)} MB`;
}

type Page = "home" | "vocabulary" | "settings";

const PAGES: { id: Page; label: string; icon: JSX.Element }[] = [
  {
    id: "home",
    label: "Home",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M3.5 8.6L10 3.5l6.5 5.1V15a1.5 1.5 0 0 1-1.5 1.5h-2.6v-4.3H7.6v4.3H5A1.5 1.5 0 0 1 3.5 15z"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinejoin="round"
        />
      </svg>
    ),
  },
  {
    id: "vocabulary",
    label: "Vocabulary",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M4 4.5A1.5 1.5 0 0 1 5.5 3H16v11.5H5.5A1.5 1.5 0 0 0 4 16zm0 11.5A1.5 1.5 0 0 0 5.5 17.5H16v-3"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinejoin="round"
        />
        <path d="M7.5 7h5M7.5 10h3.5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    ),
  },
  {
    id: "settings",
    label: "Settings",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M3.5 6h6M13.5 6h3M3.5 14h3M10.5 14h6"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinecap="round"
        />
        <circle cx="11.5" cy="6" r="2" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <circle cx="8.5" cy="14" r="2" fill="none" stroke="currentColor" strokeWidth="1.6" />
      </svg>
    ),
  },
];

export function App() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [model, setModel] = useState<ModelStatus | null>(null);
  const [perms, setPerms] = useState<Permissions | null>(null);
  const [mics, setMics] = useState<string[]>([]);
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [mac, setMac] = useState(true);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [page, setPage] = useState<Page>("home");
  const [version, setVersion] = useState("");
  const scroller = useRef<HTMLDivElement>(null);
  const focusAfterNav = useRef<string | null>(null);

  useEffect(() => {
    api.getSettings().then(setSettings);
    api.modelStatus().then(setModel);
    api.permissions().then(setPerms);
    api.listMicrophones().then(setMics);
    api.platform().then((p) => setMac(p === "macos"));
    api.getHistory().then(setHistory);
    api.currentProblem().then(setProblem);
    getVersion().then(setVersion, () => {});
    const unState = onState((s) => {
      setPhase(s.phase);
      if (s.error) setError(s.error);
    });
    const unModel = onModel(setModel);
    const unProblem = onProblem(setProblem);
    const unHistory = onHistory(setHistory);
    // Permissions change in System Settings and microphones come and go,
    // so re-check whenever the window gains focus.
    const unFocus = onWindowFocus(() => {
      api.permissions().then(setPerms);
      api.listMicrophones().then(setMics);
    });
    return () => {
      unState.then((f) => f());
      unModel.then((f) => f());
      unProblem.then((f) => f());
      unHistory.then((f) => f());
      unFocus.then((f) => f());
    };
  }, []);

  // Each page opens at its top, or at the setting a link pointed to.
  useEffect(() => {
    const target = focusAfterNav.current && document.getElementById(focusAfterNav.current);
    focusAfterNav.current = null;
    if (target) {
      target.scrollIntoView({ block: "center" });
      target.focus();
    } else if (scroller.current) {
      scroller.current.scrollTop = 0;
    }
  }, [page]);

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
  const openSetting = (id: string) => {
    focusAfterNav.current = id;
    setPage("settings");
  };

  return (
    <>
      <div className="titlebar" data-tauri-drag-region />
      <nav className="rail" aria-label="Pages" data-tauri-drag-region>
        <span className="rail-mark" data-tauri-drag-region>
          <Wordmark height={20} />
        </span>
        <div className="rail-items">
          {PAGES.map((p) => (
            <button
              key={p.id}
              className="rail-item"
              title={p.label}
              aria-current={page === p.id ? "page" : undefined}
              onClick={() => setPage(p.id)}
            >
              {p.icon}
              <span className="rail-label">{p.label}</span>
            </button>
          ))}
        </div>
        <div className="rail-foot" data-tauri-drag-region>
          <svg width="11" height="12" viewBox="0 0 11 12" aria-hidden="true">
            <rect x="1" y="5" width="9" height="6.2" rx="1.6" fill="currentColor" />
            <path d="M3 5V3.6a2.5 2.5 0 0 1 5 0V5" fill="none" stroke="currentColor" strokeWidth="1.4" />
          </svg>
          <span className="rail-label">
            On this computer
            {version && <span className="version">Version {version}</span>}
          </span>
        </div>
      </nav>
      <div className="panel">
        <div className="scroll" ref={scroller}>
          <main className="page">
            {page !== "home" && (
              <header className="page-head" data-tauri-drag-region>
                <h1>{page === "vocabulary" ? "Vocabulary" : "Settings"}</h1>
                {page === "vocabulary" && (
                  <p>Names and words Yapp keeps getting wrong. Each one is fixed every time you dictate.</p>
                )}
              </header>
            )}

            {page === "home" && problem && !problem.setup && (
              <div className="banner" role="status">
                <span className="icon">
                  <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
                    <circle cx="8" cy="8" r="7" fill="currentColor" />
                    <rect x="7.1" y="3.8" width="1.8" height="5.4" rx="0.9" fill="#fff" />
                    <circle cx="8" cy="11.6" r="1.05" fill="#fff" />
                  </svg>
                </span>
                <p>{problem.text}</p>
              </div>
            )}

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

            {page === "home" && (
              <>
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
                <History
                  entries={history}
                  keep={settings.keepHistory}
                  onTurnOn={() => openSetting("history")}
                  onError={setError}
                />
              </>
            )}

            {page === "vocabulary" && (
              <Vocabulary rules={settings.vocabulary} onChange={(vocabulary) => save({ vocabulary })} />
            )}

            {page === "settings" && (
              <>
                <section className="group">
                  <h2>Dictation</h2>
                  <div className="card">
                    <ShortcutRow keys={settings.shortcut} mac={mac} onChange={(shortcut) => save({ shortcut })} />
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
                      <Select
                        labelledBy="microphone-label"
                        value={settings.microphone ?? ""}
                        onChange={(v) => save({ microphone: v || null })}
                        options={[
                          { value: "", label: "System default" },
                          ...(settings.microphone && !mics.includes(settings.microphone)
                            ? [{ value: settings.microphone, label: `${settings.microphone} (not connected)` }]
                            : []),
                          ...mics.map((m) => ({ value: m, label: m })),
                        ]}
                      />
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
                    <ToggleRow
                      id="fillers"
                      title="Remove filler words"
                      hint="Drops um, uh and er."
                      checked={settings.removeFillers}
                      onChange={(removeFillers) => save({ removeFillers })}
                    />
                    <ToggleRow
                      id="commands"
                      title="Spoken commands"
                      hint="Say new line, new paragraph or scratch that."
                      checked={settings.spokenCommands}
                      onChange={(spokenCommands) => save({ spokenCommands })}
                    />
                  </div>
                </section>

                <section className="group">
                  <h2>General</h2>
                  <div className="card">
                    <ToggleRow
                      id="history"
                      title="Keep history"
                      hint="Your last 20 dictations on Home, to copy one again. Cleared when Yapp quits."
                      checked={settings.keepHistory}
                      onChange={(keepHistory) => save({ keepHistory })}
                    />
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
              </>
            )}
          </main>
        </div>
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
        {!capture.capturing && settings.shortcut.length > 1 && (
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
                    ? model.error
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

/** A dropdown drawn by the page, so it matches the theme on every platform
 * (the native Windows list ignores dark mode). */
function Select(props: {
  value: string;
  options: { value: string; label: string }[];
  onChange: (value: string) => void;
  labelledBy: string;
}) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const selected = Math.max(
    0,
    props.options.findIndex((o) => o.value === props.value),
  );

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const blur = () => setOpen(false);
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", blur);
    };
  }, [open]);

  const show = () => {
    setActive(selected);
    setOpen(true);
  };
  const pick = (i: number) => {
    setOpen(false);
    button.current?.focus();
    if (props.options[i] && props.options[i].value !== props.value) props.onChange(props.options[i].value);
  };
  const onKey = (e: ReactKeyboardEvent) => {
    const last = props.options.length - 1;
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) {
        e.preventDefault();
        show();
      }
      return;
    }
    if (e.key === "Escape" || e.key === "Tab") {
      if (e.key === "Escape") e.preventDefault();
      setOpen(false);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((a) => Math.min(last, a + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((a) => Math.max(0, a - 1));
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      setActive(e.key === "Home" ? 0 : last);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      pick(active);
    }
  };

  return (
    <div className="select" ref={root}>
      <button
        ref={button}
        type="button"
        className="select-button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-labelledby={props.labelledBy}
        aria-activedescendant={open ? `${props.labelledBy}-opt-${active}` : undefined}
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={onKey}
      >
        <span className="select-value">{props.options[selected]?.label}</span>
        <svg width="8" height="12" viewBox="0 0 8 12" aria-hidden="true">
          <path
            d="M1 4.5l3-3 3 3M1 7.5l3 3 3-3"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      </button>
      {open && (
        <ul className="menu" role="listbox" aria-labelledby={props.labelledBy}>
          {props.options.map((o, i) => (
            <li
              key={o.value || "default"}
              id={`${props.labelledBy}-opt-${i}`}
              role="option"
              aria-selected={i === selected}
              className={i === active ? "active" : undefined}
              onMouseEnter={() => setActive(i)}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => pick(i)}
            >
              <span className="check" aria-hidden="true">
                {i === selected && <Tick />}
              </span>
              <span className="label">{o.label}</span>
            </li>
          ))}
        </ul>
      )}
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

/** Words to fix in every transcript. Edits are kept here while typing and
 * saved when a field loses focus, so each keystroke doesn't write settings. */
function Vocabulary(props: { rules: VocabRule[]; onChange: (rules: VocabRule[]) => void }) {
  const [rules, setRules] = useState(props.rules);
  const [draft, setDraft] = useState<VocabRule>({ heard: "", written: "" });
  const heardField = useRef<HTMLInputElement>(null);

  useEffect(() => setRules(props.rules), [props.rules]);

  const commit = (next: VocabRule[]) => {
    const kept = next.filter((r) => r.heard.trim() || r.written.trim());
    setRules(kept);
    if (JSON.stringify(kept) !== JSON.stringify(props.rules)) props.onChange(kept);
  };
  const edit = (i: number, patch: Partial<VocabRule>) =>
    setRules(rules.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  const ready = draft.heard.trim() !== "" && draft.written.trim() !== "";
  const add = () => {
    if (!ready) return;
    commit([{ heard: draft.heard.trim(), written: draft.written.trim() }, ...rules]);
    setDraft({ heard: "", written: "" });
    heardField.current?.focus();
  };
  const onEnter = (e: ReactKeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      add();
    }
  };

  return (
    <>
      <section className="composer" aria-label="Add a word">
        <label className="composer-field">
          <span>Yapp hears</span>
          <input
            ref={heardField}
            className="field"
            placeholder="jason"
            spellCheck={false}
            value={draft.heard}
            onChange={(e) => setDraft({ ...draft, heard: e.target.value })}
            onKeyDown={onEnter}
          />
        </label>
        <Arrow />
        <label className="composer-field">
          <span>Write it as</span>
          <input
            className="field"
            placeholder="Jayson"
            spellCheck={false}
            value={draft.written}
            onChange={(e) => setDraft({ ...draft, written: e.target.value })}
            onKeyDown={onEnter}
          />
        </label>
        <button className="btn primary" disabled={!ready} onClick={add}>
          Add
        </button>
      </section>

      <section className="group">
        {rules.length > 0 && (
          <div className="group-head">
            <h2>{rules.length === 1 ? "1 word" : `${rules.length} words`}</h2>
          </div>
        )}
        {rules.length === 0 ? (
          <div className="card empty">
            <p>No words yet. Add a name or term above and Yapp will spell it your way from now on.</p>
          </div>
        ) : (
          <ul className="card vocab-list">
            {rules.map((r, i) => (
              <li className="vocab" key={i}>
                <input
                  className="quiet heard"
                  aria-label="Yapp hears"
                  spellCheck={false}
                  value={r.heard}
                  onChange={(e) => edit(i, { heard: e.target.value })}
                  onBlur={() => commit(rules)}
                />
                <Arrow />
                <input
                  className="quiet written"
                  aria-label="Write it as"
                  spellCheck={false}
                  value={r.written}
                  onChange={(e) => edit(i, { written: e.target.value })}
                  onBlur={() => commit(rules)}
                />
                <button
                  className="remove"
                  aria-label={`Remove ${r.written || r.heard}`}
                  title="Remove"
                  onClick={() => commit(rules.filter((_, j) => j !== i))}
                >
                  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                    <path d="M2 2l6 6M8 2L2 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                  </svg>
                </button>
              </li>
            ))}
          </ul>
        )}
        {rules.length > 0 && <p className="list-note">Click a word to change it.</p>}
      </section>
    </>
  );
}

function Arrow() {
  return (
    <svg className="arrow" width="14" height="10" viewBox="0 0 14 10" aria-hidden="true">
      <path
        d="M1 5h11M8.5 1.5L12 5 8.5 8.5"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function clock(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

function dayLabel(at: number, now: number): string {
  const day = (t: number) => new Date(t).toDateString();
  if (day(at) === day(now)) return "Today";
  if (day(at) === day(now - 86_400_000)) return "Yesterday";
  return new Date(at).toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" });
}

/** Recent dictations of this session, grouped by day, to copy one again. */
function History(props: {
  entries: HistoryEntry[];
  keep: boolean;
  onTurnOn: () => void;
  onError: (e: string) => void;
}) {
  const [now, setNow] = useState(Date.now());
  const [copied, setCopied] = useState<number | null>(null);

  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(t);
  }, []);
  useEffect(() => setNow(Date.now()), [props.entries]);
  useEffect(() => {
    if (copied === null) return;
    const t = setTimeout(() => setCopied(null), 1500);
    return () => clearTimeout(t);
  }, [copied]);

  const copy = (at: number) =>
    api
      .copyHistoryItem(at)
      .then(() => setCopied(at))
      .catch((e) => props.onError(String(e)));

  const days: { label: string; entries: HistoryEntry[] }[] = [];
  for (const e of props.entries) {
    const label = dayLabel(e.at, now);
    const last = days[days.length - 1];
    if (last?.label === label) last.entries.push(e);
    else days.push({ label, entries: [e] });
  }

  return (
    <section className="group recent" aria-label="Recent dictations">
      {(!props.keep || props.entries.length === 0) && (
        <div className="group-head">
          <h2>Recent</h2>
        </div>
      )}
      {!props.keep ? (
        <div className="card empty">
          <p>History is off, so your dictations aren't kept.</p>
          <button className="link" onClick={props.onTurnOn}>
            Turn on Keep history in Settings
          </button>
        </div>
      ) : props.entries.length === 0 ? (
        <div className="card empty">
          <p>Nothing yet. What you dictate shows up here.</p>
        </div>
      ) : (
        days.map((d, i) => (
          <div className="day" key={d.label}>
            <div className="group-head">
              <h2>{d.label}</h2>
              {i === 0 && (
                <button className="link" onClick={() => api.clearHistory()}>
                  Clear history
                </button>
              )}
            </div>
            <ul className="card history-list">
              {d.entries.map((e) => (
                <li className="history" key={e.at}>
                  <time dateTime={new Date(e.at).toISOString()}>{clock(e.at)}</time>
                  <div className="entry">{e.text}</div>
                  <button
                    className={`copy ${copied === e.at ? "done" : ""}`}
                    aria-label="Copy"
                    title="Copy"
                    onClick={() => copy(e.at)}
                  >
                    {copied === e.at ? (
                      <>
                        <Tick />
                        Copied
                      </>
                    ) : (
                      <svg width="15" height="15" viewBox="0 0 15 15" aria-hidden="true">
                        <rect
                          x="5"
                          y="5"
                          width="8"
                          height="8"
                          rx="1.8"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.4"
                        />
                        <path
                          d="M10 3.2A1.8 1.8 0 0 0 8.2 2H3.8A1.8 1.8 0 0 0 2 3.8v4.4A1.8 1.8 0 0 0 3.2 10"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.4"
                        />
                      </svg>
                    )}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ))
      )}
    </section>
  );
}

/** Shortcut row for the settings list, always the first row of Dictation. */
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
