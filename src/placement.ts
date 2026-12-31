// Where a clip's picture is drawn in the frame (see `Placement` in
// src-tauri/src/project/model.rs).

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { position } from "./playback";
import { useShared } from "./shared";
import { isDrawn, type Clip, type Edit, type Grade, type GradeChange, type CardLook, type Cursor, type Mount, type Placement, type PlacementChange, type Project, type Zoom } from "./project";

export const FILLING: Placement = { x: 0, y: 0, scale: 1, rotation: 0, opacity: 1, crop: { left: 0, top: 0, right: 0, bottom: 0 }, backdrop: false };
export const SMALLEST = 0.01;
export const LARGEST = 20;

export const samePlacement = (a: Placement, b: Placement) =>
  a.x === b.x &&
  a.y === b.y &&
  a.scale === b.scale &&
  a.rotation === b.rotation &&
  a.opacity === b.opacity &&
  a.backdrop === b.backdrop &&
  a.crop.left === b.crop.left &&
  a.crop.top === b.crop.top &&
  a.crop.right === b.crop.right &&
  a.crop.bottom === b.crop.bottom;

/// The picture's width and height as parts of the frame's, before cropping
/// and turning; shapes are width over height. Mirrors `Placement::size`.
export function sizeIn(scale: number, picture: number, frame: number) {
  return picture > frame ? { width: scale, height: (scale * frame) / picture } : { width: (scale * picture) / frame, height: scale };
}

/// The box of something Montague draws: how big it is at a scale of 1, as
/// parts of the frame's width and height, and how far its middle is from the
/// frame's when it hasn't been moved. A card's place is its template's.
export type OwnBox = { width: number; height: number; x: number; y: number };

/// `clip`'s box, if it is a title, a card or a scene; null until it is known.
export function useOwnBox(clip: Clip | null, settings: { width: number; height: number } | undefined, look: CardLook | undefined) {
  const [box, setBox] = useState<OwnBox | null>(null);
  const [width, height] = [settings?.width, settings?.height];
  // The project is a new object after every edit; what it says often isn't
  // any different.
  const key = clip && isDrawn(clip) ? JSON.stringify({ title: clip.title, card: clip.card, scene: !!clip.scene, look: clip.card && look }) : null;
  useEffect(() => {
    if (!key) return setBox(null);
    let alive = true;
    const { title, card, scene, look } = JSON.parse(key);
    // A scene is as large as the frame.
    if (scene) return setBox({ width: 1, height: 1, x: 0, y: 0 });
    const asked = card
      ? invoke<OwnBox>("card_place", { card, look, width, height })
      : invoke<[number, number]>("title_size", { title, width, height }).then(([width, height]) => ({ width, height, x: 0, y: 0 }));
    asked.then((box) => alive && setBox(box)).catch(() => alive && setBox(null));
    return () => {
      alive = false;
    };
  }, [key, width, height]);
  return box;
}

/// The scale at which a picture just fills the frame, leaving no bars.
export const fillScale = (picture: number, frame: number) => Math.max(picture / frame, frame / picture);

/// The shape of a clip's picture; the frame's own when it isn't known.
export function shapeOf(project: Project, clip: Clip) {
  return project.media[String(clip.media)]?.aspect ?? project.settings.width / project.settings.height;
}

/// A clip's placement, colours, zooms, background or cursor, as they'd be.
export type Tried = { clip: number; placement?: Placement; grade?: Grade; zooms?: Zoom[]; mount?: Mount; cursor?: Cursor };

/// A change being dragged or slid to: the preview draws it at once, and it
/// becomes an edit, one step of undo, when let go.
export function usePlacing(project: Project | undefined, fail: (e: unknown) => void) {
  const [tried, setTried] = useShared<Tried | null>("tried", null);
  const due = useRef(0);
  const show = useCallback(
    ({ clip, placement, grade, zooms, mount, cursor }: Tried) => {
      // The preview only needs the latest, once a frame.
      cancelAnimationFrame(due.current);
      due.current = requestAnimationFrame(() => {
        // With none, it goes back to how the project has it.
        const [command, change] = grade ? (["preview_try_grade", { grade }] as const) : zooms ? (["preview_try_zooms", { zooms }] as const) : mount ? (["preview_try_mount", { mount }] as const) : cursor ? (["preview_try_cursor", { cursor }] as const) : (["preview_try_placement", { placement: placement ?? null }] as const);
        invoke(command, { clip, ...change }).catch(fail);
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
  const attemptZooms = useCallback(
    (clip: number, zooms: Zoom[] | null) => {
      setTried(zooms && { clip, zooms });
      show({ clip, zooms: zooms ?? undefined });
    },
    [show, setTried],
  );
  const attemptMount = useCallback(
    (clip: number, mount: Mount | null) => {
      setTried(mount && { clip, mount });
      show({ clip, mount: mount ?? undefined });
    },
    [show, setTried],
  );
  const attemptCursor = useCallback(
    (clip: number, cursor: Cursor | null) => {
      setTried(cursor && { clip, cursor });
      show({ clip, cursor: cursor ?? undefined });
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
  return { tried, attempt, place, attemptGrade, grade, attemptZooms, attemptMount, attemptCursor, finish };
}
