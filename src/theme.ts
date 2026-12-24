// Themes: every colour in the app is one of these tokens, set on :root as a
// CSS variable (--text-dim for textDim). A theme has a dark and a light
// variant; each must pass the contrast rules below before it is used.

export type Tokens = {
  bg: string;
  panel: string;
  raised: string;
  sunken: string;
  line: string;
  lineStrong: string;
  text: string;
  textDim: string;
  textFaint: string;
  accent: string;
  accentInk: string;
  playhead: string;
  mark: string;
  video: string;
  audio: string;
  graphics: string;
  caption: string;
  music: string;
  clipInk: string;
  add: string;
  remove: string;
  change: string;
  ok: string;
  warn: string;
  danger: string;
  cue: string;
  note: string;
  surround: string;
};

export type Theme = { id: string; name: string; dark: Tokens; light: Tokens };
export type Mode = "dark" | "light" | "system";

export const THEMES: Theme[] = [
  {
    id: "montague",
    name: "Montague",
    dark: { bg: "#0f0f0f", panel: "#1a1a1a", raised: "#262626", sunken: "#141414", line: "#2a2a2a", lineStrong: "#3b3b3b", text: "#dcdcdc", textDim: "#a6a6a6", textFaint: "#8c8c8c", accent: "#e8a33d", accentInk: "#1a1206", playhead: "#ef5350", mark: "#e8a33d", video: "#3d5a80", audio: "#33695f", graphics: "#62528a", caption: "#6b5d2f", music: "#7a5a2e", clipInk: "#f2f2f2", add: "#3fb27f", remove: "#ef5350", change: "#6aa5e0", ok: "#3fb27f", warn: "#d6bf4f", danger: "#ef5350", cue: "#cdbc8f", note: "#8c8c8c", surround: "#1c1c1c" },
    light: { bg: "#e4e4e4", panel: "#f5f5f5", raised: "#e6e6e6", sunken: "#ffffff", line: "#dadada", lineStrong: "#bdbdbd", text: "#1c1c1c", textDim: "#4d4d4d", textFaint: "#666666", accent: "#a85f00", accentInk: "#ffffff", playhead: "#d32f2f", mark: "#a85f00", video: "#466894", audio: "#3d7a6d", graphics: "#6f5e9e", caption: "#7a6a2c", music: "#8f6a36", clipInk: "#ffffff", add: "#1d7a50", remove: "#c62828", change: "#2a64a8", ok: "#1d7a50", warn: "#756200", danger: "#c62828", cue: "#7a5a12", note: "#666666", surround: "#8c8c8c" },
  },
  {
    id: "nord",
    name: "Nord",
    dark: { bg: "#242933", panel: "#2e3440", raised: "#3b4252", sunken: "#272c36", line: "#3b4252", lineStrong: "#4c566a", text: "#eceff4", textDim: "#d8dee9", textFaint: "#a8b1c2", accent: "#88c0d0", accentInk: "#2e3440", playhead: "#bf616a", mark: "#ebcb8b", video: "#4c6c94", audio: "#41706e", graphics: "#7a6390", caption: "#7a6b42", music: "#8a6448", clipInk: "#eceff4", add: "#a3be8c", remove: "#dfa08a", change: "#81a1c1", ok: "#a3be8c", warn: "#ebcb8b", danger: "#dfa08a", cue: "#ebcb8b", note: "#a8b1c2", surround: "#262626" },
    light: { bg: "#e5e9f0", panel: "#eceff4", raised: "#dfe3eb", sunken: "#ffffff", line: "#d8dee9", lineStrong: "#b9c2d2", text: "#2e3440", textDim: "#434c5e", textFaint: "#566178", accent: "#4c6f9a", accentInk: "#ffffff", playhead: "#bf616a", mark: "#b06a3e", video: "#4c6c94", audio: "#41706e", graphics: "#7a6390", caption: "#7a6b42", music: "#8a6448", clipInk: "#ffffff", add: "#4d7536", remove: "#a8414b", change: "#46679a", ok: "#4d7536", warn: "#8a5d00", danger: "#a8414b", cue: "#82521f", note: "#566178", surround: "#8c8c8c" },
  },
  {
    id: "catppuccin",
    name: "Catppuccin",
    dark: { bg: "#11111b", panel: "#1e1e2e", raised: "#313244", sunken: "#181825", line: "#313244", lineStrong: "#45475a", text: "#cdd6f4", textDim: "#bac2de", textFaint: "#a0a6bf", accent: "#cba6f7", accentInk: "#1e1e2e", playhead: "#f38ba8", mark: "#f9e2af", video: "#4a5f9e", audio: "#35796b", graphics: "#7a55a8", caption: "#7f6a35", music: "#8f5c40", clipInk: "#f5f5fa", add: "#a6e3a1", remove: "#f38ba8", change: "#89b4fa", ok: "#a6e3a1", warn: "#f9e2af", danger: "#f38ba8", cue: "#f9e2af", note: "#a0a6bf", surround: "#232323" },
    light: { bg: "#dce0e8", panel: "#eff1f5", raised: "#e2e5ec", sunken: "#ffffff", line: "#ccd0da", lineStrong: "#acb0be", text: "#4c4f69", textDim: "#4c4f69", textFaint: "#5c5f77", accent: "#7a35d6", accentInk: "#ffffff", playhead: "#d20f39", mark: "#b8700f", video: "#3c58a8", audio: "#2b6e60", graphics: "#7044b4", caption: "#7a5f1c", music: "#93502a", clipInk: "#ffffff", add: "#2e7520", remove: "#c20e35", change: "#1a5ad8", ok: "#2e7520", warn: "#8f5200", danger: "#c20e35", cue: "#7f500c", note: "#5c5f77", surround: "#8c8c8c" },
  },
  {
    id: "rose-pine",
    name: "Rosé Pine",
    dark: { bg: "#191724", panel: "#1f1d2e", raised: "#26233a", sunken: "#1a1826", line: "#26233a", lineStrong: "#403d52", text: "#e0def4", textDim: "#c4c1dc", textFaint: "#908caa", accent: "#ebbcba", accentInk: "#191724", playhead: "#eb6f92", mark: "#f6c177", video: "#34647e", audio: "#386e68", graphics: "#6f5596", caption: "#7d6633", music: "#8a5443", clipInk: "#f5f4fb", add: "#9ccfd8", remove: "#eb6f92", change: "#c4a7e7", ok: "#9ccfd8", warn: "#f6c177", danger: "#eb6f92", cue: "#f6c177", note: "#908caa", surround: "#222222" },
    light: { bg: "#f2e9e1", panel: "#faf4ed", raised: "#f0e7df", sunken: "#fffaf3", line: "#dfdad9", lineStrong: "#c5bfc3", text: "#464261", textDim: "#575279", textFaint: "#615d79", accent: "#286983", accentInk: "#ffffff", playhead: "#b4637a", mark: "#a8651a", video: "#286983", audio: "#386e68", graphics: "#6f5596", caption: "#7d6633", music: "#8a5443", clipInk: "#ffffff", add: "#2c6e62", remove: "#a8506a", change: "#286983", ok: "#2c6e62", warn: "#94570a", danger: "#a8506a", cue: "#80520f", note: "#615d79", surround: "#8c8c8c" },
  },
  {
    id: "tokyo-night",
    name: "Tokyo Night",
    dark: { bg: "#16161e", panel: "#1a1b26", raised: "#292e42", sunken: "#15161e", line: "#292e42", lineStrong: "#3b4261", text: "#c0caf5", textDim: "#a9b1d6", textFaint: "#979fc4", accent: "#7aa2f7", accentInk: "#1a1b26", playhead: "#f7768e", mark: "#e0af68", video: "#3a5494", audio: "#2c6d6d", graphics: "#6b50a8", caption: "#7a6338", music: "#8a573a", clipInk: "#f0f2fb", add: "#9ece6a", remove: "#f7768e", change: "#7dcfff", ok: "#9ece6a", warn: "#e0af68", danger: "#f7768e", cue: "#e0af68", note: "#979fc4", surround: "#212121" },
    light: { bg: "#d0d5e3", panel: "#e1e2e7", raised: "#d5d7e0", sunken: "#f3f4f8", line: "#c4c8da", lineStrong: "#a3a9c6", text: "#343b58", textDim: "#3f4664", textFaint: "#4c5373", accent: "#2563c9", accentInk: "#ffffff", playhead: "#c64343", mark: "#80612e", video: "#2e5aa8", audio: "#2b6b62", graphics: "#6a40ae", caption: "#6e5428", music: "#8c5028", clipInk: "#ffffff", add: "#336a61", remove: "#b03a3a", change: "#2257b0", ok: "#336a61", warn: "#7a5520", danger: "#b03a3a", cue: "#6e4d16", note: "#4c5373", surround: "#8c8c8c" },
  },
  {
    id: "everforest",
    name: "Everforest",
    dark: { bg: "#232a2e", panel: "#2d353b", raised: "#3d484d", sunken: "#272e33", line: "#3d484d", lineStrong: "#56635f", text: "#d3c6aa", textDim: "#c9bc9e", textFaint: "#b4beb6", accent: "#a7c080", accentInk: "#2d353b", playhead: "#e67e80", mark: "#dbbc7f", video: "#406b7a", audio: "#466c50", graphics: "#7a5e7a", caption: "#786b40", music: "#875d40", clipInk: "#f4f0e0", add: "#a7c080", remove: "#e67e80", change: "#7fbbb3", ok: "#a7c080", warn: "#dbbc7f", danger: "#e67e80", cue: "#dbbc7f", note: "#b4beb6", surround: "#262626" },
    light: { bg: "#efebd4", panel: "#fdf6e3", raised: "#f2eed8", sunken: "#fffbef", line: "#e0dcc7", lineStrong: "#c4c0a8", text: "#3d484d", textDim: "#4a555b", textFaint: "#5c6a72", accent: "#4f6b22", accentInk: "#ffffff", playhead: "#c84c4c", mark: "#8f6a14", video: "#386474", audio: "#3d6346", graphics: "#735673", caption: "#6e6234", music: "#82553a", clipInk: "#ffffff", add: "#4a6a1a", remove: "#b13b39", change: "#2c6660", ok: "#4a6a1a", warn: "#835a0c", danger: "#b13b39", cue: "#73540e", note: "#5c6a72", surround: "#8c8c8c" },
  },
];

function luminance(hex: string) {
  const c = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}

export function contrast(a: string, b: string) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

/// The rules every theme passes, as [foreground, background, minimum ratio].
const RULES: [keyof Tokens, keyof Tokens, number][] = [];
for (const f of ["text", "textDim", "textFaint"] as const)
  for (const b of ["bg", "panel", "raised", "sunken"] as const) RULES.push([f, b, 4.5]);
for (const f of ["ok", "warn", "danger", "cue", "note", "change", "add", "remove"] as const)
  for (const b of ["panel", "sunken"] as const) RULES.push([f, b, 4.5]);
for (const t of ["video", "audio", "graphics", "caption", "music"] as const) RULES.push(["clipInk", t, 4.5]);
RULES.push(["accentInk", "accent", 4.5], ["accent", "panel", 3], ["playhead", "sunken", 3], ["lineStrong", "sunken", 1.4]);

/// What a variant gets wrong, in words; empty when it may be used.
export function check(v: Tokens): string[] {
  const fails = RULES.filter(([f, b, m]) => contrast(v[f], v[b]) < m).map(
    ([f, b, m]) => `${f} on ${b}: ${contrast(v[f], v[b]).toFixed(2)}:1 (needs ${m}:1)`,
  );
  const channels = [1, 3, 5].map((i) => parseInt(v.surround.slice(i, i + 2), 16));
  if (Math.max(...channels) - Math.min(...channels) > 4) {
    fails.push(`surround ${v.surround} is tinted; it must be neutral grey so colour judgement isn't thrown off`);
  }
  return fails;
}

const THEME_KEY = "montague.theme";
const MODE_KEY = "montague.theme.mode";
const ACCENT_KEY = "montague.theme.accent";

/// Accents to pick from; any colour works too. Each is tuned to pass the
/// contrast rules in every theme, light and dark (see `fitAccent`).
const RED = "#e5484d";
export const ACCENTS: { name: string; color: string }[] = [
  { name: "Amber", color: "#e8a33d" },
  { name: "Red", color: RED },
  { name: "Coral", color: "#f07a5a" },
  { name: "Rose", color: "#e86a92" },
  { name: "Violet", color: "#a98bf5" },
  { name: "Blue", color: "#5b9cf0" },
  { name: "Teal", color: "#3fbfae" },
  { name: "Green", color: "#7cc65a" },
];

/// The chosen accent, or null for the theme's own.
export function loadAccent(): string | null {
  const a = localStorage.getItem(ACCENT_KEY);
  return a && /^#[0-9a-f]{6}$/i.test(a) ? a.toLowerCase() : null;
}

export function saveAccent(accent: string | null) {
  if (accent) localStorage.setItem(ACCENT_KEY, accent);
  else localStorage.removeItem(ACCENT_KEY);
  applyTheme();
}

const hex = (rgb: number[]) => "#" + rgb.map((c) => Math.round(Math.min(255, Math.max(0, c))).toString(16).padStart(2, "0")).join("");
const rgbOf = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));

/// `accent`, made lighter (on dark panels) or darker (on light ones) until
/// it stands out from the panel, and the theme's ink from it, as the rules
/// ask. Red is the theme's own red.
export function fitAccent(accent: string, v: Tokens): { accent: string; accentInk: string } {
  const toward = luminance(v.panel) < 0.3 ? 255 : 0;
  let rgb = rgbOf(accent === RED ? v.playhead : accent);
  // Moving away from the panel also moves away from the theme's ink, which
  // is near it, so the same steps fix both.
  const fits = (c: string) => contrast(c, v.panel) >= 3 && contrast(v.accentInk, c) >= 4.5;
  for (let step = 0; step < 30 && !fits(hex(rgb)); step++) {
    rgb = rgb.map((c) => c + (toward - c) * 0.08);
  }
  return { accent: hex(rgb), accentInk: v.accentInk };
}

/// The theme in use, light or dark.
function current(): { v: Tokens; light: boolean } {
  const { id, mode } = loadTheme();
  const theme = THEMES.find((t) => t.id === id) ?? THEMES[0];
  const light = mode === "light" || (mode === "system" && prefersLight());
  return { v: light ? theme.light : theme.dark, light };
}

/// How an accent looks in the theme in use.
export const accentNow = (accent: string) => fitAccent(accent, current().v).accent;

export function loadTheme(): { id: string; mode: Mode } {
  const id = localStorage.getItem(THEME_KEY) ?? "montague";
  const mode = localStorage.getItem(MODE_KEY);
  return {
    id: THEMES.some((t) => t.id === id) ? id : "montague",
    mode: mode === "light" || mode === "system" ? mode : "dark",
  };
}

export function saveTheme(id: string, mode: Mode) {
  localStorage.setItem(THEME_KEY, id);
  localStorage.setItem(MODE_KEY, mode);
  applyTheme();
}

const kebab = (s: string) => s.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
const prefersLight = () => matchMedia("(prefers-color-scheme: light)").matches;

/// Sets the saved theme's tokens on :root.
export function applyTheme() {
  const { v: base, light } = current();
  const accent = loadAccent();
  // A chosen accent also marks in/out ranges where the theme's did.
  const v = accent ? { ...base, ...fitAccent(accent, base), ...(base.mark === base.accent ? { mark: fitAccent(accent, base).accent } : {}) } : base;
  const root = document.documentElement.style;
  for (const [k, c] of Object.entries(v)) root.setProperty("--" + kebab(k), c);
  // Behind the panels: darker than they are, so they stand off it.
  root.setProperty("--ground", light ? v.bg : `color-mix(in srgb, ${v.bg} 55%, #000)`);
  root.colorScheme = light ? "light" : "dark";
  // For what is drawn rather than styled.
  window.dispatchEvent(new Event("theme"));
}

/// Applies the theme now, and again when another window or the system
/// changes it.
export function followTheme() {
  applyTheme();
  window.addEventListener("storage", (e) => {
    if (e.key === THEME_KEY || e.key === MODE_KEY || e.key === ACCENT_KEY) applyTheme();
  });
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", applyTheme);
}
