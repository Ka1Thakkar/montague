// Zooming and panning the preview. Only how the picture is looked at: the
// project and the export don't change.

import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";

/// How the picture sits in its hole: times its fitted size, and its centre's
/// distance from the hole's, in hole widths and heights (down is positive).
export type View = { zoom: number; x: number; y: number };
export const FIT: View = { zoom: 1, x: 0, y: 0 };
const MAX_ZOOM = 16;

type Size = { width: number; height: number };

/// The size of a picture of shape `picture` fitted inside `hole`.
export function fitted(hole: Size, picture: Size): Size {
  const ratio = picture.width / picture.height;
  const width = Math.min(hole.width, hole.height * ratio);
  return { width, height: width / ratio };
}

/// `view` with the picture kept over the hole: it can't be dragged past its
/// own edges.
export function clampView(view: View, hole: Size, picture: Size): View {
  const zoom = Math.min(MAX_ZOOM, Math.max(1, view.zoom));
  const fit = fitted(hole, picture);
  const limit = (at: number, size: number, room: number) => {
    const max = Math.max(0, (size * zoom - room) / 2 / room);
    return Math.min(max, Math.max(-max, at));
  };
  return { zoom, x: limit(view.x, fit.width, hole.width), y: limit(view.y, fit.height, hole.height) };
}

/// `view` zoomed to `zoom` with what is at `at` (hole widths and heights
/// from its centre) staying there.
export function zoomAt(view: View, zoom: number, at: { x: number; y: number }): View {
  const k = Math.min(MAX_ZOOM, Math.max(1, zoom)) / view.zoom;
  return { zoom: view.zoom * k, x: at.x + (view.x - at.x) * k, y: at.y + (view.y - at.y) * k };
}

type Gesture = UIEvent & { scale: number; clientX: number; clientY: number };

/// The view of the picture in `hole`: pinch, or ⌘ or Ctrl and the wheel,
/// zooms where the pointer is; scrolling or dragging pans once zoomed.
/// `active` while the picture is in this window.
export function useView(hole: RefObject<HTMLElement | null>, picture: Size | null, active: boolean) {
  const [view, setView] = useState(FIT);
  const now = useRef({ view, picture });
  now.current = { view, picture };

  const change = useCallback(
    (next: (view: View) => View) => {
      const el = hole.current;
      const { picture } = now.current;
      if (!el || !picture || !(picture.width > 0 && picture.height > 0)) return;
      const box = el.getBoundingClientRect();
      if (box.width && box.height) setView((v) => clampView(next(v), box, picture));
    },
    [hole],
  );

  useEffect(() => {
    if (active) invoke("preview_set_view", { ...view }).catch(() => {});
  }, [view, active]);

  // Another shape of picture or hole may leave the old view past an edge.
  useEffect(() => {
    const el = hole.current;
    if (!el || !active) return;
    const observer = new ResizeObserver(() => change((v) => v));
    observer.observe(el);
    return () => observer.disconnect();
  }, [hole, active, change, picture?.width, picture?.height]);

  useEffect(() => {
    const el = hole.current;
    if (!el || !active) return;
    const at = (e: { clientX: number; clientY: number }) => {
      const r = el.getBoundingClientRect();
      return { x: (e.clientX - r.left) / r.width - 0.5, y: (e.clientY - r.top) / r.height - 0.5 };
    };
    const wheel = (e: WheelEvent) => {
      const zooming = e.ctrlKey || e.metaKey;
      if (!zooming && now.current.view.zoom === 1) return;
      e.preventDefault();
      const r = el.getBoundingClientRect();
      if (zooming) change((v) => zoomAt(v, v.zoom * Math.exp(-e.deltaY * 0.01), at(e)));
      else change((v) => ({ ...v, x: v.x - e.deltaX / r.width, y: v.y - e.deltaY / r.height }));
    };
    // WebKit reports a pinch as gesture events rather than a wheel.
    let from = 1;
    const start = (e: Event) => {
      e.preventDefault();
      from = now.current.view.zoom;
    };
    const pinch = (e: Event) => {
      e.preventDefault();
      const g = e as Gesture;
      change((v) => zoomAt(v, from * g.scale, at(g)));
    };
    const drag = (e: PointerEvent) => {
      if (e.button !== 0 || now.current.view.zoom === 1 || (e.target as Element).closest("button, textarea, input, .place-box")) return;
      const r = el.getBoundingClientRect();
      let last = e;
      const move = (m: PointerEvent) => {
        const [dx, dy] = [(m.clientX - last.clientX) / r.width, (m.clientY - last.clientY) / r.height];
        last = m;
        change((v) => ({ ...v, x: v.x + dx, y: v.y + dy }));
      };
      const up = () => {
        el.removeEventListener("pointermove", move);
        el.removeEventListener("pointerup", up);
        el.removeEventListener("pointercancel", up);
      };
      el.setPointerCapture(e.pointerId);
      el.addEventListener("pointermove", move);
      el.addEventListener("pointerup", up);
      el.addEventListener("pointercancel", up);
    };
    el.addEventListener("wheel", wheel, { passive: false });
    el.addEventListener("gesturestart", start);
    el.addEventListener("gesturechange", pinch);
    el.addEventListener("pointerdown", drag);
    return () => {
      el.removeEventListener("wheel", wheel);
      el.removeEventListener("gesturestart", start);
      el.removeEventListener("gesturechange", pinch);
      el.removeEventListener("pointerdown", drag);
    };
  }, [hole, active, change]);

  /// Fits the picture, or when it fits, shows it pixel for pixel (or twice
  /// its size when it's too small for that to be closer).
  const toggle = useCallback(() => {
    const el = hole.current;
    const { picture } = now.current;
    if (!el || !picture) return;
    const exact = picture.width / window.devicePixelRatio / fitted(el.getBoundingClientRect(), picture).width;
    change((v) => (v.zoom > 1 ? FIT : { ...FIT, zoom: exact > 1.01 ? exact : 2 }));
  }, [hole, change]);

  return { view, toggle };
}
