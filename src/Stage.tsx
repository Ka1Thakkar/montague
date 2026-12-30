// The panels, each where the arrangement has it. They are placed rather than
// nested, so that one that moves is still the same and loses nothing.

import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { arranged, dragged, toStart, type Box, type Gap, type PaneId, type Tree } from "./layouts";
import { PANELS } from "./Splitter";

const at = ({ x, y, width, height }: Box) => ({ left: x, top: y, width, height });

export function Stage({
  tree: kept,
  gone,
  panes,
  onTree,
}: {
  tree: Tree;
  /// The panels that aren't here.
  gone: readonly PaneId[];
  /// What each one is, in the order Tab goes through them. `always` stays
  /// while it is out of sight.
  panes: { id: PaneId; className?: string; always?: boolean; content: ReactNode }[];
  /// The sizes were changed.
  onTree: (tree: Tree) => void;
}) {
  const root = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  /// As it is while a gap is dragged.
  const [live, setLive] = useState<Tree | null>(null);
  const tree = live ?? kept;
  const missing = gone.join();
  const { panes: places, gaps } = useMemo(() => (size ? arranged(tree, gone, { x: 0, y: 0, ...size }) : { panes: [], gaps: [] }), [tree, missing, size]);

  useLayoutEffect(() => {
    const el = root.current!;
    const measure = () => setSize((s) => (s?.width === el.clientWidth && s.height === el.clientHeight ? s : { width: el.clientWidth, height: el.clientHeight }));
    measure();
    // In the same frame, so the panels are never behind the window.
    const observer = new ResizeObserver(() => flushSync(measure));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  // The picture has to follow its hole, even one that only moved.
  useLayoutEffect(() => {
    window.dispatchEvent(new Event(PANELS));
  }, [places]);

  return (
    <div className="stage" ref={root}>
      {panes.map(({ id, className, always, content }) => {
        const place = places.find((p) => p.front === id);
        if (!place && !always && size) return null;
        return (
          <div key={id} className={className ? `pane ${className}` : "pane"} data-pane={id} hidden={!place} style={place && at(place.box)}>
            {content}
          </div>
        );
      })}
      {gaps.map((gap) => (
        <GapBar key={`${gap.path.join()}:${gap.before}`} gap={gap} tree={tree} onLive={setLive} onTree={onTree} />
      ))}
    </div>
  );
}

/// Drag it to resize what is either side; double-click for the size that
/// starts with.
function GapBar({ gap, tree, onLive, onTree }: { gap: Gap; tree: Tree; onLive: (tree: Tree | null) => void; onTree: (tree: Tree) => void }) {
  const across = gap.way === "column";
  const grab = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget;
    const from = across ? e.clientY : e.clientX;
    let to: Tree | null = null;
    const move = (m: PointerEvent) => onLive((to = dragged(tree, gap, (across ? m.clientY : m.clientX) - from)));
    const done = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("lostpointercapture", done);
      if (to) onTree(to);
      onLive(null);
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
    onTree(dragged(tree, gap, by * (e.shiftKey ? 40 : 10)));
  };
  const [size, least] = [Math.round(gap.sizes[gap.before]), Math.round(gap.least[gap.before])];
  return (
    <div
      className={across ? "splitter across" : "splitter"}
      style={at(gap.box)}
      role="separator"
      tabIndex={0}
      aria-orientation={across ? "horizontal" : "vertical"}
      aria-label="Resize the panels on either side"
      aria-valuenow={size}
      aria-valuemin={least}
      aria-valuemax={Math.round(size + gap.sizes[gap.after] - gap.least[gap.after])}
      onPointerDown={grab}
      onDoubleClick={() => onTree(dragged(tree, gap, toStart(tree, gap)))}
      onKeyDown={key}
    />
  );
}
