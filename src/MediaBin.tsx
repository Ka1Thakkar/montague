import { useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";
import { onMedia, picture, want, wantNothing } from "./clipMedia";
import { Icon, KindIcon, type IconName } from "./Icon";
import { mediaKind } from "./kinds";
import type { Carried } from "./carry";
import { CARDS, Library, TITLES, TRANSITIONS, type WordsKind } from "./Library";
import { useBinTab, type BinTab } from "./prefs";
import { baseName, type CardLook, type Edit, type Media, type Project, secs, isDrawn, timelines, type Transition } from "./project";
import { useShared } from "./shared";

const TABS: [BinTab, string, IconName][] = [
  ["media", "Media", "media"],
  ["graphics", "Graphics", "graphics"],
  ["transitions", "Transitions", "transition"],
  ["subtitles", "Subtitles", "subtitles"],
];

/// The project's look, for the pictures of its cards (see cards.rs).
function cardColours({ style, accent, ink, panel }: CardLook) {
  const bold = style === "bold";
  return {
    "--card-panel": style === "plain" ? "transparent" : bold ? accent : panel,
    "--card-cover": bold ? accent : panel,
    "--card-ink": ink,
    "--card-accent": bold ? ink : accent,
    "--card-ring": accent,
  } as React.CSSProperties;
}

const length = (t: number) => `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, "0")}`;

/// The frame at `at`, flicks, or from a little way in; or a note for sound.
export function Thumb({ media, at }: { media: Media; at?: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const owner = useRef({}).current;
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const time = media.still ? 0 : at !== undefined ? secs(at) : Math.min(2, secs(media.duration) / 4);
  useEffect(() => {
    const stop = onMedia("picture", media.path, redraw);
    return () => {
      stop();
      wantNothing(owner);
    };
  }, [media.path, owner]);
  useLayoutEffect(() => {
    const g = canvas.current?.getContext("2d");
    if (!g || !media.hasVideo) return;
    want(owner, media.path, [time]);
    const image = picture(media.path, time);
    const { width, height } = g.canvas;
    g.clearRect(0, 0, width, height);
    if (!image) return;
    const fit = Math.min(width / image.width, height / image.height);
    const [w, h] = [image.width * fit, image.height * fit];
    g.drawImage(image, (width - w) / 2, (height - h) / 2, w, h);
  });
  return media.hasVideo ? (
    <canvas className="bin-thumb" ref={canvas} width={128} height={72} aria-hidden />
  ) : (
    <span className="bin-thumb heard" aria-hidden />
  );
}

/// The project's files, whether or not a clip uses them.
export function MediaBin({
  project,
  missing,
  onTitle,
  onTransition,
  everyCut,
  onImport,
  onRecord,
  onEdit,
  onPlace,
  onRelink,
  onCarry,
  subtitles,
  onDetach,
  onClose,
  head,
  grip,
}: {
  project: Project;
  /// Files that aren't where they were.
  missing: Set<number>;
  /// Adds a title or a card at the playhead.
  onTitle: (style: WordsKind) => void;
  /// Adds a transition at the cut nearest the playhead, or at every one.
  onTransition: (kind: Transition["kind"], where: "nearest" | "every") => void;
  /// What `every` would be.
  everyCut: string;
  onImport: () => void;
  /// Records the screen, where that can be done.
  onRecord?: () => void;
  onEdit: (edit: Edit) => void;
  onPlace: (media: number, how: "end" | "insert" | "over") => void;
  onRelink: (media: Media) => void;
  /// A file was pressed, and may be dragged to the timeline.
  onCarry: (e: React.PointerEvent, item: Carried) => void;
  subtitles: ReactNode;
  /// Both missing when it is in a window of its own.
  onDetach?: () => void;
  onClose?: () => void;
  /// The tabs of the panels it shares its place with.
  head?: ReactNode;
  /// Moves the panel.
  grip?: ReactNode;
}) {
  const [picked, setPicked] = useShared<number | null>("bin.picked", null);
  const [tab, setTab] = useBinTab();
  const [style, setStyle] = useState<WordsKind | null>(null);
  const [kind, setKind] = useState<Transition["kind"] | null>(null);
  const [query, setQuery] = useState("");
  const uses = useMemo(() => {
    const count = new Map<number, number>();
    for (const { tracks } of timelines(project)) for (const t of tracks) for (const c of t.clips) {
      const media = isDrawn(c) ? c.card?.picture : c.media;
      if (media) count.set(media, (count.get(media) ?? 0) + 1);
    }
    return count;
  }, [project]);
  const files = useMemo(
    () => Object.values(project.media).sort((a, b) => baseName(a.path).localeCompare(baseName(b.path), undefined, { numeric: true }) || a.id - b.id),
    [project],
  );
  const unused = files.filter((m) => !uses.has(m.id));
  const wanted = query.trim().toLowerCase();
  const listed = wanted ? files.filter((m) => baseName(m.path).toLowerCase().includes(wanted)) : files;
  const chosen = listed.find((m) => m.id === picked);
  // One picked from elsewhere, such as ⌘K, comes into view.
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (tab === "media" && picked !== null) list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [tab, picked]);
  const inUse = chosen ? (uses.get(chosen.id) ?? 0) : 0;
  const lost = chosen !== undefined && missing.has(chosen.id);
  return (
    <section className="bin" aria-label="Media">
      {head && <div className="agent-head">{head}</div>}
      <div className="bin-head" data-tauri-drag-region={onClose ? undefined : true}>
        <div className="stack" role="tablist" aria-label="Things to add">
          {TABS.map(([t, name, icon]) => (
            <button key={t} role="tab" aria-selected={t === tab} onClick={() => setTab(t)}>
              <Icon name={icon} />
              {name}
            </button>
          ))}
        </div>
        {onDetach && (
          <button className="ghost icon" onClick={onDetach} aria-label="Pop out" title="Open the media in a window of its own, for another screen (⇧⌥⌘1). Closing it puts it back.">
            <Icon name="pop" />
          </button>
        )}
        {onClose && (
          <button className="ghost icon" onClick={onClose} aria-label="Hide the media" title="Hide the media">
            <Icon name="close" />
          </button>
        )}
        {grip}
      </div>
      {tab === "graphics" && (
        <>
          <div className="lib-groups" style={cardColours(project.look)}>
            {([["Titles", TITLES], ["Cards", CARDS]] as [string, [WordsKind, string, string][]][]).map(([name, kinds]) => (
              <section key={name}>
                <h3>{name}</h3>
                <Library label={name} kinds={kinds} className="lib-title" picked={style} onPick={setStyle} onAdd={onTitle} carried={(style) => ({ kind: "title", style })} onCarry={onCarry} />
              </section>
            ))}
          </div>
          {style && (
            <div className="bin-actions">
              <button onClick={() => onTitle(style)} title="Add it over the picture at the playhead (double-click)">
                Add at playhead
              </button>
            </div>
          )}
        </>
      )}
      {tab === "transitions" && (
        <>
          <Library label="Transitions" kinds={TRANSITIONS} className="lib-trans" picked={kind} onPick={setKind} onAdd={(k) => onTransition(k, "nearest")} carried={(transition) => ({ kind: "transition", transition })} onCarry={onCarry} />
          {kind && (
            <div className="bin-actions">
              <button onClick={() => onTransition(kind, "nearest")} title="Add it at the cut nearest the playhead, of the selected clips if there are any (double-click)">
                Nearest cut
              </button>
              <button onClick={() => onTransition(kind, "every")} title={everyCut}>
                Every cut
              </button>
            </div>
          )}
        </>
      )}
      {tab === "subtitles" && subtitles}
      {tab === "media" && (<>
      <div className="bin-find">
        <label>
          <Icon name="search" />
          <input type="text" aria-label="Search the files" placeholder="Search" value={query} onChange={(e) => setQuery(e.currentTarget.value)} onKeyDown={(e) => e.key === "Escape" && (query ? setQuery("") : e.currentTarget.blur())} />
        </label>
        <button className="ghost icon" onClick={onImport} aria-label="Add files to the project" title="Add files to the project, without putting them on the timeline">
          <Icon name="plus" />
        </button>
        {onRecord && (
          <button className="ghost icon" onClick={onRecord} aria-label="Record the screen" title="Record the screen">
            <Icon name="screen" />
          </button>
        )}
      </div>
      <div className="bin-list" ref={list} role="listbox" aria-label="Files" onPointerDown={(e) => e.target === e.currentTarget && setPicked(null)}>
        {files.length === 0 ? <p className="faint">Files you add show up here.</p> : !listed.length && <p className="faint">No file has that in its name.</p>}
        {listed.map((m) => {
          const n = uses.get(m.id) ?? 0;
          return (
            <div
              key={m.id}
              role="option"
              tabIndex={0}
              aria-selected={m.id === picked}
              className="bin-file"
              title={m.path}
              onPointerDown={(e) => {
                setPicked(m.id);
                if (!missing.has(m.id)) onCarry(e, { kind: "media", media: m });
              }}
              onFocus={() => setPicked(m.id)}
              onDoubleClick={() => !missing.has(m.id) && onPlace(m.id, "end")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.repeat && !missing.has(m.id)) onPlace(m.id, "end");
                if (e.key !== "Delete" && e.key !== "Backspace") return;
                // This file, not the clips selected on the timeline.
                e.stopPropagation();
                if (!e.repeat && !n) onEdit({ kind: "removeMedia", media: [m.id] });
              }}
            >
              <span className="thumbed">
                <Thumb media={m} />
                <KindIcon kind={mediaKind(m)[0]} icon={mediaKind(m)[1]} />
              </span>
              <span className="bin-name">
                {baseName(m.path)}
                <small className={missing.has(m.id) ? "warn" : ""}>
                  {missing.has(m.id) ? "Missing" : `${m.still ? "Image" : length(secs(m.duration))} · ${n ? `${n} clip${n > 1 ? "s" : ""}` : "not used"}`}
                </small>
              </span>
            </div>
          );
        })}
      </div>
      {(chosen || unused.length > 0) && <div className="bin-actions">
        {lost ? (
          <button className="primary" onClick={() => onRelink(chosen)}>
            Find the file…
          </button>
        ) : (
          chosen && <>
            <button onClick={() => onPlace(chosen.id, "end")} title="Add it after the last clip (double-click)">
              Add at end
            </button>
            <button onClick={() => onPlace(chosen.id, "insert")} title="Insert it at the playhead, moving what follows along">
              Insert
            </button>
            <button onClick={() => onPlace(chosen.id, "over")} title="Add it at the playhead, moving nothing: pictures on top, sound alongside">
              On top
            </button>
          </>
        )}
        <span className="spacer" />
        {!chosen && unused.length > 0 && files.length > 0 ? (
          <button className="ghost" onClick={() => onEdit({ kind: "removeMedia", media: unused.map((m) => m.id) })} title="Take the files no clip uses out of the project. They stay on your disk.">
            Remove {unused.length} unused
          </button>
        ) : (
          chosen && (
            <button
              className="ghost icon"
              aria-label="Remove from the project"
              disabled={inUse > 0}
              onClick={() => onEdit({ kind: "removeMedia", media: [chosen.id] })}
              title={inUse > 0 ? "Clips use it; delete those first to take it out of the project" : "Take it out of the project. The file stays on your disk."}
            >
              <Icon name="trash" />
            </button>
          )
        )}
      </div>}
      </>)}
    </section>
  );
}
