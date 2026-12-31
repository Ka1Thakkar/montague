// How the panels are arranged: rows and columns inside each other, with
// panels, or a few sharing a place as tabs, at their ends.

import { useCallback } from "react";
import { usePref } from "./prefs";

export type PanelId = "media" | "viewer" | "inspector" | "agent" | "timeline";
/// What has a place on the page: a panel, or the Script page.
export type PaneId = PanelId | "script";
export const PANEL_NAMES: Record<PanelId, string> = { media: "Media", viewer: "Preview", inspector: "Inspector", agent: "Agent", timeline: "Timeline" };
const IDS = Object.keys(PANEL_NAMES) as PanelId[];

/// Tabs, and which is in front.
type Leaf = { tabs: PaneId[]; on: number };
/// `sizes` are along the way it goes, px. The one with the preview in it
/// takes what the others leave; without the preview they share all there is.
type Split = { way: "row" | "column"; sizes: number[]; parts: Tree[] };
export type Tree = Leaf | Split;
/// The hidden ones keep their place.
export type Arrangement = { tree: Tree; hidden: PanelId[] };

export const GAP = 6;
/// Each panel's size as it starts, and the least it is usable at, px.
const START: Record<PaneId, [number, number]> = { media: [304, 260], viewer: [700, 400], inspector: [340, 300], agent: [340, 300], timeline: [900, 340], script: [800, 600] };
const LEAST: Record<PaneId, [number, number]> = { media: [180, 130], viewer: [260, 150], inspector: [240, 150], agent: [240, 180], timeline: [560, 170], script: [420, 200] };
const axis = (way: Split["way"]) => (way === "row" ? 0 : 1);

export const isLeaf = (t: Tree): t is Leaf => "tabs" in t;
const leaf = (...tabs: PaneId[]): Leaf => ({ tabs, on: 0 });
export const split = (way: Split["way"], sizes: number[], ...parts: Tree[]): Split => ({ way, sizes, parts });
export const leaves = (t: Tree): Leaf[] => (isLeaf(t) ? [t] : t.parts.flatMap(leaves));
const homeOf = (t: Tree, id: PaneId) => leaves(t).find((l) => l.tabs.includes(id));
/// Only these can be hidden or share a place: there is always a picture and
/// a timeline.
export const canHide = (ids: PaneId[]) => ids.every((id) => id !== "viewer" && id !== "timeline" && id !== "script");
const isMain = (id: PaneId) => id === "viewer" || id === "script";
const hasMain = (t: Tree) => leaves(t).some((l) => l.tabs.some(isMain));

const standard = (media = 304, side = 340, timeline = 340) =>
  split("column", [400, timeline], split("row", [media, 700, side], leaf("media"), leaf("viewer"), leaf("inspector", "agent")), leaf("timeline"));

export type Layout = Arrangement & { id: string; name: string };
export const LAYOUTS: Layout[] = [
  { id: "standard", name: "Standard", tree: standard(), hidden: [] },
  { id: "left", name: "Tall left", tree: split("row", [340, 1000], leaf("inspector", "agent"), split("column", [400, 340], split("row", [700, 304], leaf("viewer"), leaf("media")), leaf("timeline"))), hidden: [] },
  { id: "both", name: "Agent beside", tree: split("row", [1000, 330], split("column", [400, 340], split("row", [230, 500, 320], leaf("media"), leaf("viewer"), leaf("inspector")), leaf("timeline")), leaf("agent")), hidden: [] },
  { id: "colour", name: "Colour", tree: split("column", [320, 220, 270], split("row", [304, 700, 330], leaf("media"), leaf("viewer"), leaf("agent")), leaf("inspector"), leaf("timeline")), hidden: [] },
  { id: "picture", name: "Picture", tree: standard(304, 340, 220), hidden: ["media", "inspector", "agent"] },
];
/// As the Picture layout, but the other way round.
export const BIG_TIMELINE: Arrangement = { tree: standard(304, 340, 560), hidden: ["media", "inspector", "agent"] };

/// The Script page, with the agent beside it.
export const scriptTree = (side: number) => split("row", [800, side], leaf("script"), leaf("agent"));

const total = (ns: number[]) => ns.reduce((a, b) => a + b, 0);

/// `t` without places that are empty or needn't be there.
function tidy(t: Tree): Tree | null {
  if (isLeaf(t)) return t.tabs.length ? t : null;
  const [sizes, parts]: [number[], Tree[]] = [[], []];
  t.parts.forEach((p, i) => {
    const part = tidy(p);
    if (!part) return;
    if (!isLeaf(part) && part.way === t.way) {
      const scale = hasMain(part) ? 1 : t.sizes[i] / total(part.sizes);
      parts.push(...part.parts);
      sizes.push(...part.sizes.map((s) => s * scale));
    } else {
      parts.push(part);
      sizes.push(t.sizes[i]);
    }
  });
  return parts.length > 1 ? { ...t, sizes, parts } : (parts[0] ?? null);
}

type Side = "left" | "right" | "top" | "bottom";
/// The edge of everything, beside the panel `by`, or in one place with it.
type Where = { edge: Side } | { by: PanelId; side: Side | "tab" };

/// `now` with `ids`, which are together, moved `where`.
function moved(now: Arrangement, ids: PanelId[], where: Where): Arrangement | null {
  const from = homeOf(now.tree, ids[0]);
  const front = from?.tabs[from.on];
  const own: Leaf = { tabs: ids, on: Math.max(0, ids.findIndex((id) => id === front)) };
  const hidden = now.hidden.filter((id) => !ids.includes(id));
  const start = (way: Split["way"]) => Math.max(...ids.map((id) => START[id][axis(way)]));
  const beside = (t: Tree, side: Side): Split => {
    const way = side === "left" || side === "right" ? "row" : "column";
    // With the preview moved, it is the rest that needs a size.
    const [mine, rest] = [start(way), isLeaf(t) ? Math.max(...t.tabs.map((id) => START[id][axis(way)])) : way === "row" ? 560 : 380];
    return side === "left" || side === "top" ? split(way, [mine, rest], own, t) : split(way, [rest, mine], t, own);
  };
  const place = (t: Tree): Tree => {
    if (!isLeaf(t)) return { ...t, parts: t.parts.map(place) };
    const tabs = t.tabs.filter((id) => !(ids as PaneId[]).includes(id));
    const rest: Leaf = { tabs, on: Math.max(0, tabs.indexOf(t.tabs[t.on])) };
    if ("edge" in where || !tabs.includes(where.by)) return rest;
    if (where.side !== "tab") return beside(rest, where.side);
    return { tabs: [...tabs, ...ids], on: tabs.length + own.on };
  };
  if ("by" in where && ids.includes(where.by)) return null;
  const rest = tidy(place(now.tree));
  if (!rest) return null;
  const tree = "edge" in where ? tidy(beside(rest, where.edge)) : rest;
  return tree && { tree, hidden };
}

/// The panels of `leaf` that show, and the one in front.
export function showing(l: Leaf, gone: readonly PaneId[]) {
  const tabs = l.tabs.filter((id) => !gone.includes(id));
  return { tabs, front: tabs.includes(l.tabs[l.on]) ? l.tabs[l.on] : tabs[0] };
}
/// What of `t` can be seen, whatever its sizes and which tab is in front.
export function shape(t: Tree, gone: readonly PaneId[]): string {
  if (isLeaf(t)) return showing(t, gone).tabs.sort().join("+");
  const parts = t.parts.map((p) => [p, shape(p, gone)] as const).filter(([, s]) => s);
  // As if what is hidden weren't there, so rows in rows are one.
  const flat = parts.map(([p, s]) => (!isLeaf(p) && s.startsWith(`${t.way}(`) ? s.slice(t.way.length + 1, -1) : s));
  return flat.length > 1 ? `${t.way}(${flat.join(" ")})` : (flat[0] ?? "");
}
export const alike = (a: Arrangement, b: Arrangement) => shape(a.tree, a.hidden) === shape(b.tree, b.hidden);

/// Shows `id`, in front of what it shares its place with.
export function revealed(now: Arrangement, id: PanelId): Arrangement {
  const home = homeOf(now.tree, id);
  if (!home) return moved(now, [id], { edge: "right" }) ?? now;
  const show = (t: Tree): Tree => (isLeaf(t) ? (t === home ? { ...t, on: t.tabs.indexOf(id) } : t) : { ...t, parts: t.parts.map(show) });
  return { tree: show(now.tree), hidden: now.hidden.filter((h) => !home.tabs.includes(h)) };
}
/// Hides `ids`.
export const without = (now: Arrangement, ids: PanelId[]): Arrangement => ({ ...now, hidden: [...new Set([...now.hidden, ...ids.filter((id) => canHide([id]))])] });
/// The panels sharing a place with `id`, itself included.
export const together = (now: Arrangement, id: PanelId) => (homeOf(now.tree, id)?.tabs ?? [id]) as PanelId[];

/// Everywhere `ids` could go: a name, how that would be, and whether it is
/// so now.
export function places(now: Arrangement, ids: PanelId[]): { name: string; to: Arrangement; now: boolean }[] {
  const seen = new Map<string, true>();
  const out: { name: string; to: Arrangement; now: boolean }[] = [];
  const shown = !ids.some((id) => now.hidden.includes(id));
  const add = (name: string, where: Where) => {
    if ("by" in where && now.hidden.includes(where.by)) return;
    const to = moved(now, ids, where);
    if (!to) return;
    const s = shape(to.tree, to.hidden);
    if (seen.has(s)) return;
    seen.set(s, true);
    out.push({ name, to, now: shown && alike(now, to) });
  };
  if (ids[0] === "viewer") {
    add("Left", { edge: "left" });
    add("Right", { edge: "right" });
    add("Top", { edge: "top" });
    add("Bottom", { edge: "bottom" });
  } else if (ids[0] === "timeline") {
    add("Bottom, full width", { edge: "bottom" });
    add("Top, full width", { edge: "top" });
    add("Under the preview", { by: "viewer", side: "bottom" });
  } else {
    add("Left, full height", { edge: "left" });
    add("Right, full height", { edge: "right" });
    add("Left of the preview", { by: "viewer", side: "left" });
    add("Right of the preview", { by: "viewer", side: "right" });
    add("Above the timeline", { by: "timeline", side: "top" });
    add("Bottom, full width", { edge: "bottom" });
    for (const by of ["media", "inspector", "agent"] as const) add(`Tab with ${PANEL_NAMES[by]}`, { by, side: "tab" });
  }
  if (shown && !out.some((o) => o.now)) out.unshift({ name: "Where it is", to: now, now: true });
  return out;
}

export type Box = { x: number; y: number; width: number; height: number };
/// A gap to drag: between parts `before` and `after` of the split at `path`.
export type Gap = { path: number[]; before: number; after: number; way: Split["way"]; box: Box; sizes: number[]; least: number[] };

function leastOf(t: Tree, gone: readonly PaneId[], way: Split["way"]): number {
  if (isLeaf(t)) return Math.max(0, ...showing(t, gone).tabs.map((id) => LEAST[id][axis(way)]));
  const parts = t.parts.map((p) => leastOf(p, gone, way)).filter((n) => n > 0);
  return t.way === way ? total(parts) + GAP * Math.max(0, parts.length - 1) : Math.max(0, ...parts);
}

/// Sizes for `parts` that fill `room`.
function shared(parts: { size: number; least: number; main: boolean }[], room: number): number[] {
  const least = total(parts.map((p) => p.least));
  // Not enough for all of them: each gives up as much for its size.
  if (room <= least) return parts.map((p) => (room * p.least) / least);
  const main = parts.findIndex((p) => p.main);
  if (main >= 0) {
    const sizes = parts.map((p) => (p.main ? p.least : Math.max(p.least, p.size)));
    const over = total(sizes) - room;
    if (over <= 0) return sizes.map((s, i) => (i === main ? s - over : s));
    const slack = total(sizes) - least;
    return sizes.map((s, i) => s - (over * (s - parts[i].least)) / slack);
  }
  // In proportion, but for those that would be too small.
  const small = new Set<number>();
  for (;;) {
    const [left, sum] = [room - total(parts.map((p, i) => (small.has(i) ? p.least : 0))), total(parts.map((p, i) => (small.has(i) ? 0 : p.size)))];
    const sizes = parts.map((p, i) => (small.has(i) ? p.least : (p.size / sum) * left));
    const more = sizes.findIndex((s, i) => !small.has(i) && s < parts[i].least);
    if (more < 0) return sizes;
    small.add(more);
  }
}

/// Where each place of `tree` is in `box`, with those `gone` left out, and
/// the gaps between them.
export function arranged(tree: Tree, gone: readonly PaneId[], box: Box) {
  const panes: { tabs: PaneId[]; front: PaneId; box: Box }[] = [];
  const gaps: Gap[] = [];
  const lay = (t: Tree, box: Box, path: number[]) => {
    if (isLeaf(t)) {
      const { tabs, front } = showing(t, gone);
      if (front) panes.push({ tabs, front, box });
      return;
    }
    const seen = t.parts.flatMap((p, i) => (leastOf(p, gone, t.way) > 0 ? [i] : []));
    const least = seen.map((i) => leastOf(t.parts[i], gone, t.way));
    const across = t.way === "row";
    const sizes = shared(seen.map((i, n) => ({ size: t.sizes[i], least: least[n], main: hasMain(t.parts[i]) })), (across ? box.width : box.height) - GAP * (seen.length - 1));
    let at = across ? box.x : box.y;
    seen.forEach((i, n) => {
      // On whole pixels, so there are no cracks.
      const from = Math.round(at);
      at += sizes[n];
      const to = n === seen.length - 1 ? (across ? box.x + box.width : box.y + box.height) : Math.round(at);
      at += GAP;
      lay(t.parts[i], across ? { ...box, x: from, width: to - from } : { ...box, y: from, height: to - from }, [...path, i]);
      if (n < seen.length - 1) {
        gaps.push({ path, before: i, after: seen[n + 1], way: t.way, box: across ? { ...box, x: to, width: GAP } : { ...box, y: to, height: GAP }, sizes: t.sizes.map((s, k) => (seen.includes(k) ? sizes[seen.indexOf(k)] : s)), least: t.parts.map((_, k) => (seen.includes(k) ? least[seen.indexOf(k)] : 0)) });
      }
    });
  };
  lay(tree, box, []);
  return { panes, gaps };
}

/// `tree` with the gap moved by `by` px, as far as it goes.
export function dragged(tree: Tree, gap: Gap, by: number): Tree {
  const { sizes, least, before, after } = gap;
  const most = Math.max(0, sizes[after] - least[after]);
  const to = Math.min(most, Math.max(-Math.max(0, sizes[before] - least[before]), by));
  const set = (t: Tree, path: number[]): Tree => {
    if (isLeaf(t)) return t;
    if (path.length) return { ...t, parts: t.parts.map((p, i) => (i === path[0] ? set(p, path.slice(1)) : p)) };
    return { ...t, sizes: sizes.map((s, i) => s + (i === before ? to : i === after ? -to : 0)) };
  };
  return set(tree, gap.path);
}

/// How far to move the gap for the panel beside it to be as it starts.
export function toStart(tree: Tree, gap: Gap): number {
  const at = gap.path.reduce((t, i) => (isLeaf(t) ? t : t.parts[i]), tree) as Split;
  const own = hasMain(at.parts[gap.before]) ? gap.after : gap.before;
  const start = Math.max(...leaves(at.parts[own]).flatMap((l) => l.tabs.map((id) => START[id][axis(gap.way)])));
  return (start - gap.sizes[own]) * (own === gap.before ? 1 : -1);
}

/// Whether what was saved is a tree with every panel in it once.
function isTree(t: unknown): t is Tree {
  const good = (t: unknown): boolean => {
    if (!t || typeof t !== "object") return false;
    if ("tabs" in t) return Array.isArray(t.tabs) && t.tabs.length > 0 && "on" in t && Number.isInteger(t.on);
    if (!("way" in t && "sizes" in t && "parts" in t) || !Array.isArray(t.sizes) || !Array.isArray(t.parts)) return false;
    return (t.way === "row" || t.way === "column") && t.parts.length > 1 && t.sizes.length === t.parts.length && t.sizes.every((s) => Number.isFinite(s) && s > 0) && t.parts.every(good);
  };
  return good(t) && leaves(t as Tree).flatMap((l) => l.tabs).sort().join() === [...IDS].sort().join();
}
function arrangement(v: unknown): Arrangement | null {
  if (!v || typeof v !== "object" || !("tree" in v) || !isTree(v.tree)) return null;
  const hidden = "hidden" in v && Array.isArray(v.hidden) ? v.hidden.filter((id) => IDS.includes(id) && canHide([id])) : [];
  return { tree: v.tree, hidden };
}
function json(raw: string | null): unknown {
  try {
    return JSON.parse(raw ?? "null");
  } catch {
    return null;
  }
}

/// As the panels were before they could be moved.
function before(): Arrangement {
  try {
    const get = (key: string) => localStorage.getItem(key);
    const sizes = (json(get("montague.layout")) ?? {}) as Record<string, number>;
    const tree = standard(Number(sizes.media) || undefined, Number(sizes.side) || undefined, Number(sizes.timeline) || undefined);
    const docks = (json(get("montague.docks")) ?? {}) as Record<string, boolean>;
    const bin = get("montague.bin");
    const now: Arrangement = { tree, hidden: [...(bin === null || bin === "on" ? [] : ["media" as const]), ...(docks.edit === false ? ["inspector" as const, "agent" as const] : [])] };
    return get("montague.side") === "agent" ? { ...revealed(now, "agent"), hidden: now.hidden } : now;
  } catch {
    return LAYOUTS[0];
  }
}
// The same for the same text, so that what depends on it doesn't change.
let known: [string | null, Arrangement] | null = null;
function parse(raw: string | null): Arrangement {
  if (known?.[0] !== raw || !known) known = [raw, arrangement(json(raw)) ?? before()];
  return known[1];
}

/// How the panels are now, the same for every project.
export const useArrangement = () => usePref("montague.panels", parse, JSON.stringify);

export type Saved = Arrangement & { name: string };
let kept: [string | null, Saved[]] = [null, []];
function parseSaved(raw: string | null): Saved[] {
  if (kept[0] !== raw) {
    const all = json(raw);
    kept = [raw, (Array.isArray(all) ? all : []).flatMap((v) => (arrangement(v) && typeof v.name === "string" ? [{ ...arrangement(v)!, name: v.name }] : []))];
  }
  return kept[1];
}
/// The user's own layouts.
export function useSavedLayouts() {
  const [saved, set] = usePref("montague.panels.saved", parseSaved, JSON.stringify);
  const add = useCallback(
    (now: Arrangement) => {
      let n = 1;
      while (saved.some((s) => s.name === `Mine ${n}`)) n++;
      set([...saved, { ...now, name: `Mine ${n}` }]);
    },
    [saved, set],
  );
  const remove = useCallback((name: string) => set(saved.filter((s) => s.name !== name)), [saved, set]);
  return { saved, add, remove };
}
