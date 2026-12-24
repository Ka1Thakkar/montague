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

/// Sound can only fade: across a cut, or to silence.
export const suits = (kind: Transition["kind"], track: Track) => !track.subtitles && (track.kind === "video" || kind === "dissolve" || kind === "dip");

/// A place a transition can go: where a clip starts, or ends with nothing
/// right after it. `at` is in flicks.
export type Join = { clip: number; edge: "start" | "end"; at: number };

export function joins(track: Track): Join[] {
  return track.clips.flatMap((clip, i) => {
    const start: Join = { clip: clip.id, edge: "start", at: clip.start };
    return track.clips[i + 1]?.start === endOf(clip) ? [start] : [start, { clip: clip.id, edge: "end", at: endOf(clip) }];
  });
}

/// The join nearest `at`, flicks: one of the `selected` clips' when some
/// are, and otherwise any picture's, the lowest track's when several are as
/// near.
export function nearestJoin(tracks: Track[], at: number, selected: Set<number>): Join | null {
  const open = tracks.filter((t) => !t.locked);
  const chosen = open.flatMap((t) => (t.clips.some((c) => selected.has(c.id)) ? endsOf(t, selected) : []));
  const all = chosen.length ? chosen : open.filter((t) => t.kind === "video").flatMap(joins).reverse();
  return all.reduce<Join | null>((best, j) => (best && Math.abs(best.at - at) <= Math.abs(j.at - at) ? best : j), null);
}

/// Both ends of the selected clips; the end of one is the start of the next
/// when that follows right on.
function endsOf(track: Track, selected: Set<number>): Join[] {
  const all = joins(track);
  return track.clips.filter((c) => selected.has(c.id)).flatMap((c) => all.filter((j) => j.at === c.start || j.at === endOf(c)));
}

/// The clips that follow right on from another: the selected ones among
/// them, or every one on the lowest unlocked picture track.
export function joined(tracks: Track[], selected: Set<number>): number[] {
  const open = tracks.filter((t) => !t.locked);
  const follows = (t: Track) => t.clips.filter((c, i) => i > 0 && endOf(t.clips[i - 1]) === c.start);
  if (selected.size) return open.flatMap(follows).filter((c) => selected.has(c.id)).map((c) => c.id);
  const main = open.filter((t) => t.kind === "video" && t.clips.length).pop();
  return main ? follows(main).map((c) => c.id) : [];
}
