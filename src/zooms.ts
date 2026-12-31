// Zooming in on parts of a clip's picture, and the background it is set on
// (see zoom.rs).

import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FLICKS_PER_SECOND, isDrawn, playedAt, shownAt, sourceOut, speedOf, type Clip, type Cursor, type Edit, type Ground, type Mount, type Project, type Track, type Zoom } from "./project";

/// How much a zoom can enlarge, and what a new one does.
export const LEAST = 1.1;
export const MOST = 5;
export const USUAL = 2;
/// How long a new zoom is, and the least there has to be room for, seconds of
/// the media.
const LENGTH = 3;
const LEAST_ROOM = 1;
/// The shortest one can be dragged to, seconds of the media.
export const SHORTEST = 0.4;

/// A click in a recording: seconds into it, and where, from 0 to 1.
export type Click = { t: number; x: number; y: number };
/// Those of the project's recordings, by their media. Other files aren't there.
export type Clicks = Map<number, Click[]>;
/// The recordings the pointer was left out of, by their media: it is drawn
/// over them.
export type Pointed = Set<number>;
/// The zoom picked on the timeline: which of a clip's.
export type PickedZoom = { clip: number; index: number };

/// What a clip on a new background starts with. Mirrors `Mount::default`.
export const GROUNDS = [
  ["Dusk", "#40304f", "#b4623f"],
  ["Sea", "#17384a", "#4e8f86"],
  ["Slate", "#2b2f36", "#565d68"],
] as const;
const [[, from, to]] = GROUNDS;
export const MOUNT: Mount = { ground: { kind: "blend", from, to }, space: 0.06, corners: 0.025, shadow: 0.5 };
/// How the pointer is drawn. Mirrors `Cursor::default` in cursor.rs.
export const CURSOR: Cursor = { shown: true, size: 1.6, smooth: 0.5, clicks: true, hides: false };
export const sameGround = (a: Ground, b: Ground) => a.kind === b.kind && (a.kind !== "blend" || b.kind !== "blend" || (a.from === b.from && a.to === b.to)) && (a.kind !== "picture" || b.kind !== "picture" || a.media === b.media);

/// Whether a clip can be zoomed in on and set on a background.
export const canMount = (project: Project, clip: Clip) => !isDrawn(clip) && !!project.media[String(clip.media)]?.hasVideo;

export const zoomsOf = (clip: Clip) => clip.zooms ?? [];

/// The clips with pictures from files, on the video tracks that show, the top
/// track first.
export const zoomable = (project: Project): { clip: Clip; track: Track }[] =>
  project.tracks.filter((t) => t.kind === "video" && !t.hidden && !t.subtitles).flatMap((track) => track.clips.filter((c) => canMount(project, c)).map((clip) => ({ clip, track })));

/// The clips cut from the same stretch of footage as `clip`, itself among
/// them: their zooms are changed together, so one across a cut stays one.
export function family(project: Project, clip: Clip): number[] {
  const zooms = JSON.stringify(zoomsOf(clip));
  const track = project.tracks.find((t) => t.clips.some((c) => c.id === clip.id));
  return (track?.clips ?? []).filter((c) => c.media === clip.media && canMount(project, c) && JSON.stringify(zoomsOf(c)) === zooms).map((c) => c.id);
}

export const swapped = (zooms: Zoom[], index: number, zoom: Zoom) => zooms.map((z, i) => (i === index ? zoom : z));

export const setZooms = (project: Project, clip: Clip, zooms: Zoom[]): Edit & { clips: number[] } => ({ kind: "setZooms", clips: family(project, clip), zooms });

/// Whether `clip` is zoomed in on at timeline second `at`.
export const zoomedAt = (clip: Clip, at: number, fps: number) => {
  const media = playedAt(clip, at, fps);
  return zoomsOf(clip).some((z) => z.from < media && media < z.to);
};
/// How large its background leaves a clip's picture.
export const spaced = (mount: Mount | undefined) => 1 - 2 * (mount?.space ?? 0);

/// The zoom that is picked, if it is still there.
export function pickedZoom(project: Project | undefined, picked: PickedZoom | null) {
  if (!project || !picked) return null;
  const clip = project.tracks.flatMap((t) => (t.locked ? [] : t.clips)).find((c) => c.id === picked.clip);
  const zoom = clip && zoomsOf(clip)[picked.index];
  return zoom ? { clip, zoom, index: picked.index } : null;
}

/// When `clip` shows media time `from` to `to`, seconds of the timeline; null
/// when it doesn't.
export function shownFrom(clip: Clip, from: number, to: number): [number, number] | null {
  // Holding a frame, there is no telling when.
  if (speedOf(clip) === 0) return null;
  const [a, b] = [Math.max(from, clip.sourceIn), Math.min(to, sourceOut(clip))];
  if (a >= b) return null;
  const ends = [shownAt(clip, a), shownAt(clip, b)].map((t) => t / FLICKS_PER_SECOND);
  return [Math.min(...ends), Math.max(...ends)];
}

/// How far the zoom at `index` can go before it meets another, or the media's
/// end, in flicks.
export function roomFor(project: Project, clip: Clip, index: number): [number, number] {
  const zooms = zoomsOf(clip);
  const media = project.media[String(clip.media)];
  return [zooms[index - 1]?.to ?? 0, zooms[index + 1]?.from ?? (media?.still ? Infinity : (media?.duration ?? Infinity))];
}

/// `clip`'s zooms with a new one at timeline second `at`, and which that is;
/// null where there is no room for it.
export function withNew(project: Project, clip: Clip, at: number, fps: number, clicks: Click[] | undefined): { zooms: Zoom[]; index: number } | null {
  const zooms = zoomsOf(clip);
  const media = playedAt(clip, at, fps);
  if (zooms.some((z) => z.from <= media && media < z.to)) return null;
  const index = zooms.filter((z) => z.to <= media).length;
  const file = project.media[String(clip.media)];
  const [least, most] = [zooms[index - 1]?.to ?? 0, zooms[index]?.from ?? (file.still ? Infinity : file.duration)];
  if (most - least < LEAST_ROOM * FLICKS_PER_SECOND) return null;
  const length = LENGTH * FLICKS_PER_SECOND;
  const from = Math.round(Math.max(least, Math.min(media - length / 2, most - length)));
  const to = Math.round(Math.min(most, from + length));
  const near = clicks?.reduce<Click | null>((best, c) => (best && Math.abs(best.t * FLICKS_PER_SECOND - media) <= Math.abs(c.t * FLICKS_PER_SECOND - media) ? best : c), null);
  const inside = (v: number) => Math.min(1, Math.max(0, v));
  const made: Zoom = { from, to, by: USUAL, x: inside(near?.x ?? 0.5), y: inside(near?.y ?? 0.5), follow: clicks !== undefined };
  return { zooms: [...zooms.slice(0, index), made, ...zooms.slice(index)], index };
}

type Known = { clicks: Click[]; drawn: boolean };

/// Where the project's recordings are clicked, and which are without the
/// pointer.
export function useRecordings(project: Project | undefined): { clicks: Clicks; pointed: Pointed } {
  const [known, setKnown] = useState<Record<string, Known | null>>({});
  const files = useMemo(() => {
    if (!project) return [];
    const used = new Set(project.tracks.filter((t) => t.kind === "video").flatMap((t) => t.clips.map((c) => c.media)));
    return [...used].map((id) => project.media[String(id)]).filter((m) => m?.hasVideo && !m.still);
  }, [project]);
  const key = files.map((m) => `${m.id} ${m.path}`).join("\n");
  useEffect(() => {
    let current = true;
    for (const m of files) {
      const name = `${m.id} ${m.path}`;
      if (name in known) continue;
      invoke<Known | null>("screen_clicks", { media: m.id }).then(
        (found) => current && setKnown((k) => ({ ...k, [name]: found ?? null })),
        () => {},
      );
    }
    return () => void (current = false);
  }, [key]);
  return useMemo(() => {
    const found = files.flatMap((m) => {
      const what = known[`${m.id} ${m.path}`];
      return what ? [[m.id, what] as const] : [];
    });
    return { clicks: new Map(found.map(([id, what]) => [id, what.clicks])), pointed: new Set(found.filter(([, what]) => what.drawn).map(([id]) => id)) };
  }, [key, known]);
}
