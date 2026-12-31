// Thumbnails: timelines that are a single picture. The backend keeps every
// clip on one a still layer (see thumbnail.rs).

import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useFonts } from "./fonts";
import { clock, duration, timelines, type Project } from "./project";

/// The moment that is the picture, seconds. Mirrors thumbnail.rs.
export const MOMENT = 2.5;

/// Words big enough to read on a phone.
export const BIG = { size: 0.2, weight: 800, shadow: 0.6 };

/// Whether the open timeline is a thumbnail.
export const onThumbnail = (project: Project | undefined | null) => !!project?.on && !!project.shorts.find((s) => s.id === project.on)?.thumbnail;

/// The full video's length as YouTube puts it on the thumbnail, or nothing
/// with nothing in it.
export const videoLength = (project: Project) => {
  const seconds = duration(timelines(project)[0]);
  return seconds >= 0.5 ? clock(seconds) : "";
};

/// All that the picture of a project's thumbnail depends on, to tell when to
/// draw it again.
export function pictureKey(project: Project, short: number) {
  const { tracks } = timelines(project).find((t) => t.id === short) ?? {};
  const files = [...new Set(tracks?.flatMap((t) => t.clips.flatMap((c) => [c.media, c.card?.picture ?? 0])))];
  return JSON.stringify([tracks, project.look, files.map((id) => project.media[String(id)]?.path)]);
}

/// A picture of thumbnail `short`, `width` pixels wide, or as `changeset`
/// would leave it. Drawn again when `key` changes, with the last one there
/// until then.
export const useThumbnail = (key: string, short: number, changeset: number | null, width: number) => useDrawn("thumbnail_picture", { short, changeset, width }, key);

/// The same of a moment of a timeline: the full video's when `on` is null.
export const useMoment = (key: string, on: number | null, changeset: number | null, at: number, width: number) => useDrawn("timeline_picture", { on, changeset, at, width }, key);

function useDrawn(command: string, args: Record<string, number | null>, key: string): string | null {
  const what = JSON.stringify(args);
  const { version } = useFonts();
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    // Not for every letter typed, or step of a slider.
    const soon = setTimeout(() => {
      invoke<ArrayBuffer>(command, args)
        .then((bytes) => current && setUrl(URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" }))))
        // The preview says what is wrong.
        .catch(() => current && setUrl(null));
    }, 80);
    return () => {
      current = false;
      clearTimeout(soon);
    };
  }, [key, command, what, version]);
  useEffect(() => () => void (url && URL.revokeObjectURL(url)), [url]);
  return url;
}
