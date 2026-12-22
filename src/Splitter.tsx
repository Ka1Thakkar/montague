// The gaps between panels, dragged to resize them.

import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import { usePref } from "./prefs";

/// Each panel's size, px: as it starts, the least and the most.
const SIZES = { media: [272, 220, 520], side: [340, 280, 620], timeline: [340, 170, 760] } as const;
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

/// The panels' sizes, set on `root` as --media, --side and --timeline.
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
  const { media, side, timeline } = layout;
  useLayoutEffect(() => {
    show("media", media);
    show("side", side);
    show("timeline", timeline);
  }, [show, media, side, timeline]);
  /// Resizes a panel; `keep` remembers it.
  const resize = useCallback(
    (name: Sized, size: number, keep: boolean) => {
      show(name, fit(name, size));
      if (keep) save({ ...latest.current, [name]: fit(name, size) });
    },
    [show, save],
  );
  /// Every panel's size at once, those left out as they start.
  const arrange = useCallback((sizes: Partial<Layout>) => save(parse(JSON.stringify(sizes))), [save]);
  return { layout, resize, arrange };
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
  const across = name === "timeline";
  const root = useRef<HTMLDivElement>(null);
  const size = () => {
    const panel = side === "before" ? root.current?.previousElementSibling : root.current?.nextElementSibling;
    const box = panel?.getBoundingClientRect();
    return box ? (across ? box.height : box.width) : SIZES[name][0];
  };
  const toward = side === "before" ? 1 : -1;
  const grab = (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = root.current!;
    const [from, start] = [across ? e.clientY : e.clientX, size()];
    let to = start;
    const move = (m: PointerEvent) => {
      to = start + ((across ? m.clientY : m.clientX) - from) * toward;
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
    const by = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
    if (!by || across !== (e.key === "ArrowUp" || e.key === "ArrowDown")) return;
    e.preventDefault();
    e.stopPropagation();
    onResize(name, size() + by * toward * (e.shiftKey ? 40 : 10), true);
  };
  return (
    <div
      ref={root}
      className={across ? "splitter across" : "splitter"}
      role="separator"
      tabIndex={0}
      aria-orientation={across ? "horizontal" : "vertical"}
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
