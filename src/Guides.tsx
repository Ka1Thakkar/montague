import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { useCropGuide, useSafeAreas, useWholePicture } from "./prefs";
import type { View } from "./view";

/// Shapes other than the timeline's own that a video may also be cut for.
const CROPS: [string, string][] = [
  ["9:16", "Shorts, Reels, TikTok"],
  ["1:1", "Square"],
  ["4:5", "Portrait feed"],
];

const ratioOf = (crop: string) => {
  const [w, h] = crop.split(":").map(Number);
  return w / h;
};

/// Guides over the picture: what a 9:16 or 1:1 crop of its middle keeps, and
/// broadcast safe areas (action, 93% of the frame, and title, 90%) with a
/// centre mark, inside the crop when there is one. Drawn in the webview over
/// the picture, which the renderer fits to the timeline's shape, so the
/// guides fit that shape inside the hole too, zoomed and moved alike.
export function Guides({ width, height, view }: { width: number; height: number; view: View }) {
  const [safe] = useSafeAreas();
  const [crop] = useCropGuide();
  if (!(width > 0 && height > 0) || (!safe && !crop)) return null;
  const ratio = width / height;
  const kept = crop ? ratioOf(crop) : ratio;
  const vars = { "--ratio": ratio, "--zoom": view.zoom, "--x": view.x, "--y": view.y } as React.CSSProperties;
  return (
    <div className="guides" aria-hidden style={vars}>
      <div className="guide-frame">
        <div
          className={crop ? "guide-crop" : "guide-whole"}
          style={{ width: `${Math.min(1, kept / ratio) * 100}%`, height: `${Math.min(1, ratio / kept) * 100}%` }}
        >
          {safe && (
            <>
              <div className="safe action" />
              <div className="safe title" />
              <div className="safe-centre" />
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/// The button that picks which guides show.
export function GuidesMenu() {
  const [safe, setSafe] = useSafeAreas();
  const [crop, setCrop] = useCropGuide();
  const [whole, setWhole] = useWholePicture();
  return (
    <Menu
      label={
        <>
          <Icon name="safe" /> {crop}
        </>
      }
      title="Guides over the picture; they aren't exported"
      on={safe || crop !== null}
    >
      {() => (
        <>
          <button role="menuitemcheckbox" aria-checked={safe} onClick={() => setSafe(!safe)}>
            Safe areas <small>Action and title</small>
          </button>
          <button role="menuitemcheckbox" aria-checked={whole} onClick={() => setWhole(!whole)}>
            Whole picture <small>When only a part shows</small>
          </button>
          <hr />
          {CROPS.map(([shape, use]) => (
            <button key={shape} role="menuitemradio" aria-checked={crop === shape} onClick={() => setCrop(crop === shape ? null : shape)}>
              {shape} <small>{use}</small>
            </button>
          ))}
        </>
      )}
    </Menu>
  );
}
