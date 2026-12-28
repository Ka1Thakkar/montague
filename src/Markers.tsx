// The markers on the timeline's ruler: moments of the footage, the user's own
// and the script's. The user's can be named, dragged and deleted.

import { useEffect, useMemo, useRef, useState } from "react";
import { markerTimes, secs, type Edit, type Marker, type Project } from "./project";

/// The room the menu takes, px, to keep it inside the window.
const MENU = { width: 180, height: 66 };
/// A press becomes a drag after moving this far, px.
const DRAG_PX = 3;

/// Whether a marker is the user's own, and not the script's.
export const isOwn = (marker: Marker) => !marker.cue && marker.length == null;

type Shown = { key: string; t: number; marker: Marker };

export function Markers({
  project,
  pps,
  fps,
  duration,
  picture,
  naming,
  onNaming,
  onSeek,
  onEdit,
}: {
  project: Project;
  pps: number;
  fps: number;
  duration: number;
  /// They can only be gone to.
  picture: boolean;
  /// The marker whose name is being typed.
  naming: number | null;
  onNaming: (marker: number | null) => void;
  onSeek: (time: number) => void;
  onEdit: (edit: Edit) => void;
}) {
  /// Each wherever it shows, in timeline seconds.
  const shown = useMemo(() => project.markers.flatMap((marker) => markerTimes(project, marker).map((t, i): Shown => ({ key: `${marker.id}-${i}`, t: secs(t), marker }))), [project]);
  const [moved, setMoved] = useState<{ key: string; t: number } | null>(null);
  // The project has it, or something else happened to it.
  useEffect(() => setMoved(null), [project]);
  const [menu, setMenu] = useState<{ marker: Marker; x: number; y: number } | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!menu) return;
    panel.current?.querySelector("button")?.focus();
    const away = (e: PointerEvent) => !panel.current?.contains(e.target as Node) && setMenu(null);
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setMenu(null);
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [menu]);
  /// Stops the drag going on, for when this goes away in the middle of it.
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  const remove = (marker: Marker) => onEdit({ kind: "removeMarker", marker: marker.id });
  const grab = (e: React.PointerEvent, { key, t, marker }: Shown) => {
    e.stopPropagation();
    if (e.button !== 0) return;
    onSeek(t);
    if (picture || !isOwn(marker)) return;
    const [x0, pointer] = [e.clientX, e.pointerId];
    let to: number | null = null;
    const move = (m: PointerEvent) => {
      if (m.pointerId !== pointer || (to === null && Math.abs(m.clientX - x0) < DRAG_PX)) return;
      to = Math.min(duration - 1 / fps, Math.max(0, Math.round((t + (m.clientX - x0) / pps) * fps) / fps));
      setMoved({ key, t: to });
      // To see the moment it would be on.
      onSeek(to);
    };
    const finish = (keep: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", esc, true);
      stop.current = null;
      setMoved(null);
      if (to === null) return;
      if (!keep) onSeek(t);
      else if (Math.abs(to - t) > 0.5 / fps) onEdit({ kind: "setMarker", marker: marker.id, to });
    };
    const up = (u: PointerEvent) => u.pointerId === pointer && finish(true);
    const cancel = () => finish(false);
    const esc = (k: KeyboardEvent) => {
      if (k.key !== "Escape") return;
      k.preventDefault();
      k.stopPropagation();
      finish(false);
    };
    stop.current = cancel;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", esc, true);
  };

  const named = naming === null || picture ? undefined : shown.find((s) => s.marker.id === naming);
  return (
    <>
      {shown.map((s) => {
        const { key, t, marker } = s;
        const own = isOwn(marker);
        const what = marker.cue ? `Cue ${marker.cue.number}: ${marker.label}` : marker.label;
        return (
          <button
            key={key}
            className={`tl-marker${marker.cue ? " cue" : own ? " own" : ""}`}
            style={{ left: (moved?.key === key ? moved.t : t) * pps }}
            title={own && !picture ? `${what}\nDrag to move it, double-click to rename it` : what}
            aria-label={what}
            onPointerDown={(e) => grab(e, s)}
            onClick={(e) => e.detail === 0 && onSeek(t)}
            onDoubleClick={() => own && !picture && onNaming(marker.id)}
            onKeyDown={(e) => {
              if (picture || (e.key !== "Delete" && e.key !== "Backspace")) return;
              // Not the selected clips.
              e.preventDefault();
              e.stopPropagation();
              remove(marker);
            }}
            onContextMenu={(e) => {
              e.preventDefault();
              if (picture) return;
              // From the keyboard there is no pointer to open it at.
              const box = e.currentTarget.getBoundingClientRect();
              setMenu({ marker, x: e.clientX || box.left, y: e.clientY || box.bottom });
            }}
          >
            {marker.cue?.number}
          </button>
        );
      })}
      {named && <Name key={naming} marker={named.marker} left={named.t * pps} onNaming={onNaming} onEdit={onEdit} />}
      {menu && (
        <div
          className="menu at"
          role="menu"
          aria-label={menu.marker.label}
          ref={panel}
          onPointerDown={(e) => e.stopPropagation()}
          style={{ left: Math.max(0, Math.min(menu.x, window.innerWidth - MENU.width)), top: menu.y + MENU.height > window.innerHeight ? menu.y - MENU.height : menu.y }}
        >
          {isOwn(menu.marker) && (
            <button
              role="menuitem"
              onClick={() => {
                setMenu(null);
                onNaming(menu.marker.id);
              }}
            >
              Rename
            </button>
          )}
          <button
            role="menuitem"
            onClick={() => {
              setMenu(null);
              remove(menu.marker);
            }}
          >
            Delete
          </button>
        </div>
      )}
    </>
  );
}

function Name({ marker, left, onNaming, onEdit }: { marker: Marker; left: number; onNaming: (marker: number | null) => void; onEdit: (edit: Edit) => void }) {
  const [name, setName] = useState(marker.label);
  /// The change was given up with Escape.
  const gaveUp = useRef(false);
  return (
    <input
      className="tl-marker-name"
      type="text"
      autoFocus
      aria-label="Marker name"
      style={{ left }}
      value={name}
      onPointerDown={(e) => e.stopPropagation()}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setName(e.currentTarget.value)}
      onBlur={() => {
        const label = name.trim();
        if (!gaveUp.current && label && label !== marker.label) onEdit({ kind: "setMarker", marker: marker.id, label });
        onNaming(null);
      }}
      onKeyDown={(e) => {
        // Leaving the field is what renames, so it happens once.
        if (e.key === "Enter") e.currentTarget.blur();
        else if (e.key === "Escape") {
          e.stopPropagation();
          gaveUp.current = true;
          e.currentTarget.blur();
        }
      }}
    />
  );
}
