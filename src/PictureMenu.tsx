import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { NumberField } from "./NumberField";
import { FILLING, fillScale, LARGEST, samePlacement, SMALLEST } from "./placement";
import type { Clip, Placement, PlacementChange } from "./project";

const SIDES = [
  ["left", "Left"],
  ["right", "Right"],
  ["top", "Top"],
  ["bottom", "Bottom"],
] as const;

/// Position, size, turn, opacity and crop of the selected clips' pictures.
/// With several selected it starts from the first, and changes only what is
/// touched.
export function PictureMenu({
  clips,
  frame,
  shape,
  tried,
  onTry,
  onPlace,
}: {
  clips: Clip[];
  /// The timeline's size, pixels.
  frame: { width: number; height: number };
  /// The first clip's picture's width over its height.
  shape: number;
  /// The first clip's placement while it is being dragged.
  tried: Placement | null;
  onTry: (placement: Placement | null) => void;
  onPlace: (change: PlacementChange, reset?: boolean) => void;
}) {
  const clip = clips[0];
  const now = tried ?? clip?.placement ?? FILLING;
  const fill = fillScale(shape, frame.width / frame.height);
  return (
    <Menu
      label={
        <>
          <Icon name="picture" /> Picture
        </>
      }
      title="Position, size, opacity and crop of the selected clips"
      disabled={!clip}
      align="left"
      role="dialog"
    >
      {() =>
        clip && (
          <div className="sound-panel picture-panel">
            <Slide
              label="Size"
              value={now.scale}
              // Even steps are even ratios, so small sizes get as much room.
              from={(v) => 10 ** v}
              to={Math.log10}
              range={[-1.3, 1, 0.005]}
              home={1}
              onTry={(scale) => onTry({ ...now, scale })}
              onSet={(scale) => onPlace({ scale })}
            />
            <Slide
              label="Opacity"
              value={now.opacity}
              range={[0, 1, 0.01]}
              home={1}
              onTry={(opacity) => onTry({ ...now, opacity })}
              onSet={(opacity) => onPlace({ opacity })}
            />
            <div className="pair">
              <NumberField label="X" unit="px" value={now.x * frame.width} onSet={(x) => onPlace({ x: x / frame.width })} />
              <NumberField label="Y" unit="px" value={now.y * frame.height} onSet={(y) => onPlace({ y: y / frame.height })} />
              <NumberField
                label="Size"
                unit="%"
                digits={1}
                min={SMALLEST * 100}
                max={LARGEST * 100}
                value={now.scale * 100}
                onSet={(scale) => onPlace({ scale: scale / 100 })}
              />
              <NumberField label="Turn" unit="°" digits={1} value={now.rotation} onSet={(rotation) => onPlace({ rotation })} />
            </div>
            <hr />
            <span className="faint">Crop</span>
            <div className="pair" role="group" aria-label="Crop">
              {SIDES.map(([side, name]) => (
                <NumberField
                  key={side}
                  label={name}
                  unit="%"
                  digits={1}
                  min={0}
                  max={99}
                  value={now.crop[side] * 100}
                  onSet={(part) => onPlace({ crop: { [side]: part / 100 } })}
                />
              ))}
            </div>
            <div className="picture-actions">
              {/* Several clips may each need a size of their own. */}
              {clips.length === 1 && fill > 1.001 && (
                <button onClick={() => onPlace({ scale: fill, x: 0, y: 0 })} title="Make it big enough to leave no bars">
                  Fill the frame
                </button>
              )}
              <button onClick={() => onPlace({}, true)} disabled={clips.every((c) => samePlacement(c.placement, FILLING))}>
                Reset
              </button>
            </div>
            {clips.length > 1 && <p className="faint">For {clips.length} clips</p>}
          </div>
        )
      }
    </Menu>
  );
}

const same = (v: number) => v;

/// A slider shown as a percentage. The preview follows it; letting go makes
/// it one edit.
function Slide({
  label,
  value,
  from = same,
  to = same,
  range: [min, max, step],
  home,
  onTry,
  onSet,
}: {
  label: string;
  value: number;
  /// From the slider's own scale to the value, and back.
  from?: (v: number) => number;
  to?: (v: number) => number;
  range: [number, number, number];
  /// Where a double-click puts it.
  home: number;
  onTry: (value: number) => void;
  onSet: (value: number) => void;
}) {
  const send = (e: React.SyntheticEvent<HTMLInputElement>) => {
    if (!e.currentTarget.dataset.moved) return;
    delete e.currentTarget.dataset.moved;
    onSet(from(Number(e.currentTarget.value)));
  };
  const shown = `${Math.round(value * 100)}%`;
  return (
    <label>
      <span>{label}</span>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={to(value)}
        aria-valuetext={shown}
        onChange={(e) => {
          e.currentTarget.dataset.moved = "1";
          onTry(from(Number(e.currentTarget.value)));
        }}
        onPointerUp={send}
        onKeyUp={send}
        onBlur={send}
        onDoubleClick={() => onSet(home)}
        title="Double-click for 100%"
      />
      <output className="mono">{shown}</output>
    </label>
  );
}
