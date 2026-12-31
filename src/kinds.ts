// The kinds of clip there are: each has one colour and one icon, the same on
// every page.

import type { IconName, Kind } from "./Icon";
import { isDrawn, type Clip, type Media, type Track } from "./project";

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

/// On a mixed track, what is drawn is a graphic whatever is around it.
export function kindOf(clip: Clip, role: Role): [Kind, IconName] {
  if (role === "subtitles" || !isDrawn(clip)) return KINDS[role];
  return ["graphics", clip.title ? "text" : "graphics"];
}

export const mediaKind = (media: Media): [Kind, IconName] => (!media.hasVideo ? ["audio", "sound"] : ["video", media.still ? "thumb" : "media"]);
