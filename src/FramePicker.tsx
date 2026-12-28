// Picks which frame of a video a layer holds: anywhere in the file on one
// strip, and to the frame on another of the seconds around it.

import { useEffect, useLayoutEffect, useReducer, useRef, useState } from "react";
import { onMedia, picture, want, wantNothing } from "./clipMedia";
import { formatTime, secs, type Clip, type Media } from "./project";

/// How much the close strip shows, seconds.
const CLOSE = 4;

export function FramePicker({ clip, media, fps, disabled, onPick }: { clip: Clip; media: Media; fps: number; disabled: boolean; onPick: (at: number) => void }) {
  const held = secs(clip.sourceIn);
  const length = secs(media.duration);
  /// One being looked for, until it's let go.
  const [tried, setTried] = useState<number | null>(null);
  const now = tried ?? held;
  // It stays where it is while a frame is dragged to on it.
  const from = Math.max(0, Math.min(held - CLOSE / 2, length - CLOSE));
  const strip = (label: string, from: number, to: number) => (
    <Strip key={label} {...{ label, media, from, to, now, fps, length, disabled, onTry: setTried, onPick }} />
  );
  return (
    <div className="frame-picker">
      {strip("Frame", 0, length)}
      {length > CLOSE * 1.5 && strip("Frame, close up", from, from + CLOSE)}
      <span className="timecode-now">{formatTime(now + 1e-6, fps)}</span>
    </div>
  );
}

/// A row of the file's frames from `from` to `to`, seconds.
function Strip({ label, media, from, to, now, fps, length, disabled, onTry, onPick }: { label: string; media: Media; from: number; to: number; now: number; fps: number; length: number; disabled: boolean; onTry: (at: number | null) => void; onPick: (at: number) => void }) {
  const root = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const owner = useRef({}).current;
  const [width, setWidth] = useState(0);
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const [held, setHeld] = useState(false);

  useEffect(() => {
    const observer = new ResizeObserver(([e]) => setWidth(Math.round(e.contentRect.width)));
    observer.observe(root.current!);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const stop = onMedia("picture", media.path, redraw);
    return () => {
      stop();
      wantNothing(owner);
    };
  }, [media.path, owner]);
  useLayoutEffect(() => {
    const g = canvas.current?.getContext("2d");
    if (!g || !width) return;
    const { clientHeight: h } = canvas.current!;
    const scale = window.devicePixelRatio;
    [g.canvas.width, g.canvas.height] = [width * scale, h * scale];
    g.scale(scale, scale);
    const count = Math.max(1, Math.round(width / (h * (media.aspect || 16 / 9))));
    const w = width / count;
    const times = Array.from({ length: count }, (_, i) => from + ((i + 0.5) / count) * (to - from));
    // The one under the pointer first.
    want(owner, media.path, held ? [now, ...times] : times);
    times.forEach((t, i) => {
      const image = picture(media.path, t);
      if (!image) return;
      // Filling its place.
      const fit = Math.max(w / image.width, h / image.height);
      const [sw, sh] = [w / fit, h / fit];
      g.drawImage(image, (image.width - sw) / 2, (image.height - sh) / 2, sw, sh, i * w, 0, w, h);
    });
  });

  const last = Math.max(0, length - 1 / fps);
  const snapped = (t: number) => Math.min(last, Math.max(0, Math.round(t * fps) / fps));
  const under = (x: number) => {
    const box = root.current!.getBoundingClientRect();
    return snapped(from + Math.min(1, Math.max(0, (x - box.left) / box.width)) * (to - from));
  };
  const start = (e: React.PointerEvent) => {
    if (e.button !== 0 || disabled) return;
    const { pointerId } = e;
    let at = under(e.clientX);
    onTry(at);
    setHeld(true);
    const move = (m: PointerEvent) => m.pointerId === pointerId && onTry((at = under(m.clientX)));
    const done = (pick: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      setHeld(false);
      onTry(null);
      if (pick) onPick(at);
    };
    const up = (u: PointerEvent) => u.pointerId === pointerId && done(true);
    const cancel = (c: PointerEvent) => c.pointerId === pointerId && done(false);
    const key = (k: KeyboardEvent) => {
      if (k.key !== "Escape") return;
      k.preventDefault();
      k.stopPropagation();
      done(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };
  const keys = (e: React.KeyboardEvent) => {
    const step = e.shiftKey ? 1 : 1 / fps;
    const to = { ArrowLeft: now - step, ArrowRight: now + step, Home: 0, End: last }[e.key];
    if (to === undefined || e.metaKey || e.ctrlKey || e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    if (!disabled) onPick(snapped(to));
  };

  const at = Math.min(1, Math.max(0, (now - from) / (to - from)));
  const image = held ? picture(media.path, now) : null;
  return (
    <div
      className="frame-strip"
      ref={root}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-disabled={disabled}
      aria-valuemin={0}
      aria-valuemax={last}
      aria-valuenow={now}
      aria-valuetext={formatTime(now, fps)}
      title="Drag to another frame. ← and → go a frame at a time, with Shift a second."
      onPointerDown={start}
      onKeyDown={keys}
    >
      <canvas ref={canvas} aria-hidden />
      <i style={{ left: `${at * 100}%` }} />
      {image && (
        <Held image={image} at={at * width} width={width} />
      )}
    </div>
  );
}

/// The frame under the pointer, above the strip.
function Held({ image, at, width }: { image: ImageBitmap; at: number; width: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const g = canvas.current!.getContext("2d")!;
    [g.canvas.width, g.canvas.height] = [image.width, image.height];
    g.drawImage(image, 0, 0);
  }, [image]);
  return <canvas className="frame-held" ref={canvas} style={{ left: Math.max(0, Math.min(at - 96, width - 192)) }} aria-hidden />;
}
