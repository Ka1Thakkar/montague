// What an agent's proposals would do to the timeline, worked out by
// comparing the project with a preview of it with them applied.

import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { duration, FLICKS_PER_SECOND, secs, type Changeset, type Clip, type Project } from "./project";

/// A stretch of a track (timeline seconds) that only one side has.
export type Span = { track: number; start: number; end: number };

/// The proposals to show on the timeline: one of a changeset's, or all.
export type Focus = { changeset: number; proposal: number | null };

/// Asks the main window to show proposals; the agent panel may be in a
/// window of its own.
export const SHOW_PROPOSAL = "review://show";
export const showProposal = (focus: Focus) => emit(SHOW_PROPOSAL, focus);

/// Whether two clips show the same thing: the same media, or for titles,
/// which have none, the same title. A split gives the later part an id of
/// its own, starting further into the same words.
function sameSource(a: Clip, b: Clip): boolean {
  if (!a.title || !b.title) return a.media === b.media;
  return a.id === b.id || (a.sourceIn !== b.sourceIn && JSON.stringify(a.title) === JSON.stringify(b.title));
}

/// The parts of `a`'s clips whose media `b` doesn't have on the same track.
export function onlyIn(a: Project, b: Project): Span[] {
  const out: Span[] = [];
  for (const track of a.tracks) {
    const others = b.tracks.find((t) => t.id === track.id)?.clips ?? [];
    for (const clip of track.clips) {
      const end = clip.sourceIn + clip.duration;
      const add = (from: number, to: number) => {
        const at = (t: number) => secs(clip.start + t - clip.sourceIn);
        const last = out[out.length - 1];
        // Stretches that touch read as one.
        if (last && last.track === track.id && Math.abs(last.end - at(from)) < 1e-6) last.end = at(to);
        else out.push({ track: track.id, start: at(from), end: at(to) });
      };
      let from = clip.sourceIn;
      const shared = others
        .filter((c) => sameSource(c, clip) && c.sourceIn < end && c.sourceIn + c.duration > clip.sourceIn)
        .sort((x, y) => x.sourceIn - y.sourceIn);
      for (const c of shared) {
        if (c.sourceIn > from) add(from, c.sourceIn);
        from = Math.max(from, c.sourceIn + c.duration);
      }
      if (from < end) add(from, end);
    }
  }
  return out;
}

export type Review = {
  changeset: Changeset;
  focus: Focus;
  /// The user asked to see these, rather than them having just arrived.
  asked: boolean;
  /// The project with the shown proposals applied.
  after: Project;
  removed: Span[];
  added: Span[];
  /// Clips differ in some way the stretches don't show, such as a move.
  rearranged: boolean;
  /// Clips whose picture, words, volume or transitions change.
  adjusted: number;
  /// How long the timeline is now, and would be, seconds.
  lengths: [number, number];
  /// The proposal needs earlier ones, so those are shown with it.
  withEarlier: boolean;
};

const layout = (p: Project) => JSON.stringify(p.tracks.map((t) => [t.id, t.clips.map((c) => [c.title ? c.id : c.media, c.start, c.sourceIn, c.duration, c.sound])]));

/// How many clips in both look or sound different.
function adjustments(a: Project, b: Project) {
  const looks = (p: Project) => new Map(p.tracks.flatMap((t) => t.clips.map((c) => [c.id, JSON.stringify([c.placement, c.level, c.title, c.enter, c.exit])])));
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
  const moment = clip.sourceIn + at - clip.start;
  const same = clipsOf(to).filter((c) => sameSource(c, clip));
  const last = playing.length ? 0 : 1;
  const holds = same.filter((c) => c.sourceIn <= moment && moment < c.sourceIn + c.duration + last).map((c) => c.start + moment - c.sourceIn);
  if (holds.length) return secs(holds.reduce((best, x) => (Math.abs(x - at) < Math.abs(best - at) ? x : best)));
  const later = same.filter((c) => c.sourceIn > moment).sort((a, b) => a.sourceIn - b.sourceIn)[0];
  return later ? secs(later.start) : fallback;
}

/// The proposals being shown on the timeline, or null when none are.
/// Waiting changesets show themselves unless the user hides them.
export function useReview(session: number | null, project: Project | undefined, changesets: Changeset[]) {
  const [picked, setPicked] = useState<Focus | null>(null);
  const [hidden, setHidden] = useState<Set<number>>(new Set());
  const [review, setReview] = useState<Review | null>(null);
  // Changeset ids are only unique within a session.
  useEffect(() => {
    setPicked(null);
    setHidden(new Set());
  }, [session]);

  const waiting = changesets.filter((c) => c.proposals.length > 0);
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
      const [removed, added] = [onlyIn(project, after), onlyIn(after, project)];
      const rearranged = !removed.length && !added.length && layout(project) !== layout(after);
      const lengths: [number, number] = [duration(project), duration(after)];
      const adjusted = adjustments(project, after);
      setReview({ changeset, focus: { changeset: changeset.id, proposal }, asked, after, removed, added, rearranged, adjusted, lengths, withEarlier });
    };
    // A proposal that no longer fits has nothing to show; the panel says why.
    load().catch(() => alive && setReview(null));
    return () => {
      alive = false;
    };
  }, [project, changeset, proposal, asked]);

  const show = useCallback((focus: Focus) => {
    setHidden((h) => new Set([...h].filter((id) => id !== focus.changeset)));
    setPicked(focus);
  }, []);
  const hide = useCallback((id: number) => setHidden((h) => new Set(h).add(id)), []);
  return { review, show, hide };
}
