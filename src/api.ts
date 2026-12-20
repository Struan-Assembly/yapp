import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type Mode = "hold" | "toggle";
export type Output = "paste" | "copy";
export type Phase = "idle" | "starting" | "recording" | "transcribing";
/** How text is shaped for the app it goes into. */
export type Style = "sentences" | "casual" | "plain";

export interface Settings {
  shortcut: string[];
  mode: Mode;
  microphone: string | null;
  output: Output;
  startAtLogin: boolean;
  showOverlay: boolean;
  livePreview: boolean;
  instantStart: boolean;
  startSound: boolean;
  vocabulary: VocabRule[];
  snippets: Snippet[];
  keepHistory: boolean;
  removeFillers: boolean;
  tidy: boolean;
  spokenCommands: boolean;
  matchAppStyle: boolean;
  /** Styles picked for apps, over the built-in ones. */
  appStyles: AppStyle[];
  saveRecordings: boolean;
  micChecked: boolean;
  /** Code folders linked for project-aware dictation. */
  projects: ProjectFolder[];
}

export interface ProjectFolder {
  path: string;
  enabled: boolean;
}

/** What a linked folder holds, as indexed in the background. */
export interface ProjectSummary {
  path: string;
  files: number;
  symbols: number;
  missing: boolean;
  scanning: boolean;
}

export interface AppStyle {
  app: string;
  style: Style;
  /** Press Enter after every dictation into the app. */
  autoSend?: boolean;
}

/** An app Yapp has typed into. */
export interface AppRow {
  id: string;
  name: string;
  style: Style;
  builtIn: Style;
}

/** A dictation saved in the test lab. */
export interface LabClip {
  id: string;
  at: number;
  /** What was really said. null until marked; "" means nobody spoke. */
  expected: string | null;
  /** What Yapp delivered. null when it found no speech. */
  output: string | null;
  transcript: string;
  mic: string;
  app: string;
  appName: string;
  style: Style | null;
  loudestDb: number;
  audioSecs: number;
  speechSecs: number;
  errors: number | null;
  words: number | null;
}

/** A marked clip run again with the current settings. */
export interface LabRerun {
  id: string;
  output: string | null;
  errors: number;
  words: number;
}

/** A recent dictation, kept in memory only. `at` is unix milliseconds. */
export interface HistoryEntry {
  text: string;
  at: number;
}

/** Every transcript has `heard` replaced by `written` before it is delivered. */
export interface VocabRule {
  heard: string;
  written: string;
}

/** Saying only `cue` pastes `text` exactly as typed. */
export interface Snippet {
  cue: string;
  text: string;
}

export interface ModelStatus {
  installed: boolean;
  tidyInstalled: boolean;
  tidyUpdate: boolean;
  tidySize: number;
  loaded: boolean;
  downloading: boolean;
  downloaded: number;
  total: number;
  error: string | null;
}

export interface StatePayload {
  phase: Phase;
  error: string | null;
  /** A message for the overlay when nothing failed. */
  notice: string | null;
  showOverlay: boolean;
  /** The plain reason a failed start has, when it is known. */
  problem: string | null;
}

/** What is stopping dictation. `setup` ones are explained by Get started. */
export interface Problem {
  text: string;
  setup: boolean;
}

/** A paragraph of a file's transcript; `at` is its start, as m:ss. */
export interface FileParagraph {
  at: string;
  text: string;
}

/** The Transcribe page's job. The transcript is kept in memory only. */
export type FileJob =
  | { state: "idle" }
  /** `totalSecs` is 0 while the file is still being read. */
  | { state: "running"; name: string; doneSecs: number; totalSecs: number }
  | { state: "done"; name: string; paragraphs: FileParagraph[]; markdown: string }
  | { state: "error"; name: string; message: string };

export interface Permissions {
  accessibility: boolean;
  needsAccessibility: boolean;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  /** The overlay answers a state, and gets the current one. */
  overlaySeen: () => invoke<StatePayload>("overlay_seen"),
  listMicrophones: () => invoke<string[]>("list_microphones"),
  modelStatus: () => invoke<ModelStatus>("model_status"),
  downloadModel: () => invoke<void>("download_model"),
  cancelDownload: () => invoke<void>("cancel_download"),
  permissions: () => invoke<Permissions>("permissions"),
  requestAccessibility: () => invoke<void>("request_accessibility"),
  setShortcutCapture: (active: boolean) => invoke<void>("set_shortcut_capture", { active }),
  platform: () => invoke<string>("platform"),
  getHistory: () => invoke<HistoryEntry[]>("get_history"),
  copyHistoryItem: (at: number) => invoke<void>("copy_history_item", { at }),
  /** Replaces an entry's text in memory; returns the rules it suggests. */
  correctHistoryItem: (at: number, text: string) => invoke<VocabRule[]>("correct_history_item", { at, text }),
  deleteHistoryItem: (at: number) => invoke<void>("delete_history_item", { at }),
  clearHistory: () => invoke<void>("clear_history"),
  currentProblem: () => invoke<Problem | null>("current_problem"),
  listApps: () => invoke<AppRow[]>("list_apps"),
  micMonitor: (on: boolean) => invoke<void>("mic_monitor", { on }),
  micLevel: () => invoke<number>("mic_level"),
  labList: () => invoke<LabClip[]>("lab_list"),
  labSetExpected: (id: string, expected: string | null) => invoke<LabClip>("lab_set_expected", { id, expected }),
  labDelete: (id: string) => invoke<void>("lab_delete", { id }),
  labDeleteAll: () => invoke<void>("lab_delete_all"),
  labAudio: (id: string) => invoke<ArrayBuffer>("lab_audio", { id }),
  labOpenFolder: () => invoke<void>("lab_open_folder"),
  labRun: () => invoke<LabRerun[]>("lab_run"),
  fileJob: () => invoke<FileJob>("file_job"),
  transcribeFile: (path: string) => invoke<void>("transcribe_file", { path }),
  chooseFile: () => invoke<void>("choose_file"),
  cancelFile: () => invoke<void>("cancel_file"),
  clearFile: () => invoke<void>("clear_file"),
  copyFileTranscript: () => invoke<void>("copy_file_transcript"),
  /** The saved file's name, or null when the dialog was cancelled. */
  saveFileTranscript: () => invoke<string | null>("save_file_transcript"),
  projectStatus: () => invoke<ProjectSummary[]>("project_status"),
  /** The folder picked, or null when the picker was cancelled. */
  chooseProjectFolder: () => invoke<string | null>("choose_project_folder"),
  windowMaterial: () => invoke<"vibrancy" | "mica" | "none">("window_material"),
};

export function onState(cb: (p: StatePayload) => void): Promise<UnlistenFn> {
  return listen<StatePayload>("yapp://state", (e) => cb(e.payload));
}

export function onProblem(cb: (p: Problem | null) => void): Promise<UnlistenFn> {
  return listen<Problem | null>("yapp://problem", (e) => cb(e.payload));
}

export function onModel(cb: (m: ModelStatus) => void): Promise<UnlistenFn> {
  return listen<ModelStatus>("yapp://model", (e) => cb(e.payload));
}

export function onProjects(cb: (s: ProjectSummary[]) => void): Promise<UnlistenFn> {
  return listen<ProjectSummary[]>("yapp://projects", (e) => cb(e.payload));
}

export function onHistory(cb: (entries: HistoryEntry[]) => void): Promise<UnlistenFn> {
  return listen<HistoryEntry[]>("yapp://history", (e) => cb(e.payload));
}

/** The words heard so far in a dictation; only the overlay receives it. */
export interface PreviewPayload {
  settled: string;
  tail: string;
}

export function onPreview(cb: (p: PreviewPayload) => void): Promise<UnlistenFn> {
  return listen<PreviewPayload>("yapp://preview", (e) => cb(e.payload));
}

export function onLevel(cb: (level: number) => void): Promise<UnlistenFn> {
  return listen<number>("yapp://level", (e) => cb(e.payload));
}

/** Fires when a dictation is saved to the test lab. */
export function onLab(cb: () => void): Promise<UnlistenFn> {
  return listen("yapp://lab", () => cb());
}

export function onFileJob(cb: (job: FileJob) => void): Promise<UnlistenFn> {
  return listen<FileJob>("yapp://file", (e) => cb(e.payload));
}

/** Files dragged onto the window. Only their paths reach the page. */
export type FileDrag = { type: "over" } | { type: "drop"; paths: string[] } | { type: "leave" };

export function onFileDrag(cb: (d: FileDrag) => void): Promise<UnlistenFn> {
  return getCurrentWebview().onDragDropEvent((e) => {
    const p = e.payload;
    if (p.type === "drop") cb({ type: "drop", paths: p.paths });
    else if (p.type === "leave") cb({ type: "leave" });
    else cb({ type: "over" });
  });
}

/** Fires when this native window gains focus. */
export function onWindowFocus(cb: () => void): Promise<UnlistenFn> {
  return getCurrentWindow().onFocusChanged((e) => {
    if (e.payload) cb();
  });
}
