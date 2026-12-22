// What an agent's proposals would do to the timeline, worked out by
// comparing the project with a preview of it with them applied.

import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { secs, type Changeset, type Project } from "./project";

/// A stretch of a track (timeline seconds) that only one side has.
export type Span = { track: number; start: number; end: number };

/// The proposals to show on the timeline: one of a changeset's, or all.
export type Focus = { changeset: number; proposal: number | null };

/// Asks the main window to show proposals; the agent panel may be in a
/// window of its own.
export const SHOW_PROPOSAL = "review://show";
export const showProposal = (focus: Focus) => emit(SHOW_PROPOSAL, focus);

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
        .filter((c) => c.media === clip.media && c.sourceIn < end && c.sourceIn + c.duration > clip.sourceIn)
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
  /// The project with the shown proposals applied.
  after: Project;
  removed: Span[];
  added: Span[];
  /// Clips differ in some way the stretches don't show, such as a move.
  rearranged: boolean;
  /// The proposal needs earlier ones, so those are shown with it.
  withEarlier: boolean;
};

const layout = (p: Project) => JSON.stringify(p.tracks.map((t) => [t.id, t.clips.map((c) => [c.media, c.start, c.sourceIn, c.duration, c.sound])]));

/// The proposals being shown on the timeline, or null when none are.
/// Waiting changesets show themselves unless the user hides them.
export function useReview(project: Project | undefined, changesets: Changeset[]) {
  const [picked, setPicked] = useState<Focus | null>(null);
  const [hidden, setHidden] = useState<Set<number>>(new Set());
  const [review, setReview] = useState<Review | null>(null);

  const waiting = changesets.filter((c) => c.proposals.length > 0);
  const changeset =
    waiting.find((c) => c.id === picked?.changeset && !hidden.has(c.id)) ?? waiting.filter((c) => !hidden.has(c.id)).pop() ?? null;
  const proposal = changeset?.proposals.find((p) => changeset.id === picked?.changeset && p.id === picked.proposal)?.id ?? null;

  useEffect(() => {
    if (!project || !changeset) return setReview(null);
    let alive = true;
    const preview = (only: number[] | null) => invoke<Project>("changeset_preview", { id: changeset.id, only });
    const load = async () => {
      let withEarlier = false;
      let after: Project;
      if (proposal === null) after = await preview(null);
      else {
        try {
          after = await preview([proposal]);
        } catch {
          // It builds on an earlier proposal's clips.
          const ids = changeset.proposals.map((p) => p.id);
          after = await preview(ids.slice(0, ids.indexOf(proposal) + 1));
          withEarlier = true;
        }
      }
      if (!alive) return;
      const [removed, added] = [onlyIn(project, after), onlyIn(after, project)];
      const rearranged = !removed.length && !added.length && layout(project) !== layout(after);
      setReview({ changeset, focus: { changeset: changeset.id, proposal }, after, removed, added, rearranged, withEarlier });
    };
    // A proposal that no longer fits has nothing to show; the panel says why.
    load().catch(() => alive && setReview(null));
    return () => {
      alive = false;
    };
  }, [project, changeset, proposal]);

  const show = useCallback((focus: Focus) => {
    setHidden((h) => new Set([...h].filter((id) => id !== focus.changeset)));
    setPicked(focus);
  }, []);
  const hide = useCallback((id: number) => setHidden((h) => new Set(h).add(id)), []);
  return { review, show, hide };
}
