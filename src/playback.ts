// Where playback is, kept outside React. It changes many times a second and
// only a few things follow it: those that need the moment itself draw it
// straight to the page, once a frame, and components take just the fact they
// show, so nothing else renders as it plays.

import { useSyncExternalStore } from "react";

/// `rate` is the playback speed: 1 normally, 2 for twice as fast, negative
/// backwards (J/K/L).
export type Position = { time: number; playing: boolean; rate: number };

/// The player reports about 15 times a second; between reports the time runs
/// on by itself, but no longer than this, ms, in case they stop.
const AHEAD = 250;
/// A report may be this far behind what was drawn, seconds, without the
/// playhead stepping back.
const SLACK = 0.1;

let now: Position = { time: 0, playing: false, rate: 1 };
let heard = 0;
let end = Infinity;
let drawn = 0;
let frame = 0;
const listeners = new Set<() => void>();
const drawers = new Set<(time: number) => void>();

/// The position as last reported or set.
export const position = () => now;

/// The time to draw now.
function timeNow() {
  if (!now.playing) return now.time;
  const run = (Math.min(AHEAD, performance.now() - heard) / 1000) * now.rate;
  const time = Math.min(end, Math.max(0, now.time + run));
  const back = (drawn - time) * Math.sign(now.rate);
  return back > 0 && back < SLACK ? drawn : time;
}

function draw() {
  drawn = timeNow();
  drawers.forEach((f) => f(drawn));
}

function loop() {
  draw();
  frame = now.playing ? requestAnimationFrame(loop) : 0;
}

export function setPosition(next: Position) {
  now = next;
  heard = performance.now();
  listeners.forEach((f) => f());
  if (!now.playing) draw();
  else if (!frame) frame = requestAnimationFrame(loop);
}

/// Moves to `time`, playing or not as before.
export function moveTo(time: number) {
  drawn = time;
  setPosition({ ...now, time });
}

/// Where the timeline ends, which playing doesn't go past.
export function setEnd(time: number) {
  end = time;
}

/// Calls `draw` with the time now and on every frame it changes, until the
/// function returned is called.
export function onTime(draw: (time: number) => void): () => void {
  drawers.add(draw);
  draw(timeNow());
  return () => {
    drawers.delete(draw);
  };
}

function subscribe(changed: () => void) {
  listeners.add(changed);
  return () => {
    listeners.delete(changed);
  };
}

/// Something about the position, rendering again only when it changes.
export function usePlayback<T extends string | number | boolean | null>(pick: (position: Position) => T): T {
  return useSyncExternalStore(subscribe, () => pick(now));
}
