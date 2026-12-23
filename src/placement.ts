// Where a clip's picture is drawn in the frame (see `Placement` in
// src-tauri/src/project/model.rs).

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { position } from "./playback";
import { useShared } from "./shared";
import type { Clip, Edit, Grade, GradeChange, Placement, PlacementChange, Project, Title } from "./project";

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

/// How big `title`'s box is at a scale of 1, as parts of the frame's width
/// and height; null until it is known.
export function useTitleSize(title: Title | undefined, settings: { width: number; height: number } | undefined) {
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  const [width, height] = [settings?.width, settings?.height];
  // The project is a new object after every edit; the title often isn't
  // any different.
  const key = title && JSON.stringify(title);
  useEffect(() => {
    if (!key) return setSize(null);
    let alive = true;
    invoke<[number, number]>("title_size", { title: JSON.parse(key), width, height })
      .then(([width, height]) => alive && setSize({ width, height }))
      .catch(() => alive && setSize(null));
    return () => {
      alive = false;
    };
  }, [key, width, height]);
  return size;
}

/// The scale at which a picture just fills the frame, leaving no bars.
export const fillScale = (picture: number, frame: number) => Math.max(picture / frame, frame / picture);

/// The shape of a clip's picture; the frame's own when it isn't known.
export function shapeOf(project: Project, clip: Clip) {
  return project.media[String(clip.media)]?.aspect ?? project.settings.width / project.settings.height;
}

/// A clip's placement or colours, as they'd be.
export type Tried = { clip: number; placement?: Placement; grade?: Grade };

/// A change being dragged or slid to: the preview draws it at once, and it
/// becomes an edit, one step of undo, when let go.
export function usePlacing(project: Project | undefined, fail: (e: unknown) => void) {
  const [tried, setTried] = useShared<Tried | null>("tried", null);
  const due = useRef(0);
  const show = useCallback(
    ({ clip, placement, grade }: Tried) => {
      // The preview only needs the latest, once a frame.
      cancelAnimationFrame(due.current);
      due.current = requestAnimationFrame(() => {
        // With neither, it goes back to how the project has it.
        (grade ? invoke("preview_try_grade", { clip, grade }) : invoke("preview_try_placement", { clip, placement: placement ?? null })).catch(fail);
      });
    },
    [fail],
  );
  const attempt = useCallback(
    (clip: number, placement: Placement | null) => {
      setTried(placement && { clip, placement });
      show({ clip, placement: placement ?? undefined });
    },
    [show, setTried],
  );
  const attemptGrade = useCallback(
    (clip: number, grade: Grade | null) => {
      setTried(grade && { clip, grade });
      show({ clip, grade: grade ?? undefined });
    },
    [show, setTried],
  );
  const finish = useCallback(
    async (edit: Edit & { clips: number[] }) => {
      cancelAnimationFrame(due.current);
      await invoke("project_edit", { edit }).catch(fail);
      // Back to the project's own, whether or not the edit went in.
      setTried(null);
      show({ clip: edit.clips[0] });
    },
    [fail, show, setTried],
  );
  const place = useCallback((clips: number[], change: PlacementChange, reset = false) => finish({ kind: "place", clips, change, reset, at: reset ? undefined : position().time }), [finish]);
  const grade = useCallback((clips: number[], change: GradeChange, reset = false) => finish({ kind: "grade", clips, change, reset, at: reset ? undefined : position().time }), [finish]);
  // The project changed some other way, such as an undo, mid-drag.
  useEffect(() => setTried(null), [project, setTried]);
  useEffect(() => () => cancelAnimationFrame(due.current), []);
  return { tried, attempt, place, attemptGrade, grade };
}
