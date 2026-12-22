import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { NumberField } from "./NumberField";
import type { Align, Clip, Edit, Title, TitleChange, TitleStyle } from "./project";

const STYLES: [TitleStyle, string, string][] = [
  ["title", "Title", "Large words over the picture"],
  ["card", "Card", "Words on a plain background that covers the picture"],
  ["lowerThird", "Lower third", "A name and what they do, low on the left"],
  ["caption", "Caption", "A line of text along the bottom"],
];

const WEIGHTS = [
  [300, "Light"],
  [400, "Regular"],
  [500, "Medium"],
  [600, "Semibold"],
  [700, "Bold"],
  [900, "Black"],
] as const;

const ALIGNS: [Align, string][] = [
  ["left", "Left"],
  ["center", "Centre"],
  ["right", "Right"],
];

/// Adds titles at the playhead, and changes the words and look of the
/// selected ones. With several selected it starts from the first, and
/// changes only what is touched.
export function TitleMenu({
  clips,
  disabled,
  onAdd,
  onEdit,
}: {
  /// The selected titles.
  clips: Clip[];
  disabled: boolean;
  onAdd: (style: TitleStyle) => void;
  onEdit: (edit: Edit) => void;
}) {
  const clip = clips[0];
  const title = clip?.title;
  return (
    <Menu
      label={
        <>
          <Icon name="text" /> Text
        </>
      }
      title="Add a title, or change the selected ones"
      disabled={disabled}
      align="left"
      role="dialog"
    >
      {() => (
        <div className="sound-panel picture-panel title-panel">
          <span className="faint">Add at the playhead</span>
          <div className="title-styles">
            {STYLES.map(([style, name, what]) => (
              <button key={style} onClick={() => onAdd(style)} title={what}>
                {name}
              </button>
            ))}
          </div>
          {title && (
            <Look
              key={clip.id}
              title={title}
              count={clips.length}
              onChange={(change) => onEdit({ kind: "setTitle", clips: clips.map((c) => c.id), change })}
            />
          )}
        </div>
      )}
    </Menu>
  );
}

function Look({ title, count, onChange }: { title: Title; count: number; onChange: (change: TitleChange) => void }) {
  const fonts = useFonts();
  // A font from another computer is still what the title asks for.
  const missing = title.font !== "" && fonts !== null && !fonts.includes(title.font);
  const boxed = alphaOf(title.background) > 0;
  return (
    <>
      <hr />
      {count === 1 ? (
        <>
          <LiveText label="Text" rows={2} value={title.text} onChange={(text) => onChange({ text })} />
          <LiveText label="Second line" rows={1} value={title.detail} onChange={(detail) => onChange({ detail })} />
        </>
      ) : (
        <span className="faint">For {count} titles</span>
      )}
      <label className="wide">
        <span>Font</span>
        <select value={title.font} onChange={(e) => onChange({ font: e.currentTarget.value })}>
          <option value="">System</option>
          {title.font !== "" && (missing || fonts === null) && (
            <option value={title.font}>
              {title.font}
              {missing ? " (not on this computer)" : ""}
            </option>
          )}
          {fonts?.map((f) => (
            <option key={f} value={f}>
              {f}
            </option>
          ))}
        </select>
      </label>
      <div className="pair">
        <label className="title-weight">
          <span>Weight</span>
          <select value={title.weight} onChange={(e) => onChange({ weight: Number(e.currentTarget.value) })}>
            {!WEIGHTS.some(([w]) => w === title.weight) && <option value={title.weight}>{title.weight}</option>}
            {WEIGHTS.map(([weight, name]) => (
              <option key={weight} value={weight}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <NumberField label="Size" unit="%" digits={1} min={1} max={100} step={0.5} value={title.size * 100} onSet={(v) => onChange({ size: v / 100 })} />
      </div>
      <div className="title-row" role="group" aria-label="Alignment">
        {ALIGNS.map(([align, name]) => (
          <button key={align} aria-pressed={title.align === align} onClick={() => onChange({ align })}>
            {name}
          </button>
        ))}
        <span className="spacer" />
        <button aria-pressed={title.italic} onClick={() => onChange({ italic: !title.italic })}>
          <i>Italic</i>
        </button>
      </div>
      <Colour label="Colour" value={title.color} onChange={(color) => onChange({ color })} />
      <hr />
      <Colour label="Behind" value={title.background} onChange={(background) => onChange({ background })} />
      {boxed && (
        <label className="title-check">
          <input type="checkbox" checked={title.fill} onChange={(e) => onChange({ fill: e.currentTarget.checked })} /> Cover the whole frame
        </label>
      )}
      <Slide label="Shadow" value={title.shadow} max={1} onChange={(shadow) => onChange({ shadow })} />
      <Slide label="Outline" value={title.outlineWidth} max={0.2} onChange={(outlineWidth) => onChange({ outlineWidth })} />
      {title.outlineWidth > 0 && <Colour label="Its colour" value={title.outline} onChange={(outline) => onChange({ outline })} />}
      <div className="pair">
        <NumberField label="Width" unit="%" min={5} max={100} value={title.width * 100} onSet={(v) => onChange({ width: v / 100 })} />
        <NumberField label="Lines" unit="×" digits={2} step={0.05} min={0.7} max={3} value={title.lineHeight} onSet={(lineHeight) => onChange({ lineHeight })} />
      </div>
    </>
  );
}

/// The computer's fonts; null until they are listed.
function useFonts() {
  const [fonts, setFonts] = useState<string[] | null>(null);
  useEffect(() => {
    let alive = true;
    invoke<string[]>("title_fonts")
      .then((f) => alive && setFonts(f))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  return fonts;
}

/// Text sent as it is typed.
function LiveText({ label, rows, value, onChange }: { label: string; rows: number; value: string; onChange: (text: string) => void }) {
  const [draft, setDraft] = useState(value);
  /// Sent, and not yet back as the project's: older text coming back must
  /// not replace what was typed since.
  const sent = useRef<string[]>([]);
  useEffect(() => {
    const i = sent.current.indexOf(value);
    if (i >= 0) {
      sent.current.splice(0, i + 1);
      return;
    }
    // Changed some other way, such as by an undo.
    sent.current = [];
    setDraft(value);
  }, [value]);
  return (
    <textarea
      aria-label={label}
      placeholder={label}
      rows={rows}
      maxLength={2000}
      value={draft}
      onChange={(e) => {
        const text = e.currentTarget.value;
        sent.current.push(text);
        setDraft(text);
        onChange(text);
      }}
    />
  );
}

const alphaOf = (color: string) => (color.length === 9 ? parseInt(color.slice(7), 16) : 255) / 255;

/// A colour, and how solid it is.
function Colour({ label, value, onChange }: { label: string; value: string; onChange: (color: string) => void }) {
  const alpha = alphaOf(value);
  const send = (rgb: string, a: number) => {
    const byte = Math.round(a * 255);
    onChange(byte === 255 ? rgb : rgb + byte.toString(16).padStart(2, "0"));
  };
  return (
    <div className="title-colour">
      <span>{label}</span>
      {/* Picking a colour for something unseen makes it seen. */}
      <input type="color" aria-label={label} value={value.slice(0, 7)} onChange={(e) => send(e.currentTarget.value, alpha || 1)} />
      <input
        type="range"
        aria-label={`${label}, how solid`}
        min={0}
        max={1}
        step={0.01}
        value={alpha}
        onChange={(e) => send(value.slice(0, 7), Number(e.currentTarget.value))}
      />
      <output className="mono">{Math.round(alpha * 100)}%</output>
    </div>
  );
}

function Slide({ label, value, max, onChange }: { label: string; value: number; max: number; onChange: (value: number) => void }) {
  const shown = value > 0 ? `${Math.round((value / max) * 100)}%` : "None";
  return (
    <label>
      <span>{label}</span>
      <input type="range" min={0} max={max} step={max / 100} value={value} aria-valuetext={shown} onChange={(e) => onChange(Number(e.currentTarget.value))} />
      <output className="mono">{shown}</output>
    </label>
  );
}
