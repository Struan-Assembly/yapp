import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  api,
  onFileDrag,
  onFileJob,
  onHistory,
  onLab,
  onModel,
  onProjects,
  onProblem,
  onState,
  onWindowFocus,
  type AppRow,
  type FileJob,
  type HistoryEntry,
  type LabClip,
  type LabRerun,
  type ModelStatus,
  type Permissions,
  type Phase,
  type Problem,
  type ProjectFolder,
  type ProjectSummary,
  type Settings,
  type Snippet,
  type Style,
  type VocabRule,
} from "./api";
import { getVersion } from "@tauri-apps/api/app";
import { Wordmark } from "./Brand";
import { isModifier, keyGlyph, keyLabel, sortKeys } from "./keys";

function formatMB(bytes: number): string {
  return `${Math.round(bytes / 1_000_000)} MB`;
}

type Page = "home" | "vocabulary" | "snippets" | "styles" | "transcribe" | "settings" | "lab";

const TITLES: Record<Page, string> = {
  home: "Home",
  vocabulary: "Vocabulary",
  snippets: "Snippets",
  styles: "Styles",
  transcribe: "Transcribe",
  settings: "Settings",
  lab: "Test lab",
};

const BLURBS: Partial<Record<Page, string>> = {
  vocabulary: "Names and words Yapp keeps getting wrong. Add them here to have them spelled your way.",
  snippets: "Say only the cue and Yapp pastes the saved text, just as you typed it. Said inside a longer sentence, a cue is typed as ordinary words.",
  styles: "Yapp shapes what you say to fit the app you're typing into.",
  transcribe: "Turn a recording into text, with a timestamp for each paragraph. It never leaves this computer.",
  lab: "Every dictation, kept with what Yapp wrote. Type what you really said to score it.",
};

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
    id: "snippets",
    label: "Snippets",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M4.5 4h11A1.5 1.5 0 0 1 17 5.5v9a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5v-9A1.5 1.5 0 0 1 4.5 4z"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinejoin="round"
        />
        <path d="M6.5 8h7M6.5 11.5h4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    ),
  },
  {
    id: "styles",
    label: "Styles",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path d="M4 5.5h12M4 10h8M4 14.5h10" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    ),
  },
  {
    id: "transcribe",
    label: "Transcribe",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M3.5 8.5v3M6.75 6v8M10 3.5v13M13.25 6.5v7M16.5 8.5v3"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinecap="round"
        />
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
  {
    id: "lab",
    label: "Test lab",
    icon: (
      <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
        <path
          d="M8 3.5h4M8.8 3.5v4.6L4.6 15a1.3 1.3 0 0 0 1.1 2h8.6a1.3 1.3 0 0 0 1.1-2l-4.2-6.9V3.5"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path d="M6.6 12.5h6.8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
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
  const [projectStatus, setProjectStatus] = useState<ProjectSummary[]>([]);
  const [page, setPage] = useState<Page>("home");
  const [version, setVersion] = useState("");
  // Saved recordings on disk; the Test lab shows while any exist.
  const [labCount, setLabCount] = useState(0);
  const [askDelete, setAskDelete] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const focusAfterNav = useRef<string | null>(null);

  useEffect(() => {
    api.getSettings().then(setSettings);
    api.modelStatus().then(setModel);
    api.permissions().then(setPerms);
    api.listMicrophones().then(setMics);
    api.platform().then((p) => setMac(p === "macos"));
    api.getHistory().then(setHistory);
    api.projectStatus().then(setProjectStatus);
    api.currentProblem().then(setProblem);
    getVersion().then(setVersion, () => {});
    const countClips = () => api.labList().then((c) => setLabCount(c.length), () => {});
    countClips();
    const unLab = onLab(countClips);
    const unState = onState((s) => {
      setPhase(s.phase);
      if (s.error) setError(s.error);
    });
    const unModel = onModel(setModel);
    const unProblem = onProblem(setProblem);
    const unHistory = onHistory(setHistory);
    const unProjects = onProjects(setProjectStatus);
    // Permissions change in System Settings and microphones come and go,
    // so re-check whenever the window gains focus.
    const unFocus = onWindowFocus(() => {
      api.permissions().then(setPerms);
      api.listMicrophones().then(setMics);
      countClips();
    });
    return () => {
      unState.then((f) => f());
      unModel.then((f) => f());
      unProblem.then((f) => f());
      unHistory.then((f) => f());
      unProjects.then((f) => f());
      unLab.then((f) => f());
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

  // The latest settings, so two quick changes don't both start from the
  // same stale copy and the second undo the first.
  const latest = useRef<Settings | null>(null);
  latest.current = settings;
  const save = useCallback(
    (patch: Partial<Settings>) => {
      if (!latest.current) return;
      const next = { ...latest.current, ...patch };
      latest.current = next;
      setSettings(next);
      api.saveSettings(next).catch((e) => {
        setError(String(e));
        api.getSettings().then(setSettings);
      });
    },
    [settings],
  );

  // The Test lab hides once Save recordings is off and nothing is saved.
  const labShown = !!settings && (settings.saveRecordings || labCount > 0);
  useEffect(() => {
    if (settings && !labShown && page === "lab") setPage("settings");
  }, [settings, labShown, page]);

  if (!settings || !model || !perms) {
    return <div className="titlebar" data-tauri-drag-region />;
  }

  const needsAccess = perms.needsAccessibility && !perms.accessibility;
  const setupDone = model.installed && !needsAccess && settings.micChecked;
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
          {PAGES.filter((p) => p.id !== "lab" || labShown).map((p) => (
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
                <h1>{TITLES[page]}</h1>
                {BLURBS[page] && <p>{BLURBS[page]}</p>}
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
                  <SetupStage
                    model={model}
                    perms={perms}
                    onMicChecked={() => save({ micChecked: true })}
                  />
                )}
                <History
                  entries={history}
                  keep={settings.keepHistory}
                  onTurnOn={() => openSetting("history")}
                  onError={setError}
                  rules={settings.vocabulary}
                  onAddRule={(rule) => {
                    // A word-only row for the same word gives way to the new replacement rule.
                    const word = rule.written.trim().toLowerCase();
                    const rest = settings.vocabulary.filter(
                      (r) => !(r.heard.trim() === "" && r.written.trim().toLowerCase() === word),
                    );
                    save({ vocabulary: [rule, ...rest] });
                  }}
                />
              </>
            )}

            {page === "vocabulary" && (
              <>
                <Vocabulary rules={settings.vocabulary} onChange={(vocabulary) => save({ vocabulary })} />
                <Projects
                  rows={settings.projects}
                  status={projectStatus}
                  onChange={(projects) => save({ projects })}
                  onError={setError}
                />
              </>
            )}

            {page === "snippets" && (
              <Snippets rows={settings.snippets} onChange={(snippets) => save({ snippets })} />
            )}

            {page === "styles" && <Styles settings={settings} save={save} />}

            {page === "transcribe" && (
              <Transcribe modelInstalled={model.installed} onGoHome={() => setPage("home")} onError={setError} />
            )}

            {page === "lab" && <TestLab onError={setError} onCount={setLabCount} />}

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
                    <MicTestRow />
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
                    <TidyRow model={model} checked={settings.tidy} onChange={(tidy) => save({ tidy })} />
                    <ToggleRow
                      id="commands"
                      title="Spoken commands"
                      hint="Say new line, new paragraph or scratch that. End with press enter or press tab to press that key when pasting. Enter can send the message or run the command."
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
                      id="live-preview"
                      title="Show live preview while speaking"
                      hint="Shows the words Yapp hears inside the indicator before pasting. Turn off for screen sharing or minimum CPU use."
                      checked={settings.livePreview}
                      disabled={!settings.showOverlay}
                      nested
                      onChange={(livePreview) => save({ livePreview })}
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

                <section className="group">
                  <h2>Testing</h2>
                  <div className="card">
                    <ToggleRow
                      id="recordings"
                      title="Save recordings"
                      hint="Keeps every recording and what Yapp wrote in the Test lab, on this computer. Recordings hold everything you say. Turning this off stops saving and offers to delete what was saved."
                      checked={settings.saveRecordings}
                      onChange={(saveRecordings) => {
                        save({ saveRecordings });
                        setAskDelete(!saveRecordings && labCount > 0);
                      }}
                    />
                    {askDelete && !settings.saveRecordings && labCount > 0 && (
                      <div className="row" role="alert">
                        <div className="text">
                          <div className="title">
                            {labCount === 1 ? "Delete the saved recording?" : `Delete the ${labCount} saved recordings?`}
                          </div>
                          <div className="hint">They stay on this computer until you delete them.</div>
                        </div>
                        <button className="btn" onClick={() => setAskDelete(false)}>
                          Keep
                        </button>
                        <button
                          className="btn primary"
                          onClick={() =>
                            api.labDeleteAll().then(
                              () => {
                                setLabCount(0);
                                setAskDelete(false);
                              },
                              (e) => setError(String(e)),
                            )
                          }
                        >
                          Delete
                        </button>
                      </div>
                    )}
                    {labShown && (
                      <div className="row">
                        <div className="text">
                          <div className="title">Test lab</div>
                          <div className="hint">Play recordings back and score what Yapp wrote.</div>
                        </div>
                        <button className="btn" onClick={() => setPage("lab")}>
                          Open
                        </button>
                      </div>
                    )}
                  </div>
                </section>

                <footer className="footer">
                  <svg width="11" height="12" viewBox="0 0 11 12" aria-hidden="true">
                    <rect x="1" y="5" width="9" height="6.2" rx="1.6" fill="currentColor" />
                    <path d="M3 5V3.6a2.5 2.5 0 0 1 5 0V5" fill="none" stroke="currentColor" strokeWidth="1.4" />
                  </svg>
                  <span>
                    Everything you say stays on this computer. Speech model: Parakeet TDT 0.6B v3 by NVIDIA, CC BY 4.0. Tidy model: fine-tuned from ModernBERT-base by Answer.AI, Apache 2.0, with data from SODA, CC BY 4.0.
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
      // macOS WebKit sends no keyup for a key released while Command is
      // held, so letting go of Command releases those keys too.
      if (e.code.startsWith("Meta")) {
        for (const k of [...down.current]) if (!isModifier(k)) down.current.delete(k);
      }
      if (down.current.size === 0) {
        const keys = peak.current;
        // A shortcut needs a modifier or a function key, so plain typing
        // can't trigger it.
        const ok = keys.some(isModifier) || keys.some((k) => /^F\d+$/.test(k));
        finish(ok ? keys : null);
      }
    };
    // Focus leaving the window loses the keyups, so capture ends unchanged.
    const onBlur = () => finish(null);
    window.addEventListener("keydown", onDown, true);
    window.addEventListener("keyup", onUp, true);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onDown, true);
      window.removeEventListener("keyup", onUp, true);
      window.removeEventListener("blur", onBlur);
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
function SetupStage(props: {
  model: ModelStatus;
  perms: Permissions;
  onMicChecked: () => void;
}) {
  const { model, perms } = props;
  const steps = perms.needsAccessibility ? 3 : 2;
  const accessDone = !perms.needsAccessibility || perms.accessibility;
  const pct = model.total > 0 ? (model.downloaded / model.total) * 100 : 0;
  return (
    <section className="stage setup" aria-label="Get started">
      <h1 className="stage-title">
        {steps === 3 ? "Three steps, then just talk" : "Two steps, then just talk"}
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
        <MicStep num={steps} current={model.installed && accessDone} onDone={props.onMicChecked} />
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
  /** Greyed out and not clickable; the saved value is kept. */
  disabled?: boolean;
  /** Sits under the row above it, which it depends on. */
  nested?: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <div className={`row${props.nested ? " nested" : ""}${props.disabled ? " disabled" : ""}`}>
      <div className="text">
        {/* A label, so clicking the title flips the switch like a native checkbox. */}
        <label className="title" id={`${props.id}-label`} htmlFor={props.id}>
          {props.title}
        </label>
        {props.hint && <div className="hint">{props.hint}</div>}
      </div>
      <button
        id={props.id}
        className="switch"
        role="switch"
        aria-checked={props.checked}
        aria-labelledby={`${props.id}-label`}
        disabled={props.disabled}
        onClick={() => props.onChange(!props.checked)}
      />
    </div>
  );
}

const TIDY_HINT = "Removes false starts, repeated words and what you corrected, like \u201cTuesday, no wait, Thursday\u201d. Runs on this computer.";

/** The tidy switch, or its one-time download when the speech model was
 * installed before the tidy model existed. */
function TidyRow(props: { model: ModelStatus; checked: boolean; onChange: (v: boolean) => void }) {
  const { model } = props;
  const toggle = (
    <ToggleRow id="tidy" title="Tidy speech" hint={TIDY_HINT} checked={props.checked} onChange={props.onChange} />
  );
  if (!model.installed) return toggle;
  if (model.tidyInstalled && !model.tidyUpdate && !model.downloading && !model.error) return toggle;
  const speech = model.total - model.tidySize;
  const got = Math.max(0, model.downloaded - speech);
  const update = model.tidyUpdate;
  const installed = model.tidyInstalled;
  const body = (
    <div className={`row${installed ? " nested" : ""}`}>
      <div className="text">
        <div className="title">{installed ? "Tidy model update" : "Tidy speech"}</div>
        <div className="hint">
          {model.downloading
            ? `${formatMB(got)} of ${formatMB(model.tidySize)}`
            : model.error
              ? model.error
              : update
                ? `A newer tidy model is ready. ${formatMB(model.tidySize)} download.`
                : `${TIDY_HINT} Needs a one-time ${formatMB(model.tidySize)} download.`}
        </div>
      </div>
      {model.downloading ? (
        <button className="btn" onClick={() => api.cancelDownload()}>
          Cancel
        </button>
      ) : (
        <button className="btn" onClick={() => api.downloadModel()}>
          {model.error ? "Try again" : update ? "Update" : "Download"}
        </button>
      )}
    </div>
  );
  return installed ? (
    <>
      {toggle}
      {body}
    </>
  ) : (
    body
  );
}

/** Words to listen for and fix in every transcript. Edits are kept here while typing and
 * saved when a field loses focus, so each keystroke doesn't write settings. */
function Vocabulary(props: { rules: VocabRule[]; onChange: (rules: VocabRule[]) => void }) {
  const [rules, setRules] = useState(props.rules);
  const [draft, setDraft] = useState<VocabRule>({ heard: "", written: "" });
  const heardField = useRef<HTMLInputElement>(null);
  const hintId = useId();

  useEffect(() => setRules(props.rules), [props.rules]);

  const commit = (next: VocabRule[]) => {
    const kept = next.filter((r) => r.heard.trim() || r.written.trim());
    setRules(kept);
    if (JSON.stringify(kept) !== JSON.stringify(props.rules)) props.onChange(kept);
  };
  const edit = (i: number, patch: Partial<VocabRule>) =>
    setRules(rules.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  const ready = draft.written.trim() !== "";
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
          <span>
            Yapp hears <small>optional</small>
          </span>
          <input
            ref={heardField}
            className="field"
            placeholder="e.g. jason"
            aria-label="Yapp hears"
            aria-describedby={hintId}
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
            placeholder="e.g. Jayson"
            spellCheck={false}
            value={draft.written}
            onChange={(e) => setDraft({ ...draft, written: e.target.value })}
            onKeyDown={onEnter}
          />
        </label>
        <button className="btn primary" disabled={!ready} onClick={add}>
          Add
        </button>
        <p className="composer-hint" id={hintId}>
          A word on its own helps Yapp hear it. Add what Yapp hears to also replace that.
        </p>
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
            {rules.map((r, i) => {
              // Judged on what is saved, so a field being cleared does not vanish mid-edit.
              const alone = props.rules[i]?.heard.trim() === "" && props.rules[i]?.written.trim() !== "";
              return (
                <li className={alone ? "vocab alone" : "vocab"} key={i}>
                  {!alone && (
                    <>
                      <input
                        className="quiet heard"
                        aria-label="Yapp hears"
                        spellCheck={false}
                        value={r.heard}
                        onChange={(e) => edit(i, { heard: e.target.value })}
                        onBlur={() => commit(rules)}
                      />
                      <Arrow />
                    </>
                  )}
                  <input
                    className="quiet written"
                    aria-label={alone ? "Word" : "Write it as"}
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
              );
            })}
          </ul>
        )}
        {rules.length > 0 && <p className="list-note">Click a word to change it.</p>}
      </section>
    </>
  );
}

/** The last part of a path, whichever separator it uses. */
function folderName(path: string) {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** The path with its middle cut out when it is long, keeping the ends. */
function shortPath(path: string) {
  return path.length <= 44 ? path : `${path.slice(0, 18)}\u2026${path.slice(-24)}`;
}

function projectNote(s: ProjectSummary | undefined, enabled: boolean) {
  if (s?.missing) return "Folder not found";
  if (!enabled) return "Off";
  if (!s || s.scanning) return "Indexing\u2026";
  const n = (k: number, one: string) => `${k} ${one}${k === 1 ? "" : "s"}`;
  return `${n(s.files, "file")}, ${n(s.symbols, "term")}`;
}

/** Code folders Yapp reads names from, so file and code names come out as written. */
function Projects(props: {
  rows: ProjectFolder[];
  status: ProjectSummary[];
  onChange: (rows: ProjectFolder[]) => void;
  onError: (message: string) => void;
}) {
  const add = async () => {
    try {
      const path = await api.chooseProjectFolder();
      if (!path) return;
      const key = (p: string) => p.replace(/[\\/]+$/, "").toLowerCase();
      if (props.rows.some((r) => key(r.path) === key(path))) return;
      props.onChange([...props.rows, { path, enabled: true }]);
    } catch (e) {
      props.onError(String(e));
    }
  };
  const set = (i: number, enabled: boolean) =>
    props.onChange(props.rows.map((r, j) => (j === i ? { ...r, enabled } : r)));
  return (
    <section className="group">
      <div className="group-head">
        <h2>Projects</h2>
        <button className="btn" onClick={add}>
          Add folder
        </button>
      </div>
      {props.rows.length === 0 ? (
        <div className="card empty">
          <p>
            No folders linked. Add a code folder and Yapp will write its file and code names as you say them, in every app.
          </p>
        </div>
      ) : (
        <div className="card">
          {props.rows.map((r, i) => {
            const status = props.status.find((s) => s.path === r.path);
            const missing = status?.missing ?? false;
            return (
              <div className={`row${missing ? " disabled" : ""}`} key={r.path}>
                <div className="text">
                  <label className="title" id={`project-${i}-label`} htmlFor={`project-${i}`}>
                    {folderName(r.path)}
                  </label>
                  <div className="hint" title={r.path}>
                    {shortPath(r.path)}
                  </div>
                  <div className="hint">{projectNote(status, r.enabled)}</div>
                </div>
                <button className="btn" aria-label={`Remove ${folderName(r.path)}`} onClick={() => props.onChange(props.rows.filter((_, j) => j !== i))}>
                  Remove
                </button>
                <button
                  id={`project-${i}`}
                  className="switch"
                  role="switch"
                  aria-checked={r.enabled}
                  aria-labelledby={`project-${i}-label`}
                  onClick={() => set(i, !r.enabled)}
                />
              </div>
            );
          })}
        </div>
      )}
      <p className="list-note">Folders are read on this computer only. Names stay in memory.</p>
    </section>
  );
}

/** Cues that paste saved text. Edits are kept here while typing and saved
 * when a field loses focus. Cues are unique ignoring case. */
function Snippets(props: { rows: Snippet[]; onChange: (rows: Snippet[]) => void }) {
  const [rows, setRows] = useState(props.rows);
  const [draft, setDraft] = useState<Snippet>({ cue: "", text: "" });
  const cueField = useRef<HTMLInputElement>(null);

  useEffect(() => setRows(props.rows), [props.rows]);

  const commit = (next: Snippet[]) => {
    const kept = next.filter((r) => r.cue.trim() || r.text.trim());
    setRows(kept);
    if (JSON.stringify(kept) !== JSON.stringify(props.rows)) props.onChange(kept);
  };
  const edit = (i: number, patch: Partial<Snippet>) =>
    setRows(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  const taken = (cue: string, except = -1) =>
    cue.trim() !== "" && rows.some((r, j) => j !== except && r.cue.trim().toLowerCase() === cue.trim().toLowerCase());
  const duplicate = taken(draft.cue);
  const ready = draft.cue.trim() !== "" && draft.text.trim() !== "" && !duplicate;
  const add = () => {
    if (!ready) return;
    commit([{ cue: draft.cue.trim(), text: draft.text }, ...rows]);
    setDraft({ cue: "", text: "" });
    cueField.current?.focus();
  };
  // An edited cue that clashes with another goes back to what was saved.
  const commitEdit = (i: number) => {
    const back = props.rows[i];
    commit(taken(rows[i].cue, i) && back ? rows.map((r, j) => (j === i ? { ...r, cue: back.cue } : r)) : rows);
  };

  return (
    <>
      <section className="composer snip-composer" aria-label="Add a snippet">
        <label className="composer-field">
          <span>When you say</span>
          <input
            ref={cueField}
            className="field"
            placeholder="e.g. my address"
            spellCheck={false}
            value={draft.cue}
            onChange={(e) => setDraft({ ...draft, cue: e.target.value })}
          />
        </label>
        <label className="composer-field">
          <span>Paste this</span>
          <textarea
            className="field snip-text"
            placeholder="e.g. 12 High Street, Leeds"
            rows={3}
            value={draft.text}
            onChange={(e) => setDraft({ ...draft, text: e.target.value })}
          />
        </label>
        <div className="snip-actions">
          {duplicate && <span className="snip-warn">You already have a snippet with that cue.</span>}
          <button className="btn primary" disabled={!ready} onClick={add}>
            Add
          </button>
        </div>
      </section>

      <section className="group">
        {rows.length > 0 && (
          <div className="group-head">
            <h2>{rows.length === 1 ? "1 snippet" : `${rows.length} snippets`}</h2>
          </div>
        )}
        {rows.length === 0 ? (
          <div className="card empty">
            <p>No snippets yet. Add a cue above, then say only that phrase to paste its text.</p>
          </div>
        ) : (
          <ul className="card vocab-list">
            {rows.map((r, i) => (
              <li className="vocab snip" key={i}>
                <input
                  className="quiet snip-cue"
                  aria-label="When you say"
                  spellCheck={false}
                  value={r.cue}
                  onChange={(e) => edit(i, { cue: e.target.value })}
                  onBlur={() => commitEdit(i)}
                />
                <textarea
                  className="quiet snip-body"
                  aria-label="Paste this"
                  rows={Math.min(5, Math.max(1, r.text.split("\n").length))}
                  value={r.text}
                  onChange={(e) => edit(i, { text: e.target.value })}
                  onBlur={() => commitEdit(i)}
                />
                <button
                  className="remove"
                  aria-label={`Remove ${r.cue || "snippet"}`}
                  title="Remove"
                  onClick={() => commit(rows.filter((_, j) => j !== i))}
                >
                  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                    <path d="M2 2l6 6M8 2L2 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                  </svg>
                </button>
              </li>
            ))}
          </ul>
        )}
        {rows.length > 0 && <p className="list-note">Click a cue or its text to change it.</p>}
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

/** A history entry's text while the user corrects it. Esc cancels. */
function Correction(props: { text: string; onSave: (text: string) => void; onCancel: () => void }) {
  const [draft, setDraft] = useState(props.text);
  const field = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    const el = field.current;
    el?.focus();
    el?.setSelectionRange(el.value.length, el.value.length);
  }, []);
  // Tall enough for all of the text, so nothing is edited out of sight.
  useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [draft]);

  return (
    <div
      className="correction"
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing) props.onCancel();
      }}
    >
      <textarea
        ref={field}
        className="field"
        aria-label="Dictation text"
        rows={1}
        spellCheck={false}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
      />
      <div className="correction-actions">
        <button className="btn" onClick={props.onCancel}>
          Cancel
        </button>
        <button className="btn primary" disabled={!draft.trim()} onClick={() => props.onSave(draft)}>
          Save
        </button>
      </div>
    </div>
  );
}

/** Vocabulary rules suggested by a correction. None is saved until its Add.
 * What to write can be changed first: a proposal drops the punctuation at a
 * word's edges, as in "C#". */
function Proposals(props: {
  proposed: VocabRule[];
  rules: VocabRule[];
  onEdit: (heard: string, written: string) => void;
  onAdd: (rule: VocabRule) => void;
  onDismiss: () => void;
}) {
  return (
    <div className="proposals" role="group" aria-label="Proposed words">
      <div className="proposals-head">
        <span>Add to Vocabulary?</span>
        <button className="link" onClick={props.onDismiss}>
          Dismiss
        </button>
      </div>
      <ul>
        {props.proposed.map((p) => {
          // A proposed `heard` had no rule, so one that exists now was added.
          const saved = props.rules.find((r) => r.heard.toLowerCase() === p.heard.toLowerCase());
          const add = () => {
            if (p.written.trim()) props.onAdd({ heard: p.heard, written: p.written.trim() });
          };
          return (
            <li key={p.heard}>
              <span className="proposal-heard">{p.heard}</span>
              <Arrow />
              {saved ? (
                <>
                  <span className="proposal-written">{saved.written}</span>
                  <span className="proposal-added" role="status">
                    <Tick />
                    Added
                  </span>
                </>
              ) : (
                <>
                  <input
                    className="field proposal-written"
                    aria-label={`Write ${p.heard} as`}
                    spellCheck={false}
                    value={p.written}
                    onChange={(e) => props.onEdit(p.heard, e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.nativeEvent.isComposing) add();
                    }}
                  />
                  <button className="btn" disabled={!p.written.trim()} onClick={add}>
                    Add
                  </button>
                </>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** A dictation clamped to three lines, with a toggle only when that cuts text. */
function EntryText({ text }: { text: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const [clipped, setClipped] = useState(false);
  const [open, setOpen] = useState(false);

  // An open entry has no clamp to measure, so the last answer stands until it closes.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || open) return;
    const measure = () => setClipped(el.scrollHeight > el.clientHeight + 1);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, [text, open]);

  return (
    <div className="entry">
      <div ref={ref} className={`entry-text ${open ? "open" : ""}`}>
        {text}
      </div>
      {clipped && (
        <button className="link more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Show less" : "Show more"}
        </button>
      )}
    </div>
  );
}

/** Recent dictations of this session, grouped by day, to copy, correct or
 * delete one. */
function History(props: {
  entries: HistoryEntry[];
  keep: boolean;
  onTurnOn: () => void;
  onError: (e: string) => void;
  rules: VocabRule[];
  onAddRule: (rule: VocabRule) => void;
}) {
  const [now, setNow] = useState(Date.now());
  const [editing, setEditing] = useState<number | null>(null);
  // Rules proposed under each corrected row, until dismissed or Home is left.
  const [proposed, setProposed] = useState<Record<number, VocabRule[]>>({});
  // The row whose Correct button takes the focus back when its editor closes.
  const refocus = useRef<number | null>(null);
  const [copied, setCopied] = useState<number | null>(null);
  const [askClear, setAskClear] = useState(false);
  const clearLink = useRef<HTMLButtonElement>(null);

  const keepAll = () => {
    setAskClear(false);
    clearLink.current?.focus();
  };

  // A list that empties on its own takes the question with it.
  useEffect(() => {
    if (!props.keep || props.entries.length === 0) setAskClear(false);
  }, [props.keep, props.entries.length]);
  useEffect(() => {
    if (!askClear) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") keepAll();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [askClear]);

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

  const closeEditor = () => {
    refocus.current = editing;
    setEditing(null);
  };
  const correct = (at: number, original: string, text: string) => {
    closeEditor();
    if (text === original) return;
    api
      .correctHistoryItem(at, text)
      .then((rules) => setProposed((p) => ({ ...p, [at]: rules })))
      .catch((e) => props.onError(String(e)));
  };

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
        <div className="card notice">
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
                <button ref={clearLink} className="link" onClick={() => setAskClear(true)}>
                  Clear history
                </button>
              )}
            </div>
            {i === 0 && askClear && (
              <div className="card ask-clear" role="alertdialog" aria-labelledby="ask-clear-title">
                <div className="row">
                  <div className="text">
                    <div className="title" id="ask-clear-title">
                      Clear all recent dictations?
                    </div>
                    <div className="hint">They can't be brought back.</div>
                  </div>
                  <button className="btn" autoFocus onClick={keepAll}>
                    Cancel
                  </button>
                  <button
                    className="btn primary"
                    onClick={() => {
                      setAskClear(false);
                      api.clearHistory().catch((e) => props.onError(String(e)));
                    }}
                  >
                    Clear
                  </button>
                </div>
              </div>
            )}
            <ul className="card history-list">
              {d.entries.map((e) => (
                <li className="history" key={e.at}>
                  <time dateTime={new Date(e.at).toISOString()}>{clock(e.at)}</time>
                  {editing === e.at ? (
                    <Correction text={e.text} onSave={(text) => correct(e.at, e.text, text)} onCancel={closeEditor} />
                  ) : (
                    <>
                      <EntryText text={e.text} />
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
                      <button
                        ref={(el) => {
                          if (el && refocus.current === e.at) {
                            refocus.current = null;
                            el.focus();
                          }
                        }}
                        className="copy correct"
                        aria-label="Correct"
                        title="Correct"
                        onClick={() => setEditing(e.at)}
                      >
                        <svg width="15" height="15" viewBox="0 0 15 15" aria-hidden="true">
                          <path
                            d="M9.8 2.7a1.5 1.5 0 0 1 2.1 0l.4.4a1.5 1.5 0 0 1 0 2.1L5.5 12l-3 .5.5-3z"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.4"
                            strokeLinejoin="round"
                          />
                        </svg>
                      </button>
                      <button
                        className="copy delete"
                        aria-label="Delete"
                        title="Delete"
                        onClick={() => api.deleteHistoryItem(e.at).catch((err) => props.onError(String(err)))}
                      >
                        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                          <path d="M2 2l6 6M8 2L2 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                        </svg>
                      </button>
                    </>
                  )}
                  {proposed[e.at]?.length > 0 && editing !== e.at && (
                    <Proposals
                      proposed={proposed[e.at]}
                      rules={props.rules}
                      onEdit={(heard, written) =>
                        setProposed((all) => ({
                          ...all,
                          [e.at]: all[e.at].map((r) => (r.heard === heard ? { heard, written } : r)),
                        }))
                      }
                      onAdd={props.onAddRule}
                      onDismiss={() => setProposed(({ [e.at]: _, ...rest }) => rest)}
                    />
                  )}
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

/** RMS levels for the microphone test. Yapp's silence trim counts anything
 * from about 0.002 as possible speech; below 0.01 it is easily lost. */
const QUIET_RMS = 0.01;
const GOOD_RMS = 0.03;
const LOUD_RMS = 0.25;
const TEST_MS = 12_000;

/** Meter position for an RMS level, on a decibel scale from -60 dB to 0. */
function meterPct(rms: number): number {
  const db = 20 * Math.log10(Math.max(rms, 1e-6));
  return Math.max(0, Math.min(100, ((db + 60) / 60) * 100));
}

/** Listens to the microphone for up to TEST_MS and judges the loudest level.
 * `stopWhenGood` ends the test once a good level has lasted a few seconds. */
function useMicTest(stopWhenGood = false) {
  const [testing, setTesting] = useState(false);
  const [level, setLevel] = useState(0);
  const [peak, setPeak] = useState<number | null>(null);
  const [started, setStarted] = useState(0);
  // Re-renders on every poll: on a silent mic level and peak stay 0, which
  // React skips, and the hint depends on how long the test has run.
  const [, setTick] = useState(0);

  useEffect(() => {
    if (!testing) return;
    api.micMonitor(true);
    setPeak(0);
    setStarted(Date.now());
    const begun = Date.now();
    let best = 0;
    const poll = setInterval(() => {
      api.micLevel().then((l) => {
        setLevel(l);
        // The level is RMS times four, capped at 1.
        best = Math.max(best, l / 4);
        setPeak(best);
      });
      setTick((t) => t + 1);
      const age = Date.now() - begun;
      if (age > TEST_MS || (stopWhenGood && best >= GOOD_RMS && age > 3000)) setTesting(false);
    }, 60);
    return () => {
      clearInterval(poll);
      setLevel(0);
      api.micMonitor(false);
    };
  }, [testing, stopWhenGood]);

  let hint: string | null = null;
  let tone: "" | "good" | "meh" | "bad" = "";
  if (peak !== null) {
    const early = testing && Date.now() - started < 2500;
    if (testing && peak < QUIET_RMS && early) hint = "Say a sentence at your normal volume.";
    else if (peak < QUIET_RMS) {
      hint = "Too quiet. Yapp can lose words. Raise the input level in your sound settings, or move closer.";
      tone = "bad";
    } else if (peak < GOOD_RMS) {
      hint = "A bit quiet, but Yapp can hear you. A higher input level is safer.";
      tone = "meh";
    } else if (peak < LOUD_RMS) {
      hint = "Good level.";
      tone = "good";
    } else {
      hint = "Very loud. Lower the input level if words come out garbled.";
      tone = "meh";
    }
  }
  return { testing, setTesting, level, tried: peak !== null, hint, tone };
}

function Meter({ level }: { level: number }) {
  return (
    <div className="meter" aria-hidden="true">
      <span style={{ width: `${meterPct(level / 4)}%` }} />
      <i style={{ left: `${meterPct(GOOD_RMS)}%` }} />
    </div>
  );
}

/** A level meter for the microphone Yapp records from, with a plain verdict. */
function MicTestRow() {
  const mic = useMicTest();
  return (
    <div className="row">
      <div className="text">
        <div className="title">Test microphone</div>
        <div className={`hint verdict ${mic.tone}`} role="status">
          {mic.hint ?? "Talk for a few seconds to check that Yapp hears you clearly."}
        </div>
      </div>
      {mic.testing && <Meter level={mic.level} />}
      <button className="btn" onClick={() => mic.setTesting((t) => !t)}>
        {mic.testing ? "Stop" : "Test"}
      </button>
    </div>
  );
}

/** The last Get started step: hear the user once, and say if the mic is too quiet. */
function MicStep(props: { num: number; current: boolean; onDone: () => void }) {
  const mic = useMicTest(true);
  const heard = !mic.testing && (mic.tone === "good" || mic.tone === "meh");
  return (
    <li className={`step ${props.current ? "current" : ""}`}>
      <span className="num">{props.num}</span>
      <div className="text">
        <div className="title">Check your microphone</div>
        <div className={`hint verdict ${mic.tone}`} role="status">
          {mic.hint ?? "Say a sentence, so Yapp can tell it hears you clearly."}
        </div>
      </div>
      {mic.testing && <Meter level={mic.level} />}
      {props.current &&
        (heard ? (
          <button className="btn on-stage primary" onClick={props.onDone}>
            Done
          </button>
        ) : (
          <>
            {mic.tried && !mic.testing && (
              <button className="btn on-stage" onClick={props.onDone}>
                Skip
              </button>
            )}
            <button
              className={`btn on-stage ${mic.testing ? "" : "primary"}`}
              onClick={() => mic.setTesting((t) => !t)}
            >
              {mic.testing ? "Stop" : mic.tried ? "Try again" : "Test"}
            </button>
          </>
        ))}
    </li>
  );
}

const STYLES: { id: Style; label: string; example: string; hint: string }[] = [
  { id: "sentences", label: "Sentences", example: "See you at three.", hint: "Email, documents and anything else." },
  { id: "casual", label: "Casual", example: "See you at three", hint: "Chat. No full stop at the end." },
  { id: "plain", label: "Plain", example: "see you at three", hint: "Code editors and terminals. No capitals or punctuation." },
];

const styleLabel = (s: Style) => STYLES.find((x) => x.id === s)?.label ?? s;

/** Writing style per app: the three styles, and the apps Yapp has typed into. */
function Styles(props: { settings: Settings; save: (patch: Partial<Settings>) => void }) {
  const { settings, save } = props;
  const [apps, setApps] = useState<AppRow[] | null>(null);

  useEffect(() => {
    api.listApps().then(setApps);
    const un = onWindowFocus(() => api.listApps().then(setApps));
    return () => {
      un.then((f) => f());
    };
  }, [settings.appStyles, settings.matchAppStyle]);

  const rowFor = (app: AppRow) => settings.appStyles.find((a) => a.app === app.id);

  /** Keeps a row only for what differs from Yapp's pick with auto-send off. */
  const update = (app: AppRow, style: Style, autoSend: boolean) => {
    const rest = settings.appStyles.filter((a) => a.app !== app.id);
    const plain = style === app.builtIn && !autoSend;
    save({ appStyles: plain ? rest : [...rest, { app: app.id, style, autoSend }] });
  };

  return (
    <>
      <section className="group">
        <div className="card">
          <ToggleRow
            id="match"
            title="Match the app"
            hint="When this is off, Yapp types what the speech model wrote, in every app."
            checked={settings.matchAppStyle}
            onChange={(matchAppStyle) => save({ matchAppStyle })}
          />
        </div>
      </section>

      <section className={`group ${settings.matchAppStyle ? "" : "dim"}`}>
        <h2>How each style writes</h2>
        <ul className="card style-list">
          {STYLES.map((s) => (
            <li className="row" key={s.id}>
              <div className="text">
                <div className="title">{s.label}</div>
                <div className="hint">{s.hint}</div>
              </div>
              <span className="sample">“{s.example}”</span>
            </li>
          ))}
        </ul>
      </section>

      <section className="group">
        <h2>Your apps</h2>
        <p className="hint group-hint">
          Auto-send presses Enter after each dictation into an app. Enter sends the message or runs the command.
        </p>
        {apps && apps.length === 0 ? (
          <div className="card empty">
            <p>No apps yet. Dictate into an app and it shows up here, so you can pick its style.</p>
          </div>
        ) : (
          <div className="card">
            {(apps ?? []).map((a, i) => (
              <div className="row" key={a.id}>
                <div className="text">
                  <div className="title" id={`app-${i}-label`}>
                    {a.name}
                  </div>
                  <div className="hint">
                    {a.style === a.builtIn ? "Yapp's pick" : `Yapp's pick is ${styleLabel(a.builtIn)}`}
                  </div>
                </div>
                <span className="auto-send">
                  <span aria-hidden="true">Auto-send</span>
                  <button
                    id={`autosend-${i}`}
                    className="switch"
                    role="switch"
                    aria-checked={rowFor(a)?.autoSend ?? false}
                    aria-label={`Auto-send in ${a.name}`}
                    // The stored style, not the shown one: with matching off
                    // the list shows no pick of its own.
                    onClick={() => update(a, rowFor(a)?.style ?? a.builtIn, !rowFor(a)?.autoSend)}
                  />
                </span>
                <div className={"app-style" + (settings.matchAppStyle ? "" : " dim")}>
                  <Select
                    labelledBy={`app-${i}-label`}
                    value={a.style}
                    onChange={(v) => update(a, v as Style, rowFor(a)?.autoSend ?? false)}
                    options={STYLES.map((s) => ({ value: s.id, label: s.label }))}
                  />
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
    </>
  );
}

function wer(errors: number, words: number): string {
  return words === 0 ? "" : `${Math.round((errors / words) * 100)}%`;
}

/** Saved dictations: play each back, mark what was said, score them. */
/** Seconds as m:ss, or h:mm:ss from an hour. */
function duration(secs: number): string {
  const t = Math.floor(secs);
  const [h, m, s] = [Math.floor(t / 3600), Math.floor((t % 3600) / 60), t % 60];
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** Drop or pick a recording, watch it transcribe, then copy or save it. */
function Transcribe(props: { modelInstalled: boolean; onGoHome: () => void; onError: (e: string) => void }) {
  const [job, setJob] = useState<FileJob | null>(null);
  const [over, setOver] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [done, setDone] = useState<"copied" | string | null>(null);
  const jobRef = useRef<FileJob | null>(null);
  jobRef.current = job;
  const installed = useRef(props.modelInstalled);
  installed.current = props.modelInstalled;

  useEffect(() => {
    api.fileJob().then(setJob);
    const unJob = onFileJob((j) => {
      setJob(j);
      if (j.state !== "running") setNote(null);
      if (j.state !== "done") setDone(null);
    });
    // The window's own drag and drop gives the file's path; its bytes never
    // cross to the page.
    const unDrag = onFileDrag((d) => {
      if (!installed.current) return;
      if (d.type !== "drop") return setOver(d.type === "over");
      setOver(false);
      const state = jobRef.current?.state;
      if (state === "running") return setNote("One file at a time. Cancel this one to start another.");
      if (state === "done") return setNote("Choose Transcribe another file first, so this transcript isn't lost.");
      const path = d.paths[0];
      if (!path) return;
      setNote(d.paths.length > 1 ? "Only the first file is transcribed." : null);
      api.transcribeFile(path).catch((e) => setNote(String(e)));
    });
    return () => {
      unJob.then((f) => f());
      unDrag.then((f) => f());
    };
  }, []);

  if (!job) return null;

  if (!props.modelInstalled && job.state !== "done") {
    return (
      <section className="group">
        <div className="card notice">
          <p>Transcribing needs the speech model. Download it on Home, then come back.</p>
          <button className="link" onClick={props.onGoHome}>
            Download on Home
          </button>
        </div>
      </section>
    );
  }

  const choose = () => {
    setNote(null);
    api.chooseFile().catch((e) => setNote(String(e)));
  };
  const another = () => {
    setNote(null);
    api.clearFile();
  };

  return (
    <section className="group">
      {job.state === "idle" && (
        <div className={`card drop ${over ? "over" : ""}`}>
          <svg width="28" height="28" viewBox="0 0 20 20" aria-hidden="true">
            <path
              d="M3.5 8.5v3M6.75 6v8M10 3.5v13M13.25 6.5v7M16.5 8.5v3"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
            />
          </svg>
          <div className="title">{over ? "Drop to transcribe" : "Drop an audio or video file here"}</div>
          <div className="hint">m4a, mp3, wav or mp4. For a video, Yapp transcribes its sound.</div>
          <button className="btn primary" onClick={choose}>
            Choose file
          </button>
        </div>
      )}

      {job.state === "running" && (
        <div className="card">
          <div className="row">
            <div className="text">
              <div className="title file-name">{job.name}</div>
              <div className="hint">
                {job.totalSecs > 0 ? `${duration(job.doneSecs)} of ${duration(job.totalSecs)}` : "Reading the file…"}
              </div>
              <div
                className="progress"
                role="progressbar"
                aria-label="Transcription progress"
                aria-valuenow={job.totalSecs > 0 ? Math.round((job.doneSecs / job.totalSecs) * 100) : 0}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <span style={{ width: `${job.totalSecs > 0 ? (job.doneSecs / job.totalSecs) * 100 : 0}%` }} />
              </div>
            </div>
            <button className="btn" onClick={() => api.cancelFile()}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {job.state === "done" && (
        <>
          <div className="group-head">
            <h2 className="file-name">{job.name}</h2>
            <div className="actions">
              <button
                className="btn"
                onClick={() =>
                  api
                    .copyFileTranscript()
                    .then(() => setDone("copied"))
                    .catch((e) => props.onError(String(e)))
                }
              >
                {done === "copied" ? "Copied" : "Copy"}
              </button>
              <button
                className="btn primary"
                onClick={() =>
                  api
                    .saveFileTranscript()
                    .then((name) => name && setDone(name))
                    .catch((e) => props.onError(String(e)))
                }
              >
                Save as .md
              </button>
            </div>
          </div>
          <div className="card transcript" tabIndex={0} aria-label="Transcript">
            {job.paragraphs.length === 0 ? (
              <p className="none">No speech was found in this file.</p>
            ) : (
              job.paragraphs.map((p, i) => (
                <p key={i}>
                  <time>{p.at}</time>
                  <span>{p.text}</span>
                </p>
              ))
            )}
          </div>
          <div className="list-note">
            {done && done !== "copied" && `Saved as ${done}. `}
            <button className="link" onClick={another}>
              Transcribe another file
            </button>
          </div>
        </>
      )}

      {job.state === "error" && (
        <div className="card">
          <div className="row">
            <div className="text">
              <div className="title file-name">Couldn't transcribe {job.name}</div>
              <div className="hint">{job.message}</div>
            </div>
            <button className="btn primary" onClick={another}>
              Try another file
            </button>
          </div>
        </div>
      )}

      {note && (
        <p className="list-note" role="status">
          {note}
        </p>
      )}
    </section>
  );
}

function TestLab(props: { onError: (e: string) => void; onCount: (n: number) => void }) {
  const [clips, setClips] = useState<LabClip[] | null>(null);
  const [runs, setRuns] = useState<Record<string, LabRerun> | null>(null);
  const [running, setRunning] = useState(false);
  const [playing, setPlaying] = useState<string | null>(null);
  const [confirmAll, setConfirmAll] = useState(false);
  const audio = useRef<HTMLAudioElement | null>(null);

  const load = useCallback(() => {
    api.labList().then(setClips, (e) => props.onError(String(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (clips) props.onCount(clips.length);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clips]);

  useEffect(() => {
    load();
    const un = onLab(load);
    return () => {
      un.then((f) => f());
      playToken.current++;
      stopAudio();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load]);

  // Each press of Play gets a number; a clip still loading when another is
  // pressed is dropped, so two never play at once.
  const playToken = useRef(0);
  const audioUrl = useRef<string | null>(null);
  const stopAudio = () => {
    audio.current?.pause();
    audio.current = null;
    if (audioUrl.current) URL.revokeObjectURL(audioUrl.current);
    audioUrl.current = null;
  };

  const play = async (id: string) => {
    const token = ++playToken.current;
    stopAudio();
    if (playing === id) return setPlaying(null);
    try {
      const bytes = await api.labAudio(id);
      if (token !== playToken.current) return;
      const url = URL.createObjectURL(new Blob([bytes], { type: "audio/wav" }));
      const a = new Audio(url);
      a.onended = () => {
        if (token !== playToken.current) return;
        setPlaying(null);
        stopAudio();
      };
      audio.current = a;
      audioUrl.current = url;
      setPlaying(id);
      await a.play();
    } catch (e) {
      if (token !== playToken.current) return;
      setPlaying(null);
      props.onError(String(e));
    }
  };

  const mark = (id: string, expected: string | null) =>
    api
      .labSetExpected(id, expected)
      .then((c) => setClips((cs) => cs?.map((x) => (x.id === id ? c : x)) ?? null))
      .catch((e) => props.onError(String(e)));

  const remove = (id: string) =>
    api
      .labDelete(id)
      .then(() => setClips((cs) => cs?.filter((x) => x.id !== id) ?? null))
      .catch((e) => props.onError(String(e)));

  const run = () => {
    setRunning(true);
    api
      .labRun()
      .then((rs) => setRuns(Object.fromEntries(rs.map((r) => [r.id, r]))))
      .catch((e) => props.onError(String(e)))
      .finally(() => setRunning(false));
  };

  const marked = (clips ?? []).filter((c) => c.expected !== null);
  const sum = (list: { errors: number | null; words: number | null }[]) =>
    list.reduce<{ errors: number; words: number }>(
      (a, c) => ({ errors: a.errors + (c.errors ?? 0), words: a.words + (c.words ?? 0) }),
      { errors: 0, words: 0 },
    );
  const asDictated = sum(marked);
  const rerun = runs ? sum(Object.values(runs)) : null;

  return (
    <>
      <section className="group">
        <div className="card">
          <div className="row">
            <div className="text">
              <div className="title">
                {marked.length === 0
                  ? "No clips scored yet"
                  : `Word error rate ${wer(asDictated.errors, asDictated.words) || "0%"}`}
              </div>
              <div className="hint">
                {marked.length === 0
                  ? "Type what you said under a recording to score it."
                  : `${asDictated.errors} of ${asDictated.words} words wrong across ${marked.length} ${
                      marked.length === 1 ? "clip" : "clips"
                    }, as dictated.`}
                {rerun &&
                  ` Run again with today's settings: ${wer(rerun.errors, rerun.words) || "0%"} (${rerun.errors} wrong).`}
              </div>
            </div>
            <button className="btn primary" disabled={marked.length === 0 || running} onClick={run}>
              {running ? "Running…" : "Run again"}
            </button>
          </div>
          <div className="row">
            <div className="text">
              <div className="title">Recordings folder</div>
              <div className="hint">Each clip is a WAV file and a clip.json, for the lab runner in the repo.</div>
            </div>
            <button className="btn" onClick={() => api.labOpenFolder().catch((e) => props.onError(String(e)))}>
              Open folder
            </button>
          </div>
        </div>
      </section>

      <section className="group">
        {clips && clips.length > 0 && (
          <div className="group-head">
            <h2>{clips?.length === 1 ? "1 recording" : `${clips?.length ?? 0} recordings`}</h2>
            {confirmAll ? (
                <span className="confirm-inline">
                  <button className="link" onClick={() => setConfirmAll(false)}>
                    Keep
                  </button>
                  <button
                    className="link danger"
                    onClick={() =>
                      api
                        .labDeleteAll()
                        .then(() => {
                          setClips([]);
                          setRuns(null);
                          setConfirmAll(false);
                        })
                        .catch((e) => props.onError(String(e)))
                    }
                  >
                    Delete {clips.length === 1 ? "it" : `all ${clips.length}`}
                  </button>
                </span>
              ) : (
                <button className="link" onClick={() => setConfirmAll(true)}>
                  Delete all
                </button>
              )}
          </div>
        )}
        {clips && clips.length === 0 ? (
          <div className="card empty">
            <p>Nothing saved yet. Dictate anywhere and each recording shows up here.</p>
          </div>
        ) : (
          <ul className="card clip-list">
            {(clips ?? []).map((c) => (
              <ClipRow
                key={c.id}
                clip={c}
                rerun={runs?.[c.id]}
                playing={playing === c.id}
                onPlay={() => play(c.id)}
                onMark={(e) => mark(c.id, e)}
                onDelete={() => remove(c.id)}
              />
            ))}
          </ul>
        )}
      </section>
    </>
  );
}

function ClipRow(props: {
  clip: LabClip;
  rerun?: LabRerun;
  playing: boolean;
  onPlay: () => void;
  onMark: (expected: string | null) => void;
  onDelete: () => void;
}) {
  const { clip, rerun } = props;
  const [said, setSaid] = useState(clip.expected ?? "");
  useEffect(() => setSaid(clip.expected ?? ""), [clip.expected]);

  const commit = () => {
    const next = said.trim();
    if (next === (clip.expected ?? "") && (clip.expected !== null || next === "")) return;
    props.onMark(next === "" ? null : next);
  };
  const facts = [
    clip.appName || null,
    clip.mic || null,
    `${clip.audioSecs.toFixed(1)}s`,
    Number.isFinite(clip.loudestDb) && clip.loudestDb > -120 ? `loudest ${Math.round(clip.loudestDb)} dB` : null,
  ].filter(Boolean);
  const quiet = clip.loudestDb < -40;

  return (
    <li className="clip">
      <div className="clip-head">
        <button
          className={`play ${props.playing ? "on" : ""}`}
          aria-label={props.playing ? "Stop" : "Play recording"}
          title={props.playing ? "Stop" : "Play"}
          onClick={props.onPlay}
        >
          {props.playing ? (
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
              <rect x="1.5" y="1.5" width="7" height="7" rx="1.2" fill="currentColor" />
            </svg>
          ) : (
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
              <path d="M2.5 1.4v7.2a.5.5 0 0 0 .76.43l5.8-3.6a.5.5 0 0 0 0-.86L3.26.97a.5.5 0 0 0-.76.43z" fill="currentColor" />
            </svg>
          )}
        </button>
        <time dateTime={new Date(clip.at).toISOString()}>
          {dayLabel(clip.at, Date.now())}, {clock(clip.at)}
        </time>
        <span className="facts">{facts.join(" · ")}</span>
        {clip.output === null && <span className="badge bad">No speech</span>}
        {quiet && <span className="badge meh">Quiet</span>}
        {clip.errors !== null && clip.words !== null && (
          <span className={`badge ${clip.errors === 0 ? "good" : "bad"}`}>
            {clip.words === 0
              ? clip.errors === 0
                ? "Correct"
                : "Wrote text"
              : clip.errors === 0
                ? "Perfect"
                : `${clip.errors} of ${clip.words} wrong`}
          </span>
        )}
        <button className="remove" aria-label="Delete recording" title="Delete" onClick={props.onDelete}>
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
            <path d="M2 2l6 6M8 2L2 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
          </svg>
        </button>
      </div>
      <p className={`clip-output ${clip.output === null ? "none" : ""}`}>{clip.output ?? "Yapp heard no speech."}</p>
      {rerun && (
        <p className="clip-rerun">
          <span>Now:</span> {rerun.output ?? "no speech"}
          {rerun.words > 0 && ` (${wer(rerun.errors, rerun.words)} wrong)`}
        </p>
      )}
      <div className="clip-said">
        <input
          className="field"
          aria-label="What you said"
          placeholder={clip.expected === "" ? "Nobody spoke" : "What you really said"}
          spellCheck={false}
          value={said}
          onChange={(e) => setSaid(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") (e.target as HTMLInputElement).blur();
          }}
        />
        {clip.output !== null && said === "" && clip.expected === null && (
          <button className="link" onClick={() => props.onMark(clip.output)}>
            It's right
          </button>
        )}
        {clip.expected === null && said === "" && (
          <button className="link" onClick={() => props.onMark("")}>
            Nobody spoke
          </button>
        )}
      </div>
    </li>
  );
}
