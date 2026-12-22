// Transitions as the timeline shows them. Mirrors transition.rs.

import type { Clip, Track, Transition } from "./project";

/// A clip coming on or going off, in flicks. One between two clips that meet
/// is the second's, reaching as far into each.
export type Passage = { clip: Clip; edge: "start" | "end"; transition: Transition; from: number; to: number; across: boolean };

const endOf = (c: Clip) => c.start + c.duration;
const half = (c: Clip) => Math.floor(c.duration / 2);

/// Every transition on `track`, in order. None takes more than half a clip.
export function passages(track: Track): Passage[] {
  return track.clips.flatMap((clip, i) => {
    const out: Passage[] = [];
    const [before, after] = [track.clips[i - 1], track.clips[i + 1]];
    if (clip.enter) {
      const across = before !== undefined && endOf(before) === clip.start;
      const reach = across ? Math.min(Math.floor(clip.enter.length / 2), half(before), half(clip)) : Math.min(clip.enter.length, half(clip));
      out.push({ clip, edge: "start", transition: clip.enter, from: across ? clip.start - reach : clip.start, to: clip.start + reach, across });
    }
    if (clip.exit && !(after?.enter && after.start === endOf(clip))) {
      out.push({ clip, edge: "end", transition: clip.exit, from: endOf(clip) - Math.min(clip.exit.length, half(clip)), to: endOf(clip), across: false });
    }
    return out;
  });
}

/// The transition at an end of a clip: at its end, the next clip's when that
/// follows right on and has one.
export function transitionAt(track: Track, clip: Clip, edge: "start" | "end"): Transition | undefined {
  if (edge === "start") return clip.enter;
  const next = track.clips[track.clips.findIndex((c) => c.id === clip.id) + 1];
  return (next?.start === endOf(clip) ? next.enter : undefined) ?? clip.exit;
}
