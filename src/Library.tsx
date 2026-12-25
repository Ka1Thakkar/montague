// Titles, cards and transitions to add, in the panel with the project's files.
// They work as files do: press one to pick it, double-click to add it at
// the playhead, or drag it to the timeline.

import type { Carried } from "./carry";
import type { Template, TitleStyle, Transition } from "./project";

export const TITLES: [TitleStyle, string, string][] = [
  ["title", "Title", "Large words over the picture"],
  ["card", "Card", "Words on a plain background that covers the picture"],
  ["lowerThird", "Lower third", "A name and what they do, low on the left"],
  ["caption", "Caption", "A line of text along the bottom"],
];
export type CardKind = `${Template}Card`;
export const CARDS: [CardKind, string, string][] = [
  ["textCard", "Text card", "Large words that come on one by one, over the whole frame"],
  ["nameCard", "Name card", "A name and what they do, that slides in low on the left"],
  ["linkCard", "Link card", "Where to go, such as a web address, low in the middle"],
  ["calloutCard", "Callout card", "A ring round something in the picture, and what it is"],
  ["quoteCard", "Quote card", "What someone said, lighting up word by word"],
  ["listCard", "List card", "Points under a heading, one after the other"],
  ["photoCard", "Photo card", "A photo that fills the frame and slowly grows, and a caption"],
];
/// All there is to add with words on it.
export type WordsKind = TitleStyle | CardKind;
export const WORDS: [WordsKind, string, string][] = [...TITLES, ...CARDS];
export const templateOf = (kind: WordsKind) => (kind.endsWith("Card") ? (kind.slice(0, -4) as Template) : null);
export const TRANSITIONS: [Transition["kind"], string, string][] = [
  ["dissolve", "Dissolve", "One picture fades into the next; sounds crossfade"],
  ["dip", "Dip to colour", "Down to black, or another colour, and up again"],
  ["wipe", "Wipe", "The next picture uncovers across the last"],
  ["push", "Push", "The next picture pushes the last one off"],
];

export function Library<T extends string>({
  label,
  kinds,
  className,
  picked,
  onPick,
  onAdd,
  carried,
  onCarry,
}: {
  label: string;
  kinds: [T, string, string][];
  className: string;
  picked: T | null;
  onPick: (kind: T | null) => void;
  onAdd: (kind: T) => void;
  carried: (kind: T) => Carried;
  onCarry: (e: React.PointerEvent, item: Carried) => void;
}) {
  return (
    <div className="lib-grid" role="listbox" aria-label={label} onPointerDown={(e) => e.target === e.currentTarget && onPick(null)}>
      {kinds.map(([kind, name, what]) => (
        <div
          key={kind}
          role="option"
          tabIndex={0}
          aria-selected={kind === picked}
          className="lib-tile"
          title={what}
          onPointerDown={(e) => {
            onPick(kind);
            onCarry(e, carried(kind));
          }}
          onFocus={() => onPick(kind)}
          onDoubleClick={() => onAdd(kind)}
          onKeyDown={(e) => e.key === "Enter" && !e.repeat && onAdd(kind)}
        >
          <span className={`${className} ${kind}`} aria-hidden>
            <i />
            <b />
          </span>
          {name}
        </div>
      ))}
    </div>
  );
}
