// A clip's colours, in the inspector (see grade.rs).

import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { Row, Section, Slide } from "./controls";
import { Icon } from "./Icon";
import { animated, COLOUR_PROPS } from "./keys";
import { position } from "./playback";
import { AS_SHOT, baseName, FLICKS_PER_SECOND, type Clip, type Grade, type GradeChange } from "./project";

type Part = Exclude<keyof Grade, "lut" | "exposure">;
const LIGHT: [Part, string][] = [
  ["contrast", "Contrast"],
  ["highlights", "Highlights"],
  ["shadows", "Shadows"],
];
const HUE: [Part, string, [string, string]?][] = [
  ["temperature", "Warmth", ["--video", "--warn"]],
  ["tint", "Tint", ["--audio", "--graphics"]],
  ["saturation", "Saturation"],
];
const signed = (v: number, digits: number) => `${v > 0 ? "+" : v < 0 ? "−" : ""}${Number(Math.abs(v).toFixed(digits))}`;

export function Colour({
  clips,
  note,
  onTry,
  onGrade,
}: {
  /// Those with footage.
  clips: Clip[];
  note: string | null;
  onTry: (clip: number, grade: Grade | null) => void;
  onGrade: (clips: number[], change: GradeChange, reset?: boolean) => void;
}) {
  const ids = clips.map((c) => c.id);
  const grade = clips[0].grade ?? AS_SHOT;
  const set = (change: GradeChange) => onGrade(ids, change);
  const attempt = (change: GradeChange | null) => {
    // On the one to be seen, when it is one of several.
    const now = position().time * FLICKS_PER_SECOND;
    const clip = clips.find((c) => c.start <= now && now < c.start + c.duration) ?? clips[0];
    onTry(clip.id, change && ({ ...(clip.grade ?? AS_SHOT), ...change } as Grade));
  };
  const part = (name: Part) => ({
    keys: [name],
    home: 0,
    min: -100,
    max: 100,
    step: 0.5,
    say: (v: number) => signed(v, 0),
    value: grade[name] * 100,
    onTry: (v: number | null) => attempt(v === null ? null : { [name]: v / 100 }),
    onSet: (v: number) => set({ [name]: v / 100 }),
  });
  const look = JSON.stringify(grade);
  const differ = clips.some((c) => JSON.stringify(c.grade ?? AS_SHOT) !== look);
  return (
    <Section name="Colour" note={note} onReset={clips.some((c) => c.grade || animated(c, COLOUR_PROPS)) ? () => onGrade(ids, {}, true) : undefined}>
      <Slide
        label="Exposure"
        keys={["exposure"]}
        digits={2}
        home={0}
        min={-5}
        max={5}
        step={0.01}
        say={(v) => signed(v, 2)}
        value={grade.exposure}
        onTry={(exposure) => attempt(exposure === null ? null : { exposure })}
        onSet={(exposure) => set({ exposure })}
      />
      {LIGHT.map(([name, label]) => (
        <Slide key={name} label={label} {...part(name)} />
      ))}
      {HUE.map(([name, label, ends]) => (
        <Slide key={name} label={label} ends={ends} {...part(name)} />
      ))}
      <LutRows lut={grade.lut ?? null} onSet={(lut) => set({ lut })} onTry={(lut) => attempt(lut ? { lut } : null)} />
      {differ && (
        <button className="insp-do" onClick={() => set({ ...grade, lut: grade.lut ?? null })} title="The colours shown here are the first clip's">
          Give all {clips.length} these colours
        </button>
      )}
    </Section>
  );
}

function LutRows({ lut, onSet, onTry }: { lut: Grade["lut"] | null; onSet: (lut: Grade["lut"] | null) => void; onTry: (lut: Grade["lut"] | null) => void }) {
  /// Why the LUT, or one just chosen, can't be used.
  const [wrong, setWrong] = useState<string | null>(null);
  const path = lut?.path;
  useEffect(() => {
    setWrong(null);
    if (!path) return;
    let alive = true;
    invoke("lut_check", { path }).catch((e) => alive && setWrong(String(e)));
    return () => {
      alive = false;
    };
  }, [path]);
  const choose = async () => {
    const chosen = await open({ filters: [{ name: "LUT", extensions: ["cube"] }] }).catch(() => null);
    if (typeof chosen !== "string") return;
    try {
      await invoke("lut_check", { path: chosen });
      setWrong(null);
      onSet({ path: chosen, amount: lut?.amount ?? 1 });
    } catch (e) {
      setWrong(String(e));
    }
  };
  return (
    <>
      <Row label="LUT">
        <button className="insp-file" onClick={choose} title={path ?? "Colours from a .cube file, such as one for your camera. It comes before the rest."}>
          {path ? baseName(path).replace(/\.cube$/i, "") : "Choose…"}
        </button>
        {lut && (
          <button className="ghost icon" onClick={() => onSet(null)} aria-label="Remove the LUT" title="Remove">
            <Icon name="close" />
          </button>
        )}
      </Row>
      {wrong && (
        <p className="insp-wrong" role="alert">
          {wrong}
        </p>
      )}
      {lut && (
        <Slide
          label="Amount"
          unit="%"
          home={100}
          min={0}
          max={100}
          step={0.5}
          value={lut.amount * 100}
          onTry={(v) => onTry(v === null ? null : { ...lut, amount: v / 100 })}
          onSet={(v) => onSet({ ...lut, amount: v / 100 })}
        />
      )}
    </>
  );
}
