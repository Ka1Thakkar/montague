// What an agent's proposals would do to the timeline, worked out by
// comparing the project with a preview of it with them applied.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useShared } from "./shared";
import { canMake, duration, isDrawn, FLICKS_PER_SECOND, secs, shownAt, sourceOut, speedOf, type Changeset, type Clip, type Project } from "./project";

/// A stretch of a track (timeline seconds) that only one side has.
export type Span = { track: number; start: number; end: number };

/// The proposals to show on the timeline: one of a changeset's, or all.
export type Focus = { changeset: number; proposal: number | null };

/// Asks the main window to show proposals; the agent panel may be in a
/// window of its own.
export const SHOW_PROPOSAL = "review://show";
export const showProposal = (focus: Focus) => emit(SHOW_PROPOSAL, focus);

/// Whether two clips show the same thing: the same media, or for titles
/// and cards, which have none, the same words. A split gives the later part an id of
/// its own, starting further into the same words.
function sameSource(a: Clip, b: Clip): boolean {
  const held = (c: Clip) => speedOf(c) === 0;
  if (held(a) || held(b)) return held(a) && held(b) && a.media === b.media && a.sourceIn === b.sourceIn;
  if (!isDrawn(a) || !isDrawn(b)) return a.media === b.media;
  return a.id === b.id || (a.sourceIn !== b.sourceIn && JSON.stringify([a.title, a.card, a.scene]) === JSON.stringify([b.title, b.card, b.scene]));
}

/// The part of its media a clip plays. A freeze frame plays none, so all of
/// it counts.
const played = (c: Clip): [number, number] => (speedOf(c) === 0 ? [0, c.duration] : [c.sourceIn, sourceOut(c)]);

/// The parts of `a`'s clips whose media `b` doesn't have on the same track.
export function onlyIn(a: Project, b: Project): Span[] {
  const out: Span[] = [];
  for (const track of a.tracks) {
    const others = b.tracks.find((t) => t.id === track.id)?.clips ?? [];
    for (const clip of track.clips) {
      const [start, end] = played(clip);
      const add = (from: number, to: number) => {
        const at = (t: number) => secs(speedOf(clip) === 0 ? clip.start + t : shownAt(clip, t));
        const [first, until] = [at(from), at(to)].sort((x, y) => x - y);
        const last = out[out.length - 1];
        // Stretches that touch read as one.
        if (last && last.track === track.id && Math.abs(last.end - first) < 1e-6) last.end = until;
        else out.push({ track: track.id, start: first, end: until });
      };
      let from = start;
      const shared = others
        .filter((c) => sameSource(c, clip))
        .map(played)
        .filter(([a, b]) => a < end && b > start)
        .sort((x, y) => x[0] - y[0]);
      // Speeds can round to a hair apart.
      const hair = 4;
      for (const [a, b] of shared) {
        if (a > from + hair) add(from, a);
        from = Math.max(from, b);
      }
      if (from + hair < end) add(from, end);
    }
  }
  return out;
}

export type Review = {
  changeset: Changeset;
  /// The timeline it is shown on.
  on: number | null;
  focus: Focus;
  /// The user asked to see these, rather than them having just arrived.
  asked: boolean;
  /// They make a new short, which is shown by itself: there is no timeline as
  /// it is to compare it with.
  makes: boolean;
  /// The project with the shown proposals applied.
  after: Project;
  removed: Span[];
  added: Span[];
  /// Clips differ in some way the stretches don't show, such as a move.
  rearranged: boolean;
  /// Clips whose picture, colours, words, volume or transitions change.
  adjusted: number;
  /// How long the timeline is now, and would be, seconds.
  lengths: [number, number];
  /// The proposal needs earlier ones, so those are shown with it.
  withEarlier: boolean;
};

const layout = (p: Project) => JSON.stringify(p.tracks.map((t) => [t.id, t.clips.map((c) => [isDrawn(c) ? c.id : c.media, c.start, c.sourceIn, c.duration, c.speed, c.sound])]));

/// How many clips in both look or sound different.
function adjustments(a: Project, b: Project) {
  const looks = (p: Project) => new Map(p.tracks.flatMap((t) => t.clips.map((c) => [c.id, JSON.stringify([c.placement, c.grade, c.level, c.title, c.card, c.scene, c.enter, c.exit, c.keys])])));
  const after = looks(b);
  return [...looks(a)].filter(([id, look]) => after.has(id) && after.get(id) !== look).length;
}

/// Where the moment at timeline time `t` of `from` is in `to`, so switching
/// between them stays on the same words. When it was cut, where the talk
/// picks up after it.
export function sameMoment(from: Project, to: Project, t: number): number {
  const at = Math.round(t * FLICKS_PER_SECOND);
  const clipsOf = (p: Project) => p.tracks.flatMap((track) => track.clips);
  // The clip playing then, or at the end of one, that one.
  const playing = clipsOf(from).filter((c) => c.start <= at && at < c.start + c.duration);
  const under = playing.length ? playing : clipsOf(from).filter((c) => c.start + c.duration === at);
  const clip = under.find((c) => c.sound) ?? under[0];
  const fallback = Math.min(t, duration(to));
  if (!clip) return fallback;
  const into = (at - clip.start) * Math.abs(speedOf(clip));
  const moment = speedOf(clip) < 0 ? sourceOut(clip) - into : clip.sourceIn + into;
  const same = clipsOf(to).filter((c) => sameSource(c, clip));
  // A freeze frame is one moment for as long as it lasts.
  const held = speedOf(clip) === 0 ? same.map((c) => c.start + Math.min(at - clip.start, c.duration)) : [];
  const last = playing.length ? 0 : 1;
  const holds = held.length ? held : same.filter((c) => c.sourceIn <= moment && moment < sourceOut(c) + last).map((c) => shownAt(c, moment));
  if (holds.length) return secs(holds.reduce((best, x) => (Math.abs(x - at) < Math.abs(best - at) ? x : best)));
  const later = same.filter((c) => c.sourceIn > moment).sort((a, b) => a.sourceIn - b.sourceIn)[0];
  return later ? secs(later.start) : fallback;
}

/// The proposals being shown on the timeline, or null when none are.
/// Runs `reset` in the main window when another project takes the place of
/// one that was open.
export function useNewSession(session: number | null, reset: () => void) {
  const last = useRef(session);
  useLayoutEffect(() => {
    const before = last.current;
    last.current = session;
    if (before !== null && before !== session && getCurrentWindow().label === "main") reset();
  });
}

/// Waiting changesets show themselves unless the user hides them.
export function useReview(session: number | null, project: Project | undefined, changesets: Changeset[]) {
  const [picked, setPicked] = useShared<Focus | null>("review.focus", null);
  const [hidden, setHidden] = useShared<Set<number>>("review.hidden", () => new Set());
  const [review, setReview] = useState<Review | null>(null);
  // Changeset ids are only unique within a session.
  useNewSession(session, () => {
    setPicked(null);
    setHidden(new Set());
  });

  // Only those for the open timeline are drawn over it. A new short takes its
  // place, so only when asked for.
  const on = project?.on ?? null;
  const waiting = changesets.filter((c) => c.proposals.length > 0 && (c.makes ? c.id === picked?.changeset && canMake(c) : c.on === on));
  const changeset =
    waiting.find((c) => c.id === picked?.changeset && !hidden.has(c.id)) ?? waiting.filter((c) => !hidden.has(c.id)).pop() ?? null;
  const proposal = changeset?.proposals.find((p) => changeset.id === picked?.changeset && p.id === picked.proposal)?.id ?? null;

  const asked = changeset !== null && changeset.id === picked?.changeset;
  useEffect(() => {
    if (!project || !changeset) return setReview(null);
    let alive = true;
    const load = async () => {
      const { project: after, withEarlier } = await invoke<{ project: Project; withEarlier: boolean }>("changeset_preview", { id: changeset.id, proposal });
      if (!alive) return;
      const focus = { changeset: changeset.id, proposal };
      if (changeset.makes) {
        const length = duration(after);
        return setReview({ changeset, on, focus, asked, makes: true, after, removed: [], added: [], rearranged: false, adjusted: 0, lengths: [length, length], withEarlier });
      }
      const [removed, added] = [onlyIn(project, after), onlyIn(after, project)];
      const rearranged = !removed.length && !added.length && layout(project) !== layout(after);
      const lengths: [number, number] = [duration(project), duration(after)];
      const adjusted = adjustments(project, after);
      setReview({ changeset, on, focus, asked, makes: false, after, removed, added, rearranged, adjusted, lengths, withEarlier });
    };
    // A proposal that no longer fits has nothing to show; the panel says why.
    load().catch(() => alive && setReview(null));
    return () => {
      alive = false;
    };
  }, [project, on, changeset, proposal, asked]);

  const show = useCallback((focus: Focus) => {
    setHidden((h) => new Set([...h].filter((id) => id !== focus.changeset)));
    setPicked(focus);
  }, [setHidden, setPicked]);
  const hide = useCallback((id: number) => setHidden((h) => new Set(h).add(id)), [setHidden]);
  // One made for the timeline that was open until now isn't drawn over this.
  return { review: review?.on === on ? review : null, show, hide };
}
