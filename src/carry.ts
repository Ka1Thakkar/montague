// What can be dragged to the timeline from the panel of files, titles and
// transitions.

import { baseName, type Media, type Transition } from "./project";
import { TRANSITIONS, WORDS, type WordsKind } from "./Library";

export type Carried =
  | { kind: "media"; media: Media }
  | { kind: "title"; style: WordsKind }
  | { kind: "transition"; transition: Transition["kind"] };

export const carriedName = (item: Carried) =>
  item.kind === "media"
    ? baseName(item.media.path)
    : item.kind === "title"
      ? WORDS.find(([k]) => k === item.style)![1]
      : TRANSITIONS.find(([k]) => k === item.transition)![1];
