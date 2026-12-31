// Preferences kept in localStorage, readable as React state anywhere: a
// change made in Settings shows at once on the page that uses it, and in the
// app's other windows.

import { useCallback, useSyncExternalStore } from "react";
import { SCRIPT_FONT, UI_FONT } from "./fonts";

const CHANGED = "montague:prefs";

export function onPrefs(onChange: () => void) {
  window.addEventListener(CHANGED, onChange);
  window.addEventListener("storage", onChange);
  return () => {
    window.removeEventListener(CHANGED, onChange);
    window.removeEventListener("storage", onChange);
  };
}

export function readPref(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function setPref(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Not remembered, but this window still hears about it below.
  }
  window.dispatchEvent(new Event(CHANGED));
}

/// A stored preference, parsed, with a setter that stores it.
export function usePref<T>(key: string, parse: (raw: string | null) => T, show: (value: T) => string): [T, (value: T) => void] {
  const raw = useSyncExternalStore(onPrefs, () => readPref(key));
  const set = useCallback((value: T) => setPref(key, show(value)), [key, show]);
  return [parse(raw), set];
}

// The app's preferences, one place each.
const onOff = (fallback: boolean) => (raw: string | null) => (raw === null ? fallback : raw === "on" || raw === "1");
const showOnOff = (on: boolean) => (on ? "on" : "off");
const wpm = (raw: string | null) => {
  const n = Number(raw);
  return Number.isFinite(n) && n >= 60 && n <= 300 ? n : 150;
};
const view = (raw: string | null): "read" | "markdown" => (raw === "read" ? "read" : "markdown");

export const useVim = () => usePref("montague.script.vim", onOff(false), showOnOff);
export const useWpm = () => usePref("montague.script.wpm", wpm, String);
export const useScriptView = () => usePref("montague.script.view", view, (v) => v);
/// Outline lengths from how fast the user speaks in their takes, once known.
export const usePaceFromTakes = () => usePref("montague.script.paceFromTakes", onOff(true), showOnOff);
/// Guides over the preview: safe areas, and the shape a crop would keep.
export const useSafeAreas = () => usePref("montague.guides.safe", onOff(false), showOnOff);
const cropGuide = (raw: string | null) => (raw && /^\d+:\d+$/.test(raw) ? raw : null);
export const useCropGuide = () => usePref("montague.guides.crop", cropGuide, (c) => c ?? "");
/// What the video's length covers of a thumbnail.
export const useBadgeGuide = () => usePref("montague.guides.badge", onOff(true), showOnOff);
/// All of the picture, beside a frame that shows only a part of it.
export const useWholePicture = () => usePref("montague.guides.whole", onOff(true), showOnOff);
/// What the panel of things to add shows.
export type BinTab = "media" | "graphics" | "transitions" | "subtitles";
const binTab = (raw: string | null): BinTab => (raw === "titles" ? "graphics" : raw === "graphics" || raw === "transitions" || raw === "subtitles" ? raw : "media");
export const useBinTab = () => usePref("montague.bin.tab", binTab, String);
/// The inspector's sections that are folded away.
const names = (raw: string | null): string[] => (raw ? raw.split(",") : []);
export const useFolded = () => usePref("montague.inspector.folded", names, String);
/// Whether it lists all of its sections, or only those with something changed.
export const useShowAll = () => usePref("montague.inspector.all", onOff(false), showOnOff);
/// Colour and Background as dials, and the names beside the tools.
export const useDials = () => usePref("montague.controls.dials", onOff(true), showOnOff);
export const useToolNames = () => usePref("montague.tools.names", onOff(true), showOnOff);
/// The interface's font, and the script's and subtitles'; "" for the usual.
const font = (raw: string | null) => raw ?? "";
export const useUiFont = () => usePref(UI_FONT, font, String);
export const useScriptFont = () => usePref(SCRIPT_FONT, font, String);
/// Whether added fonts are saved with the projects that use them.
export const useKeepFonts = () => usePref("montague.fonts.keep", onOff(true), showOnOff);
/// The microphone voice-overs are recorded with, null for the system's own,
/// and whether the timeline is silent meanwhile.
export const useVoiceInput = () => usePref("montague.voice.input", (raw) => raw || null, (id) => id ?? "");
export const useVoiceMute = () => usePref("montague.voice.mute", onOff(true), showOnOff);
/// What is recorded with the screen: the microphone, and what the computer
/// plays; and whether Montague hides meanwhile.
export const useScreenVoice = () => usePref("montague.screen.voice", onOff(true), showOnOff);
export const useScreenSound = () => usePref("montague.screen.sound", onOff(false), showOnOff);
export const useScreenHide = () => usePref("montague.screen.hide", onOff(true), showOnOff);
/// How fast Play plays, for reviewing long cuts.
export const SPEEDS = [1, 1.5, 2];
const speed = (raw: string | null) => (SPEEDS.includes(Number(raw)) ? Number(raw) : 1);
export const useSpeed = () => usePref("montague.speed", speed, String);
export const useProxiesPref = () => usePref("montague.proxies", onOff(true), showOnOff);
