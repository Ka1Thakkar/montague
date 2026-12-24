import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";

/// The bottom of the scale, dB below full scale.
const FLOOR = -60;
const MARKS = [0, -6, -12, -24, -36, -48];
/// How fast a bar falls, dB a second, and how long its peak line stays, ms.
const FALL = 24;
const HOLD = 1500;

const db = (peak: number) => (peak > 0 ? Math.max(FLOOR, 20 * Math.log10(peak)) : FLOOR);
/// Height on the scale, 0 to 1.
const height = (level: number) => Math.min(1, 1 - level / FLOOR);

/// Peak meters for the preview's sound, before the volume control. They
/// move many times a second, so they are drawn straight to the page rather
/// than through React.
export function Meters() {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const channels = [...root.current!.querySelectorAll<HTMLElement>(".meter")].map((el) => ({
      el,
      bar: el.querySelector<HTMLElement>(".meter-bar")!,
      line: el.querySelector<HTMLElement>(".meter-peak")!,
      level: FLOOR,
      peak: FLOOR,
      peakAt: 0,
    }));
    let frame = 0;
    let last = 0;
    const draw = (now: number) => {
      const fall = (FALL * (now - last)) / 1000;
      last = now;
      let moving = false;
      for (const c of channels) {
        c.level = Math.max(FLOOR, c.level - fall);
        if (now - c.peakAt > HOLD) c.peak = Math.max(c.level, c.peak - fall);
        c.bar.style.clipPath = `inset(${(1 - height(c.level)) * 100}% 0 0 0)`;
        c.line.style.bottom = `${height(c.peak) * 100}%`;
        c.line.hidden = c.peak <= FLOOR;
        moving ||= c.peak > FLOOR;
      }
      frame = moving ? requestAnimationFrame(draw) : 0;
    };
    const levels = listen<[number, number]>("preview://levels", (e) => {
      const now = performance.now();
      channels.forEach((c, i) => {
        const level = db(e.payload[i]);
        c.level = Math.max(c.level, level);
        if (level >= c.peak) [c.peak, c.peakAt] = [level, now];
        // Lit until clicked, so a clip isn't missed.
        if (e.payload[i] >= 1) c.el.classList.add("clipped");
      });
      if (!frame) {
        last = now;
        frame = requestAnimationFrame(draw);
      }
    });
    return () => {
      cancelAnimationFrame(frame);
      levels.then((f) => f());
    };
  }, []);

  const clear = () => root.current?.querySelectorAll(".meter").forEach((el) => el.classList.remove("clipped"));
  return (
    <div className="meters" ref={root} onClick={clear} title="Sound level, dB below full scale. Red at the top means it clipped; click to clear." aria-hidden>
      {["L", "R"].map((name) => (
        <div className="meter" key={name}>
          <div className="meter-clip" />
          <div className="meter-track">
            <div className="meter-bar" />
            <div className="meter-peak" hidden />
          </div>
        </div>
      ))}
      <div className="meter-scale">
        {MARKS.map((m) => (
          <span key={m} style={{ bottom: `${height(m) * 100}%` }}>
            {-m}
          </span>
        ))}
      </div>
    </div>
  );
}
