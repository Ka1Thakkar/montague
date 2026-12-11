import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { baseName, Clip, Project, secs, Track } from "./project";

/// Width of the track name column, px.
const HEAD = 56;
const ROW = { video: 56, audio: 40 } as const;
/// Ruler label spacing never gets tighter than this, px.
const LABEL_GAP = 90;
const STEPS = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600];

type Props = {
  project: Project;
  duration: number;
  fps: number;
  time: number;
  playing: boolean;
  selection: Set<number>;
  onSelect: (selection: Set<number>) => void;
  /// Seek to a timeline time (repeatedly while dragging).
  onSeek: (time: number) => void;
  /// Changes when a different project is loaded, to zoom it to fit.
  fitKey: string;
};

function rulerLabel(t: number, step: number) {
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = Math.floor(t % 60);
  const mm = h > 0 ? `${h}:${String(m).padStart(2, "0")}` : String(m);
  const tenths = step < 1 ? `.${Math.round((t % 1) * 10) % 10}` : "";
  return `${mm}:${String(s).padStart(2, "0")}${tenths}`;
}

const ClipBlock = memo(function ClipBlock({
  clip,
  name,
  kind,
  pps,
  selected,
  hasSound,
  onPick,
}: {
  clip: Clip;
  name: string;
  kind: Track["kind"];
  pps: number;
  selected: boolean;
  hasSound: boolean;
  onPick: (id: number, additive: boolean) => void;
}) {
  const start = secs(clip.start);
  const length = secs(clip.duration);
  const sound = kind === "video" && clip.sound && hasSound;
  return (
    <div
      className={`tl-clip ${kind}${selected ? " selected" : ""}`}
      style={{ left: start * pps, width: Math.max(2, length * pps - 1) }}
      title={`${name}\n${length.toFixed(2)} s from ${secs(clip.sourceIn).toFixed(2)} s${
        kind === "video" && !sound ? "\nno sound" : ""
      }`}
      onPointerDown={(e) => {
        e.stopPropagation();
        onPick(clip.id, e.shiftKey || e.metaKey || e.ctrlKey);
      }}
    >
      <span className="tl-clip-name">{name}</span>
      {sound && <span className="tl-clip-sound" />}
    </div>
  );
});

export function Timeline({ project, duration, fps, time, playing, selection, onSelect, onSeek, fitKey }: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const [pps, setPps] = useState(50);
  const [view, setView] = useState({ left: 0, width: 800 });
  // Scroll position to restore after a zoom renders the new width.
  const pendingScroll = useRef<number | null>(null);

  const maxPps = fps * 40;
  const fit = useCallback(() => {
    const el = scrollRef.current;
    if (!el || duration <= 0) return;
    setPps(Math.min(maxPps, Math.max(0.01, (el.clientWidth - HEAD - 40) / duration)));
    pendingScroll.current = 0;
  }, [duration, maxPps]);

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
      const x = anchorX ?? Math.min(Math.max(0, time * pps - el.scrollLeft), el.clientWidth - HEAD);
      const t = (el.scrollLeft + x) / pps;
      const next = Math.min(maxPps, Math.max(0.01, pps * factor));
      setPps(next);
      pendingScroll.current = Math.max(0, t * next - x);
    },
    [pps, time, maxPps],
  );

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el && pendingScroll.current !== null) {
      el.scrollLeft = pendingScroll.current;
      pendingScroll.current = null;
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
      if (e.target instanceof HTMLInputElement && e.target.type === "text") return;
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

  // Keep the playhead in view while playing, a page at a time.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !playing) return;
    const x = time * pps;
    const visible = el.clientWidth - HEAD;
    if (x < el.scrollLeft || x > el.scrollLeft + visible - 20) {
      el.scrollLeft = Math.max(0, x - visible * 0.1);
    }
  }, [time, playing, pps]);

  const timeAt = (clientX: number) => {
    const rect = contentRef.current!.getBoundingClientRect();
    const t = (clientX - rect.left - HEAD) / pps;
    return Math.min(Math.max(0, Math.round(t * fps) / fps), duration);
  };

  // Press on the ruler or an empty part of a track: move the playhead there
  // and drag to scrub.
  const startScrub = (e: React.PointerEvent, clearSelection: boolean) => {
    if (e.button !== 0) return;
    if (clearSelection && !(e.shiftKey || e.metaKey || e.ctrlKey)) onSelect(new Set());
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

  const width = Math.max(duration * pps + 200, view.width - HEAD);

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

  const lanes = useMemo(
    () =>
      project.tracks.map((track) => (
        <div className={`tl-row ${track.kind}`} key={track.id} style={{ height: ROW[track.kind] }}>
          <div className="tl-head">{track.name}</div>
          <div className="tl-lane" style={{ width }} onPointerDown={(e) => startScrub(e, true)}>
            {track.clips.map((clip) => {
              const media = project.media[String(clip.media)];
              return (
                <ClipBlock
                  key={clip.id}
                  clip={clip}
                  name={media ? baseName(media.path) : "missing"}
                  kind={track.kind}
                  pps={pps}
                  selected={selection.has(clip.id)}
                  hasSound={media?.hasAudio ?? false}
                  onPick={pick}
                />
              );
            })}
          </div>
        </div>
      )),
    // startScrub reads pps, fps, duration, onSeek and onSelect.
    [project, pps, selection, width, pick, fps, duration, onSeek, onSelect],
  );

  return (
    <div
      className="timeline"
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
            <div className="tl-playhead-handle" style={{ left: time * pps }} />
          </div>
        </div>
        {lanes}
        <div className="tl-playhead" style={{ left: HEAD + time * pps }} />
      </div>
    </div>
  );
}
