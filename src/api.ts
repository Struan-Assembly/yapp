import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type Mode = "hold" | "toggle";
export type Output = "paste" | "copy";
export type Phase = "idle" | "starting" | "recording" | "transcribing";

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

/** Fires when this native window gains focus. */
export function onWindowFocus(cb: () => void): Promise<UnlistenFn> {
  return getCurrentWindow().onFocusChanged((e) => {
    if (e.payload) cb();
  });
}
