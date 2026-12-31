// Picking a font from what it looks like.

import { useContext, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { addFonts, FontsInUse, stack, useAllFonts, useFonts } from "./fonts";
import { useDismiss } from "./Menu";
import { Icon } from "./Icon";

const [WIDTH, HEIGHT, GAP] = [300, 440, 6];

type Props = {
  label: string;
  value: string;
  /// What no font of its own is called.
  usual: string;
  /// What it is shown with.
  sample?: string;
  onChange: (font: string) => void;
};

export function FontPicker({ label, value, usual, sample, onChange }: Props) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const all = useAllFonts();
  const list = useRef<HTMLDivElement>(null);
  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  useDismiss(root, open, close, list);
  // A font from another computer is still what is asked for.
  const missing = value !== "" && all !== null && !all.includes(value);
  return (
    <div className="font-pick" ref={root}>
      <button ref={button} aria-label={label} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen((o) => !o)} title={missing ? `${value} isn't on this computer, so another font stands in for it` : value || usual}>
        <span style={{ fontFamily: stack(value) }}>{value || usual}</span>
        {missing && <small>missing</small>}
        <Icon name="down" />
      </button>
      {open && (
        <List
          box={list}
          under={button.current!}
          value={value}
          usual={usual}
          sample={sample}
          onPick={(font) => {
            close();
            if (font !== value) onChange(font);
          }}
        />
      )}
    </div>
  );
}

function beside(button: HTMLElement) {
  const r = button.getBoundingClientRect();
  const height = Math.min(HEIGHT, innerHeight - 2 * GAP);
  return {
    left: Math.max(GAP, Math.min(r.right - WIDTH, innerWidth - WIDTH - GAP)),
    top: Math.max(GAP, Math.min(r.bottom + 4, innerHeight - GAP - height)),
    width: WIDTH,
    height,
  };
}

function List({ box, under, value, usual, sample, onPick }: { box: RefObject<HTMLDivElement | null>; under: HTMLElement; value: string; usual: string; sample?: string; onPick: (font: string) => void }) {
  const all = useAllFonts();
  const { added } = useFonts();
  const inUse = useContext(FontsInUse);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Beside its button, wherever there is room in the window.
  const [place, setPlace] = useState(() => beside(under));
  useEffect(() => {
    const move = () => setPlace(beside(under));
    addEventListener("resize", move);
    return () => removeEventListener("resize", move);
  }, [under]);

  const groups = useMemo(() => {
    const typed = query.trim().toLowerCase();
    const fits = (f: string) => f.toLowerCase().includes(typed);
    const own = added.map((a) => a.name);
    const used = [...inUse.keys()].sort((a, b) => a.localeCompare(b));
    return [
      { name: "", fonts: typed ? [] : [""] },
      { name: "In this project", fonts: used.filter(fits) },
      { name: "Your fonts", fonts: own.filter((f) => fits(f) && !inUse.has(f)) },
      { name: "On this computer", fonts: (all ?? []).filter((f) => fits(f) && !inUse.has(f) && !own.includes(f)) },
    ].filter((g) => g.fonts.length);
  }, [query, added, all, inUse]);
  const flat = groups.flatMap((g) => g.fonts);
  const chosen = Math.min(at ?? (query ? 0 : Math.max(0, flat.indexOf(value))), flat.length - 1);
  useEffect(() => {
    box.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [chosen, groups]);

  const add = async () => {
    setError(null);
    try {
      const [first] = await addFonts();
      if (first) onPick(first);
    } catch (e) {
      setError(String(e));
    }
  };

  let n = 0;
  // Outside the panel, which would cut it off.
  return createPortal(
    <div className="font-list" role="dialog" aria-label="Fonts" ref={box} style={place}>
      <div className="bin-find">
        <label>
          <Icon name="search" />
          <input
            type="text"
            autoFocus
            role="combobox"
            aria-expanded="true"
            aria-controls="fonts"
            aria-activedescendant={`font-${chosen}`}
            aria-label="Find a font"
            placeholder="Find a font"
            spellCheck={false}
            value={query}
            onChange={(e) => {
              setQuery(e.currentTarget.value);
              setAt(null);
            }}
            onKeyDown={(e) => {
              // An input method's own keys; see Palette.tsx.
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
              if (by && flat.length) setAt((chosen + by + flat.length) % flat.length);
              else if (e.key === "Enter" && flat.length) onPick(flat[chosen]);
              else return;
              e.preventDefault();
              e.stopPropagation();
            }}
          />
        </label>
      </div>
      <div className="font-rows" id="fonts" role="listbox" aria-label="Fonts">
        {groups.map((g) => (
          <div key={g.name} role="group" aria-label={g.name || usual}>
            {g.name && <h4>{g.name}</h4>}
            {g.fonts.map((f) => {
              const i = n++;
              return (
                <button key={f} id={`font-${i}`} role="option" tabIndex={-1} aria-selected={i === chosen} aria-current={f === value} title={f || usual} onClick={() => onPick(f)}>
                  <span style={{ fontFamily: stack(f) }}>{sample?.trim() || f || usual}</span>
                  {sample?.trim() && <small>{f || usual}</small>}
                </button>
              );
            })}
          </div>
        ))}
        {!flat.length && <p className="faint">{all ? "No font is called that." : "Listing the fonts…"}</p>}
      </div>
      <div className="font-add">
        <button className="ghost" onClick={add} title="Add font files. Montague keeps a copy of its own.">
          <Icon name="plus" /> Add a font…
        </button>
        {error && <span className="warn">{error}</span>}
      </div>
    </div>,
    document.body,
  );
}
