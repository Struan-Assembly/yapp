import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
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
  instantStart: boolean;
  startSound: boolean;
  vocabulary: VocabRule[];
  keepHistory: boolean;
  removeFillers: boolean;
  spokenCommands: boolean;
  matchAppStyle: boolean;
  /** Styles picked for apps, over the built-in ones. */
  appStyles: AppStyle[];
  saveRecordings: boolean;
  micChecked: boolean;
}

export interface AppStyle {
  app: string;
  style: Style;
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

export interface ModelStatus {
  installed: boolean;
  loaded: boolean;
  downloading: boolean;
  downloaded: number;
  total: number;
  error: string | null;
}

export interface StatePayload {
  phase: Phase;
  error: string | null;
  showOverlay: boolean;
  /** The plain reason a failed start has, when it is known. */
  problem: string | null;
}

/** What is stopping dictation. `setup` ones are explained by Get started. */
export interface Problem {
  text: string;
  setup: boolean;
}

export interface Permissions {
  accessibility: boolean;
  needsAccessibility: boolean;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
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

export function onHistory(cb: (entries: HistoryEntry[]) => void): Promise<UnlistenFn> {
  return listen<HistoryEntry[]>("yapp://history", (e) => cb(e.payload));
}

export function onLevel(cb: (level: number) => void): Promise<UnlistenFn> {
  return listen<number>("yapp://level", (e) => cb(e.payload));
}

/** Fires when a dictation is saved to the test lab. */
export function onLab(cb: () => void): Promise<UnlistenFn> {
  return listen("yapp://lab", () => cb());
}

/** Fires when this native window gains focus. */
export function onWindowFocus(cb: () => void): Promise<UnlistenFn> {
  return getCurrentWindow().onFocusChanged((e) => {
    if (e.payload) cb();
  });
}
