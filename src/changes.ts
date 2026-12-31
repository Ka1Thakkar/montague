// What has been changed about a clip, in words, for the clip panel's
// sections: nothing for one that is as it came.

import { animated, COLOUR_PROPS, PICTURE_PROPS } from "./keys";
import { FILLING } from "./placement";
import { AS_SHOT, secs, speedName, type Clip, type Grade, type Track } from "./project";
import { transitionAt } from "./transitions";
import { CURSOR, GROUNDS, MOUNT, sameGround, zoomsOf } from "./zooms";

export type Changeable = "Zooms" | "Picture" | "Cursor" | "Background" | "Cut-out" | "Colour" | "Speed" | "Sound" | "Transitions";

export const signed = (v: number, digits: number) => `${v > 0 ? "+" : v < 0 ? "−" : ""}${Number(Math.abs(v).toFixed(digits))}`;
/// Decibels: silence, and as loud as it goes (see `Level` in the backend).
export const SILENT = -60;
export const decibels = (gain: number) => (gain <= SILENT ? "Silent" : `${signed(gain, 1)} dB`);

export const COLOURS: [Exclude<keyof Grade, "lut">, string][] = [
  ["exposure", "Exposure"],
  ["contrast", "Contrast"],
  ["highlights", "Highlights"],
  ["shadows", "Shadows"],
  ["temperature", "Warmth"],
  ["tint", "Tint"],
  ["saturation", "Saturation"],
];
const TRANSITIONS = { dissolve: "Dissolve", dip: "Dip", wipe: "Wipe", push: "Push" } as const;

const off = (a: number, b: number) => Math.abs(a - b) > 1e-4;
const say = (...all: (string | false | null | undefined)[]) => all.filter((s): s is string => !!s);
const percent = (v: number) => `${Number((v * 100).toFixed(1))}%`;

export function changed(what: Changeable, clip: Clip, track: Track): string[] {
  switch (what) {
    case "Zooms": {
      const n = zoomsOf(clip).length;
      return n ? [`${n} ${n === 1 ? "zoom" : "zooms"}`] : [];
    }
    case "Picture": {
      const p = clip.placement;
      return say(
        off(p.scale, FILLING.scale) && `Size ${percent(p.scale)}`,
        (off(p.x, 0) || off(p.y, 0)) && "Moved",
        off(p.rotation, 0) && `Turn ${signed(p.rotation, 1)}°`,
        off(p.opacity, 1) && `Opacity ${percent(p.opacity)}`,
        Object.values(p.crop).some((c) => off(c, 0)) && "Cropped",
        p.backdrop && "Blurred behind",
        animated(clip, PICTURE_PROPS) && "Changes over time",
      );
    }
    case "Cursor": {
      const c = clip.cursor;
      if (!c) return [];
      if (!c.shown) return ["Not shown"];
      return say(off(c.size, CURSOR.size) && `Size ${Number(c.size.toFixed(1))}×`, off(c.smooth, CURSOR.smooth) && `Smoothing ${percent(c.smooth)}`, !c.clicks && "No clicks", c.hides && "Hides at rest");
    }
    case "Background": {
      const m = clip.mount;
      if (!m) return [];
      const { ground } = m;
      const named = GROUNDS.find(([, from, to]) => sameGround(ground, { kind: "blend", from, to }));
      return say(
        named?.[0] ?? (ground.kind === "blend" ? "Two colours" : ground.kind === "picture" ? "An image" : "The tracks below"),
        off(m.space, MOUNT.space) && `Space ${percent(m.space)}`,
        off(m.corners, MOUNT.corners) && `Corners ${percent(m.corners)}`,
        off(m.shadow, MOUNT.shadow) && `Shadow ${percent(m.shadow)}`,
      );
    }
    case "Cut-out":
      return clip.cutOut ? ["On"] : [];
    case "Colour": {
      const g = clip.grade ?? AS_SHOT;
      return [...COLOURS.flatMap(([name, label]) => (off(g[name], 0) ? [`${label} ${name === "exposure" ? signed(g[name], 2) : signed(g[name] * 100, 0)}`] : [])), ...say(g.lut && "LUT", animated(clip, COLOUR_PROPS) && "Changes over time")];
    }
    case "Speed":
      return say(speedName(clip));
    case "Sound": {
      const { gain, fadeIn, fadeOut } = clip.level;
      const s = (length: number) => `${Number(secs(length).toFixed(2))} s`;
      return say(clip.keys?.gain ? "Volume over time" : off(gain, 0) && decibels(gain), fadeIn > 0 && `Fade in ${s(fadeIn)}`, fadeOut > 0 && `Fade out ${s(fadeOut)}`);
    }
    case "Transitions":
      return (["start", "end"] as const).flatMap((edge) => {
        const t = transitionAt(track, clip, edge);
        return t ? [`${TRANSITIONS[t.kind]} at the ${edge}`] : [];
      });
  }
}
