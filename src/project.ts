// The project as the backend sends it (see src-tauri/src/project). Times are
// integer flicks; the UI converts to seconds only for display and input.

import { invoke } from "@tauri-apps/api/core";
import type { Ease, Keys, Prop } from "./keys";

export const FLICKS_PER_SECOND = 705_600_000;

export type Rate = { num: number; den: number };
export type Settings = { width: number; height: number; rate: Rate; sampleRate: number; chosen: boolean };
export type Media = {
  id: number;
  path: string;
  duration: number;
  hasVideo: boolean;
  hasAudio: boolean;
  /// A picture that doesn't move; clips of it can be any length.
  still: boolean;
  /// Width over height as displayed, when known.
  aspect: number | null;
};
export type Clip = {
  id: number;
  /// 0 for a title or a card, which have no media.
  media: number;
  start: number;
  sourceIn: number;
  duration: number;
  /// Thousandths of normal speed: negative is backwards and 0 a freeze
  /// frame. Left out at normal speed.
  speed?: number;
  sound: boolean;
  level: Level;
  placement: Placement;
  /// Left out when it is as shot.
  grade?: Grade;
  /// Its subject is cut out of what is behind it, when it holds still. The
  /// outline is a part of the picture's height.
  cutOut?: { outline: number; color: string };
  /// Where it moves in on its picture, in order; left out when it doesn't.
  zooms?: Zoom[];
  /// The background its picture is set on.
  mount?: Mount;
  /// How the pointer is drawn over a recording; left out when it is as usual.
  cursor?: Cursor;
  title?: Title;
  card?: Card;
  scene?: Scene;
  /// How it comes on, from the clip before it when they meet, and goes off.
  enter?: Transition;
  exit?: Transition;
  /// What of it changes as it plays.
  keys?: Keys;
  /// The speech a subtitle puts in words.
  spoken?: Spoken;
  /// The script's cue it was made for.
  cue?: CueKey;
};
/// One move in on a picture and back out, `by` times larger (see zoom.rs).
/// The times are the media's own, in flicks. It is on a place in the picture,
/// from 0 to 1 across and down, or goes with the pointer.
export type Zoom = { from: number; to: number; by: number; x: number; y: number; follow: boolean };
/// What a picture is set on: nothing, two colours, or a still image.
export type Ground = { kind: "none" } | { kind: "blend"; from: string; to: string } | { kind: "picture"; media: number };
/// The free space around it as a part of the frame, how round its corners are
/// as a part of its height, and how dark its shadow is.
export type Mount = { ground: Ground; space: number; corners: number; shadow: number };
export type MountChange = Partial<Mount>;
/// The pointer over a recording that is without it: how many times its real
/// size, how smoothly it moves from 0 to 1, whether its clicks show, and
/// whether it goes while it rests (see cursor.rs).
export type Cursor = { shown: boolean; size: number; smooth: number; clicks: boolean; hides: boolean };
/// See subtitles.rs: parts of media in their own time, in flicks.
export type Stretch = { media: number; from: number; to: number };
/// `words` are the media, when in it, and the word as it was heard.
export type Spoken = { parts: Stretch[]; fixed?: boolean; timed?: boolean; words?: [number, number, string][] };
/// See transition.rs. `length` is in flicks.
export type Transition = { kind: "dissolve" | "dip" | "wipe" | "push"; length: number; direction: "left" | "right" | "up" | "down"; color: string };
export type Align = "left" | "center" | "right";
/// What a title says and how it looks (see title.rs). Sizes are parts of the
/// frame, and colours `#rrggbb` or `#rrggbbaa`.
export type Title = {
  text: string;
  detail: string;
  font: string;
  size: number;
  weight: number;
  italic: boolean;
  color: string;
  align: Align;
  lineHeight: number;
  width: number;
  background: string;
  fill: boolean;
  outline: string;
  outlineWidth: number;
  shadow: number;
};
export type TitleChange = Partial<Title>;
/// A graphic from a template, which comes on and goes off by itself (see
/// card.rs).
export type Template = "text" | "name" | "link" | "callout" | "quote" | "list" | "photo";
export type Motion = "calm" | "snappy" | "none";
/// `picture` is a photo card's still image, by its media id. In a change, 0
/// takes it off.
export type Card = { template: Template; text: string; detail: string; motion: Motion; picture?: number; look?: CardLook; beats?: (Beat | null)[] };
/// A moment in a file, in flicks, that a word or a point comes on at (see
/// beats.rs). None at all has them follow each other at the card's own pace.
export type Beat = { media: number; at: number };
export type CardChange = Partial<Omit<Card, "template" | "look">>;
/// How cards look: the project's, or one's own (see look.rs). A changed style
/// starts the rest over.
export type CardStyle = "clean" | "paper" | "bold" | "plain";
export type CardLook = { style: CardStyle; font: string; accent: string; ink: string; panel: string; corner: number };
export type CardLookChange = Partial<CardLook>;
/// An animated drawing the agent builds from layers (see scene.rs). A colour
/// is one of the look's, by name, or its own.
export type Paint = "accent" | "ink" | "panel" | `#${string}`;
export type SceneLayer = {
  name: string;
  kind: "text" | "rectangle" | "ellipse" | "path" | "picture" | "group";
  group?: string;
  text?: string;
  media?: number;
  fill?: Paint;
  stroke?: Paint;
  hidden?: boolean;
};
export type Scene = { name: string; backdrop?: Paint; motion: Motion; layers: SceneLayer[] };
export type LayerChange = { name: string; text?: string; fill?: Paint; stroke?: Paint; hidden?: boolean };
/// A null backdrop takes it off.
export type SceneChange = { motion?: Motion; backdrop?: Paint | null; layers?: LayerChange[] };
/// What a new title starts as.
export type TitleStyle = "title" | "card" | "lowerThird" | "caption";
/// Where a clip's picture is drawn: its middle's distance from the frame's in
/// frame widths and heights, its size where 1 fits the frame, degrees
/// clockwise, how solid it is, the parts cut off each side, and whether a
/// blurred copy fills what it leaves of the frame.
export type Placement = { x: number; y: number; scale: number; rotation: number; opacity: number; crop: Crop; backdrop: boolean };
/// Covering the frame, which shows the part of the picture around `x` and `y`
/// (0 to 1 across and down it); or all of it, over a blurred copy.
export type Framing = { as: "fill"; x: number; y: number } | { as: "whole" };
export type Crop = { left: number; top: number; right: number; bottom: number };
/// Sides and values left out stay as they are.
export type PlacementChange = Partial<Omit<Placement, "crop" | "backdrop">> & { crop?: Partial<Crop> };
/// How a clip's colours are changed: stops of exposure, the rest from -1 to 1,
/// and a `.cube` file, `amount` of which (0 to 1) comes first. See grade.rs.
export type Grade = {
  exposure: number;
  contrast: number;
  highlights: number;
  shadows: number;
  temperature: number;
  tint: number;
  saturation: number;
  lut?: { path: string; amount: number };
};
export const AS_SHOT: Grade = { exposure: 0, contrast: 0, highlights: 0, shadows: 0, temperature: 0, tint: 0, saturation: 0 };
/// What is left out stays as it is, and a null LUT is taken off.
export type GradeChange = Partial<Omit<Grade, "lut">> & { lut?: Grade["lut"] | null };
/// How loud a clip is: decibels (-60 is silent), and fades in flicks.
export type Level = { gain: number; fadeIn: number; fadeOut: number };
export type TrackKind = "video" | "audio";
/// How far a track is lowered to begin with, and the most, dB.
export const DUCK = 12;
export const MOST_DUCK = 40;
export type Track = { id: number; kind: TrackKind; name: string; muted: boolean; hidden: boolean; locked: boolean;
  /// How much its sound drops while other tracks are heard, dB. None for 0.
  duck?: number;
  clips: Clip[]; subtitles?: SubtitlesLook };
/// How all the lines of a subtitles track look.
export type SubtitlesLook = { title: Title; placement: Placement; colourWords?: boolean; skipped?: Stretch[] };
/// A clip on the clipboard, and the track it came from.
export type Copied = { track: number; kind: TrackKind; clip: Clip };
/// A script, as the Markdown it was written in.
export type ScriptDoc = { id: number; name: string; source: string };
/// A moment in a media file, such as where a script's cue falls. In the
/// media's own time, so it shows wherever a clip plays that moment.
export type Marker = {
  id: number;
  media: number;
  at: number;
  label: string;
  cue: { script: number; number: number } | null;
  /// For a placeholder: how long the shot runs, flicks of timeline time.
  length: number | null;
};
/// How fast a script is spoken in its takes (see `align::Pace`).
export type Pace = { wpm: number; words: number; seconds: number; sentences: number };
export type CueKind = "performance" | "text" | "card" | "illustration" | "screen" | "pacing" | "asset";
/// What an agent decided a script's cue is, found by the cue's text and
/// which of the cues with that text it is.
export type CueKey = { script: number; text: string; occurrence: number };
export type CueEntry = CueKey & {
  kind: CueKind;
  plan: string;
  hold: number | null;
  /// For a screen or asset cue: the shot's seconds.
  length: number | null;
};
/// A timeline beside the full video's, with a size of its own.
/// A thumbnail is one that is a single picture (see thumbnails.ts).
export type Short = { id: number; name: string; thumbnail?: boolean; settings: Settings; tracks: Track[] };
export type Project = {
  version: number;
  /// The open timeline's, as `tracks` are.
  settings: Settings;
  /// The short that is open, left out when the full video is. Its entry in
  /// `shorts` then holds the full video's settings and tracks.
  on?: number;
  shorts: Short[];
  look: CardLook;
  // JSON object keys are strings.
  media: Record<string, Media>;
  tracks: Track[];
  scripts: ScriptDoc[];
  markers: Marker[];
  cues: CueEntry[];
};
export type Snapshot = {
  /// Counts snapshots sent; a lower number is an older state.
  seq: number;
  /// Changes when a different project is started or opened.
  session: number;
  project: Project;
  path: string | null;
  dirty: boolean;
  undo: string | null;
  redo: string | null;
  /// Changes agents have proposed, waiting for the user.
  changesets: Changeset[];
  /// What cuts took out, to bring back.
  cuts: Cut[];
};

/// Media a cut took out (see `Cut` in edit.rs): at `at` on the timeline,
/// `from`–`to` of the media's own time, all in flicks.
export type Cut = { track: number; at: number; media: number; from: number; to: number; speed: number };

/// What a proposal does (see `Intent` in changeset.rs).
export type Intent =
  | { kind: "cutSource"; media: number; ranges: [number, number][] }
  | { kind: "edit"; edit: Edit }
  | { kind: "place"; media: number; ranges: [number, number][] }
  | { kind: "setCues"; cues: CueEntry[] }
  | { kind: "fill"; marker: number; media: number; from: number }
  /// Stretches of media, seconds of its own time.
  | { kind: "makeShort"; name: string; parts: { media: number; from: number; to: number }[] };
export type Proposal = {
  id: number;
  label: string;
  intent: Intent;
  /// Why it no longer fits the project, if it doesn't.
  conflict: string | null;
};
export type Changeset = {
  id: number;
  title: string;
  author: string;
  proposals: Proposal[];
  /// The short its proposals are for, null for the full video.
  on: number | null;
  /// The short they would make, `length` seconds long.
  makes?: { id: number; name: string; thumbnail?: boolean; length: number; firstLine: string | null } | null;
};

/// Whether a proposal is what makes the short its changeset is for.
export const makes = ({ intent }: Proposal) => intent.kind === "makeShort" || (intent.kind === "edit" && intent.edit.kind === "makeThumbnail");
/// Whether the short a changeset is for can still be made.
export const canMake = (c: Changeset) => !!c.makes && c.proposals.every((p) => !makes(p) || !p.conflict);

/// Keeps a proposed short, with everything proposed for it that still fits.
export const keepShort = (c: Changeset) => invoke("changeset_apply", { id: c.id, only: c.proposals.filter((p) => !p.conflict).map((p) => p.id) });

/// An edit the UI asks the backend for (see `Edit` in session.rs). Times are
/// timeline seconds; the backend snaps them to frames.
export type Edit =
  | { kind: "split"; at: number; clips: number[] }
  | { kind: "delete"; clips: number[]; ripple: boolean }
  | { kind: "detachSound"; clips: number[] }
  | { kind: "trim"; clip: number; edge: "start" | "end"; to: number }
  | { kind: "move"; clips: number[]; by: number; track: number | null }
  /// `from` and `to` are seconds of the media's own time.
  | { kind: "restore"; media: number; from: number; to: number; at: number | null }
  /// Decibels, and fades in seconds; what is left out stays as it is. With
  /// `at`, here and below, what has keyframes gets one there; with none, it
  /// stops having any.
  | { kind: "setLevel"; clips: number[]; gain?: number; fadeIn?: number; fadeOut?: number; at?: number }
  /// Shows what comes `by` seconds later in the clips' media, in place.
  | { kind: "slip"; clips: number[]; by: number }
  /// Moves the cut between `clip` and the one right after it.
  | { kind: "roll"; clip: number; to: number }
  | { kind: "nudge"; clips: number[]; frames: number; slip: boolean }
  | { kind: "addMarker"; at: number }
  | { kind: "setMarker"; marker: number; label?: string; to?: number }
  | { kind: "removeMarker"; marker: number }
  /// What is left out of `change` stays as it is, or with `reset` goes back
  /// to filling the frame.
  | { kind: "place"; clips: number[]; change: PlacementChange; reset: boolean; at?: number }
  /// Fits footage to the frame, in place of where it was put.
  | { kind: "frame"; clips: number[]; framing: Framing }
  /// With `reset`, what is left out goes back to as shot.
  | { kind: "grade"; clips: number[]; change: GradeChange; reset: boolean; at?: number }
  /// Adds keyframes at `at`, or with `on` false takes them away; left out,
  /// whichever changes something.
  | { kind: "key"; clips: number[]; props: Prop[]; at: number; on?: boolean }
  | { kind: "moveKeys"; clip: number; from: number; to: number }
  | { kind: "ease"; clips: number[]; at: number; ease: Ease }
  | { kind: "addTitle"; at: number; style: TitleStyle; title?: TitleChange }
  /// What is left out of `change` stays as it is. For a subtitle, all but
  /// the words changes on every line.
  | { kind: "setTitle"; clips: number[]; change: TitleChange }
  | { kind: "addCard"; at: number; template: Template; card?: CardChange }
  | { kind: "setCard"; clips: number[]; change: CardChange }
  | { kind: "setLook"; clips?: number[]; change?: CardLookChange; shared?: boolean }
  | { kind: "setScene"; clip: number; change: SceneChange }
  | { kind: "joinSubtitles"; clips: number[] }
  /// Null is a plain cut. `length` is in seconds.
  | { kind: "setTransition"; clips: number[]; edge: "start" | "end"; transition: Partial<Omit<Transition, "kind">> & Pick<Transition, "kind"> | null }
  /// The whole file, after the last clip or at `at`. See session.rs.
  | { kind: "placeMedia"; media: number; at?: number; track?: number; insert?: boolean }
  | { kind: "removeMedia"; media: number[] }
  | { kind: "setFormat"; width: number; height: number; rate: Rate }
  /// Times normal speed; what is left out stays as it is.
  | { kind: "setSpeed"; clips: number[]; speed?: number; reverse?: boolean; ripple: boolean }
  | { kind: "freeze"; at: number; clip: number | null }
  | { kind: "paste"; clips: Copied[]; at: number; insert: boolean }
  | { kind: "addTrack"; track: TrackKind }
  | { kind: "removeTrack"; track: number }
  | { kind: "setTrack"; track: number; name?: string; muted?: boolean; hidden?: boolean; locked?: boolean; duck?: number }
  /// A new, empty short, which is opened.
  | { kind: "addShort"; name: string | null }
  | { kind: "renameShort"; short: number; name: string }
  | { kind: "removeShort"; short: number }
  /// A new thumbnail, which is opened: a copy of `like`, or the frame at `at`
  /// on the open timeline.
  | { kind: "makeThumbnail"; name: string | null; at?: number; like?: number }
  /// Has a clip that holds a frame of a video hold the one at `at`, seconds
  /// of the video's own time.
  | { kind: "pickFrame"; clip: number; at: number }
  | { kind: "cutOut"; clips: number[]; on: boolean; outline?: number; color?: string }
  /// All of the clips' zooms, in place of those they have.
  | { kind: "setZooms"; clips: number[]; zooms: Zoom[] }
  /// What is left out of `change` stays as it is.
  | { kind: "mount"; clips: number[]; on: boolean; change?: MountChange }
  | { kind: "setCursor"; clips: number[]; change: Partial<Cursor> }
  /// Puts a cut-out copy of a thumbnail's layer in front of everything.
  | { kind: "inFront"; clip: number }
  /// To `index` from the top.
  | { kind: "moveTrack"; track: number; index: number };

export const secs = (flicks: number) => flicks / FLICKS_PER_SECOND;
/// "1:05" for 65 seconds, "1:00:05" for an hour more.
export const clock = (seconds: number) => {
  const s = Math.round(seconds);
  const two = (n: number) => String(n).padStart(2, "0");
  const m = Math.floor(s / 60);
  return m < 60 ? `${m}:${two(s % 60)}` : `${Math.floor(m / 60)}:${two(m % 60)}:${two(s % 60)}`;
};
/// Whether the app can find what a picture is of here (see subject.rs).
export const FINDS_SUBJECTS = navigator.userAgent.includes("Mac");
/// Whether a clip's subject can be cut out: it holds one picture of a file's.
export const canCutOut = (project: Project, clip: Clip) => {
  const media = project.media[String(clip.media)];
  return !!media?.hasVideo && (media.still || speedOf(clip) === 0);
};
/// Times normal speed, negative backwards, and 0 for a freeze frame.
export const speedOf = (clip: Clip) => (clip.speed ?? 1000) / 1000;
/// Where the media a clip plays ends, in the media. Mirrors speed.rs.
export const sourceOut = (clip: Clip) => clip.sourceIn + Math.floor((clip.duration * Math.abs(clip.speed ?? 1000)) / 1000);
/// The media time a clip shows at timeline second `time`, flicks.
export function playedAt(clip: Clip, time: number, fps: number) {
  const speed = speedOf(clip);
  const into = Math.max(0, Math.min(time * FLICKS_PER_SECOND - clip.start, clip.duration));
  // Backwards, it starts with the last frame, which begins before the end.
  return speed < 0 ? Math.max(clip.sourceIn, sourceOut(clip) + into * speed - FLICKS_PER_SECOND / fps) : clip.sourceIn + into * speed;
}
/// When a clip shows media time `m`, on the timeline.
export function shownAt(clip: Clip, m: number) {
  const speed = speedOf(clip);
  if (speed === 0) return clip.start;
  return clip.start + (speed < 0 ? sourceOut(clip) - m : m - clip.sourceIn) / Math.abs(speed);
}
/// "2×", "−1×" or "Freeze"; nothing at normal speed.
export function speedName(clip: Clip) {
  const speed = speedOf(clip);
  return speed === 1 ? null : speed === 0 ? "Freeze" : `${speed < 0 ? "−" : ""}${Number(Math.abs(speed).toFixed(2))}×`;
}
export const fps = (rate: Rate) => rate.num / rate.den;

/// Every timeline, the full video's first, each with its own settings and
/// tracks whichever is open.
export function timelines(project: Project) {
  const on = project.on ?? null;
  const full = project.shorts.find((s) => s.id === on) ?? project;
  return [
    { id: null as number | null, name: "Full video", thumbnail: false, settings: full.settings, tracks: full.tracks, open: on === null },
    ...project.shorts.map(({ id, name, thumbnail, ...held }) => ({ id: id as number | null, name, thumbnail: !!thumbnail, ...(id === on ? { settings: project.settings, tracks: project.tracks } : held), open: id === on })),
  ];
}

export function duration(project: Pick<Project, "tracks">) {
  let end = 0;
  for (const t of project.tracks) {
    const last = t.clips[t.clips.length - 1];
    if (last) end = Math.max(end, last.start + last.duration);
  }
  return secs(end);
}

export const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/// Whether Montague draws a clip's picture, rather than it coming from a
/// file. Mirrors `Clip::is_drawn`.
export const isDrawn = (clip: Clip) => clip.title !== undefined || clip.card !== undefined || clip.scene !== undefined;

/// What a clip is called: its file, or the first line of a title or a card.
/// Mirrors `Title::name`.
export function clipName(project: Project, clip: Clip) {
  if (clip.scene) return clip.scene.name.trim() || "Scene";
  const words = clip.title ?? clip.card;
  if (words) {
    // A list goes by its heading.
    const lines = (clip.card?.template === "list" ? `${words.detail}\n${words.text}` : `${words.text}\n${words.detail}`).split("\n");
    const photo = clip.card?.picture && project.media[String(clip.card.picture)];
    return lines.map((l) => l.trim()).find(Boolean) ?? (photo ? baseName(photo.path) : clip.title ? "Title" : "Card");
  }
  const media = project.media[String(clip.media)];
  return media ? baseName(media.path) : "missing";
}

/// "Talk" for ".../Talk.montague".
export const projectName = (path: string | null) =>
  path ? baseName(path).replace(/\.montague$/, "") : "Untitled";

// A parsed script (see src-tauri/src/script.rs). `from`/`to` are UTF-16
// offsets into the source, which is how the editor counts.
export type Span = { start: number; end: number; from: number; to: number };
export type ScriptText = { text: string; span: Span };
export type ScriptWord = { text: string; span: Span; section: number; emphasis: boolean };
export type Cue = {
  number: number;
  text: string;
  span: Span;
  section: number;
  afterWord: number | null;
  beforeWord: number | null;
};
export type Note = { text: string; span: Span; section: number; afterWord: number | null };
export type Section = { heading: ScriptText | null; span: Span; words: { start: number; end: number } };
export type Parsed = {
  title: ScriptText | null;
  preamble: ScriptText | null;
  sections: Section[];
  words: ScriptWord[];
  cues: Cue[];
  notes: Note[];
  warnings: { message: string; span: Span }[];
};

/// Where on the timeline (flicks) a marker shows: wherever a clip playing
/// its media's sound shows that moment, or its picture when none plays the
/// sound. Mirrors `Project::marker_times`.
export function markerTimes(project: Project, marker: Marker): number[] {
  const clips = project.tracks.flatMap((t) => t.clips).filter((c) => c.media === marker.media);
  const heard = clips.some((c) => c.sound);
  const times = clips
    .filter((c) => (c.sound || !heard) && marker.at >= c.sourceIn && marker.at < sourceOut(c))
    .map((c) => Math.floor(shownAt(c, marker.at)));
  return [...new Set(times)].sort((a, b) => a - b);
}

/// Whether another file's picture covers placeholder `marker` wherever it
/// shows. Titles and cards over it don't count. Mirrors `Project::filled`.
export function filled(project: Project, marker: Marker): boolean {
  if (marker.length == null) return false;
  const times = markerTimes(project, marker);
  const length = marker.length;
  return (
    times.length > 0 &&
    times.every((start) => {
      const end = start + length;
      const spans = project.tracks
        .filter((t) => t.kind === "video")
        .flatMap((t) => t.clips)
        .filter((c) => !isDrawn(c) && c.media !== marker.media && c.start + c.duration > start && c.start < end)
        .map((c) => [c.start, c.start + c.duration] as const)
        .sort((a, b) => a[0] - b[0]);
      let covered = start;
      for (const [s, e] of spans) {
        if (s > covered) break;
        covered = Math.max(covered, e);
      }
      return covered >= end;
    })
  );
}

export function formatTime(t: number, fps: number) {
  const total = Math.max(0, t);
  const m = Math.floor(total / 60);
  const s = Math.floor(total % 60);
  const f = Math.floor((total % 1) * fps + 1e-6);
  return `${m}:${String(s).padStart(2, "0")}:${String(f).padStart(2, "0")}`;
}
