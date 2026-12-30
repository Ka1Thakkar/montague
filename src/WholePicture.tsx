import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { posed } from "./keys";
import { shapeOf, sizeIn, type Tried } from "./placement";
import { spaced, zoomedAt } from "./zooms";
import { usePlayback } from "./playback";
import { isDrawn, playedAt, secs, type Clip, type Placement, type PlacementChange, type Project } from "./project";

/// How tall the picture is fetched, pixels.
const HEIGHT = 360;
/// How long the playhead rests before it is, ms.
const REST = 120;

const covers = (clip: Clip, time: number) => time >= secs(clip.start) - 1e-3 && time < secs(clip.start + clip.duration) - 1e-3;

/// Which of the footage at `time` this is about: the selected clip, or else
/// what is lowest, which the rest lies over.
function shownIn(project: Project, chosen: number | null, time: number): Clip | null {
  const tracks = project.tracks.filter((t) => t.kind === "video" && !t.hidden && !t.subtitles && !t.locked);
  const there = tracks.flatMap((t) => t.clips.filter((c) => !isDrawn(c) && covers(c, time)));
  return there.find((c) => c.id === chosen) ?? there[there.length - 1] ?? null;
}

/// All of a clip's picture, beside a frame that shows only a part of it, with
/// that part outlined: drag it to show another.
export function WholePicture({
  project,
  chosen,
  fps,
  tried,
  onTry,
  onPlace,
}: {
  project: Project;
  /// The clip selected, if one is.
  chosen: number | null;
  fps: number;
  tried: Tried | null;
  /// Shows a placement while dragging; null puts it back.
  onTry: (clip: number, placement: Placement | null) => void;
  onPlace: (clip: number, change: PlacementChange) => void;
}) {
  const time = usePlayback((p) => (p.playing ? null : p.time));
  const clip = time === null ? null : shownIn(project, chosen, time);
  // Zoomed in on, what shows isn't where it is placed.
  if (time === null || !clip || zoomedAt(clip, time, fps)) return null;
  const own = posed(clip, time, fps).placement;
  const placement = (tried?.clip === clip.id && tried.placement) || own;
  const [picture, frame] = [shapeOf(project, clip), project.settings.width / project.settings.height];
  const { width, height } = sizeIn(placement.scale * spaced((tried?.clip === clip.id && tried.mount) || clip.mount), picture, frame);
  const media = project.media[String(clip.media)];
  // Nothing of it is outside the frame, or it's turned and no upright part
  // of it is what shows.
  if (!media || placement.rotation !== 0 || (width < 1.001 && height < 1.001)) return null;
  return (
    <div className="guides whole" style={{ "--ratio": frame } as React.CSSProperties}>
      <div className="whole-side">
        <Part
          key={clip.id}
          path={media.path}
          time={media.still ? 0 : secs(playedAt(clip, time, fps))}
          aspect={picture}
          size={{ width, height }}
          placement={placement}
          onTry={(p) => onTry(clip.id, p)}
          onPlace={(change) => onPlace(clip.id, change)}
        />
      </div>
    </div>
  );
}

function Part({
  path,
  time,
  aspect,
  size,
  placement,
  onTry,
  onPlace,
}: {
  path: string;
  /// In the media, seconds.
  time: number;
  aspect: number;
  /// The picture's, as parts of the frame's.
  size: { width: number; height: number };
  placement: Placement;
  onTry: (placement: Placement | null) => void;
  onPlace: (change: PlacementChange) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [here, setHere] = useState(false);
  useEffect(() => {
    let alive = true;
    const due = setTimeout(async () => {
      try {
        const bytes = await invoke<ArrayBuffer>("clip_picture", { media: path, time, height: HEIGHT });
        const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
        const to = canvas.current;
        if (alive && to) {
          [to.width, to.height] = [image.width, image.height];
          to.getContext("2d")?.drawImage(image, 0, 0);
          setHere(true);
        }
        image.close();
      } catch {
        // The preview says what's wrong with the file.
        if (alive) setHere(false);
      }
    }, REST);
    return () => {
      alive = false;
      clearTimeout(due);
    };
  }, [path, time]);

  /// Stops the drag going on, for when this goes away in the middle of it.
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  const drag = (down: React.PointerEvent<HTMLDivElement>) => {
    if (down.button !== 0) return;
    down.preventDefault();
    down.stopPropagation();
    const box = down.currentTarget.getBoundingClientRect();
    const pointer = down.pointerId;
    let change: { x: number; y: number } | null = null;
    // The picture goes the other way from the part of it that shows, and no
    // further than its edge being the frame's.
    const moved = (from: number, by: number, size: number) => {
      const most = (size - 1) / 2;
      return most <= 0 ? from : Math.min(most, Math.max(-most, from - by * size));
    };
    const move = (e: PointerEvent) => {
      if (e.pointerId !== pointer) return;
      if (!change && Math.hypot(e.clientX - down.clientX, e.clientY - down.clientY) < 3) return;
      change = {
        x: moved(placement.x, (e.clientX - down.clientX) / box.width, size.width),
        y: moved(placement.y, (e.clientY - down.clientY) / box.height, size.height),
      };
      onTry({ ...placement, ...change });
    };
    const finish = (keep: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      stop.current = null;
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
    stop.current = cancel;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };

  const percent = (part: number) => `${part * 100}%`;
  return (
    <div className="whole-picture" hidden={!here} style={{ aspectRatio: aspect, "--aspect": aspect } as React.CSSProperties} onPointerDown={drag} title="The whole picture. Drag to choose the part that shows.">
      <canvas ref={canvas} />
      <div
        className="whole-part"
        style={{
          width: percent(1 / size.width),
          height: percent(1 / size.height),
          left: percent(0.5 - (0.5 + placement.x) / size.width),
          top: percent(0.5 - (0.5 + placement.y) / size.height),
        }}
      />
    </div>
  );
}
