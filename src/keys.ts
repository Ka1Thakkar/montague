// Keyframes: what of a clip changes as it plays (see keys.rs).

import { AS_SHOT, FLICKS_PER_SECOND, type Clip } from "./project";

const PICTURE = ["x", "y", "scale", "rotation", "opacity", "cropLeft", "cropTop", "cropRight", "cropBottom"] as const;
const COLOUR = ["exposure", "contrast", "highlights", "shadows", "temperature", "tint", "saturation"] as const;
export type Prop = (typeof PICTURE)[number] | (typeof COLOUR)[number] | "gain";
export type Ease = "smooth" | "linear" | "in" | "out" | "hold";
/// `at` is in flicks from the clip's start, and can be outside the clip.
export type Key = { at: number; value: number; ease: Ease };
export type Keys = Partial<Record<Prop, Key[]>>;
export const PICTURE_PROPS: readonly Prop[] = PICTURE;
export const COLOUR_PROPS: readonly Prop[] = COLOUR;

export const EASES: [Ease, string][] = [
  ["smooth", "Smooth"],
  ["linear", "Even"],
  ["in", "Ease in"],
  ["out", "Ease out"],
  ["hold", "Hold, then jump"],
];

const eased = (ease: Ease, t: number) => (ease === "smooth" ? t * t * (3 - 2 * t) : ease === "in" ? t * t : ease === "out" ? t * (2 - t) : ease === "hold" ? 0 : t);

/// What `keys` say `at` flicks into the clip. Mirrors `Keys::value`.
export function valueAt(keys: Key[], at: number) {
  const next = keys.findIndex((k) => k.at > at);
  if (next === 0) return keys[0].value;
  const from = keys[next === -1 ? keys.length - 1 : next - 1];
  if (next === -1) return from.value;
  const to = keys[next];
  return from.value + (to.value - from.value) * eased(from.ease, (at - from.at) / (to.at - from.at));
}

/// How far into `clip` timeline second `time` is, flicks; at the nearest end
/// when it's outside, as edits then go there.
export const into = (clip: Clip, time: number, fps: number) =>
  Math.max(0, Math.min(Math.round(time * fps) * (FLICKS_PER_SECOND / fps) - clip.start, clip.duration - FLICKS_PER_SECOND / fps));

/// The clip as its keyframes have it at timeline second `time`. Turns aren't
/// brought back to under half of one, so a slider shows them all.
export function posed(clip: Clip, time: number, fps: number): Clip {
  if (!clip.keys) return clip;
  const at = into(clip, time, fps);
  const now = (prop: Prop, own: number) => (clip.keys![prop] ? valueAt(clip.keys![prop]!, at) : own);
  const { placement: p, level } = clip;
  const { crop } = p;
  const g = clip.grade ?? AS_SHOT;
  return {
    ...clip,
    placement: {
      ...p,
      x: now("x", p.x),
      y: now("y", p.y),
      scale: now("scale", p.scale),
      rotation: now("rotation", p.rotation),
      opacity: now("opacity", p.opacity),
      crop: { left: now("cropLeft", crop.left), top: now("cropTop", crop.top), right: now("cropRight", crop.right), bottom: now("cropBottom", crop.bottom) },
    },
    grade: animated(clip, COLOUR) ? { ...g, ...Object.fromEntries(COLOUR.map((c) => [c, now(c, g[c])])) } : clip.grade,
    level: { ...level, gain: now("gain", level.gain) },
  };
}

export const animated = (clip: Clip, props: readonly Prop[]) => props.some((p) => clip.keys?.[p]);

/// A keyframe nearer than this counts as being at a time, flicks. Mirrors
/// `near` in session.rs.
export const slack = (fps: number) => FLICKS_PER_SECOND / fps / 2 + 1;
const near = (at: number, time: number, fps: number) => Math.abs(at - time) < slack(fps);

/// Whether any of `props` have keyframes, and one at `at` flicks into the clip.
export type Keyed = "none" | "some" | "here";
export function keyed(clip: Clip, props: readonly Prop[], at: number, fps: number): Keyed {
  const has = props.filter((p) => clip.keys?.[p]);
  return !has.length ? "none" : has.some((p) => clip.keys![p]!.some((k) => near(k.at, at, fps))) ? "here" : "some";
}

/// When the clip has keyframes, each time once, flicks from its start: those
/// it shows.
export function keyTimes(clip: Clip): number[] {
  const all = Object.values(clip.keys ?? {}).flatMap((keys) => keys.map((k) => k.at));
  return [...new Set(all)].filter((at) => at >= 0 && at < clip.duration).sort((a, b) => a - b);
}

/// How the keyframes at `at` go on, or null with none there.
export function easeAt(clip: Clip, at: number, fps: number): Ease | null {
  for (const keys of Object.values(clip.keys ?? {})) for (const k of keys) if (near(k.at, at, fps)) return k.ease;
  return null;
}
