// The zooms, on a lane of their own above the tracks, with a tick at each
// click of a recording.

import { memo, useEffect, useRef, useState } from "react";
import { Icon, KindIcon } from "./Icon";
import { position } from "./playback";
import { FLICKS_PER_SECOND, secs, speedOf, type Clip, type Edit, type Project, type Zoom } from "./project";
import { family, roomFor, setZooms, SHORTEST, shownFrom, swapped, withNew, zoomable, zoomsOf, type Clicks, type PickedZoom } from "./zooms";

/// A press becomes a drag after moving this far, px.
const DRAG_PX = 3;

type Props = {
  project: Project;
  clicks: Clicks;
  pps: number;
  fps: number;
  width: number;
  /// The part of the timeline in view, seconds.
  first: number;
  last: number;
  picked: PickedZoom | null;
  onPick: (zoom: PickedZoom | null) => void;
  onSeek: (time: number) => void;
  onEdit: (edit: Edit) => void;
};

/// Whether there is anything for the lane to show.
export const hasZooms = (project: Project, clicks: Clicks) => zoomable(project).some(({ clip }) => clicks.has(clip.media) || zoomsOf(clip).length > 0);

export const ZoomLane = memo(function ZoomLane({ project, clicks, pps, fps, width, first, last, picked, onPick, onSeek, onEdit }: Props) {
  /// The zoom being dragged, as it would be.
  const [moved, setMoved] = useState<{ clip: number; index: number; zoom: Zoom } | null>(null);
  // The project has it, or changed some other way.
  useEffect(() => setMoved(null), [project]);
  /// Whether the press began on an empty place: one let go away from the zoom
  /// it began on is a click on the lane too.
  const empty = useRef(false);
  const shown = zoomable(project).filter(({ clip }) => secs(clip.start + clip.duration) >= first && secs(clip.start) <= last);
  /// The clips that have the zooms of the one with this id in common with it.
  const sharing = (id: number | undefined) => {
    const clip = project.tracks.flatMap((t) => t.clips).find((c) => c.id === id);
    return clip ? family(project, clip) : [];
  };
  const [moving, chosen] = [sharing(moved?.clip), sharing(picked?.clip)];

  const grab = (clip: Clip, index: number, part: "body" | "start" | "end") => (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const [x0, pointer] = [e.clientX, e.pointerId];
    const zoom = zoomsOf(clip)[index];
    const [least, most] = roomFor(project, clip, index);
    const speed = speedOf(clip);
    // Backwards, what is on the left is what comes later in the media.
    const end = part === "body" ? "body" : (part === "start") === speed > 0 ? "from" : "to";
    const shortest = Math.min(SHORTEST * FLICKS_PER_SECOND, zoom.to - zoom.from);
    let next: Zoom | null = null;
    const move = (m: PointerEvent) => {
      if (m.pointerId !== pointer || (!next && Math.abs(m.clientX - x0) < DRAG_PX)) return;
      const by = ((m.clientX - x0) / pps) * speed * FLICKS_PER_SECOND;
      const within = (v: number, low: number, high: number) => Math.round(Math.min(high, Math.max(low, v)));
      if (end === "from") next = { ...zoom, from: within(zoom.from + by, least, zoom.to - shortest) };
      else if (end === "to") next = { ...zoom, to: within(zoom.to + by, zoom.from + shortest, most) };
      else {
        const from = within(zoom.from + by, least, most - (zoom.to - zoom.from));
        next = { ...zoom, from, to: from + zoom.to - zoom.from };
      }
      setMoved({ clip: clip.id, index, zoom: next });
    };
    const finish = (keep: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      if (!keep) return setMoved(null);
      onPick({ clip: clip.id, index });
      if (next && (next.from !== zoom.from || next.to !== zoom.to)) {
        onEdit(setZooms(project, clip, swapped(zoomsOf(clip), index, next)));
        // It goes back if the edit didn't go in.
        setTimeout(() => setMoved((m) => (m?.zoom === next ? null : m)), 800);
      } else {
        setMoved(null);
        // To see what is changed of it.
        const span = shownFrom(clip, zoom.from, zoom.to);
        const now = position().time;
        if (!next && span && (now < span[0] || now >= span[1])) onSeek(Math.round(((span[0] + span[1]) / 2) * fps) / fps);
      }
    };
    const up = (u: PointerEvent) => u.pointerId === pointer && finish(true);
    const cancel = (c: PointerEvent) => c.pointerId === pointer && finish(false);
    const key = (k: KeyboardEvent) => {
      if (k.key !== "Escape") return;
      k.preventDefault();
      k.stopPropagation();
      finish(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };

  const add = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!empty.current || e.target !== e.currentTarget) return;
    const at = (e.clientX - e.currentTarget.getBoundingClientRect().left) / pps;
    for (const { clip, track } of zoomable(project)) {
      if (track.locked || at < secs(clip.start) || at >= secs(clip.start + clip.duration) || speedOf(clip) === 0) continue;
      const made = withNew(project, clip, at, fps, clicks.get(clip.media));
      if (!made) return;
      onEdit(setZooms(project, clip, made.zooms));
      onPick({ clip: clip.id, index: made.index });
      return;
    }
  };

  return (
    <div className="tl-row zooms">
      <div className="tl-head">
        <KindIcon kind="plain" icon="zoom" />
        <span className="tl-head-name">Zooms</span>
      </div>
      <div className="tl-lane" style={{ width }} title="Click an empty place to zoom in there" onPointerDownCapture={(e) => (empty.current = e.target === e.currentTarget)} onClick={add}>
        {shown.flatMap(({ clip }) =>
          (clicks.get(clip.media) ?? []).map((c, i) => {
            const at = shownFrom(clip, c.t * FLICKS_PER_SECOND, c.t * FLICKS_PER_SECOND + 1);
            return at && <span key={`${clip.id}-${i}`} className="tl-click" style={{ left: at[0] * pps }} />;
          }),
        )}
        {shown.flatMap(({ clip, track }) =>
          zoomsOf(clip).map((own, index) => {
            const zoom = moved?.index === index && moving.includes(clip.id) ? moved.zoom : own;
            const at = shownFrom(clip, zoom.from, zoom.to);
            if (!at) return null;
            const on = picked?.index === index && chosen.includes(clip.id);
            const what = `Zoom ${zoom.by.toFixed(1)}×${zoom.follow ? ", following the pointer" : ""}`;
            return (
              <button
                key={`${clip.id}-${index}`}
                className={`tl-zoomed${track.locked ? " locked" : ""}`}
                aria-pressed={on}
                aria-label={what}
                title={`${what}\nDrag to move it, or its ends`}
                style={{ left: at[0] * pps, width: Math.max(4, (at[1] - at[0]) * pps - 1) }}
                onPointerDown={grab(clip, index, "body")}
                // From the keyboard; the pointer has already picked it.
                onClick={(e) => e.detail === 0 && onPick({ clip: clip.id, index })}
              >
                <i className="start" onPointerDown={grab(clip, index, "start")} />
                <Icon name={zoom.follow ? "pointer" : "place"} />
                <span>{zoom.by.toFixed(1)}×</span>
                <i className="end" onPointerDown={grab(clip, index, "end")} />
              </button>
            );
          }),
        )}
      </div>
    </div>
  );
});
