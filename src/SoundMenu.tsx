import { useEffect, useState } from "react";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { NumberField } from "./NumberField";
import { secs, type Clip, type Edit } from "./project";

/// Decibels: silence, and as loud as it goes (see `Level` in the backend).
const SILENT = -60;
const LOUDEST = 24;

const shown = (gain: number) => (gain <= SILENT ? "−∞" : `${gain > 0 ? "+" : gain < 0 ? "−" : ""}${Math.abs(gain).toFixed(1)}`);

/// Volume and fades for the selected clips that have sound. With several
/// selected it starts from the first, and changes only what is touched.
export function SoundMenu({ clips, onEdit }: { clips: Clip[]; onEdit: (edit: Edit) => void }) {
  const ids = clips.map((c) => c.id);
  const set = (change: { gain?: number; fadeIn?: number; fadeOut?: number }) => onEdit({ kind: "setLevel", clips: ids, ...change });
  const level = clips[0]?.level;
  return (
    <Menu
      label={
        <>
          <Icon name="sound" /> Volume
        </>
      }
      title="Volume and fades of the selected clips"
      disabled={!level}
      align="left"
      role="dialog"
    >
      {() =>
        level && (
          <div className="sound-panel">
            <Gain key={ids.join()} gain={level.gain} onSet={(gain) => set({ gain })} />
            <NumberField label="Fade in" unit="s" digits={2} step={0.1} min={0} value={secs(level.fadeIn)} onSet={(fadeIn) => set({ fadeIn })} />
            <NumberField label="Fade out" unit="s" digits={2} step={0.1} min={0} value={secs(level.fadeOut)} onSet={(fadeOut) => set({ fadeOut })} />
            {clips.length > 1 && <p className="faint">For {clips.length} clips</p>}
          </div>
        )
      }
    </Menu>
  );
}

function Gain({ gain, onSet }: { gain: number; onSet: (gain: number) => void }) {
  // Sent when the drag ends, so it is one undo step.
  const [draft, setDraft] = useState(gain);
  useEffect(() => setDraft(gain), [gain]);
  const send = () => draft !== gain && onSet(draft);
  return (
    <label>
      <span>Volume</span>
      <input
        type="range"
        min={SILENT}
        max={LOUDEST}
        step={0.5}
        value={draft}
        aria-valuetext={`${shown(draft)} dB`}
        onChange={(e) => setDraft(Number(e.currentTarget.value))}
        onPointerUp={send}
        onKeyUp={send}
        onBlur={send}
        onDoubleClick={() => onSet(0)}
        title="Double-click for 0 dB, as recorded"
      />
      <output className="mono">{shown(draft)} dB</output>
    </label>
  );
}
