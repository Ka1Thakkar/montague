import { useState } from "react";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { NumberField } from "./NumberField";
import { speedOf, type Clip, type Edit } from "./project";

const PRESETS = [0.5, 1, 1.5, 2, 4];

/// How fast the selected clips play, and freeze frames. With several
/// selected it starts from the first.
export function SpeedMenu({ clips, disabled, onEdit, onFreeze }: { clips: Clip[]; disabled: boolean; onEdit: (edit: Edit) => void; onFreeze: () => void }) {
  const [ripple, setRipple] = useState(true);
  const clip = clips[0];
  const now = clip ? speedOf(clip) : 1;
  const set = (change: { speed?: number; reverse?: boolean }) => onEdit({ kind: "setSpeed", clips: clips.map((c) => c.id), ripple, ...change });
  return (
    <Menu
      label={
        <>
          <Icon name="speed" /> Speed
        </>
      }
      title="How fast the selected clips play, and freeze frames"
      disabled={disabled}
      align="left"
      role="dialog"
    >
      {(close) => (
        <div className="sound-panel picture-panel title-panel speed-panel">
          {clip ? (
            <>
              <div className="title-row" role="group" aria-label="Speed">
                {PRESETS.map((speed) => (
                  <button key={speed} aria-pressed={Math.abs(now) === speed} onClick={() => set({ speed })}>
                    {speed}×
                  </button>
                ))}
              </div>
              <NumberField label="Speed" unit="%" digits={1} min={10} max={1000} value={Math.abs(now) * 100} onSet={(v) => set({ speed: v / 100 })} />
              <label className="title-check">
                <input type="checkbox" checked={now < 0} onChange={(e) => set({ reverse: e.currentTarget.checked })} /> Play backwards
              </label>
              <label className="title-check">
                <input type="checkbox" checked={ripple} onChange={(e) => setRipple(e.currentTarget.checked)} /> Move what follows along
              </label>
              {clips.length > 1 && <p className="faint">For {clips.length} clips</p>}
            </>
          ) : (
            <span className="faint">Select a clip to change its speed</span>
          )}
          <hr />
          <div className="title-row">
            <button
              onClick={() => {
                onFreeze();
                close();
              }}
              title="Hold the frame at the playhead for 2 seconds, then play on"
            >
              Freeze frame at playhead
            </button>
          </div>
        </div>
      )}
    </Menu>
  );
}
