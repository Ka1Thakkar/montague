// Where a clip's picture is drawn in the frame (see `Placement` in
// src-tauri/src/project/model.rs).

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Clip, Placement, PlacementChange, Project } from "./project";

export const FILLING: Placement = { x: 0, y: 0, scale: 1, rotation: 0, opacity: 1, crop: { left: 0, top: 0, right: 0, bottom: 0 } };
export const SMALLEST = 0.01;
export const LARGEST = 20;

export const samePlacement = (a: Placement, b: Placement) =>
  a.x === b.x &&
  a.y === b.y &&
  a.scale === b.scale &&
  a.rotation === b.rotation &&
  a.opacity === b.opacity &&
  a.crop.left === b.crop.left &&
  a.crop.top === b.crop.top &&
  a.crop.right === b.crop.right &&
  a.crop.bottom === b.crop.bottom;

/// The picture's width and height as parts of the frame's, before cropping
/// and turning; shapes are width over height. Mirrors `Placement::size`.
export function sizeIn(scale: number, picture: number, frame: number) {
  return picture > frame ? { width: scale, height: (scale * frame) / picture } : { width: (scale * picture) / frame, height: scale };
}

/// The scale at which a picture just fills the frame, leaving no bars.
export const fillScale = (picture: number, frame: number) => Math.max(picture / frame, frame / picture);

/// The shape of a clip's picture; the frame's own when it isn't known.
export function shapeOf(project: Project, clip: Clip) {
  return project.media[String(clip.media)]?.aspect ?? project.settings.width / project.settings.height;
}

/// A placement being dragged or slid to: the preview draws it at once, and
/// it becomes an edit, one step of undo, when let go.
export function usePlacing(project: Project | undefined, fail: (e: unknown) => void) {
  const [tried, setTried] = useState<{ clip: number; placement: Placement } | null>(null);
  const due = useRef(0);
  const show = useCallback(
    (clip: number, placement: Placement | null) => {
      // The preview only needs the latest, once a frame.
      cancelAnimationFrame(due.current);
      due.current = requestAnimationFrame(() => invoke("preview_try_placement", { clip, placement }).catch(fail));
    },
    [fail],
  );
  const attempt = useCallback(
    (clip: number, placement: Placement | null) => {
      setTried(placement && { clip, placement });
      show(clip, placement);
    },
    [show],
  );
  const place = useCallback(
    async (clips: number[], change: PlacementChange, reset = false) => {
      cancelAnimationFrame(due.current);
      await invoke("project_edit", { edit: { kind: "place", clips, change, reset } }).catch(fail);
      // Back to the project's own, whether or not the edit went in.
      setTried(null);
      show(clips[0], null);
    },
    [fail, show],
  );
  // The project changed some other way, such as an undo, mid-drag.
  useEffect(() => setTried(null), [project]);
  useEffect(() => () => cancelAnimationFrame(due.current), []);
  return { tried, attempt, place };
}
