// The gaps between the parts of the Script page, dragged to resize them. For
// those between panels, see Stage.tsx.

import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import { usePref } from "./prefs";

/// Each panel's size, px: as it starts, the least and the most.
const SIZES = { side: [340, 240, 620], scripts: [210, 140, 420], cues: [320, 200, 560] } as const;
export type Sized = keyof typeof SIZES;
/// Sent to the window when panels may have moved.
export const PANELS = "panels";
type Layout = Record<Sized, number>;
const NAMES = Object.keys(SIZES) as Sized[];

const fit = (name: Sized, size: number) => Math.round(Math.min(SIZES[name][2], Math.max(SIZES[name][1], size)));

function parse(raw: string | null): Layout {
  let saved: Partial<Layout> = {};
  try {
    saved = JSON.parse(raw ?? "{}") ?? {};
  } catch {
    // Corrupt: start as new.
  }
  return Object.fromEntries(NAMES.map((n) => [n, fit(n, Number(saved[n]) || SIZES[n][0])])) as Layout;
}

/// The panels' sizes, set on `root` as --scripts, --cues and so on.
export function useLayout(root: RefObject<HTMLElement | null>) {
  const [layout, save] = usePref("montague.layout", parse, JSON.stringify);
  const latest = useRef(layout);
  latest.current = layout;
  const show = useCallback(
    (name: Sized, size: number) => {
      root.current?.style.setProperty(`--${name}`, `${size}px`);
      window.dispatchEvent(new Event(PANELS));
    },
    [root],
  );
  // Only when they change: drawing again mid-drag must not put them back.
  const sizes = JSON.stringify(layout);
  useLayoutEffect(() => {
    for (const n of NAMES) show(n, latest.current[n]);
  }, [show, sizes]);
  /// Resizes a panel; `keep` remembers it.
  const resize = useCallback(
    (name: Sized, size: number, keep: boolean) => {
      show(name, fit(name, size));
      if (keep) save({ ...latest.current, [name]: fit(name, size) });
    },
    [show, save],
  );
  return { layout, resize };
}

/// The gap beside the panel `name`, which is `side` of it. Double-click for
/// the size it started with.
export function Splitter({
  name,
  side,
  label,
  now,
  onResize,
}: {
  name: Sized;
  side: "before" | "after";
  label: string;
  /// The panel's size, px.
  now: number;
  onResize: (name: Sized, size: number, keep: boolean) => void;
}) {
  const root = useRef<HTMLDivElement>(null);
  const size = () => {
    const panel = side === "before" ? root.current?.previousElementSibling : root.current?.nextElementSibling;
    const box = panel?.getBoundingClientRect();
    return box ? box.width : SIZES[name][0];
  };
  const toward = side === "before" ? 1 : -1;
  const grab = (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = root.current!;
    const [from, start] = [e.clientX, size()];
    let to = start;
    const move = (m: PointerEvent) => {
      to = start + (m.clientX - from) * toward;
      onResize(name, to, false);
    };
    const done = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("lostpointercapture", done);
      if (to !== start) onResize(name, to, true);
    };
    el.setPointerCapture(e.pointerId);
    el.addEventListener("pointermove", move);
    el.addEventListener("lostpointercapture", done);
  };
  const key = (e: React.KeyboardEvent) => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (!by) return;
    e.preventDefault();
    e.stopPropagation();
    onResize(name, size() + by * toward * (e.shiftKey ? 40 : 10), true);
  };
  return (
    <div
      ref={root}
      className="splitter"
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={now}
      aria-valuemin={SIZES[name][1]}
      aria-valuemax={SIZES[name][2]}
      onPointerDown={grab}
      onDoubleClick={() => onResize(name, SIZES[name][0], true)}
      onKeyDown={key}
    />
  );
}
