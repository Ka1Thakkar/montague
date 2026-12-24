import { useEffect, useLayoutEffect, useReducer, useRef } from "react";
import { onMedia, PEAKS_PER_SECOND, picture, waveform, want, wantNothing } from "./clipMedia";
import { valueAt } from "./keys";
import { type Clip, FLICKS_PER_SECOND, type Media, secs, sourceOut, speedOf } from "./project";

type Props = {
  clip: Clip;
  media: Media;
  pps: number;
  /// The part of the clip in or near view, px from its left edge.
  from: number;
  to: number;
  /// How far a trim in progress has moved its start, seconds.
  trimmed: number;
  /// How wide the clip is drawn, px.
  width: number;
  /// Whether a trim is in progress.
  trimming: boolean;
};

/// Clips narrower than this are plain bars, px.
export const NARROW = 12;
/// Pictures are never closer in time than this, seconds.
const FINEST = 1 / 32;

/// The media time a clip shows `x` px from its left edge, seconds.
function mediaTime({ clip, pps, trimmed }: Props, x: number) {
  const speed = speedOf(clip);
  return secs(speed < 0 ? sourceOut(clip) : clip.sourceIn) + (x / pps + trimmed) * speed;
}

/// A canvas over the part in view, drawn again when the file has more to
/// draw or the theme changes.
function useCanvas(kind: "waveform" | "picture", props: Props, draw: (g: CanvasRenderingContext2D, width: number, height: number) => void) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const { path } = props.media;
  useEffect(() => {
    const stop = onMedia(kind, path, redraw);
    window.addEventListener("theme", redraw);
    // It may have arrived before this was listening.
    redraw();
    return () => {
      stop();
      window.removeEventListener("theme", redraw);
    };
  }, [kind, path]);
  useLayoutEffect(() => {
    const el = canvas.current;
    const g = el?.getContext("2d");
    if (!el || !g) return;
    const [width, height, sharp] = [props.to - props.from, el.clientHeight, window.devicePixelRatio || 1];
    el.width = Math.ceil(width * sharp);
    el.height = Math.ceil(height * sharp);
    g.scale(sharp, sharp);
    draw(g, width, height);
  });
  return { ref: canvas, style: { left: props.from, width: props.to - props.from }, "aria-hidden": true } as const;
}

/// The clip's sound, as loud as the clip plays it.
export function Waveform(props: Props) {
  const canvas = useCanvas("waveform", props, (g, width, height) => {
    const peaks = waveform(props.media.path);
    if (!peaks?.length) return;
    const loud = (decibels: number) => Math.sqrt(10 ** (decibels / 20)) / 255;
    const over = props.clip.keys?.gain;
    const own = loud(props.clip.level.gain);
    g.fillStyle = getComputedStyle(g.canvas).color;
    g.globalAlpha = 0.6;
    for (let x = 0; x < width; x++) {
      const [a, b] = [mediaTime(props, props.from + x), mediaTime(props, props.from + x + 1)].map((t) => t * PEAKS_PER_SECOND);
      const [first, last] = [Math.min(a, b), Math.max(a, b)];
      let peak = 0;
      if (last - first < 1) {
        // Between two of them.
        const i = Math.floor(first);
        peak = (peaks[i] ?? 0) * (1 - first + i) + (peaks[i + 1] ?? 0) * (first - i);
      } else {
        for (let i = Math.max(0, Math.floor(first)); i < last && i < peaks.length; i++) if (peaks[i] > peak) peak = peaks[i];
      }
      const gain = over ? loud(valueAt(over, ((props.from + x) / props.pps + props.trimmed) * FLICKS_PER_SECOND)) : own;
      const h = Math.min(1, peak * gain) * height;
      g.fillRect(x, height - h, 1, h);
    }
  });
  return <canvas className="tl-wave" {...canvas} />;
}

/// Frames of the clip along its length.
export function Filmstrip(props: Props) {
  const { clip, media, pps, from, to } = props;
  const owner = useRef({}).current;
  useEffect(() => () => wantNothing(owner), [owner]);
  const canvas = useCanvas("picture", props, (g, width, height) => {
    if (width < NARROW) return wantNothing(owner);
    const speed = speedOf(clip);
    const held = media.still || speed === 0;
    const rate = held ? 1 : Math.abs(speed);
    const tile = height * (media.aspect || 16 / 9);
    // Media time across one picture; the pictures stay where they are in the
    // media, so trimming uncovers them rather than sliding them along.
    const across = (tile / pps) * rate;
    const step = Math.max(FINEST, 2 ** Math.floor(Math.log2(across)));
    const left = held ? props.trimmed : mediaTime(props, 0);
    // Only frames the clip shows; while it is being trimmed, any near its
    // ends, so each movement doesn't ask for another.
    const edges = [mediaTime(props, 0), mediaTime(props, props.width)];
    const earliest = props.trimming ? 0 : Math.min(...edges);
    const latest = props.trimming ? secs(media.duration) : Math.max(earliest, Math.max(...edges) - 0.02);
    const place = (k: number) => (!held && speed < 0 ? ((left - (k + 1) * across) / rate) * pps : ((k * across - left) / rate) * pps);
    const at = (x: number) => (!held && speed < 0 ? left - (x / pps) * rate : left + (x / pps) * rate);
    const ends = [at(from), at(to)].map((t) => Math.floor(t / across));
    const times: number[] = [];
    for (let k = Math.min(...ends); k <= Math.max(...ends); k++) {
      const shown = (speed < 0 ? k + 1 : k) * across;
      // Times on a grid, so zooming a little asks for the same ones.
      const on = (grid: number) => Math.min(latest, Math.max(earliest, Math.round(shown / grid) * grid));
      const time = held ? (media.still ? 0 : secs(clip.sourceIn)) : on(step);
      times.push(time);
      let image = picture(media.path, time);
      // Until it's here, what a wider view had there.
      for (let grid = step * 2; !image && !held && grid <= step * 8; grid *= 2) image = picture(media.path, on(grid));
      // A hair wider, so no seam shows.
      if (image) g.drawImage(image, place(k) - from, 0, tile + 0.5, height);
    }
    want(owner, media.path, times);
  });
  return <canvas className="tl-film" {...canvas} />;
}
