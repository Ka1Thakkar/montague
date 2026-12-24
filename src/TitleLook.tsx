// How the selected titles read and look, in the inspector.

import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Amount, Check, Choices, Row, Slide } from "./controls";
import type { Align, Title, TitleChange } from "./project";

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

/// With several selected it starts from the first, and changes only what is
/// touched.
export function TitleLook({ title, count, onChange }: { title: Title; count: number; onChange: (change: TitleChange) => void }) {
  const fonts = useFonts();
  // A font from another computer is still what the title asks for.
  const missing = title.font !== "" && fonts !== null && !fonts.includes(title.font);
  const boxed = alphaOf(title.background) > 0;
  return (
    <>
      {count === 1 && (
        <>
          <LiveText label="Text" rows={2} value={title.text} onChange={(text) => onChange({ text })} />
          <LiveText label="Second line" rows={1} value={title.detail} onChange={(detail) => onChange({ detail })} />
        </>
      )}
      <Row label="Font">
        <select aria-label="Font" value={title.font} onChange={(e) => onChange({ font: e.currentTarget.value })}>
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
      </Row>
      <Row label="Weight">
        <select aria-label="Weight" value={title.weight} onChange={(e) => onChange({ weight: Number(e.currentTarget.value) })}>
          {!WEIGHTS.some(([w]) => w === title.weight) && <option value={title.weight}>{title.weight}</option>}
          {WEIGHTS.map(([weight, name]) => (
            <option key={weight} value={weight}>
              {name}
            </option>
          ))}
        </select>
      </Row>
      <Row label="Align">
        <Choices label="Alignment" options={ALIGNS} value={title.align} onPick={(align) => onChange({ align })} />
        <div className="insp-choices insp-italic">
          <button aria-pressed={title.italic} aria-label="Italic" title="Italic" onClick={() => onChange({ italic: !title.italic })}>
            <i>I</i>
          </button>
        </div>
      </Row>
      <Slide label="Size" unit="%" digits={1} min={1} max={100} from={(v) => 10 ** v} to={Math.log10} home={title.size * 100} step={0.1} value={title.size * 100} onSet={(v) => onChange({ size: v / 100 })} />
      <Colour label="Colour" value={title.color} onChange={(color) => onChange({ color })} />
      <Colour label="Behind" value={title.background} onChange={(background) => onChange({ background })} />
      {boxed && <Check label="Cover the whole frame" checked={title.fill} onChange={(fill) => onChange({ fill })} />}
      <Slide label="Shadow" unit="%" min={0} max={100} home={0} step={1} value={title.shadow * 100} onSet={(v) => onChange({ shadow: v / 100 })} />
      <Slide label="Outline" unit="%" min={0} max={100} home={0} step={1} value={title.outlineWidth * 500} onSet={(v) => onChange({ outlineWidth: v / 500 })} />
      {title.outlineWidth > 0 && <Colour label="Its colour" value={title.outline} onChange={(outline) => onChange({ outline })} />}
      <Row label="Box">
        <Amount label="Width" prefix="Width" unit="%" min={5} max={100} home={title.width * 100} step={0.5} value={title.width * 100} onSet={(v) => onChange({ width: v / 100 })} />
        <Amount label="Line height" prefix="Lines" digits={2} min={0.7} max={3} home={title.lineHeight} step={0.01} value={title.lineHeight} onSet={(lineHeight) => onChange({ lineHeight })} />
      </Row>
    </>
  );
}

/// The computer's fonts; null until they are listed, once.
let listed: string[] | null = null;
function useFonts() {
  const [fonts, setFonts] = useState(listed);
  useEffect(() => {
    let alive = true;
    if (!listed)
      invoke<string[]>("title_fonts")
        .then((f) => {
          listed = f;
          if (alive) setFonts(f);
        })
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
    <Row label={label}>
      {/* Picking a colour for something unseen makes it seen. */}
      <input type="color" aria-label={label} value={value.slice(0, 7)} onChange={(e) => send(e.currentTarget.value, alpha || 1)} />
      <Amount label={`${label}, how solid`} unit="%" min={0} max={100} home={Math.round(alpha * 100)} step={1} value={Math.round(alpha * 100)} onSet={(v) => send(value.slice(0, 7), v / 100)} />
    </Row>
  );
}
