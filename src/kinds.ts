// The kinds of clip there are: each has one colour and one icon, the same on
// every page.

import type { IconName, Kind } from "./Icon";
import { isDrawn, type Clip, type CueKind, type Media, type Track } from "./project";

export type Role = "main" | "video" | "titles" | "subtitles" | "sound" | "music";

/// What a track is for, as it's drawn: the footage (the lowest video track),
/// pictures over it, titles, subtitles, the first audio track, and those under it.
export function role(track: Track, tracks: Track[]): Role {
  const last = <T,>(all: T[]) => all[all.length - 1];
  if (track.kind === "audio") return track === tracks.find((t) => t.kind === "audio") ? "sound" : "music";
  if (track.subtitles) return "subtitles";
  if (track === last(tracks.filter((t) => t.kind === "video"))) return "main";
  return track.clips.length && track.clips.every(isDrawn) ? "titles" : "video";
}

export const KINDS: Record<Role, [Kind, IconName]> = {
  main: ["video", "media"],
  video: ["video", "media"],
  titles: ["graphics", "graphics"],
  subtitles: ["caption", "subtitles"],
  sound: ["audio", "speech"],
  music: ["music", "music"],
};

/// What a script's cue asks for.
export const CUES: Record<CueKind, [Kind, IconName]> = {
  performance: ["video", "person"],
  text: ["graphics", "text"],
  card: ["graphics", "graphics"],
  illustration: ["graphics", "picture"],
  screen: ["video", "screen"],
  pacing: ["plain", "speed"],
  asset: ["video", "thumb"],
};
/// One nobody has said anything about yet.
export const UNSAID: [Kind, IconName] = ["plain", "place"];

/// On a mixed track, what is drawn is a graphic whatever is around it.
export function kindOf(clip: Clip, role: Role): [Kind, IconName] {
  if (role === "subtitles" || !isDrawn(clip)) return KINDS[role];
  return ["graphics", clip.title ? "text" : "graphics"];
}

/// The two, as ⌘K takes them.
export const kindIcon = ([kind, icon]: [Kind, IconName]) => ({ kind, icon });

export const mediaKind = (media: Media): [Kind, IconName] => (!media.hasVideo ? ["audio", "sound"] : ["video", media.still ? "thumb" : "media"]);
