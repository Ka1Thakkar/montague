// In the timeline's place while a thumbnail is open: its layers, which frame
// the footage holds, and how it looks at the sizes YouTube shows it.

import { useRef, type ReactNode } from "react";
import { Icon } from "./Icon";
import { Thumb } from "./MediaBin";
import { FramePicker } from "./FramePicker";
import { TitleMenu } from "./TitleMenu";
import type { WordsKind } from "./Library";
import type { Carried } from "./carry";
import type { Drop } from "./Timeline";
import { canCutOut, clipName, FINDS_SUBJECTS, speedOf, timelines, type Edit, type Project } from "./project";
import { pictureKey, useThumbnail } from "./thumbnails";

/// Where YouTube shows a thumbnail, and how wide there, px.
const PLACES = [
  ["Home", 246],
  ["Phone", 168],
  ["Suggested", 120],
] as const;

type Props = {
  project: Project;
  fps: number;
  /// The changeset it is shown as left by, when it is.
  changeset: number | null;
  /// How long the video is, as the badge says it.
  length: string;
  selection: Set<number>;
  onSelect: (selection: Set<number>) => void;
  onEdit: (edit: Edit) => void;
  onText: (style: WordsKind) => void;
  onImport: () => void;
  onVariant: () => void;
  /// Puts a layer's subject in front of the rest, once it is found.
  onFront: (clip: number) => void;
  /// It is being looked for.
  finding: boolean;
  /// Has the agent make some; absent with nothing to make them from.
  onAsk?: () => void;
  onOpen: (short: number) => void;
  onExport: () => void;
  /// As for the timeline (see Timeline.tsx).
  dropAt: React.RefObject<((x: number, y: number, item: Carried) => Drop | null) | null>;
  dropping: boolean;
  tabs: ReactNode;
  notice: ReactNode;
  solo: boolean;
  onDetach?: () => void;
  /// Moves the panel.
  grip?: ReactNode;
};

export function ThumbnailBoard({ project, fps, changeset, length, selection, onSelect, onEdit, onText, onImport, onVariant, onFront, finding, onAsk, onOpen, onExport, dropAt, dropping, tabs, notice, solo, onDetach, grip }: Props) {
  const root = useRef<HTMLDivElement>(null);
  const away = changeset !== null;
  const layers = project.tracks.flatMap((track, index) => track.clips.slice(0, 1).map((clip) => ({ track, index, clip })));
  /// Those that hold a frame of a video.
  const holding = layers.filter(({ clip }) => speedOf(clip) === 0 && project.media[String(clip.media)]?.hasVideo);
  const held = holding.find(({ clip }) => selection.has(clip.id)) ?? holding[holding.length - 1];
  /// Those with a subject to put in front: the one selected, or the lowest.
  const whole = layers.filter(({ clip }) => canCutOut(project, clip) && !clip.cutOut);
  const front = whole.find(({ clip }) => selection.has(clip.id)) ?? whole[whole.length - 1];
  const own = timelines(project).filter((t) => t.thumbnail);
  const picture = useThumbnail(pictureKey(project, project.on!), project.on!, changeset, PLACES[0][1] * 2);

  dropAt.current = (x, y, item) => {
    const box = root.current?.getBoundingClientRect();
    if (!box || away || x < box.left || x > box.right || y < box.top || y > box.bottom) return null;
    return item.kind === "title" || (item.kind === "media" && item.media.hasVideo) ? { track: null, at: 0 } : null;
  };

  return (
    <div className="tl-main">
      {tabs}
      <div className="tl-tools" data-tauri-drag-region={solo || undefined}>
        <TitleMenu disabled={away} onAdd={onText} />
        <button className="ghost" onClick={onImport} aria-label="Add image" disabled={away} title="Put an image or a frame of another video on top">
          <Icon name="picture" /> <span className="tool-name">Add image</span>
        </button>
        {FINDS_SUBJECTS && (
          <button className="ghost" onClick={() => front && onFront(front.clip.id)} aria-label={finding ? "Finding the subject" : "Subject in front"} disabled={away || !front || finding} title="Cut the person, or whatever the picture is of, out of a copy of it and put that in front, so words go behind">
            <Icon name="person" /> <span className="tool-name">{finding ? "Finding the subject…" : "Subject in front"}</span>
          </button>
        )}
        <span className="divider" />
        <button className="ghost" onClick={onVariant} aria-label="New variant" disabled={away} title="Make a copy of this thumbnail to try something else on">
          <Icon name="plus" /> <span className="tool-name">New variant</span>
        </button>
        {onAsk && (
          <button className="ghost" onClick={onAsk} aria-label="Suggest thumbnails" title="Have the agent propose thumbnails, for you to keep or reject">
            <Icon name="chat" /> <span className="tool-name">Suggest thumbnails</span>
          </button>
        )}
        <span className="spacer" />
        <button onClick={onExport} disabled={away || !layers.length} title="Save it as a 1280×720 JPEG or PNG (⌘E)">
          Export thumbnail…
        </button>
        {onDetach && (
          <button className="ghost icon" onClick={onDetach} aria-label="Pop out this panel" title="Open this panel in a window of its own, for another screen (⇧⌥⌘4). Closing it puts it back.">
            <Icon name="pop" />
          </button>
        )}
        {grip}
      </div>
      {notice}
      <div className={`board${dropping ? " dropping" : ""}`} ref={root}>
        <section className="board-layers" aria-label="Layers">
          <h3>Layers</h3>
          <ul>
            {layers.map(({ track, clip }, i) => {
              const media = project.media[String(clip.media)];
              const name = clipName(project, clip);
              const to = (index: number) => onEdit({ kind: "moveTrack", track: track.id, index });
              return (
                <li key={track.id} className={`${selection.has(clip.id) ? "selected" : ""}${track.hidden ? " off" : ""}`}>
                  <button
                    className="layer"
                    aria-pressed={selection.has(clip.id)}
                    onClick={(e) => {
                      if (!(e.metaKey || e.ctrlKey || e.shiftKey)) return onSelect(new Set([clip.id]));
                      const next = new Set(selection);
                      if (!next.delete(clip.id)) next.add(clip.id);
                      onSelect(next);
                    }}
                  >
                    {media ? (
                      <Thumb media={media} at={clip.sourceIn} />
                    ) : (
                      <span className="bin-thumb">
                        <Icon name="text" />
                      </span>
                    )}
                    <span>
                      {name} {clip.cutOut && <small>cut out</small>}
                    </span>
                  </button>
                  <button className="ghost icon" disabled={away || i === 0} onClick={() => to(layers[i - 1].index)} aria-label={`Bring ${name} forward`} title="Bring forward">
                    <Icon name="up" />
                  </button>
                  <button className="ghost icon" disabled={away || i === layers.length - 1} onClick={() => to(layers[i + 1].index)} aria-label={`Send ${name} back`} title="Send back">
                    <Icon name="down" />
                  </button>
                  <button className="ghost icon" disabled={away} aria-pressed={track.hidden} onClick={() => onEdit({ kind: "setTrack", track: track.id, hidden: !track.hidden })} aria-label={`${track.hidden ? "Show" : "Hide"} ${name}`} title={track.hidden ? "Show" : "Hide"}>
                    <Icon name={track.hidden ? "hidden" : "eye"} />
                  </button>
                </li>
              );
            })}
          </ul>
          {!layers.length && <p className="dim">Nothing on it yet. Add text or an image, or drag a file here.</p>}
        </section>
        <section className="board-middle">
          {held && (
            <>
              <h3>
                Frame <small>{clipName(project, held.clip)}</small>
              </h3>
              <FramePicker key={held.clip.id} clip={held.clip} media={project.media[String(held.clip.media)]} fps={fps} disabled={away || held.track.locked} onPick={(at) => onEdit({ kind: "pickFrame", clip: held.clip.id, at })} />
            </>
          )}
          {own.length > 1 && (
            <>
              <h3>Thumbnails</h3>
              <div className="variants">
                {own.map(({ id, name, open }) => (
                  <button key={id} aria-pressed={open} onClick={() => onOpen(id!)} title={name}>
                    <Variant project={project} id={id!} changeset={open ? changeset : null} />
                    <span>{name}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </section>
        <section className="board-sizes" aria-label="At YouTube's sizes">
          <h3>
            On YouTube <small>at actual size</small>
          </h3>
          <div>
            {PLACES.map(([name, width]) => (
              <figure key={name}>
                <div style={{ width }}>
                  {picture && <img src={picture} alt="" draggable={false} />}
                  {length && <b>{length}</b>}
                </div>
                <figcaption>
                  {name} <small>{width} px</small>
                </figcaption>
              </figure>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}

function Variant({ project, id, changeset }: { project: Project; id: number; changeset: number | null }) {
  const picture = useThumbnail(pictureKey(project, id), id, changeset, 240);
  return <div>{picture && <img src={picture} alt="" draggable={false} />}</div>;
}
