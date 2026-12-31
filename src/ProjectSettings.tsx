import { useState } from "react";
import { Dialog } from "./Dialog";
import { type Edit, fps, timelines, type Project, type Rate } from "./project";

const SHAPES = [
  { name: "Wide", w: 16, h: 9 },
  { name: "Vertical", w: 9, h: 16 },
  { name: "Square", w: 1, h: 1 },
  { name: "Portrait", w: 4, h: 5 },
  { name: "Classic", w: 4, h: 3 },
  { name: "Cinema", w: 21, h: 9 },
];
const SIDES = [
  { side: 720, name: "720p" },
  { side: 1080, name: "1080p" },
  { side: 1440, name: "1440p" },
  { side: 2160, name: "4K" },
];
const RATES: Rate[] = [
  { num: 24000, den: 1001 },
  { num: 24, den: 1 },
  { num: 25, den: 1 },
  { num: 30000, den: 1001 },
  { num: 30, den: 1 },
  { num: 48, den: 1 },
  { num: 50, den: 1 },
  { num: 60000, den: 1001 },
  { num: 60, den: 1 },
];

const even = (v: number) => 2 * Math.round(v / 2);
/// A shape with its shorter side `side` pixels.
const sized = (s: { w: number; h: number }, side: number) => {
  const scale = side / Math.min(s.w, s.h);
  return { width: even(s.w * scale), height: even(s.h * scale) };
};
const rateKey = (r: Rate) => `${r.num}/${r.den}`;

/// The size and frame rate of the project's picture.
export function ProjectSettings({ project, onEdit, onClose }: { project: Project; onEdit: (edit: Edit) => void; onClose: () => void }) {
  const now = project.settings;
  const [width, setWidth] = useState(String(now.width));
  const [height, setHeight] = useState(String(now.height));
  const [rate, setRate] = useState(now.rate);
  const [w, h] = [Number(width), Number(height)];
  const good = (v: number) => Number.isInteger(v) && v >= 16 && v <= 8192 && v % 2 === 0;
  const valid = good(w) && good(h);
  const side = Math.min(w, h);
  // Whichever shape makes these numbers at this size.
  const shape = SHAPES.find((s) => {
    const at = sized(s, side);
    return at.width === w && at.height === h;
  });
  const set = (size: { width: number; height: number }) => {
    setWidth(String(size.width));
    setHeight(String(size.height));
  };
  const rates = RATES.some((r) => rateKey(r) === rateKey(now.rate)) ? RATES : [now.rate, ...RATES];
  // As the import decides it.
  const videoDecides = !now.chosen && !Object.values(project.media).some((m) => m.hasVideo && !m.still);
  const hasClips = project.tracks.some((t) => t.clips.length > 0);
  return (
    <Dialog title="Project settings" onClose={onClose}>
      {project.shorts.length > 0 && (
        <p className="help">
          {project.on === undefined ? "These are for the full video. Each short has its own." : `These are for the short “${timelines(project).find((t) => t.open)?.name}” only.`}
        </p>
      )}
      <div className="shapes" role="group" aria-label="Shape">
        {SHAPES.map((s) => (
          <button key={s.name} type="button" aria-pressed={s === shape} onClick={() => set(sized(s, valid ? side : 1080))}>
            <i style={{ aspectRatio: `${s.w} / ${s.h}`, [s.w >= s.h ? "width" : "height"]: 26 }} />
            {s.name}
            <small>
              {s.w}:{s.h}
            </small>
          </button>
        ))}
      </div>
      <div className="setrow">
        <span>Resolution</span>
        <span className="segments cut" role="group" aria-label="Resolution">
          {SIDES.map((s) => (
            <button key={s.side} type="button" aria-pressed={side === s.side} disabled={!valid} onClick={() => set(sized(shape ?? { w, h }, s.side))}>
              {s.name}
            </button>
          ))}
        </span>
      </div>
      <div className="setrow">
        <span>Size</span>
        <span className="size">
          <input type="number" min={16} max={8192} step={2} value={width} onChange={(e) => setWidth(e.currentTarget.value)} aria-label="Width" aria-invalid={!good(w)} />
          ×
          <input type="number" min={16} max={8192} step={2} value={height} onChange={(e) => setHeight(e.currentTarget.value)} aria-label="Height" aria-invalid={!good(h)} />
        </span>
      </div>
      <div className="setrow">
        <span>Frame rate</span>
        <select aria-label="Frame rate" value={rateKey(rate)} onChange={(e) => setRate(rates.find((r) => rateKey(r) === e.currentTarget.value)!)}>
          {rates.map((r) => (
            <option key={rateKey(r)} value={rateKey(r)}>
              {Number(fps(r).toFixed(3))} fps
            </option>
          ))}
        </select>
      </div>
      <p className="help">
        {!valid
          ? "Width and height must be even numbers from 16 to 8192."
          : hasClips
            ? "Clips keep their timing and fit inside the new frame. Use Picture to make one fill it."
            : videoDecides
              ? "Until you set these, the first video you add does."
              : "Videos you add fit inside this frame."}
      </p>
      <div className="dialog-actions">
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button
          className="primary"
          disabled={!valid}
          onClick={() => {
            onEdit({ kind: "setFormat", width: w, height: h, rate });
            onClose();
          }}
        >
          Apply
        </button>
      </div>
    </Dialog>
  );
}
