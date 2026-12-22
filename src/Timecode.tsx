import { useLayoutEffect, useRef, useState } from "react";
import { onTime, position } from "./playback";
import { formatTime } from "./project";

/// A typed timecode as timeline seconds. Accepts the displayed form
/// (`m:ss:ff`, or `h:mm:ss:ff`, `ss:ff`), plain seconds (`12.5`), and
/// seconds relative to `now` (`+2`, `-0.5`). `null` if it doesn't parse.
export function parseTimecode(text: string, fps: number, now: number): number | null {
  const t = text.trim();
  if (/^[+-]\d+(\.\d+)?$/.test(t)) return now + Number(t);
  if (/^\d+(\.\d+)?$/.test(t)) return Number(t);
  if (!/^\d+(:\d+){1,3}$/.test(t)) return null;
  const parts = t.split(":").map(Number).reverse();
  const [frames, seconds = 0, minutes = 0, hours = 0] = parts;
  if (frames >= Math.ceil(fps) || (parts.length > 2 && seconds >= 60) || (parts.length > 3 && minutes >= 60)) return null;
  return hours * 3600 + minutes * 60 + seconds + frames / fps;
}

/// The time at the playhead, drawn straight to the page as it plays. Press
/// it to type another.
export function Timecode({ fps, disabled, onSeek, onError }: { fps: number; disabled: boolean; onSeek: (time: number) => void; onError: (error: string) => void }) {
  /// The timecode being typed, while it's being edited.
  const [typed, setTyped] = useState<string | null>(null);
  const shown = useRef<HTMLButtonElement>(null);
  const typing = typed !== null;
  useLayoutEffect(() => {
    if (typing) return;
    let last = "";
    return onTime((time) => {
      const text = formatTime(time, fps);
      if (text !== last && shown.current) shown.current.textContent = last = text;
    });
  }, [fps, typing]);
  if (!typing)
    return <button ref={shown} className="timecode" disabled={disabled} title="Type a timecode to jump to it" onClick={() => setTyped(formatTime(position().time, fps))} />;
  const commit = () => {
    setTyped(null);
    const t = parseTimecode(typed, fps, position().time);
    if (t === null) onError(`"${typed}" isn't a timecode; try 1:23:12 or 83.4`);
    else onSeek(t);
  };
  return (
    <input
      className="timecode"
      type="text"
      autoFocus
      aria-label="Go to timecode"
      value={typed}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setTyped(e.currentTarget.value)}
      onBlur={() => setTyped(null)}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        else if (e.key === "Escape") setTyped(null);
      }}
    />
  );
}
