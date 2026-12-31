// What the inspector is made of: sections that fold, and values to slide,
// drag or type.

import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Icon, Lozenge, type IconName } from "./Icon";
import type { Keyed, Prop } from "./keys";
import { useDials, useFolded } from "./prefs";

/// What the section inside has changed, in words. Null when it isn't about a
/// change.
export const Says = createContext<string[] | null>(null);

export function Section({ name, icon, note, onReset, children }: { name: string; icon: IconName; note?: ReactNode; onReset?: () => void; children: ReactNode }) {
  const [folded, setFolded] = useFolded();
  const open = !folded.includes(name);
  const says = useContext(Says);
  const toggle = () => setFolded(open ? [...folded, name] : folded.filter((n) => n !== name));
  return (
    <section className={`insp-section${open ? " open" : ""}`} data-section={name}>
      <div className="insp-head">
        <button aria-expanded={open} onClick={toggle}>
          <Icon name={icon} /> {name}
        </button>
        <span className={says?.length ? "changed" : undefined} title={says?.join(", ")} onClick={toggle}>
          {[says && (says.length > 1 ? `${says[0]} and ${says.length - 1} more` : (says[0] ?? "As it is")), note].filter(Boolean).join(" · ")}
        </span>
        {onReset && (
          <button className="insp-reset" onClick={onReset} aria-label={`Reset ${name.toLowerCase()}`} title="Put it back as it was">
            <Icon name="undo" />
          </button>
        )}
        <i className="insp-caret" onClick={toggle}>
          <Icon name="forward" />
        </i>
      </div>
      {open && <div className="insp-rows">{children}</div>}
    </section>
  );
}

/// Adds and removes the clips' keyframes at the playhead; null when it isn't
/// over them.
export const Keying = createContext<{ state: (props: readonly Prop[]) => Keyed; toggle: ((props: Prop[], on: boolean) => void) | null } | null>({ state: () => "none", toggle: null });

/// Whether something changes over time, and has a keyframe at the playhead.
function KeyDot({ label, props }: { label: string; props: Prop[] }) {
  const keying = useContext(Keying);
  // Nothing can on a thumbnail.
  if (!keying) return null;
  const { state, toggle } = keying;
  const now = state(props);
  return (
    <button
      className={`insp-key ${now}`}
      aria-pressed={now === "here"}
      aria-label={`${label} keyframe`}
      disabled={!toggle}
      title={!toggle ? "Put the playhead over the clip to add keyframes" : now === "here" ? "Remove the keyframe here" : now === "some" ? "Add a keyframe here" : "Change it over time: adds a keyframe here"}
      onClick={() => toggle?.(props, now !== "here")}
    >
      <Lozenge state={now === "here" ? "full" : "hollow"} />
    </button>
  );
}

export function Row({ label, title, keys, children }: { label: string; title?: string; keys?: Prop[]; children: ReactNode }) {
  return (
    <div className="insp-row" title={title}>
      {keys && <KeyDot label={label} props={keys} />}
      <span>{label}</span>
      {children}
    </div>
  );
}

/// Whether the values are for several clips, showing the first one's: the
/// others may differ, so setting it to what it already shows still counts.
export const Several = createContext(false);

type Shape = {
  /// The project's.
  value: number;
  /// What the preview shows, while something is being tried there.
  tried?: number;
  /// What it is when nothing has been changed.
  home: number;
  min: number;
  max: number;
  unit?: string;
  digits?: number;
  /// How much an arrow key, or a point of dragging, changes it.
  step: number;
  /// Shown instead of the number.
  say?: (value: number) => string;
  /// While it is being changed; null when that is given up.
  onTry?: (value: number | null) => void;
  /// One edit, once it's let go.
  onSet: (value: number) => void;
};

/// The value while it's being changed, and until the project has it.
function useDraft({ value, tried, onTry, onSet }: Pick<Shape, "value" | "tried" | "onTry" | "onSet">) {
  const [draft, setDraft] = useState<number | null>(null);
  const latest = useRef<number | null>(null);
  const wait = useRef(0);
  const several = useContext(Several);
  const tryNow = useRef(onTry);
  tryNow.current = onTry;
  const show = (v: number | null) => {
    latest.current = v;
    setDraft(v);
  };
  useEffect(() => show(null), [value]);
  useEffect(
    () => () => {
      clearTimeout(wait.current);
      // Gone while it was being changed: the preview mustn't keep it.
      if (latest.current !== null) tryNow.current?.(null);
    },
    [],
  );
  return {
    now: draft ?? tried ?? value,
    attempt: (v: number) => {
      clearTimeout(wait.current);
      show(v);
      onTry?.(v);
    },
    keep: () => {
      const v = latest.current;
      if (v === null) return;
      // Sent once, though leaving the field asks again.
      latest.current = null;
      if (v === value && !several) {
        show(null);
        onTry?.(null);
        return;
      }
      onSet(v);
      // It goes back if the edit didn't go in.
      clearTimeout(wait.current);
      wait.current = window.setTimeout(() => show(null), 800);
    },
    drop: () => {
      if (latest.current === null) return;
      show(null);
      onTry?.(null);
    },
  };
}
type Draft = ReturnType<typeof useDraft>;

const text = (value: number, digits: number) => String(Number(value.toFixed(digits)));

/// A number: drag it sideways, press it to type, or use the arrow keys.
/// As a dial it is dragged up and down as well, and a double-click puts it
/// back.
function Number_({ label, shape, draft, prefix, dial }: { label: string; shape: Shape; draft: Draft; prefix?: string; dial?: (shown: string, changed: boolean) => ReactNode }) {
  const { home, min, max, unit = "", digits = 0, step, say, onSet, value } = shape;
  const [typed, setTyped] = useState<string | null>(null);
  const several = useContext(Several);
  const field = useRef<HTMLInputElement>(null);
  /// The number itself, to go back to when typing was begun from the keys.
  const number = useRef<HTMLDivElement>(null);
  const back = useRef(false);
  /// Typing begun with a digit carries on from it.
  const begun = useRef(false);
  const fit = (v: number) => Number(Math.min(max, Math.max(min, v)).toFixed(6));
  const commit = (entered = false) => {
    if (typed === null) return;
    setTyped(null);
    const v = Number(typed.trim().replace(",", ".").replace("−", "-"));
    if (typed.trim() !== "" && Number.isFinite(v) && (fit(v) !== Number(text(value, digits)) || (several && entered))) onSet(fit(v));
  };
  // A press on the timeline or another clip keeps what was typed, for the
  // clip it was typed for.
  const finish = useRef(commit);
  finish.current = commit;
  const draftNow = useRef(draft);
  draftNow.current = draft;
  const typing = typed !== null;
  /// A click types once it's clear there won't be another.
  const second = useRef(0);
  useEffect(() => () => clearTimeout(second.current), []);
  useEffect(() => {
    if (!typing) return;
    const away = (e: PointerEvent) => e.target !== field.current && finish.current();
    window.addEventListener("pointerdown", away, true);
    return () => window.removeEventListener("pointerdown", away, true);
  }, [typing]);
  useEffect(() => {
    if (typing || !back.current) return;
    back.current = false;
    number.current?.focus();
  }, [typing]);
  if (typing)
    return (
      <input
        ref={field}
        className="insp-value"
        type="text"
        inputMode="decimal"
        autoFocus
        aria-label={label}
        value={typed}
        onFocus={(e) => (begun.current ? e.currentTarget.setSelectionRange(9, 9) : e.currentTarget.select())}
        onChange={(e) => setTyped(e.currentTarget.value)}
        onBlur={() => commit()}
        onKeyDown={(e) => {
          if (e.key === "Tab") back.current = false;
          if (e.key === "Enter") commit(true);
          else if (e.key === "Escape") setTyped(null);
        }}
      />
    );
  const type = (byKeys: boolean, start?: string) => {
    back.current = byKeys;
    begun.current = start !== undefined;
    setTyped(start ?? text(draft.now, digits));
  };
  const grab = (e: React.PointerEvent<HTMLElement>) => {
    if (e.button !== 0) return;
    const el = e.currentTarget;
    const [from, x0, y0] = [draft.now, e.clientX, e.clientY];
    let moved = false;
    const move = (m: PointerEvent) => {
      const far = m.clientX - x0 + (dial ? y0 - m.clientY : 0);
      if (!moved && Math.abs(far) < 3) return;
      moved = true;
      const by = dial ? ((far * (max - min)) / 200) * (m.shiftKey || m.altKey ? 0.1 : 1) : far * step * (m.shiftKey ? 10 : m.altKey ? 0.1 : 1);
      draft.attempt(fit(Number((from + by).toFixed(m.altKey ? digits + 1 : digits))));
    };
    const stop = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
    };
    const up = () => {
      stop();
      if (moved) draftNow.current.keep();
      else if (dial) {
        clearTimeout(second.current);
        second.current = window.setTimeout(() => type(false), 250);
      } else type(false);
    };
    const cancel = () => {
      stop();
      draftNow.current.drop();
    };
    const key = (k: KeyboardEvent) => {
      if (k.key !== "Escape") return;
      k.stopPropagation();
      cancel();
    };
    el.setPointerCapture(e.pointerId);
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };
  const shown = say ? say(draft.now) : `${text(draft.now, digits).replace("-", "−")}${unit}`;
  const changed = Math.abs(draft.now - home) > 10 ** -digits / 2;
  return (
    <div
      ref={number}
      className={`${dial ? "insp-turn" : "insp-value"}${changed ? " changed" : ""}`}
      role="spinbutton"
      tabIndex={0}
      aria-label={label}
      aria-valuenow={draft.now}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuetext={shown}
      title={dial ? "Drag up or down, or press to type. Double-click to put it back." : "Drag sideways, or press to type"}
      onPointerDown={grab}
      onDoubleClick={() => {
        if (!dial) return;
        clearTimeout(second.current);
        if (several || value !== home) onSet(home);
      }}
      onKeyDown={(e) => {
        if (e.metaKey || e.ctrlKey) return;
        const by = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1 }[e.key];
        if (by) draft.attempt(fit(Number((draft.now + by * step * (e.shiftKey ? 10 : 1)).toFixed(digits))));
        else if (e.key === "Enter") type(true);
        else if (/^[\d.-]$/.test(e.key)) type(true, e.key);
        else return;
        e.preventDefault();
        e.stopPropagation();
      }}
      onKeyUp={(e) => e.key.startsWith("Arrow") && draft.keep()}
      onBlur={draft.keep}
    >
      {dial ? (
        dial(shown, changed)
      ) : (
        <>
          {prefix && <i>{prefix}</i>}
          {shown}
        </>
      )}
    </div>
  );
}

/// A value on its own, such as X beside Y.
export function Amount({ label, prefix, ...shape }: { label: string; prefix?: string } & Shape) {
  const draft = useDraft(shape);
  return <Number_ label={label} shape={shape} draft={draft} prefix={prefix} />;
}

/// Values balanced against each other: dials, unless sliders are asked for in
/// Settings.
const Turning = createContext(false);
export function Dials({ children }: { children: ReactNode }) {
  const [dials] = useDials();
  return dials ? (
    <Turning.Provider value={true}>
      <div className="insp-dials">{children}</div>
    </Turning.Provider>
  ) : (
    children
  );
}

/// How far round a dial goes either way, degrees, and its arc's radius.
const ROUND = 135;
const RADIUS = 22;
const angle = (part: number) => (part * 2 - 1) * ROUND;
function arc(from: number, to: number) {
  const at = (part: number) => {
    const r = ((angle(part) - 90) * Math.PI) / 180;
    return `${(29 + RADIUS * Math.cos(r)).toFixed(2)} ${(29 + RADIUS * Math.sin(r)).toFixed(2)}`;
  };
  return `M${at(from)}A${RADIUS} ${RADIUS} 0 ${(to - from) * ROUND * 2 > 180 ? 1 : 0} 1 ${at(to)}`;
}

function Dial({ label, keys, ...shape }: { label: string; keys?: Prop[] } & Shape) {
  const draft = useDraft(shape);
  const { min, max, home } = shape;
  const part = (v: number) => Math.min(1, Math.max(0, (v - min) / (max - min)));
  const [now, usual] = [part(draft.now), part(home)];
  return (
    <div className="insp-dial">
      <Number_
        label={label}
        shape={shape}
        draft={draft}
        dial={(shown, changed) => (
          <svg viewBox="0 0 58 58" aria-hidden>
            <path className="all" d={arc(0, 1)} />
            {changed && <path className="by" d={arc(Math.min(now, usual), Math.max(now, usual))} />}
            <path className="at" d="M29-1 32.8 7 29 15 25.2 7z" transform={`rotate(${angle(now)} 29 29)`} />
            <text x="29" y="33.5">
              {shown}
            </text>
          </svg>
        )}
      />
      <span>
        {keys && <KeyDot label={label} props={keys} />}
        {label}
      </span>
    </div>
  );
}

type SlideProps = Parameters<typeof Slider>[0];
/// A value to slide, or to turn among `Dials`.
export function Slide(props: SlideProps) {
  if (!useContext(Turning)) return <Slider {...props} />;
  const { from: _from, to: _to, ends: _ends, ...rest } = props;
  return <Dial {...rest} />;
}

/// A slider with its value. Double-click the slider to put it back.
function Slider({
  label,
  from = (v) => v,
  to = (v) => v,
  ends,
  keys,
  ...shape
}: {
  label: string;
  /// From the slider's own scale to the value, and back.
  from?: (v: number) => number;
  to?: (v: number) => number;
  /// The colour tokens it goes from and to, for one about colour.
  ends?: [string, string];
  keys?: Prop[];
} & Shape) {
  const draft = useDraft(shape);
  const several = useContext(Several);
  const draftNow = useRef(draft);
  draftNow.current = draft;
  /// Escape while it's dragged: it stays put until it's let go.
  const givenUp = useRef(false);
  const grab = () => {
    givenUp.current = false;
    const key = (k: KeyboardEvent) => {
      if (k.key !== "Escape") return;
      k.stopPropagation();
      givenUp.current = true;
      draftNow.current.drop();
    };
    const stop = () => {
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      givenUp.current = false;
    };
    window.addEventListener("keydown", key, true);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };
  const [low, high] = [to(shape.min), to(shape.max)];
  const part = (v: number) => `${(Math.min(1, Math.max(0, (to(v) - low) / (high - low))) * 100).toFixed(2)}%`;
  const changed = Math.abs(draft.now - shape.home) > 10 ** -(shape.digits ?? 0) / 2;
  return (
    <div className="insp-row">
      {keys && <KeyDot label={label} props={keys} />}
      <span>{label}</span>
      <input
        type="range"
        className={`${changed ? "changed" : ""}${ends ? " hued" : ""}`}
        style={{ "--home": part(shape.home), "--now": part(draft.now), ...(ends && { "--low": `var(${ends[0]})`, "--high": `var(${ends[1]})` }) } as React.CSSProperties}
        min={low}
        max={high}
        step={(high - low) / 400}
        value={to(draft.now)}
        aria-label={label}
        aria-valuetext={shape.say ? shape.say(draft.now) : `${text(draft.now, shape.digits ?? 0)}${shape.unit ?? ""}`}
        title="Double-click to put it back"
        onPointerDown={grab}
        onChange={(e) => !givenUp.current && draft.attempt(Number(from(Number(e.currentTarget.value)).toFixed(shape.digits ?? 0)))}
        onPointerUp={draft.keep}
        onKeyUp={draft.keep}
        onBlur={draft.keep}
        onDoubleClick={() => (several || shape.value !== shape.home) && shape.onSet(shape.home)}
      />
      <Number_ label={`${label}, exactly`} shape={shape} draft={draft} />
    </div>
  );
}

/// A few choices side by side.
export function Choices<T extends string | number>({
  label,
  options,
  value,
  onPick,
}: {
  label: string;
  options: readonly (readonly [value: T, name: string, title?: string, icon?: IconName])[];
  value: T | null;
  onPick: (value: T) => void;
}) {
  return (
    <div className="insp-choices cut" role="group" aria-label={label}>
      {options.map(([v, name, title, icon]) => (
        <button key={v} aria-pressed={v === value} title={title} onClick={() => onPick(v)}>
          {icon && <Icon name={icon} />}
          {name}
        </button>
      ))}
    </div>
  );
}

export function Check({ label, checked, onChange }: { label: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <label className="insp-check">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.currentTarget.checked)} /> {label}
    </label>
  );
}
