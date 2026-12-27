// How the selected titles read and look, in the inspector.

import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Amount, Check, Choices, Row, Slide } from "./controls";
import type { Align, Placement, Title, TitleChange } from "./project";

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

/// The usual ways subtitles stand out from the picture.
const CLEAR = "#00000000";
const STYLES = [
  ["boxed", "Boxed"],
  ["outline", "Outline"],
  ["shadow", "Shadow"],
] as const;
type Style = (typeof STYLES)[number][0];
const LOOKS: Record<Style, TitleChange> = {
  boxed: { background: "#000000a6", outlineWidth: 0, shadow: 0 },
  outline: { background: CLEAR, outline: "#000000", outlineWidth: 0.08, shadow: 0 },
  shadow: { background: CLEAR, outlineWidth: 0, shadow: 0.8 },
};
const styleOf = (t: Title): Style | null => (alphaOf(t.background) > 0 ? "boxed" : t.outlineWidth > 0 ? "outline" : t.shadow > 0 ? "shadow" : null);

/// How high up the frame the middle of the subtitles is, in percent, and
/// where new ones are (see `Subtitles::new`). And whether each word is
/// coloured as it is said.
export type Lines = { placement: Placement; shown: Placement; home: number; onTry: (y: number | null) => void; onSet: (y: number) => void; colourWords: boolean; onColourWords: (on: boolean) => void };
const height = (y: number) => (0.5 - y) * 100;

/// With several selected it starts from the first, and changes only what is
/// touched.
export function TitleLook({ title, count, subtitles, onChange }: { title: Title; count: number; subtitles?: Lines; onChange: (change: TitleChange) => void }) {
  const boxed = alphaOf(title.background) > 0;
  const size = (
    <Slide label="Size" unit="%" digits={1} min={1} max={100} from={(v) => 10 ** v} to={Math.log10} home={title.size * 100} step={0.1} value={title.size * 100} onSet={(v) => onChange({ size: v / 100 })} />
  );
  return (
    <>
      {count === 1 && (
        <>
          <LiveText label="Text" rows={2} value={title.text} onChange={(text) => onChange({ text })} />
          {!subtitles && <LiveText label="Second line" rows={1} value={title.detail} onChange={(detail) => onChange({ detail })} />}
        </>
      )}
      {subtitles && (
        <>
          <Row label="Style">
            <Choices label="Style" options={STYLES} value={styleOf(title)} onPick={(style) => onChange(LOOKS[style])} />
          </Row>
          {size}
          <Slide
            label="Height"
            unit="%"
            digits={1}
            min={3}
            max={97}
            step={0.5}
            home={subtitles.home}
            value={height(subtitles.placement.y)}
            tried={height(subtitles.shown.y)}
            onTry={(v) => subtitles.onTry(v === null ? null : 0.5 - v / 100)}
            onSet={(v) => subtitles.onSet(0.5 - v / 100)}
          />
          <Check label="Colour each word as it is said" checked={subtitles.colourWords} onChange={subtitles.onColourWords} />
        </>
      )}
      <Font value={title.font} onChange={(font) => onChange({ font })} />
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
      {!subtitles && size}
      <Colour label="Colour" value={title.color} onChange={(color) => onChange({ color })} />
      <Colour label="Behind" value={title.background} onChange={(background) => onChange({ background })} />
      {boxed && !subtitles && <Check label="Cover the whole frame" checked={title.fill} onChange={(fill) => onChange({ fill })} />}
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

/// `usual` is what no font of its own is called.
export function Font({ value, usual = "System", onChange }: { value: string; usual?: string; onChange: (font: string) => void }) {
  const fonts = useFonts();
  // A font from another computer is still what is asked for.
  const missing = value !== "" && fonts !== null && !fonts.includes(value);
  return (
    <Row label="Font">
      <select aria-label="Font" value={value} onChange={(e) => onChange(e.currentTarget.value)}>
        <option value="">{usual}</option>
        {value !== "" && (missing || fonts === null) && (
          <option value={value}>
            {value}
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

/// Text sent as it is typed: what the field shows, and how to change it.
export function useLive(value: string, onChange: (text: string) => void): [string, (text: string) => void] {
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
  const write = (text: string) => {
    sent.current.push(text);
    setDraft(text);
    onChange(text);
  };
  return [draft, write];
}

export function LiveText({ label, rows, longest = 2000, value, onChange }: { label: string; rows: number; longest?: number; value: string; onChange: (text: string) => void }) {
  const [draft, write] = useLive(value, onChange);
  return (
    <textarea
      aria-label={label}
      placeholder={label}
      rows={rows}
      maxLength={longest}
      value={draft}
      onChange={(e) => write(e.currentTarget.value)}
    />
  );
}

const alphaOf = (color: string) => (color.length === 9 ? parseInt(color.slice(7), 16) : 255) / 255;

/// A colour, and how solid it is.
export function Colour({ label, value, onChange }: { label: string; value: string; onChange: (color: string) => void }) {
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
