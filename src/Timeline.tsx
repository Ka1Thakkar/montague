import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Filmstrip, NARROW, Waveform } from "./ClipArt";
import { Icon, KindIcon, type IconName } from "./Icon";
import { kindOf, KINDS, role, type Role } from "./kinds";
import { keyTimes, type Prop } from "./keys";
import { onTime, position, usePlayback } from "./playback";
import { Markers } from "./Markers";
import { Recorded } from "./VoiceBar";
import type { Span } from "./review";
import type { Carried } from "./carry";
import { hasZooms, ZoomLane } from "./ZoomLane";
import type { Clicks, PickedZoom } from "./zooms";
import { joins, passages, suits, type Join } from "./transitions";
import { DUCK, isDrawn, baseName, Clip, clipName, sourceOut, speedName, speedOf, type Cut, type Edit, filled, FLICKS_PER_SECOND, markerTimes, type Media, Project, secs, Track } from "./project";

/// Width of the track name column, px.
const HEAD = 146;
/// Heights, px: the footage has the most room, titles need little.
const ROW = { main: 78, video: 50, titles: 30, subtitles: 30, sound: 46, music: 38 } as const;
/// Clips are drawn in steps of this while scrolling, px, and only those in
/// view exist.
const STRETCH = 480;
/// Ruler label spacing never gets tighter than this, px.
const LABEL_GAP = 90;
const STEPS = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600];
/// A drag snaps to the playhead and clip edges within this distance, px.
const SNAP_PX = 8;
/// How long a title or a card is when it's added, seconds (see session.rs).
const TITLE_SECS = 4;
/// A press on a clip becomes a drag after moving this far, px.
const DRAG_PX = 3;

const ROLL = "Drag to trim; ⌥-drag to move the cut between two clips";

type Part = "body" | "start" | "end";

/// What a drag in progress would do, shown before it is sent.
type Drag =
  | { kind: "move"; ids: Set<number>; by: number; track: number | null; snap: number | null }
  | { kind: "trim"; id: number; edge: "start" | "end"; to: number; snap: number | null }
  /// `by` is how much later in their media they would start, seconds of the
  /// timeline.
  | { kind: "slip"; ids: Set<number>; by: number; snap: null }
  /// The cut between two clips.
  | { kind: "roll"; left: number; right: number; to: number; snap: number | null };

/// Which end of a clip the drag moves, and to when.
const trimOf = (drag: Drag | null, id: number) =>
  drag?.kind === "trim" && drag.id === id
    ? { edge: drag.edge, to: drag.to }
    : drag?.kind === "roll" && (drag.left === id || drag.right === id)
      ? { edge: drag.left === id ? ("end" as const) : ("start" as const), to: drag.to }
      : null;

/// Where a file dragged from the project's media would land: on `track`, or
/// where there is room when null.
/// Where something dragged here would land; a transition, at `join`.
export type Drop = { track: number | null; at: number; join?: Join };

type Props = {
  project: Project;
  duration: number;
  fps: number;
  selection: Set<number>;
  onSelect: (selection: Set<number>) => void;
  /// Seek to a timeline time (repeatedly while dragging).
  onSeek: (time: number) => void;
  /// Trims and moves made by dragging clips.
  onEdit: (edit: Edit) => void;
  /// A transition was clicked: the one at this end of this clip.
  onTransition: (clip: number, edge: "start" | "end") => void;
  /// Where recordings are clicked, and the zoom picked.
  clicks: Clicks;
  zoom: PickedZoom | null;
  onZoom: (zoom: PickedZoom | null) => void;
  /// Range marks, timeline seconds.
  marks: { in: number | null; out: number | null };
  /// The marker whose name is being typed.
  naming: number | null;
  onNaming: (marker: number | null) => void;
  /// Changes when a different project is loaded, to zoom it to fit.
  fitKey: string;
  /// What cuts took out, each marked where it was, to bring back.
  cuts: Cut[];
  /// What an agent's proposals would remove, or have added.
  changes: { kind: "removed" | "added"; spans: Span[] } | null;
  /// `project` is how the timeline would be: it plays, but nothing on it
  /// can be moved.
  picture: boolean;
  /// Set to what says where a file held at a point on the page would land;
  /// null when it can't.
  dropAt: React.RefObject<((x: number, y: number, item: Carried) => Drop | null) | null>;
  /// The file being dragged here, and where it would land.
  dropping: (Drop & { item: Carried }) | null;
  /// The strip that says which timeline is open.
  tabs: ReactNode;
  /// Buttons for the bar above it, and what goes under that bar.
  tools: ReactNode;
  /// Those for the selected clips, which stay near them.
  clipTools: ReactNode;
  /// In a window of its own, with the tools for its title bar.
  solo: boolean;
  onDetach?: () => void;
  /// Moves the panel.
  grip?: ReactNode;
  notice: ReactNode;
  /// Where on the timeline a voice-over is being recorded from, seconds.
  recording?: number;
};

const slippable = (project: Project, clip: Clip) => !isDrawn(clip) && speedOf(clip) !== 0 && !!project.media[String(clip.media)] && !project.media[String(clip.media)].still;

/// How much more a clip has to show before and after what it plays, seconds
/// of the timeline. Without end for what is the same throughout.
function moreOf(project: Project, clip: Clip) {
  if (!slippable(project, clip)) return { before: Infinity, after: Infinity };
  const speed = speedOf(clip);
  const [first, last] = [secs(clip.sourceIn), secs(project.media[String(clip.media)].duration - sourceOut(clip))].map((s) => Math.max(0, s / Math.abs(speed)));
  return speed < 0 ? { before: last, after: first } : { before: first, after: last };
}

/// How far in the timeline is zoomed: all of it on the left, single frames
/// on the right.
function Zoom({ pps, least, most, onZoom }: { pps: number; least: number; most: number; onZoom: (pps: number) => void }) {
  const low = Math.min(least, pps);
  const range = Math.max(1e-6, Math.log(most / low));
  return (
    <input
      className="tl-zoom"
      type="range"
      min={0}
      max={1}
      step={0.001}
      aria-label="Timeline zoom"
      title="Zoom (− and =, or ⌘ and scroll)"
      value={Math.log(pps / low) / range}
      onChange={(e) => onZoom(low * Math.exp(Number(e.currentTarget.value) * range))}
    />
  );
}

function rulerLabel(t: number, step: number) {
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = Math.floor(t % 60);
  const mm = h > 0 ? `${h}:${String(m).padStart(2, "0")}` : String(m);
  const tenths = step < 1 ? `.${Math.round((t % 1) * 10) % 10}` : "";
  return `${mm}:${String(s).padStart(2, "0")}${tenths}`;
}

/// The clip's keyframes, along its foot: press one to go to it, or drag it.
function KeyMarks({ clip, pps, fps, trimmed, width, onSeek, onSelect, onEdit }: { clip: Clip; pps: number; fps: number; trimmed: number; width: number } & Pick<Props, "onSeek" | "onSelect" | "onEdit">) {
  const [moved, setMoved] = useState<{ at: number; to: number } | null>(null);
  // The project has it, or something else happened to the clip.
  useEffect(() => setMoved(null), [clip]);
  const last = secs(clip.duration) - 1 / fps;
  const grab = (at: number) => (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const [x0, pointer] = [e.clientX, e.pointerId];
    let to: number | null = null;
    const move = (m: PointerEvent) => {
      if (m.pointerId !== pointer || (to === null && Math.abs(m.clientX - x0) < DRAG_PX)) return;
      to = Math.min(last, Math.max(0, Math.round((secs(at) + (m.clientX - x0) / pps) * fps) / fps));
      setMoved({ at, to });
    };
    const finish = (keep: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      if (!keep || (to !== null && Math.abs(to - secs(at)) < 0.5 / fps)) return setMoved(null);
      onSelect(new Set([clip.id]));
      if (to === null) onSeek(secs(clip.start + at));
      else onEdit({ kind: "moveKeys", clip: clip.id, from: secs(clip.start + at), to: secs(clip.start) + to });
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
  return keyTimes(clip).map((at) => {
    const x = ((moved?.at === at ? moved.to : secs(at)) - trimmed) * pps;
    return x < -1 || x > width + 1 ? null : (
      <span
        key={at}
        className="tl-key"
        // Whole at the clip's ends.
        style={{ left: Math.min(width - 6, Math.max(6, x)) }}
        title="Drag to move this keyframe; right-click to remove it"
        onPointerDown={grab(at)}
        onContextMenu={(e) => {
          e.preventDefault();
          onEdit({ kind: "key", clips: [clip.id], props: Object.keys(clip.keys!) as Prop[], at: secs(clip.start + at), on: false });
        }}
      />
    );
  });
}

const ClipBlock = memo(function ClipBlock({
  clip,
  track,
  start,
  length,
  name,
  kind,
  icon,
  pps,
  selected,
  dragging,
  media,
  from,
  to,
  trimmed,
  trimming,
  slipped,
  fps,
  onGrab,
  onSeek,
  onSelect,
  onEdit,
}: {
  clip: Clip;
  track: number;
  /// Where the clip is drawn, seconds: its own place, or where a drag would
  /// put it.
  start: number;
  length: number;
  name: string;
  kind: Track["kind"];
  icon: IconName;
  pps: number;
  selected: boolean;
  dragging: boolean;
  media: Media | undefined;
  /// The part of it to draw on, px, and how far a trim has moved its start,
  /// seconds.
  from: number;
  to: number;
  trimmed: number;
  trimming: boolean;
  /// How far a drag has slipped it, seconds.
  slipped: number | null;
  fps: number;
  onGrab: (e: React.PointerEvent, clip: Clip, track: number, part: Part) => void;
} & Pick<Props, "onSeek" | "onSelect" | "onEdit">) {
  const isTitle = isDrawn(clip);
  const width = Math.max(2, length * pps - 1);
  const sound = kind === "video" && clip.sound && (media?.hasAudio ?? false) && speedOf(clip) !== 0;
  const narrow = width < NARROW;
  const audible = kind === "audio" || sound;
  const grab = (part: Part) => (e: React.PointerEvent) => {
    e.stopPropagation();
    onGrab(e, clip, track, part);
  };
  return (
    <div
      className={`tl-clip ${kind}${isTitle ? " title" : ""}${sound ? " sounds" : ""}${selected ? " selected" : ""}${dragging ? " dragging" : ""}${narrow ? " narrow" : ""}`}
      style={{ left: start * pps, width }}
      title={
        isTitle
          ? `${name}\n${length.toFixed(2)} s`
          : `${name}\n${length.toFixed(2)} s from ${secs(clip.sourceIn).toFixed(2)} s${speedName(clip) ? `, ${speedName(clip)}` : ""}${kind === "video" && !sound ? "\nno sound" : ""}${media && !media.still && speedOf(clip) !== 0 ? "\n⌥-drag to slip: show another part of it" : ""}`
      }
      onPointerDown={grab("body")}
    >
      {media && to - from >= NARROW && kind === "video" && <Filmstrip {...{ clip, media, pps, from, to, trimmed, width, trimming }} />}
      {media && to - from >= NARROW && audible && <Waveform {...{ clip, media, pps, from, to, trimmed, width, trimming }} />}
      {!narrow && (
        <span className="tl-clip-name">
          {!clip.spoken && <Icon name={icon} />}
          {slipped !== null && <b className="tl-clip-speed">{`${slipped < 0 ? "−" : "+"}${Math.abs(slipped).toFixed(2)} s`}</b>}
          {speedName(clip) && <b className="tl-clip-speed">{speedName(clip)}</b>}
          <span>{name}</span>
        </span>
      )}
      {audible && clip.level.gain !== 0 && !clip.keys?.gain && <span className="tl-clip-gain">{clip.level.gain <= -60 ? "silent" : `${clip.level.gain > 0 ? "+" : "−"}${Math.abs(clip.level.gain)} dB`}</span>}
      {audible && clip.level.fadeIn > 0 && <span className="tl-fade in" style={{ width: Math.min(length, secs(clip.level.fadeIn)) * pps }} />}
      {audible && clip.level.fadeOut > 0 && <span className="tl-fade out" style={{ width: Math.min(length, secs(clip.level.fadeOut)) * pps }} />}
      {length * pps >= 16 && (
        <>
          <div className="tl-trim start" title={ROLL} onPointerDown={grab("start")} />
          <div className="tl-trim end" title={ROLL} onPointerDown={grab("end")} />
        </>
      )}
      {clip.keys && !narrow && <KeyMarks {...{ clip, pps, fps, trimmed, width, onSeek, onSelect, onEdit }} />}
    </div>
  );
});

/// A track's name and switches. Double-click the name to change it.
const TrackHead = memo(function TrackHead({ track, role, onEdit }: { track: Track; role: Role; onEdit: (edit: Edit) => void }) {
  const [name, setName] = useState<string | null>(null);
  /// The change was given up with Escape.
  const left = useRef(false);
  const set = (change: { name?: string; muted?: boolean; hidden?: boolean; locked?: boolean; duck?: number }) =>
    onEdit({ kind: "setTrack", track: track.id, ...change });
  const rename = () => {
    const next = name?.trim();
    if (next && next !== track.name) set({ name: next });
    setName(null);
  };
  return (
    <div className="tl-head">
      <KindIcon kind={KINDS[role][0]} icon={KINDS[role][1]} />
      {name === null ? (
        <span className="tl-head-name" onDoubleClick={() => {
          left.current = false;
          setName(track.name);
        }} title={`${track.name}\nDouble-click to rename`}>
          {track.name}
        </span>
      ) : (
        <input
          type="text"
          autoFocus
          aria-label="Track name"
          value={name}
          onFocus={(e) => e.currentTarget.select()}
          onChange={(e) => setName(e.currentTarget.value)}
          onBlur={() => !left.current && rename()}
          onKeyDown={(e) => {
            // Leaving the field is what renames, so it happens once.
            if (e.key === "Enter") e.currentTarget.blur();
            else if (e.key === "Escape") {
              left.current = true;
              setName(null);
            }
          }}
        />
      )}
      {track.kind === "video" && (
        <button aria-pressed={track.hidden} aria-label={`Hide ${track.name}`} title={track.hidden ? "Show its picture" : "Hide its picture"} onClick={() => set({ hidden: !track.hidden })}>
          <Icon name={track.hidden ? "hidden" : "eye"} />
        </button>
      )}
      {track.kind === "audio" && (
        <button
          aria-pressed={!!track.duck}
          aria-label={`Lower ${track.name} under other sound`}
          title={track.duck ? `Drops by ${track.duck} dB while other tracks are heard. Press to stop.` : "Lower it while other tracks are heard, such as music under speech"}
          onClick={() => set({ duck: track.duck ? 0 : DUCK })}
        >
          <Icon name="duck" />
        </button>
      )}
      {!track.subtitles && (
        <button aria-pressed={track.muted} aria-label={`Mute ${track.name}`} title={track.muted ? "Hear its sound" : "Mute its sound"} onClick={() => set({ muted: !track.muted })}>
          <Icon name={track.muted ? "muted" : "sound"} />
        </button>
      )}
      <button aria-pressed={track.locked} aria-label={`Lock ${track.name}`} title={track.locked ? "Unlock it" : "Lock it, so nothing on it changes or moves"} onClick={() => set({ locked: !track.locked })}>
        <Icon name={track.locked ? "lock" : "unlock"} />
      </button>
    </div>
  );
});

export function Timeline({ project, duration, fps, selection, onSelect, onSeek, onEdit, onTransition, clicks, zoom, onZoom, marks, naming, onNaming, fitKey, cuts, changes, picture, dropAt, dropping, tabs, tools, clipTools, solo, onDetach, grip, notice, recording }: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const [pps, setPps] = useState(50);
  const [view, setView] = useState({ left: 0, width: 800 });
  const latestView = useRef(view);
  latestView.current = view;
  const [drag, setDrag] = useState<Drag | null>(null);
  const playing = usePlayback((p) => p.playing);
  const handleRef = useRef<HTMLDivElement>(null);
  const lineRef = useRef<HTMLDivElement>(null);
  // Scroll position to restore after a zoom renders the new width.
  const pendingScroll = useRef<number | null>(null);

  const maxPps = fps * 40;
  const fitted = useCallback((width: number) => Math.min(maxPps, Math.max(0.01, (width - HEAD - 40) / duration)), [duration, maxPps]);
  const fit = useCallback(() => {
    const el = scrollRef.current;
    if (!el || duration <= 0) return;
    setPps(fitted(el.clientWidth));
    pendingScroll.current = 0;
  }, [duration, fitted]);

  // Fit when a project is opened, and when the first media arrives.
  const hadContent = useRef(false);
  useEffect(() => {
    hadContent.current = false;
  }, [fitKey]);
  useEffect(() => {
    if (duration > 0 && !hadContent.current) fit();
    hadContent.current = duration > 0;
  }, [duration, fit, fitKey]);

  const zoomAround = useCallback(
    (factor: number, anchorX?: number) => {
      const el = scrollRef.current;
      if (!el) return;
      const x = anchorX ?? Math.min(Math.max(0, position().time * pps - el.scrollLeft), el.clientWidth - HEAD);
      const t = (el.scrollLeft + x) / pps;
      const next = Math.min(maxPps, Math.max(0.01, pps * factor));
      setPps(next);
      pendingScroll.current = Math.max(0, t * next - x);
    },
    [pps, maxPps],
  );

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el && pendingScroll.current !== null) {
      el.scrollLeft = pendingScroll.current;
      pendingScroll.current = null;
      // Before it's painted, so what comes into view is there.
      setView({ left: el.scrollLeft, width: el.clientWidth });
    }
  }, [pps]);

  // Zoom with Cmd/Ctrl + wheel (and trackpad pinch, which arrives as that).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      zoomAround(Math.exp(-e.deltaY * 0.01), Math.max(0, e.clientX - rect.left - HEAD));
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [zoomAround]);

  // = and - zoom around the playhead; Shift+Z fits the whole timeline.
  const keys = useRef({ zoomAround, fit });
  keys.current = { zoomAround, fit };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Not while typing, or from a dialog over the page.
      if (e.target instanceof Element && e.target.closest("input:not([type=range]), textarea, select, [contenteditable=true], .scrim")) return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === "=" || e.key === "+") keys.current.zoomAround(1.5);
      else if (e.key === "-") keys.current.zoomAround(1 / 1.5);
      else if (e.code === "KeyZ" && e.shiftKey) keys.current.fit();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => setView({ left: el.scrollLeft, width: el.clientWidth });
    const observer = new ResizeObserver(update);
    observer.observe(el);
    update();
    return () => observer.disconnect();
  }, []);

  // The playhead moves every frame as it plays, without rendering, and stays
  // in view, a page at a time.
  useLayoutEffect(
    () =>
      onTime((time) => {
        const x = time * pps;
        const el = scrollRef.current;
        const { left, width } = latestView.current;
        const visible = width - HEAD;
        if (el && playing && (x < left || x > left + visible - 20)) {
          el.scrollLeft = Math.max(0, x - visible * 0.1);
          setView({ left: el.scrollLeft, width });
        }
        for (const ref of [handleRef, lineRef]) if (ref.current) ref.current.style.transform = `translateX(${x}px)`;
      }),
    [pps, playing],
  );

  // Bring the first change into view when others are shown.
  const firstChange = changes?.spans.length ? Math.min(...changes.spans.map((s) => s.start)) : null;
  const scale = useRef(pps);
  scale.current = pps;
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || firstChange === null) return;
    const x = firstChange * scale.current;
    const visible = el.clientWidth - HEAD;
    if (x < el.scrollLeft || x > el.scrollLeft + visible - 160) el.scrollLeft = Math.max(0, x - visible * 0.25);
  }, [changes, firstChange]);

  const timeAt = (clientX: number) => {
    const rect = contentRef.current!.getBoundingClientRect();
    const t = (clientX - rect.left - HEAD) / pps;
    return Math.min(Math.max(0, Math.round(t * fps) / fps), duration);
  };

  dropAt.current = (x, y, item) => {
    const el = scrollRef.current;
    const box = el?.getBoundingClientRect();
    if (!el || !box || picture || x < box.left + HEAD || x > box.right || y < box.top || y > box.bottom) return null;
    const row = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-track]");
    const track = project.tracks.find((t) => t.id === Number(row?.dataset.track));
    if (item.kind === "transition") {
      if (!track || track.locked || !suits(item.transition, track)) return null;
      const under = ((x - contentRef.current!.getBoundingClientRect().left - HEAD) / pps) * FLICKS_PER_SECOND;
      const join = joins(track).reduce<Join | null>((best, j) => (best && Math.abs(best.at - under) <= Math.abs(j.at - under) ? best : j), null);
      return join && { track: null, at: secs(join.at), join };
    }
    const media = item.kind === "media" ? item.media : null;
    if (media && track && (track.locked || track.subtitles || !(track.kind === "video" ? media.hasVideo : media.hasAudio))) return null;
    const at = Math.max(0, (x - contentRef.current!.getBoundingClientRect().left - HEAD) / pps);
    // Either end snaps to the playhead and the clips, as a clip's do.
    const points = [0, position().time, ...project.tracks.flatMap((t) => t.clips.flatMap((c) => [secs(c.start), secs(c.start + c.duration)]))];
    const length = media ? secs(media.duration) : TITLE_SECS;
    let by = Math.round(at * fps) / fps - at;
    let near = SNAP_PX / pps;
    for (const p of points)
      for (const edge of [at, at + length])
        if (Math.abs(p - edge) <= near && at + p - edge >= 0) {
          near = Math.abs(p - edge);
          by = p - edge;
        }
    // A title or a card goes on top wherever it's let go.
    return { track: (media && track?.id) ?? null, at: at + by };
  };

  // Press on the ruler or an empty part of a track: move the playhead there
  // and drag to scrub.
  const startScrub = (e: React.PointerEvent, clearSelection: boolean) => {
    if (e.button !== 0) return;
    if (clearSelection && !(e.shiftKey || e.metaKey || e.ctrlKey)) {
      onSelect(new Set());
      onZoom(null);
    }
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    onSeek(timeAt(e.clientX));
    const move = (m: PointerEvent) => onSeek(timeAt(m.clientX));
    const up = () => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  };

  const pick = useCallback(
    (id: number, additive: boolean) => {
      if (!additive) return onSelect(new Set([id]));
      const next = new Set(selection);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      onSelect(next);
    },
    [selection, onSelect],
  );

  // Pressing a clip selects it; dragging its body moves it (with the rest of
  // the selection), dragging an edge trims it. With Alt, the body slips what
  // it shows, and an edge where two clips meet moves the cut between them. Nothing is sent until the
  // pointer is released, so a drag is one undo step; Escape cancels it.
  const grab = useCallback(
    (e: React.PointerEvent, clip: Clip, trackId: number, part: Part) => {
      if (e.button !== 0) return;
      e.preventDefault();
      onZoom(null);
      const additive = e.shiftKey || e.metaKey || e.ctrlKey;
      if (part === "body") {
        // A click on a clip that is already selected keeps the selection,
        // so the whole selection can be dragged.
        if (additive || !selection.has(clip.id)) pick(clip.id, additive);
        if (additive) return;
      } else if (!selection.has(clip.id)) {
        onSelect(new Set([clip.id]));
      }
      const ids = part === "body" && selection.has(clip.id) ? new Set(selection) : new Set([clip.id]);
      const fromTrack = new Map<number, number>();
      for (const t of project.tracks) for (const c of t.clips) if (ids.has(c.id)) fromTrack.set(c.id, t.id);
      const oneTrack = new Set(fromTrack.values()).size === 1;
      // The earliest moving clip can go back to zero, no further.
      let earliest = Infinity;
      for (const t of project.tracks) for (const c of t.clips) if (ids.has(c.id)) earliest = Math.min(earliest, secs(c.start));
      const kind = project.tracks.find((t) => t.id === trackId)?.kind;

      // Edges a drag snaps to: the playhead, zero, and the clips that stay.
      const points = [0, position().time];
      for (const t of project.tracks)
        for (const c of t.clips)
          if (!ids.has(c.id)) points.push(secs(c.start), secs(c.start + c.duration));
      const snapTo = (t: number) => {
        let best: number | null = null;
        for (const p of points) if (Math.abs(p - t) * pps <= SNAP_PX && (best === null || Math.abs(p - t) < Math.abs(best - t))) best = p;
        return best;
      };
      const frame = (t: number) => Math.round(t * fps) / fps;

      const start = secs(clip.start);
      const end = secs(clip.start + clip.duration);
      const track = project.tracks.find((t) => t.id === trackId)!;
      const index = track.clips.findIndex((c) => c.id === clip.id);
      const prevEnd = index > 0 ? secs(track.clips[index - 1].start + track.clips[index - 1].duration) : 0;
      const nextStart = index + 1 < track.clips.length ? secs(track.clips[index + 1].start) : Infinity;
      const more = moreOf(project, clip);
      const mediaEnd = end + more.after;
      const mediaStart = start - more.before;

      // The two clips either side of the cut, when it's that being dragged.
      const beside = part === "body" || !e.altKey ? undefined : track.clips[part === "start" ? index - 1 : index + 1];
      const pair = !beside ? null : part === "start" ? ([beside, clip] as const) : ([clip, beside] as const);
      const rolls = pair && pair[0].start + pair[0].duration === pair[1].start ? pair : null;
      // The footage slipped: all of it by the same, as far as each has more.
      const slips = part === "body" && e.altKey ? project.tracks.flatMap((t) => (t.locked ? [] : t.clips.filter((c) => ids.has(c.id) && slippable(project, c)))) : [];
      const [least, most] = slips.map((c) => moreOf(project, c)).reduce(([l, m], { before, after }) => [Math.max(l, -before), Math.min(m, after)], [-Infinity, Infinity]);
      const slipIds = new Set(slips.map((c) => c.id));

      const [x0, y0] = [e.clientX, e.clientY];
      const pointer = e.pointerId;
      let started = false;
      let latest: Drag | null = null;

      // Listened for on the window: a clip dragged to another track is drawn
      // in that track's lane, which replaces its element mid-drag.
      const move = (m: PointerEvent) => {
        if (m.pointerId !== pointer) return;
        if (!started && Math.hypot(m.clientX - x0, m.clientY - y0) < DRAG_PX) return;
        started = true;
        const dx = (m.clientX - x0) / pps;
        if (slips.length) {
          // Dragged right, what comes earlier shows.
          latest = { kind: "slip", ids: slipIds, by: Math.min(most, Math.max(least, -frame(dx))), snap: null };
        } else if (rolls) {
          const [a, b] = rolls;
          const cut = secs(b.start);
          const snap = snapTo(cut + dx);
          const lowest = Math.max(secs(a.start) + 1 / fps, cut - moreOf(project, b).before);
          const highest = Math.min(secs(b.start + b.duration) - 1 / fps, cut + moreOf(project, a).after);
          latest = { kind: "roll", left: a.id, right: b.id, to: Math.max(lowest, Math.min(highest, snap ?? frame(cut + dx))), snap };
        } else if (part === "body") {
          // Snap whichever edge of the grabbed clip is nearer a snap point.
          let by = dx;
          const s1 = snapTo(start + dx);
          const s2 = snapTo(end + dx);
          let snap: number | null = null;
          if (s1 !== null && (s2 === null || Math.abs(s1 - start - dx) <= Math.abs(s2 - end - dx))) {
            by = s1 - start;
            snap = s1;
          } else if (s2 !== null) {
            by = s2 - end;
            snap = s2;
          } else {
            by = frame(start + dx) - start;
          }
          by = Math.max(by, -earliest);
          // A different track of the same kind under the pointer, when the
          // clips all come from one track.
          let to: number | null = null;
          const row = document.elementFromPoint(m.clientX, m.clientY)?.closest<HTMLElement>("[data-track]");
          const over = row ? Number(row.dataset.track) : null;
          if (oneTrack && over !== null && over !== trackId && project.tracks.find((t) => t.id === over && !t.subtitles)?.kind === kind) to = over;
          latest = { kind: "move", ids, by, track: to, snap };
        } else {
          const edge = part;
          let to = (edge === "start" ? start : end) + dx;
          const snap = snapTo(to);
          to = snap ?? frame(to);
          const minLen = 1 / fps;
          to =
            edge === "start"
              ? Math.min(Math.max(to, prevEnd, mediaStart, 0), end - minLen)
              : Math.max(Math.min(to, nextStart, mediaEnd), start + minLen);
          latest = { kind: "trim", id: clip.id, edge, to, snap };
        }
        setDrag(latest);
      };
      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", move);
        window.removeEventListener("pointerup", up);
        window.removeEventListener("pointercancel", cancel);
        window.removeEventListener("keydown", key, true);
        setDrag(null);
        // A click (no drag) on a clip in a larger selection selects just it.
        if (commit && !started && part === "body" && !additive && selection.size > 1 && selection.has(clip.id)) {
          onSelect(new Set([clip.id]));
        }
        if (!commit || !latest) return;
        if (latest.kind === "move") {
          if (latest.by !== 0 || latest.track !== null)
            onEdit({ kind: "move", clips: [...latest.ids], by: latest.by, track: latest.track });
        } else if (latest.kind === "slip") {
          if (latest.by !== 0) onEdit({ kind: "slip", clips: [...latest.ids], by: latest.by });
        } else if (latest.kind === "roll") {
          if (latest.to !== secs(rolls![1].start)) onEdit({ kind: "roll", clip: latest.left, to: latest.to });
        } else if (latest.to !== (latest.edge === "start" ? start : end)) {
          onEdit({ kind: "trim", clip: latest.id, edge: latest.edge, to: latest.to });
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
    },
    [selection, pick, onSelect, onZoom, project, pps, fps, onEdit],
  );

  // Some room past the end, unless it all fits.
  const room = view.width - HEAD;
  /// For a moment after an edit, clips glide to where it put them.
  const [settled, setSettled] = useState(project);
  useEffect(() => {
    if (settled === project) return;
    const timer = setTimeout(() => setSettled(project), 200);
    return () => clearTimeout(timer);
  }, [project, settled]);
  const width = duration * pps + 40 <= room ? room : duration * pps + 200;

  const ticks = useMemo(() => {
    const step = STEPS.find((s) => s * pps >= LABEL_GAP) ?? STEPS[STEPS.length - 1];
    const minor = step / 5;
    const from = Math.max(0, Math.floor(view.left / pps / step) * step);
    const to = (view.left + view.width) / pps;
    const out: { t: number; major: boolean }[] = [];
    for (let i = 0; from + i * minor <= to && i < 2000; i++) {
      const t = from + i * minor;
      out.push({ t, major: i % 5 === 0 });
    }
    return { step, out };
  }, [pps, view]);

  const near = Math.floor(view.left / STRETCH) * STRETCH;
  const far = Math.ceil((view.left + view.width) / STRETCH) * STRETCH;
  const lanes = useMemo(() => {
    // Where each clip is drawn: in place, or where the drag would put it.
    const moving = drag?.kind === "move" ? drag : null;
    // Placeholders still waiting for a shot, on the video track above the
    // footage.
    const video = project.tracks.filter((t) => t.kind === "video" && !t.subtitles);
    const slotTrack = video.length > 1 ? video[0].id : null;
    const slots = project.markers
      .filter((m) => m.length != null && !filled(project, m))
      .flatMap((m) => markerTimes(project, m).map((t, i) => ({ key: `${m.id}-${i}`, start: secs(t), length: secs(m.length!), marker: m })));
    // A cut through several tracks is brought back on all of them at once,
    // so it's marked on the first.
    const seen = new Set<number>();
    const seams = cuts.filter((c) => !seen.has(c.at) && seen.add(c.at));
    const [first, last] = [near / pps, far / pps];
    const inView = (start: number, end: number) => end >= first && start <= last;
    // The clip being dragged stays, wherever it goes.
    const held = moving?.ids ?? new Set(drag?.kind === "trim" ? [drag.id] : drag?.kind === "roll" ? [drag.left, drag.right] : []);
    const slipping = drag?.kind === "slip" ? drag : null;
    return project.tracks.map((track) => {
      const away = moving?.track != null;
      const shown = track.clips
        .filter((c) => (held.has(c.id) ? !away : inView(secs(c.start), secs(c.start + c.duration))))
        .map((clip) => ({ clip, from: track.id }));
      if (moving && moving.track === track.id)
        for (const t of project.tracks) for (const clip of t.clips) if (held.has(clip.id)) shown.push({ clip, from: t.id });
      const kind = role(track, project.tracks);
      return (
        <div className={`tl-row ${track.kind} ${kind}${track.locked ? " locked" : ""}${(track.kind === "video" ? track.hidden : track.muted) ? " off" : ""}`} key={track.id} data-track={track.id} style={{ height: ROW[kind] }}>
          <TrackHead track={track} role={kind} onEdit={onEdit} />
          <div className="tl-lane" style={{ width }} onPointerDown={(e) => startScrub(e, true)}>
            {track.id === slotTrack &&
              slots.filter((s) => inView(s.start, s.start + s.length)).map(({ key, start, length, marker }) => (
                <div
                  key={key}
                  className="tl-slot"
                  style={{ left: start * pps, width: Math.max(2, length * pps) }}
                  title={`Needs a shot: ${marker.label}`}
                >
                  <span>{marker.cue ? `${marker.cue.number} · ` : ""}{marker.label}</span>
                </div>
              ))}
            {shown.map(({ clip: own, from }) => {
              const slipped = slipping?.ids.has(own.id) ? slipping.by : null;
              const clip = slipped === null ? own : { ...own, sourceIn: own.sourceIn + slipped * speedOf(own) * FLICKS_PER_SECOND };
              const trim = trimOf(drag, own.id);
              const media = project.media[String(clip.media)];
              let start = secs(clip.start);
              let length = secs(clip.duration);
              let dragging = false;
              let trimmed = 0;
              if (moving?.ids.has(clip.id)) {
                start += moving.by;
                dragging = true;
              } else if (trim) {
                const end = start + length;
                if (trim.edge === "start") {
                  trimmed = trim.to - start;
                  start = trim.to;
                }
                length = (trim.edge === "start" ? end : trim.to) - start;
                dragging = true;
              } else if (slipped !== null) dragging = true;
              const inside = (x: number) => Math.min(Math.max(0, x - start * pps), Math.max(2, length * pps - 1));
              return (
                <ClipBlock
                  key={clip.id}
                  clip={clip}
                  track={from}
                  start={start}
                  length={length}
                  name={clipName(project, clip)}
                  kind={track.kind}
                  icon={kindOf(clip, kind)[1]}
                  pps={pps}
                  selected={selection.has(clip.id)}
                  dragging={dragging}
                  media={media}
                  from={inside(near)}
                  to={inside(far)}
                  trimmed={trimmed}
                  trimming={dragging && !moving}
                  slipped={slipped}
                  fps={fps}
                  onGrab={grab}
                  onSeek={onSeek}
                  onSelect={onSelect}
                  onEdit={onEdit}
                />
              );
            })}
            {dropping?.track === track.id && dropping.item.kind === "media" && (
              <div className={`tl-drop ${track.kind}`} style={{ left: dropping.at * pps, width: Math.max(2, secs(dropping.item.media.duration) * pps - 1) }}>
                {baseName(dropping.item.media.path)}
              </div>
            )}
            {!drag &&
              passages(track).filter((p) => inView(secs(p.from), secs(p.to))).map(({ clip, edge, transition, from, to, across }) => {
                const what = `${transition.kind[0].toUpperCase()}${transition.kind.slice(1)}, ${secs(to - from).toFixed(2)} s`;
                return (
                  <button
                    key={`${clip.id}-${edge}`}
                    className={`tl-transition ${across ? "across" : edge}`}
                    style={{ left: secs(from) * pps, width: Math.max(6, secs(to - from) * pps) }}
                    title={what}
                    aria-label={what}
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={() => onTransition(clip.id, edge)}
                  />
                );
              })}
            {changes?.spans
              .filter((s) => s.track === track.id && inView(s.start, s.end))
              .map((s) => (
                <div
                  key={`${s.start}-${s.end}`}
                  className={`tl-change ${changes.kind}`}
                  style={{ left: s.start * pps, width: Math.max(2, (s.end - s.start) * pps) }}
                />
              ))}
            {!drag &&
              !picture &&
              seams
                .filter((c) => c.track === track.id && inView(secs(c.at), secs(c.at)))
                .map((c) => {
                  const media = project.media[String(c.media)];
                  const what = `Bring back ${secs((c.to - c.from) / (c.speed / 1000)).toFixed(1)} s cut from ${media ? baseName(media.path) : "the footage"}`;
                  return (
                    <button
                      key={`cut-${c.at}`}
                      className="tl-cut"
                      style={{ left: secs(c.at) * pps }}
                      title={what}
                      aria-label={what}
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={() =>
                        onEdit({ kind: "restore", media: c.media, from: secs(c.from), to: secs(c.to), at: secs(c.at) })
                      }
                    />
                  );
                })}
          </div>
        </div>
      );
    });
    // startScrub reads pps, fps, duration, onSeek, onSelect and onZoom.
  }, [project, pps, selection, width, grab, drag, fps, duration, onSeek, onSelect, onZoom, onEdit, onTransition, cuts, changes, picture, near, far, dropping]);

  // The selected clips' tools stand over them, as far as there is room.
  const held = useMemo(() => {
    const clips = project.tracks.flatMap((t) => t.clips.filter((c) => selection.has(c.id)));
    if (!clips.length) return null;
    return { from: secs(Math.min(...clips.map((c) => c.start))), to: secs(Math.max(...clips.map((c) => c.start + c.duration))) };
  }, [project, selection]);
  const over = held && !picture ? { left: Math.max(0, HEAD + held.from * pps - view.left - 6), at: HEAD + ((Math.max(held.from, view.left / pps) + Math.min(held.to, (view.left + room) / pps)) / 2) * pps - view.left - 6 } : null;
  const bar = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = bar.current;
    if (el && over) el.style.setProperty("--at", `${Math.min(el.offsetWidth - 14, Math.max(14, over.at - el.offsetLeft + el.parentElement!.offsetLeft))}px`);
  });

  return (
    <div className="tl-main">
      {tabs}
      <div className="tl-tools" data-tauri-drag-region={solo || undefined}>
        {solo && tools}
        <div className="tl-over" data-tauri-drag-region={solo || undefined}>
          <i style={{ flexBasis: over?.left ?? 0 }} />
          <div className={`tl-clip-tools${over ? " on" : ""}`} ref={bar}>
            {clipTools}
          </div>
        </div>
        {!solo && tools}
        <Zoom pps={pps} least={duration > 0 ? fitted(view.width) : pps} most={maxPps} onZoom={(to) => zoomAround(to / pps)} />
        <button className="ghost" onClick={fit} disabled={duration <= 0} title="Fit the whole timeline (⇧Z)">
          Fit
        </button>
        {onDetach && (
          <button className="ghost icon" onClick={onDetach} aria-label="Pop out the timeline" title="Open the timeline in a window of its own, for another screen (⇧⌥⌘4). Closing it puts it back.">
            <Icon name="pop" />
          </button>
        )}
        {grip}
      </div>
      {notice}
      <div
        className={`timeline${picture ? " picture" : ""}${settled !== project ? " settling" : ""}`}
        ref={scrollRef}
        onScroll={(e) => setView({ left: e.currentTarget.scrollLeft, width: e.currentTarget.clientWidth })}
      >
        <div className="tl-content" ref={contentRef} style={{ width: width + HEAD }}>
          <div className="tl-row tl-ruler-row">
            <div className="tl-head tl-corner" />
            <div className="tl-ruler" style={{ width }} onPointerDown={(e) => startScrub(e, false)}>
              {ticks.out.map(({ t, major }) => (
                <div key={t.toFixed(4)} className={`tl-tick${major ? " major" : ""}`} style={{ left: t * pps }}>
                  {major && <span>{rulerLabel(t, ticks.step)}</span>}
                </div>
              ))}
              {held && !picture && <i className="tl-held" style={{ left: held.from * pps, width: (held.to - held.from) * pps }} />}
              <Markers {...{ project, pps, fps, duration, picture, naming, onNaming, onSeek, onEdit }} />
              <div className="tl-playhead-handle" ref={handleRef} />
            </div>
          </div>
          {!picture && (marks.in !== null || marks.out !== null) && (
            <div
              className="tl-range"
              style={{ left: HEAD + (marks.in ?? 0) * pps, width: Math.max(1, ((marks.out ?? duration) - (marks.in ?? 0)) * pps) }}
            >
              {marks.in !== null && <span className="tl-mark in" />}
              {marks.out !== null && <span className="tl-mark out" />}
            </div>
          )}
          {hasZooms(project, clicks) && <ZoomLane {...{ project, clicks, pps, fps, width, onSeek, onEdit }} first={near / pps} last={far / pps} picked={zoom} onPick={onZoom} />}
          {lanes}
          {recording !== undefined && <Recorded from={recording} pps={pps} left={HEAD} />}
          <div className="tl-playhead" ref={lineRef} style={{ left: HEAD }} />
          {dropping?.track === null && <div className="tl-snap" style={{ left: HEAD + dropping.at * pps }} />}
          {drag?.snap != null && <div className="tl-snap" style={{ left: HEAD + drag.snap * pps }} />}
        </div>
      </div>
    </div>
  );
}
