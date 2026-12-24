// What the user is doing (what is selected, marked, tried…), the same in
// every window with panels of the main one. Each window changes it at once
// for itself and tells the others; one that has just opened asks the main
// window how things are.

import { useCallback, useSyncExternalStore, type Dispatch, type SetStateAction } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { position, setPosition, type Position } from "./playback";

const CHANGED = "shared://changed";
const HELLO = "shared://hello";
/// `to` is the one window it is for, when it answers that one's hello.
type Change = { from: string; values: Record<string, unknown>; to?: string; position?: Position };

const self = getCurrentWindow().label;
const values = new Map<string, unknown>();
const listeners = new Set<() => void>();
let unsent = new Map<string, unknown>();
let sending = false;

/// Sets, which JSON has no way to say.
const pack = (v: unknown) => (v instanceof Set ? { set: [...v] } : v);
const unpack = (v: unknown) => (v && typeof v === "object" && "set" in v && Array.isArray(v.set) ? new Set(v.set) : v);

/// Sends what changed since the last one went out, so that a drag sends
/// only where it has got to.
async function send() {
  if (sending) return;
  sending = true;
  while (unsent.size) {
    const change: Change = { from: self, values: Object.fromEntries(unsent) };
    unsent = new Map();
    await emit(CHANGED, change).catch(() => {});
  }
  sending = false;
}

function put(key: string, value: unknown) {
  if (Object.is(values.get(key), value)) return;
  values.set(key, value);
  unsent.set(key, pack(value));
  listeners.forEach((f) => f());
  queueMicrotask(send);
}

/// Follows the other windows, until the function returned is called.
export function followShared(): () => void {
  const changes = listen<Change>(CHANGED, ({ payload: { from, values: news, to, position: at } }) => {
    if (from === self || (to && to !== self)) return;
    if (at) setPosition(at);
    for (const [key, value] of Object.entries(news)) values.set(key, unpack(value));
    listeners.forEach((f) => f());
  });
  const hello = () => emit(HELLO, self).catch(() => {});
  const hellos = listen<string>(HELLO, ({ payload: from }) => {
    if (from === self) return;
    // The main window has just started, after this one.
    if (from === "main") return void hello();
    if (self !== "main") return;
    const all = Object.fromEntries([...values].map(([k, v]) => [k, pack(v)]));
    const answer: Change = { from: self, to: from, values: all, position: position() };
    emit(CHANGED, answer).catch(() => {});
  });
  Promise.all([changes, hellos]).then(hello);
  return () => {
    changes.then((f) => f());
    hellos.then((f) => f());
  };
}

function subscribe(changed: () => void) {
  listeners.add(changed);
  return () => {
    listeners.delete(changed);
  };
}

/// State under `key` that every window has. `initial` must be the same
/// value each time, or a function making it.
export function useShared<T>(key: string, initial: T | (() => T)): [T, Dispatch<SetStateAction<T>>] {
  if (!values.has(key)) values.set(key, initial instanceof Function ? initial() : initial);
  const value = useSyncExternalStore(subscribe, () => values.get(key) as T);
  const set = useCallback(
    (next: SetStateAction<T>) => put(key, next instanceof Function ? next(values.get(key) as T) : next),
    [key],
  );
  return [value, set];
}
