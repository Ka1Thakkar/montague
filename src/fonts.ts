// The fonts there are: the computer's, those the user added, and those that
// came with the project (see fonts.rs). Added ones are loaded into the page,
// so lists can show them and the interface can use them.

import { createContext, useEffect, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { onPrefs, readPref } from "./prefs";
import type { Project } from "./project";

/// A family that isn't the computer's own.
export type Added = {
  name: string;
  /// Added here, rather than having come with the project.
  own: boolean;
  /// Lightest and heaviest differ in a variable font.
  styles: { file: number; weight: [number, number]; italic: boolean }[];
};
type Fonts = {
  /// Every family, by name; null until they are listed.
  all: string[] | null;
  added: Added[];
  /// Counts changes, for what is drawn with them.
  version: number;
};

export const FONT_FILE = /\.(ttf|otf|ttc|otc)$/i;

let fonts: Fonts = { all: null, added: [], version: 0 };
const heard = new Set<() => void>();
const set = (next: Partial<Fonts>) => {
  fonts = { ...fonts, ...next };
  heard.forEach((f) => f());
};
const subscribe = (onChange: () => void) => {
  heard.add(onChange);
  return () => void heard.delete(onChange);
};
/// The page's own copies of the added ones.
let faces: FontFace[] = [];

/// The name is taken as it is, except by older web views, which read it as CSS
/// and refuse the likes of "2 Tone" without quotes.
function face(name: string, data: ArrayBuffer, how: FontFaceDescriptors) {
  try {
    return new FontFace(name, data, how);
  } catch {
    return new FontFace(JSON.stringify(name), data, how);
  }
}

async function load(added: Added[]) {
  const next = added.flatMap(({ name, styles }) => {
    const files = new Map<number, Promise<ArrayBuffer>>();
    return styles.map(async ({ file, weight: [light, heavy], italic }) => {
      if (!files.has(file)) files.set(file, invoke<ArrayBuffer>("fonts_file", { name, file }));
      const data = await files.get(file)!;
      return face(name, data, { weight: light === heavy ? String(light) : `${light} ${heavy}`, style: italic ? "italic" : "normal" }).load();
    });
  });
  // One the page can't show still works in titles.
  return (await Promise.allSettled(next)).flatMap((f) => (f.status === "fulfilled" ? [f.value] : []));
}

let asked = 0;
async function refresh() {
  const mine = ++asked;
  const added = (await invoke<Added[]>("fonts_added")) ?? [];
  const loaded = await load(added);
  // Listed again only by who shows them all.
  const all = fonts.all && (await invoke<string[]>("title_fonts"));
  if (mine !== asked) return;
  faces.forEach((f) => document.fonts.delete(f));
  faces = loaded;
  faces.forEach((f) => document.fonts.add(f));
  set({ added, all, version: fonts.version + 1 });
}

/// The system's font, and what stands in for one that isn't there.
const SYSTEM = '-apple-system, BlinkMacSystemFont, "SF Pro Text", Inter, sans-serif';
export const stack = (font: string) => (font ? `${JSON.stringify(font)}, ${SYSTEM}` : SYSTEM);
export const UI_FONT = "montague.font.ui";
export const SCRIPT_FONT = "montague.font.script";

/// Keeps the page's fonts as the user chose them, from the start.
export function followFonts() {
  const apply = () => {
    const [ui, said] = [readPref(UI_FONT) ?? "", readPref(SCRIPT_FONT) ?? ""];
    document.documentElement.style.setProperty("--ui", stack(ui));
    document.documentElement.style.setProperty("--said", stack(said || ui));
  };
  apply();
  onPrefs(apply);
  const again = () => refresh().catch(() => {});
  listen("fonts://changed", again).then(again);
}

export const useFonts = () => useSyncExternalStore(subscribe, () => fonts);
/// Every family's name; null until they are listed.
export function useAllFonts() {
  const { all } = useFonts();
  useEffect(() => {
    if (!fonts.all) invoke<string[]>("title_fonts").then((all) => set({ all }), () => {});
  }, []);
  return all;
}

/// Asks for font files and adds them; the families in them.
export async function addFonts(): Promise<string[]> {
  const paths = await open({ multiple: true, title: "Add Fonts", filters: [{ name: "Fonts", extensions: ["ttf", "otf", "ttc", "otc"] }] });
  return paths?.length ? invoke<string[]>("fonts_add", { paths }) : [];
}

/// The fonts a project uses, and how many titles and cards each is in.
export function fontsIn(project: Project | undefined): Map<string, number> {
  const found = new Map<string, number>();
  const look = (value: unknown) => {
    if (!value || typeof value !== "object") return;
    for (const [name, v] of Object.entries(value)) {
      if (name === "font" && typeof v === "string" && v) found.set(v, (found.get(v) ?? 0) + 1);
      else look(v);
    }
  };
  if (project) look([project.look, project.tracks, project.shorts]);
  return found;
}
export const FontsInUse = createContext<Map<string, number>>(new Map());
