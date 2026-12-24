import { useRef } from "react";
import { LARGEST, SMALLEST } from "./placement";
import type { Placement, PlacementChange } from "./project";
import type { View } from "./view";

/// How near the frame's middle or edges a dragged picture sticks, pixels.
const SNAP = 7;
const CORNERS = ["nw", "ne", "se", "sw"] as const;

/// Handles over the selected clip's picture: drag it to move it, a corner to
/// resize it and the knob above to turn it. The picture itself is drawn
/// below the webview; this only outlines it, in the same place.
export function Placer({
  frame,
  size,
  home = { x: 0, y: 0 },
  view,
  placement: moved,
  turns,
  onTry: attempt,
  onPlace: place,
}: {
  /// The timeline's size, pixels.
  frame: { width: number; height: number };
  /// The picture's size at a scale of 1, as parts of the frame's.
  size: { width: number; height: number };
  /// Where its middle is when it isn't moved, from the frame's, as parts of
  /// the frame.
  home?: { x: number; y: number };
  view: View;
  placement: Placement;
  /// Turning on past half way round counts, as it changes over time.
  turns: boolean;
  /// Shows a placement while dragging; null puts it back.
  onTry: (placement: Placement | null) => void;
  onPlace: (change: PlacementChange) => void;
}) {
  // On screen it is where it is; what is kept is how far that is from home.
  const placement = { ...moved, x: moved.x + home.x, y: moved.y + home.y };
  const onTry = (p: Placement | null) => attempt(p && { ...p, x: p.x - home.x, y: p.y - home.y });
  const onPlace = ({ x, y, ...change }: PlacementChange) => place({ ...change, ...(x !== undefined && { x: x - home.x }), ...(y !== undefined && { y: y - home.y }) });
  const frameRef = useRef<HTMLDivElement>(null);
  const ratio = frame.width / frame.height;
  const [width, height] = [size.width * placement.scale, size.height * placement.scale];
  const { crop } = placement;

  const drag = (part: "move" | "size" | "turn") => (down: React.PointerEvent) => {
    if (down.button !== 0) return;
    down.preventDefault();
    down.stopPropagation();
    const box = frameRef.current!.getBoundingClientRect();
    const middle = { x: box.left + (0.5 + placement.x) * box.width, y: box.top + (0.5 + placement.y) * box.height };
    const reach = (e: { clientX: number; clientY: number }) => Math.hypot(e.clientX - middle.x, e.clientY - middle.y);
    const angle = (e: { clientX: number; clientY: number }) => (Math.atan2(e.clientY - middle.y, e.clientX - middle.x) * 180) / Math.PI;
    const pointer = down.pointerId;
    let change: Partial<Omit<Placement, "crop">> | null = null;

    /// Where the middle goes along one side of the frame: at the frame's
    /// middle, or with an edge on the frame's, when near.
    const settle = (at: number, size: number, pixels: number, free: boolean) => {
      if (free) return at;
      const stops = placement.rotation === 0 ? [0, (1 - size) / 2, (size - 1) / 2] : [0];
      return stops.find((s) => Math.abs(s - at) * pixels < SNAP) ?? at;
    };
    const move = (e: PointerEvent) => {
      if (e.pointerId !== pointer) return;
      if (!change && Math.hypot(e.clientX - down.clientX, e.clientY - down.clientY) < 3) return;
      const free = e.metaKey || e.ctrlKey;
      if (part === "move") {
        change = {
          x: settle(placement.x + (e.clientX - down.clientX) / box.width, width, box.width, free),
          y: settle(placement.y + (e.clientY - down.clientY) / box.height, height, box.height, free),
        };
      } else if (part === "size") {
        const scale = placement.scale * (reach(e) / Math.max(1, reach(down)));
        change = { scale: Math.min(LARGEST, Math.max(SMALLEST, scale)) };
      } else {
        let turned = placement.rotation + angle(e) - angle(down);
        if (e.shiftKey) turned = Math.round(turned / 15) * 15;
        else if (!free && Math.abs(turned - Math.round(turned / 90) * 90) < 2) turned = Math.round(turned / 90) * 90;
        const half = (a: number) => ((((a + 180) % 360) + 360) % 360) - 180;
        change = { rotation: turns ? placement.rotation + half(turned - placement.rotation) : half(turned) };
      }
      onTry({ ...placement, ...change });
    };
    const finish = (keep: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      if (!change) return;
      if (keep) onPlace(change);
      else onTry(null);
    };
    const up = (e: PointerEvent) => e.pointerId === pointer && finish(true);
    const cancel = () => finish(false);
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      finish(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };

  const vars = { "--ratio": ratio, "--zoom": view.zoom, "--x": view.x, "--y": view.y } as React.CSSProperties;
  const percent = (part: number) => `${part * 100}%`;
  return (
    <div className="guides placer" style={vars}>
      <div className="guide-frame" ref={frameRef}>
        <div
          className="place-picture"
          style={{
            width: percent(width),
            height: percent(height),
            left: percent(0.5 + placement.x - width / 2),
            top: percent(0.5 + placement.y - height / 2),
            transform: `rotate(${placement.rotation}deg)`,
          }}
        >
          <div
            className="place-box"
            style={{ inset: `${percent(crop.top)} ${percent(crop.right)} ${percent(crop.bottom)} ${percent(crop.left)}` }}
            onPointerDown={drag("move")}
            title="Drag to move; corners resize, and the knob turns"
          >
            <span className="place-turn" onPointerDown={drag("turn")} />
            {CORNERS.map((c) => (
              <span key={c} className={`place-corner ${c}`} onPointerDown={drag("size")} />
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
