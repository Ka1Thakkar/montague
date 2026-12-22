// Panels in windows of their own (see src-tauri/src/panels.rs).

import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Carried } from "./carry";

/// The panels a window shows by itself, sharing what the user is doing with
/// the main one.
const PANELS = ["timeline", "inspector", "media", "script"] as const;
export type Panel = (typeof PANELS)[number];
export const isPanel = (label: string): label is Panel => (PANELS as readonly string[]).includes(label);

/// Which panels are in windows of their own; the agent's may be too.
export function useAway(fail: (e: unknown) => void) {
  const [away, setAway] = useState<(Panel | "agent")[]>([]);
  useEffect(() => {
    let heard = false;
    const changes = listen<(Panel | "agent")[]>("panels://changed", (e) => {
      heard = true;
      setAway(e.payload);
    });
    // The remembered window layout may have opened some at startup.
    changes
      .then(() => invoke<(Panel | "agent")[]>("panels_open"))
      .then((open) => !heard && setAway(open))
      .catch(fail);
    return () => {
      changes.then((f) => f());
    };
  }, [fail]);
  return away;
}

/// Only macOS is sure to say where windows and the pointer are on the
/// desktop, which dragging between windows needs.
export const CARRIES = navigator.userAgent.includes("Mac");

/// Where this page's top left corner is on the desktop, in the points that
/// pointer events' `screenX` and `screenY` count.
async function pageOrigin() {
  const self = getCurrentWindow();
  const [at, size, scale] = await Promise.all([self.innerPosition(), self.innerSize(), self.scaleFactor()]);
  // The webview may run up under the title bar while the page starts below.
  return { x: at.x / scale, y: at.y / scale + Math.max(0, size.height / scale - window.innerHeight) };
}

/// Something dragged from the media in another window: where on the desktop,
/// and whether it was let go there.
export type Carry = { item: Carried; x: number; y: number; done: boolean };

/// Calls `over` with where in this page a drag from another window is, and
/// with null when it ends elsewhere.
export function useCarryIn(carry: Carry | null, active: boolean, over: (at: Carry | null) => void) {
  const origin = useRef<ReturnType<typeof pageOrigin> | null>(null);
  const latest = useRef(over);
  latest.current = over;
  useEffect(() => {
    if (!active) return;
    if (!carry) {
      if (origin.current) latest.current(null);
      origin.current = null;
      return;
    }
    // Let go before there was anywhere to drop it.
    if (carry.done && !origin.current) return;
    let current = true;
    origin.current ??= pageOrigin();
    origin.current.then((o) => current && latest.current({ ...carry, x: carry.x - o.x, y: carry.y - o.y })).catch(() => {});
    return () => {
      current = false;
    };
  }, [carry, active]);
}
