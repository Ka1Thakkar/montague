/// The waveforms and pictures drawn on timeline clips, fetched as they come
/// into view and kept while the app runs.
import { invoke } from "@tauri-apps/api/core";

/// Matches index/peaks.rs.
export const PEAKS_PER_SECOND = 200;
/// Pictures kept, about 80 KB each.
const KEEP = 1500;
/// Pictures fetched at once.
const AT_ONCE = 2;

type Kind = "waveform" | "picture";
const listeners = new Map<string, Set<() => void>>();
/// Those to call before the next frame, once each however much arrives.
const due = new Set<() => void>();

/// Calls `redraw` when more of that kind can be drawn for the file at `path`.
export function onMedia(kind: Kind, path: string, redraw: () => void) {
  const key = `${kind} ${path}`;
  const set = listeners.get(key) ?? new Set();
  listeners.set(key, set.add(redraw));
  return () => {
    set.delete(redraw);
    due.delete(redraw);
  };
}
function changed(kind: Kind, path: string) {
  if (!due.size)
    requestAnimationFrame(() => {
      const now = [...due];
      due.clear();
      for (const redraw of now) redraw();
    });
  listeners.get(`${kind} ${path}`)?.forEach((redraw) => due.add(redraw));
}

const waveforms = new Map<string, Uint8Array | null>();

/// The file's sound levels, 200 a second, once they are known.
export function waveform(path: string): Uint8Array | null {
  const known = waveforms.get(path);
  if (known !== undefined) return known;
  waveforms.set(path, null);
  invoke<ArrayBuffer>("clip_waveform", { media: path })
    .then((bytes) => {
      waveforms.set(path, new Uint8Array(bytes));
      changed("waveform", path);
    })
    // Drawn without one; the preview says what's wrong with the file.
    .catch(() => {});
  return null;
}

type Picture = { image: ImageBitmap | null; round: number };
/// By path and time, the one used longest ago first.
const pictures = new Map<string, Picture>();
/// Counts up when a file's pictures should be fetched again.
const rounds = new Map<string, number>();
/// What each clip in view still needs.
const wanted = new Map<object, { path: string; times: number[] }>();
const fetching = new Set<string>();

const keyOf = (path: string, time: number) => `${Math.round(time * 1000)} ${path}`;

/// The file's frame at `time`, if it is here.
export function picture(path: string, time: number): ImageBitmap | null {
  const key = keyOf(path, time);
  const found = pictures.get(key);
  if (!found) return null;
  pictures.delete(key);
  pictures.set(key, found);
  return found.image;
}

/// The pictures `owner` shows. Those that aren't here are fetched, and what
/// it wanted before is dropped.
export function want(owner: object, path: string, times: number[]) {
  const round = rounds.get(path) ?? 0;
  const missing = times.filter((t) => pictures.get(keyOf(path, t))?.round !== round);
  if (missing.length) wanted.set(owner, { path, times: missing });
  else wanted.delete(owner);
  fetchNext();
}

export function wantNothing(owner: object) {
  wanted.delete(owner);
}

/// Fetches the file's pictures again, as there is now a better source.
export function refreshPictures(path: string) {
  rounds.set(path, (rounds.get(path) ?? 0) + 1);
  changed("picture", path);
}

/// Gives a file that couldn't be read another try.
export function retryMedia(path: string) {
  if (!waveforms.get(path)) waveforms.delete(path);
  changed("waveform", path);
  refreshPictures(path);
}

function fetchNext() {
  for (const { path, times } of wanted.values()) {
    const round = rounds.get(path) ?? 0;
    for (const time of times) {
      if (fetching.size >= AT_ONCE) return;
      const key = keyOf(path, time);
      if (fetching.has(key) || pictures.get(key)?.round === round) continue;
      fetching.add(key);
      invoke<ArrayBuffer>("clip_picture", { media: path, time })
        .then((bytes) => createImageBitmap(new Blob([bytes], { type: "image/jpeg" })))
        // Not asked for again: it would fail again.
        .catch(() => pictures.get(key)?.image ?? null)
        .then((image) => {
          fetching.delete(key);
          const before = pictures.get(key)?.image;
          if (before !== image) before?.close();
          pictures.delete(key);
          pictures.set(key, { image, round });
          for (const [oldest, { image }] of pictures) {
            if (pictures.size <= KEEP) break;
            image?.close();
            pictures.delete(oldest);
          }
          changed("picture", path);
          fetchNext();
        });
    }
  }
}
