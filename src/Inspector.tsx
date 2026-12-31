// Everything about the selected clips, in one place beside the picture.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { changed, decibels, SILENT, type Changeable } from "./changes";
import { Colour } from "./Colour";
import { Amount, Check, Choices, Keying, Row, Says, Section, Several, Slide } from "./controls";
import { Icon, KindIcon, type IconName } from "./Icon";
import { animated, easeAt, EASES, into, keyed, keyTimes, PICTURE_PROPS, posed, slack, type Ease, type Prop } from "./keys";
import { kindOf, role } from "./kinds";
import { CARDS } from "./Library";
import { Thumb } from "./MediaBin";
import { FILLING, fillScale, LARGEST, samePlacement, shapeOf, sizeIn, SMALLEST, type Tried } from "./placement";
import { position, usePlayback } from "./playback";
import { baseName, canCutOut, clipName, DUCK, FINDS_SUBJECTS, isDrawn, FLICKS_PER_SECOND, formatTime, fps as rateFps, MOST_DUCK, secs, speedOf, type CardChange, type CardLookChange, type CardStyle, type Clip, type Cursor, type Edit, type Framing, type Grade, type GradeChange, type Motion, type Mount, type Placement, type PlacementChange, type Paint, type Project, type SceneChange, type SceneLayer, type Template, type Track, type Transition, type Zoom } from "./project";
import { useFolded, useShowAll } from "./prefs";
import { onThumbnail } from "./thumbnails";
import { Colour as Swatch, Font, LiveText, TitleLook } from "./TitleLook";
import { transitionAt } from "./transitions";
import { Background, Pointer, ZoomLook, Zooms } from "./ZoomLook";
import { canMount, pickedZoom, type Clicks, type PickedZoom, type Pointed } from "./zooms";

export type ClipEdge = "start" | "end";

const LOUDEST = 24;
const SPEEDS = [0.5, 1, 1.5, 2, 4].map((s) => [s, `${s}×`] as const);
const SIDES = [
  ["left", "Left"],
  ["right", "Right"],
  ["top", "Top"],
  ["bottom", "Bottom"],
] as const;
const DIRECTIONS = [
  ["left", "Left"],
  ["right", "Right"],
  ["up", "Up"],
  ["down", "Down"],
] as const;
const DIPS = [
  ["#000000", "Black"],
  ["#ffffff", "White"],
] as const;

type Props = {
  /// The panel's tabs.
  head: ReactNode;
  project: Project | undefined;
  selection: Set<number>;
  /// The timeline shows what an agent proposes, so nothing here changes it.
  away: boolean;
  /// What is shown is a short that was proposed, with no other side to it.
  making: boolean;
  /// A change being dragged on the picture or slid to here.
  tried: Tried | null;
  onTry: (clip: number, placement: Placement | null) => void;
  onPlace: (clips: number[], change: PlacementChange, reset?: boolean) => void;
  onTryGrade: (clip: number, grade: Grade | null) => void;
  onGrade: (clips: number[], change: GradeChange, reset?: boolean) => void;
  onTryZooms: (clip: number, zooms: Zoom[] | null) => void;
  onTryMount: (clip: number, mount: Mount | null) => void;
  onTryCursor: (clip: number, cursor: Cursor | null) => void;
  /// Makes an edit to what is being tried.
  onTried: (edit: Edit & { clips: number[] }) => void;
  /// Where recordings are clicked, and the zoom picked on the timeline.
  clicks: Clicks;
  /// The recordings the pointer is drawn over.
  pointed: Pointed;
  zoom: PickedZoom | null;
  onZoom: (zoom: PickedZoom | null) => void;
  /// Has clips zoom in on what is clicked in them.
  onClicks: (clips: number[]) => void;
  onEdit: (edit: Edit) => void;
  onSeek: (time: number) => void;
  /// Has the parts of a card come on as they are said.
  onTime: (clip: number) => void;
  /// Has each word of the subtitles coloured as it is said, or not.
  onColourWords: (on: boolean) => void;
  /// How far looking for faces has got, from 0 to 1, while it goes on.
  following: number | null;
  /// Has the part of these clips that shows go with the face; null stops
  /// looking for it.
  onFollow: (clips: number[] | null) => void;
  /// The subject of a picture is being looked for.
  finding: boolean;
  /// Makes this edit once the clip's picture is seen to have a subject.
  onCutOut: (clip: number, edit: Edit) => void;
  /// The transition last pressed on the timeline, to bring into view.
  asked: { clip: number; edge: ClipEdge } | null;
  /// The section last asked for elsewhere, to bring into view.
  wanted: { section: string; at: number } | null;
  onProject: () => void;
};

/// With several clips selected each part starts from the first it's about,
/// and changes only what is touched, on all of them.
export function Inspector({ head, project, selection, away, making, tried, onTry, onPlace, onTryGrade, onGrade, onTryZooms, onTryMount, onTryCursor, onTried, clicks, pointed, zoom, onZoom, onClicks, onEdit, onSeek, onTime, onColourWords, following, onFollow, finding, onCutOut, asked, wanted, onProject }: Props) {
  const all = (project?.tracks ?? []).flatMap((track) => track.clips.filter((c) => selection.has(c.id)).map((clip) => ({ clip, track })));
  const picked = all.filter(({ track }) => !track.locked);
  // Once a control has been used with the pointer, the keys go back to the
  // timeline. Reached with Tab, it keeps them.
  const pointer = useRef(false);
  const release = (e: React.SyntheticEvent) => {
    const el = document.activeElement;
    if (pointer.current && el instanceof HTMLElement && e.currentTarget.contains(el) && !el.matches('textarea, input[type="text"]')) el.blur();
  };
  return (
    <div className="inspector">
      {head}
      <div
        className="insp-body"
        onPointerDown={() => (pointer.current = true)}
        onKeyDownCapture={() => (pointer.current = false)}
        onClick={(e) => !(e.target as HTMLElement).closest('select, input[type="color"]') && release(e)}
        onChange={(e) => e.target instanceof HTMLSelectElement && release(e)}
      >
        {!project ? null : away ? (
          <p className="insp-empty">{making ? "This isn't yours yet. Keep it to change what is on it." : "This is the timeline as the agent would leave it. Switch it to Current to change your clips."}</p>
        ) : picked.length ? (
          <Clips key={picked.map(({ clip }) => clip.id).join()} {...{ project, picked, tried, onTry, onPlace, onTryGrade, onGrade, onTryZooms, onTryMount, onTryCursor, onTried, clicks, pointed, zoom, onZoom, onClicks, onEdit, onSeek, onTime, onColourWords, following, onFollow, finding, onCutOut, asked, wanted }} />
        ) : all.length ? (
          <p className="insp-empty">{all.length > 1 ? "These clips are on locked tracks." : `${all[0].track.name} is locked. Unlock it to change this clip.`}</p>
        ) : (
          <About project={project} onProject={onProject} />
        )}
      </div>
    </div>
  );
}

function About({ project, onProject }: { project: Project; onProject: () => void }) {
  const { width, height, rate } = project.settings;
  const still = onThumbnail(project);
  const count = project.tracks.reduce((n, t) => n + t.clips.length, 0);
  return (
    <>
      <p className="insp-empty">{still ? "Select a layer to change it." : "Select a clip to change it."}</p>
      {count > 0 && !still && (
        <div className="insp-rows about">
          <Row label="Frame">
            <span>
              {width} × {height}
            </span>
          </Row>
          <Row label="Rate">
            <span>{Number(rateFps(rate).toFixed(3))} fps</span>
          </Row>
          <Row label="Clips">
            <span>{count}</span>
          </Row>
          <button onClick={onProject}>Project settings…</button>
        </div>
      )}
    </>
  );
}

type Picked = { clip: Clip; track: Track }[];

function Clips({ project, picked: kept, tried, onTry, onPlace, onTryGrade, onGrade, onTryZooms, onTryMount, onTryCursor, onTried, clicks, pointed, zoom, onZoom, onClicks, onEdit, onSeek, onTime, onColourWords, following, onFollow, finding, onCutOut, asked, wanted }: Pick<Props, "tried" | "onTry" | "onPlace" | "onTryGrade" | "onGrade" | "onTryZooms" | "onTryMount" | "onTryCursor" | "onTried" | "clicks" | "pointed" | "zoom" | "onZoom" | "onClicks" | "onEdit" | "onSeek" | "onTime" | "onColourWords" | "following" | "onFollow" | "finding" | "onCutOut" | "asked" | "wanted"> & { project: Project; picked: Picked }) {
  const fps = rateFps(project.settings.rate);
  /// On a thumbnail, where nothing is about time.
  const still = onThumbnail(project);
  // Those that change over time show how they are at the playhead.
  const moves = kept.some(({ clip }) => clip.keys);
  const time = usePlayback((p) => (moves ? p.time : 0));
  const picked = kept.map(({ clip, track }) => ({ clip: posed(clip, time, fps), track }));
  const clips = picked.map(({ clip }) => clip);
  const [first] = clips;
  const over = usePlayback((p) => p.time * FLICKS_PER_SECOND >= first.start - 1 && p.time * FLICKS_PER_SECOND < first.start + first.duration - 1);
  const keying = {
    state: (props: readonly Prop[]) => keyed(first, props, into(first, time, fps), fps),
    toggle: over ? (props: Prop[], on: boolean) => onEdit({ kind: "key", clips: ids(clips), props, at: position().time, on }) : null,
  };
  const media = project.media[String(first.media)];
  // Subtitles all look the same, so theirs is a section of its own.
  const lines = picked.filter(({ track }) => track.subtitles).map(({ clip }) => clip);
  const others = picked.filter(({ track }) => !track.subtitles);
  const titles = others.map(({ clip }) => clip).filter((c) => c.title);
  const cards = others.map(({ clip }) => clip).filter((c) => c.card);
  const scene = clips.length === 1 && first.scene ? first : null;
  const pictures = others.filter(({ track }) => track.kind === "video").map(({ clip }) => clip);
  const footage = pictures.filter((c) => !isDrawn(c));
  const heard = clips.filter((c) => c.sound && project.media[String(c.media)]?.hasAudio);
  const held = pictures.filter((c) => canCutOut(project, c));
  const moving = clips.filter((c) => !isDrawn(c) && c.speed !== 0 && !project.media[String(c.media)]?.still);
  const grounded = footage.filter((c) => canMount(project, c));
  const recorded = grounded.filter((c) => pointed.has(c.media) && !c.cutOut);
  const zoomed = clips.length === 1 ? pickedZoom(project, zoom) : null;
  const start = Math.min(...clips.map((c) => c.start));
  const end = Math.max(...clips.map((c) => c.start + c.duration));

  // What can be changed about them, and what has been: the rest is a press
  // away, unless all of it is asked for.
  const [all, setAll] = useShowAll();
  const says = (what: Changeable, some: Clip[]) => {
    const those = picked.filter(({ clip }) => some.includes(clip)).map(({ clip, track }) => changed(what, clip, track));
    return those.find((words) => words.length) ?? [];
  };
  const parts: { name: Changeable; icon: IconName; says: string[]; always?: boolean; body: ReactNode }[] = [];
  const add = (name: Changeable, icon: IconName, some: Clip[], body: ReactNode, always = false) => some.length > 0 && parts.push({ name, icon, says: says(name, some), always, body });
  if (!still && !zoomed && clips.length === 1 && speedOf(first) !== 0) add("Zooms", "zoom", grounded, <Zooms {...{ project, clip: first, fps, onEdit, onClicks }} clicks={clicks.get(first.media)} onPick={onZoom} />);
  // How it fits a frame of another shape is the first thing to choose.
  add("Picture", "picture", pictures, <Picture {...{ project, clips: pictures, note: of(pictures, clips), tried, onTry, onPlace, following, onFollow, onEdit }} />, still || footage.some((c) => fillScale(shapeOf(project, c), project.settings.width / project.settings.height) > 1.001));
  add("Background", "ground", grounded, <Background {...{ project, clips: grounded, note: of(grounded, clips) }} onTry={onTryMount} onEdit={onTried} />);
  add("Cursor", "pointer", recorded, <Pointer clips={recorded} note={of(recorded, clips)} onTry={onTryCursor} onEdit={onTried} />);
  add("Colour", "colour", footage, <Colour clips={footage} note={of(footage, clips)} onTry={onTryGrade} onGrade={onGrade} />);
  add("Speed", "speed", moving, <Speed clips={moving} onEdit={onEdit} />);
  add("Sound", "sound", heard, <Sound clips={heard} tracks={project.tracks.filter((t) => t.clips.some((c) => heard.some((h) => h.id === c.id)))} onEdit={onEdit} />);
  if (FINDS_SUBJECTS) add("Cut-out", "person", held, <CutOut {...{ project, clips: held, note: of(held, clips), finding, onCutOut, onEdit }} />);
  if (!still) add("Transitions", "transition", others.map(({ clip }) => clip), <Transitions {...{ picked: others, onEdit, asked }} />);
  const count = parts.reduce((n, p) => n + p.says.length, 0);

  // One that was opened stays while these are selected, even put back.
  const root = useRef<HTMLDivElement>(null);
  const [opened, setOpened] = useState<string[]>([]);
  const [folded, setFolded] = useFolded();
  const [more, setMore] = useState(false);
  const now = parts.filter((p) => p.says.length || p.always).map((p) => p.name);
  // Left for its clip, even by deleting it, a zoom has the rest of them there.
  if (zoomed) now.push("Zooms");
  useEffect(() => setOpened((o) => (now.every((n) => o.includes(n)) ? o : [...new Set([...o, ...now])])), [now.join()]);
  const open = (name: string) => {
    setOpened((o) => (o.includes(name) ? o : [...o, name]));
    if (folded.includes(name)) setFolded(folded.filter((n) => n !== name));
    setMore(false);
    requestAnimationFrame(() => root.current?.parentElement?.querySelector(`[data-section="${name}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" }));
  };
  const last = useRef(wanted?.at);
  useEffect(() => {
    // Asked for just now, or just before this was here to hear it.
    if (wanted && (wanted.at !== last.current || Date.now() - wanted.at < 500)) open(wanted.section);
    last.current = wanted?.at;
  }, [wanted]);
  useEffect(() => {
    if (asked?.clip === first.id) setOpened((o) => (o.includes("Transitions") ? o : [...o, "Transitions"]));
  }, [asked, first.id]);
  const shown = parts.filter((p) => all || p.says.length || p.always || opened.includes(p.name));
  const rest = parts.filter((p) => !shown.includes(p));
  const own = lines.length + titles.length + cards.length > 0 || scene || zoomed;
  const [kind, icon] = kindOf(first, role(picked[0].track, project.tracks));
  return (
    <Keying.Provider value={still ? null : keying}>
    <Several.Provider value={clips.length > 1}>
      <div className="insp-who" ref={root}>
        <span className="thumbed">
          {media ? <Thumb media={media} at={still ? first.sourceIn : undefined} /> : <span className="bin-thumb" />}
          <KindIcon kind={kind} icon={icon} />
        </span>
        <div title={still ? undefined : `${formatTime(secs(start), fps)} to ${formatTime(secs(end), fps)}`}>
          <b>{clips.length > 1 ? `${clips.length} ${still ? "layers" : "clips"}` : clipName(project, first)}</b>
          <span>{count ? `${count} ${count === 1 ? "change" : "changes"}` : own ? "" : "Nothing changed yet"}</span>
        </div>
        <Choices
          label="Settings shown"
          options={[
            [0, "Changed", "Only what has been changed"],
            [1, "All", "Everything there is to change"],
          ]}
          value={all ? 1 : 0}
          onPick={(to) => setAll(to === 1)}
        />
      </div>
      {zoomed && <ZoomLook key={zoomed.index} {...{ project, clip: zoomed.clip, index: zoomed.index, zoom: zoomed.zoom }} clicks={clicks.get(zoomed.clip.media)} onTry={onTryZooms} onEdit={onTried} onPick={onZoom} />}
      {first.keys && <Keyframes {...{ clip: first, clips, time, fps, over, onEdit, onSeek }} />}
      {lines.length > 0 && <Lines {...{ project, lines, tried, onTry, onPlace, onEdit, onColourWords }} />}
      {titles.length > 0 && (
        <Section name="Title" icon="text" note={of(titles, clips)}>
          <TitleLook title={titles[0].title!} count={titles.length} onChange={(change) => onEdit({ kind: "setTitle", clips: ids(titles), change })} />
        </Section>
      )}
      {cards.length > 0 && <CardWords project={project} cards={cards} note={of(cards, clips)} onChange={(change) => onEdit({ kind: "setCard", clips: ids(cards), change })} onTime={onTime} />}
      {cards.length > 0 && <Look project={project} cards={cards} onEdit={onEdit} />}
      {scene && <Layers project={project} clip={scene} onChange={(change) => onEdit({ kind: "setScene", clip: scene.id, change })} />}
      {shown.map((p) => (
        <Says.Provider key={p.name} value={p.says}>
          {p.body}
        </Says.Provider>
      ))}
      {rest.length > 0 && (
        <div className="insp-more">
          {/* With nothing changed and nothing else to see, they are all there is. */}
          {(shown.length > 0 || own) && (
            <button aria-expanded={more} onClick={() => setMore(!more)}>
              <Icon name="plus" /> Change something else
            </button>
          )}
          {(more || !(shown.length || own)) && (
            <div className="insp-rest">
              {rest.map((p) => (
                <button key={p.name} onClick={() => open(p.name)}>
                  <Icon name={p.icon} /> {p.name}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
    </Several.Provider>
    </Keying.Provider>
  );
}

const MOTIONS = [
  ["calm", "Calm", "Comes on and goes off gently"],
  ["snappy", "Snappy", "Quicker, with a little bounce"],
  ["none", "None", "There all at once"],
] as const satisfies readonly (readonly [Motion, string, string])[];

/// What the text of each kind of card is, how many lines its field has, and
/// what its smaller line is if it has one.
const CARD_FIELDS: Record<Template, [text: string, rows: number, detail?: string]> = {
  text: ["Text", 3],
  name: ["Name", 1, "What they do"],
  link: ["Link", 1, "Line above it"],
  callout: ["What it is", 2],
  quote: ["Quote", 3, "Who said it"],
  list: ["Points, one on each line", 4, "Heading"],
  photo: ["Caption", 1],
};

/// What of a card can come on as it is said (see `Card::parts`).
const PARTS: Partial<Record<Template, string>> = { text: "Words", quote: "Words", list: "Points" };

/// What the selected cards say, and how they move.
function CardWords({ project, cards, note, onChange, onTime }: { project: Project; cards: Clip[]; note: string | null; onChange: (change: CardChange) => void } & Pick<Props, "onTime">) {
  const card = cards[0].card!;
  const [text, rows, detail] = CARD_FIELDS[card.template];
  const still = onThumbnail(project);
  const photos = Object.values(project.media).filter((m) => m.still);
  const words = <LiveText key="text" label={text} rows={rows} longest={300} value={card.text} onChange={(text) => onChange({ text })} />;
  const smaller = detail && <LiveText key="detail" label={detail} rows={1} longest={300} value={card.detail} onChange={(detail) => onChange({ detail })} />;
  return (
    <Section name={CARDS.find(([kind]) => kind === `${card.template}Card`)![1]} icon="graphics" note={note}>
      {/* A list's heading comes first, as it does on the card. */}
      {cards.length === 1 && (card.template === "list" ? [smaller, words] : [words, smaller])}
      {cards.length === 1 && card.template === "photo" && (
        <Row label="Photo">
          <select aria-label="Photo" value={card.picture ?? 0} onChange={(e) => onChange({ picture: Number(e.currentTarget.value) })}>
            <option value={0}>{photos.length ? "None" : "Add an image to Media first"}</option>
            {photos.map((m) => (
              <option key={m.id} value={m.id}>
                {baseName(m.path)}
              </option>
            ))}
          </select>
        </Row>
      )}
      {!still && (
        <Row label="Motion">
          <Choices label="Motion" options={MOTIONS} value={cards.every((c) => c.card!.motion === card.motion) ? card.motion : null} onPick={(motion) => onChange({ motion })} />
        </Row>
      )}
      {!still && cards.length === 1 && PARTS[card.template] && (
        <Row label={PARTS[card.template]!}>
          <Choices
            label={PARTS[card.template]!}
            options={[
              ["own", "In turn", "They follow each other at the card's own pace"],
              ["said", "As said", "Each comes on as it is said while the card is on screen. Press again after changing the words."],
            ]}
            value={card.beats?.length ? "said" : "own"}
            onPick={(to) => (to === "said" ? onTime(cards[0].id) : onChange({ beats: [] }))}
          />
        </Row>
      )}
    </Section>
  );
}

const CARD_STYLES = [
  ["clean", "Clean", "Light words on a dark panel"],
  ["paper", "Paper", "Dark words on a light panel, in a font with serifs"],
  ["bold", "Bold", "Heavy words on a panel in the accent colour"],
  ["plain", "Plain", "Words straight on the picture"],
] as const satisfies readonly (readonly [CardStyle, string, string])[];

/// How all the project's cards look, or the selected ones when they have a
/// look of their own.
function Look({ project, cards, onEdit }: { project: Project; cards: Clip[] } & Pick<Props, "onEdit">) {
  const own = cards.filter((c) => c.card!.look);
  const mine = own.length > 0;
  const look = own[0]?.card!.look ?? project.look;
  const clips = mine ? ids(cards) : [];
  const change = (change: CardLookChange) => onEdit({ kind: "setLook", clips, change });
  const these = cards.length > 1 ? "These cards" : "This card";
  return (
    <Section name="Look" icon="colour" note={mine ? these.toLowerCase() : "all cards"}>
      <Row label="Applies to">
        <Choices
          label="Applies to"
          options={[
            ["all", "All cards", "Look like the project's other cards"],
            ["own", these, "Look different from the project's other cards"],
          ]}
          value={mine && own.length < cards.length ? null : mine ? "own" : "all"}
          onPick={(to) => onEdit({ kind: "setLook", clips: ids(cards), shared: to === "all" })}
        />
      </Row>
      <Row label="Style">
        <Choices label="Style" options={CARD_STYLES} value={look.style} onPick={(style) => change({ style })} />
      </Row>
      <Font value={look.font} usual="The style's" onChange={(font) => change({ font })} />
      <Swatch label="Accent" value={look.accent} onChange={(accent) => change({ accent })} />
      <Swatch label="Words" value={look.ink} onChange={(ink) => change({ ink })} />
      {/* A bold panel is in the accent colour, and a plain card has none. */}
      {(look.style === "clean" || look.style === "paper") && <Swatch label="Panel" value={look.panel} onChange={(panel) => change({ panel })} />}
      {look.style !== "plain" && (
        <Slide label="Corners" unit="%" digits={1} min={0} max={10} home={CORNERS[look.style] * 100} step={0.1} value={look.corner * 100} onSet={(v) => change({ corner: v / 100 })} />
      )}
    </Section>
  );
}

const LAYER_KINDS: Record<SceneLayer["kind"], string> = { text: "Text", rectangle: "Rectangle", ellipse: "Ellipse", path: "Line", picture: "Picture", group: "Group" };

/// A scene's layers, the front one first: each can be hidden, and the one
/// picked have its words and colours changed. Where they are and how they
/// move is up to the agent.
function Layers({ project, clip, onChange }: { project: Project; clip: Clip; onChange: (change: SceneChange) => void }) {
  const { layers, motion, backdrop } = clip.scene!;
  const [picked, setPicked] = useState<string | null>(null);
  const color = (paint: Paint) => (paint === "accent" || paint === "ink" || paint === "panel" ? project.look[paint] : paint);
  const groups = new Map(layers.map((l) => [l.name, l.group]));
  const depth = (name: string | undefined): number => (name === undefined ? 0 : 1 + depth(groups.get(name)));
  // Groups come before what is in them, and stay above it here.
  const under = (group?: string): SceneLayer[] =>
    layers
      .filter((l) => l.group === group)
      .reverse()
      .flatMap((l) => (l.kind === "group" ? [l, ...under(l.name)] : [l]));
  return (
    <Section name="Scene" icon="graphics" note={`${layers.length} ${layers.length === 1 ? "layer" : "layers"}`}>
      {!onThumbnail(project) && (
        <Row label="Motion">
          <Choices label="Motion" options={SCENE_MOTIONS} value={motion} onPick={(motion) => onChange({ motion })} />
        </Row>
      )}
      <Check label="Backdrop" checked={backdrop !== undefined} onChange={(on) => onChange({ backdrop: on ? "panel" : null })} />
      {backdrop && <Swatch label="Colour" value={color(backdrop)} onChange={(c) => onChange({ backdrop: c as Paint })} />}
      <ul className="scene-layers">
        {under().map((l) => {
          const open = picked === l.name;
          const set = (change: { text?: string; fill?: Paint; stroke?: Paint; hidden?: boolean }) => onChange({ layers: [{ name: l.name, ...change }] });
          const fill = l.fill ?? (l.kind === "text" ? "ink" : undefined);
          const changes = l.kind === "text" || l.stroke || (fill && l.kind !== "picture");
          return (
            <li key={l.name} className={l.hidden ? "off" : undefined} style={{ paddingLeft: depth(l.group) * 12 }}>
              <div>
                <button className="layer-name" aria-expanded={changes ? open : undefined} disabled={!changes} title={LAYER_KINDS[l.kind]} onClick={() => setPicked(open ? null : l.name)}>
                  <i style={{ background: l.kind === "group" || l.kind === "picture" ? undefined : color(fill ?? l.stroke ?? "ink") }} />
                  <span>{l.name}</span>
                </button>
                <button className="layer-eye" aria-pressed={!l.hidden} aria-label={`Show ${l.name}`} title={l.hidden ? "Show" : "Hide"} onClick={() => set({ hidden: !l.hidden })}>
                  <Icon name={l.hidden ? "hidden" : "eye"} />
                </button>
              </div>
              {open && changes && (
                <div className="layer-more">
                  {l.kind === "text" && <LiveText label={`Text of ${l.name}`} rows={2} longest={300} value={l.text ?? ""} onChange={(text) => set({ text })} />}
                  {fill && l.kind !== "picture" && <Swatch label="Colour" value={color(fill)} onChange={(c) => set({ fill: c as Paint })} />}
                  {l.stroke && <Swatch label="Line" value={color(l.stroke)} onChange={(c) => set({ stroke: c as Paint })} />}
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </Section>
  );
}

const SCENE_MOTIONS = [
  ["calm", "Calm", "All of it fades in and out gently"],
  ["snappy", "Snappy", "All of it fades in and out quickly"],
  ["none", "None", "There all at once"],
] as const satisfies readonly (readonly [Motion, string, string])[];

/// How round each style's corners are (see `CardStyle::look`).
const CORNERS: Record<CardStyle, number> = { clean: 0.016, paper: 0.006, bold: 0, plain: 0 };

/// How the subtitles look, all of them, and the words of the one selected.
function Lines({ project, lines, tried, onTry, onPlace, onEdit, onColourWords }: { project: Project; lines: Clip[] } & Pick<Props, "tried" | "onTry" | "onPlace" | "onEdit" | "onColourWords">) {
  const [line] = lines;
  const { width, height } = project.settings;
  /// Height is tried on the line that can be seen.
  const seen = usePlayback((p) => {
    const at = p.time * FLICKS_PER_SECOND;
    return project.tracks.find((t) => t.subtitles)?.clips.find((c) => at >= c.start - 1 && at < c.start + c.duration - 1)?.id ?? line.id;
  });
  return (
    <Section name="Subtitles look" icon="subtitles" note="all lines">
      <TitleLook
        title={line.title!}
        count={lines.length}
        subtitles={{
          placement: line.placement,
          shown: (tried?.clip === seen && tried.placement) || line.placement,
          home: width / height < 0.8 ? 25 : 11,
          onTry: (y) => onTry(seen, y === null ? null : { ...line.placement, y }),
          onSet: (y) => onPlace([seen], { y }),
          colourWords: project.tracks.find((t) => t.subtitles)?.subtitles?.colourWords ?? false,
          onColourWords,
        }}
        onChange={(change) => onEdit({ kind: "setTitle", clips: ids(lines), change })}
      />
    </Section>
  );
}

/// Goes from one of the clip's keyframes to the next, and says how it does.
function Keyframes({ clip, clips, time, fps, over, onEdit, onSeek }: { clip: Clip; clips: Clip[]; time: number; fps: number; over: boolean } & Pick<Props, "onEdit" | "onSeek">) {
  const times = keyTimes(clip);
  const now = into(clip, time, fps);
  const near = slack(fps);
  const here = over ? times.findIndex((t) => Math.abs(t - now) < near) : -1;
  const outside = time * FLICKS_PER_SECOND - clip.start;
  const before = times.filter((t) => t < outside - near).pop();
  const after = times.find((t) => t > outside + near);
  const go = (to: number | undefined) => to !== undefined && onSeek(secs(clip.start + to));
  const ease = over ? easeAt(clip, into(clip, time, fps), fps) : null;
  return (
    <div className="insp-keys">
      <button className="ghost icon" disabled={before === undefined} onClick={() => go(before)} aria-label="Previous keyframe" title="Previous keyframe (⌥←)">
        <Icon name="back" />
      </button>
      <button className="ghost icon" disabled={after === undefined} onClick={() => go(after)} aria-label="Next keyframe" title="Next keyframe (⌥→)">
        <Icon name="forward" />
      </button>
      <span>{here >= 0 ? `Keyframe ${here + 1} of ${times.length}` : `${times.length} ${times.length === 1 ? "keyframe" : "keyframes"}`}</span>
      {ease && here < times.length - 1 && (
        <select aria-label="How it goes on to the next keyframe" title="How it goes on to the next keyframe" value={ease} onChange={(e) => onEdit({ kind: "ease", clips: ids(clips), at: position().time, ease: e.currentTarget.value as Ease })}>
          {EASES.map(([ease, name]) => (
            <option key={ease} value={ease}>
              {name}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

const ids = (clips: Clip[]) => clips.map((c) => c.id);
/// How many of the selected clips a section is about, when not all.
const of = (some: Clip[], all: Clip[]) => (some.length < all.length ? `${some.length} of ${all.length}` : null);

/// The parts of a picture that fill a frame of another shape.
const SHOWN = {
  x: [
    [0, "Left"],
    [0.5, "Centre"],
    [1, "Right"],
  ],
  y: [
    [0, "Top"],
    [0.5, "Middle"],
    [1, "Bottom"],
  ],
} as const;

/// Whether the app can find faces here (see faces.rs).
const FINDS_FACES = navigator.userAgent.includes("Mac");

/// How footage fits a frame of another shape.
function Frame({ project, clips, now, following, onFollow, onEdit }: { project: Project; clips: Clip[]; now: Placement } & Pick<Props, "following" | "onFollow" | "onEdit">) {
  const frame = project.settings.width / project.settings.height;
  const picture = shapeOf(project, clips[0]);
  const { width, height } = sizeIn(now.scale, picture, frame);
  const near = (a: number, b: number) => Math.abs(a - b) < 1e-3;
  const plain = now.rotation === 0 && Object.values(now.crop).every((c) => c === 0);
  const filled = plain && near(now.scale, fillScale(picture, frame)) && Math.abs(now.x) <= (width - 1) / 2 + 1e-3 && Math.abs(now.y) <= (height - 1) / 2 + 1e-3;
  const whole = plain && now.backdrop && near(now.scale, 1) && near(now.x, 0) && near(now.y, 0);
  /// The way there is more of the picture than shows.
  const along = picture > frame ? "x" : "y";
  const most = ((along === "x" ? width : height) - 1) / 2;
  const follows = filled && !!clips[0].keys?.[along]?.length;
  const part = filled ? (SHOWN[along].find(([at]) => near(now[along], (1 - 2 * at) * most))?.[0] ?? null) : null;
  const set = (framing: Framing) => onEdit({ kind: "frame", clips: ids(clips), framing });
  return (
    <>
      <Row label="Framing">
        <Choices
          label="Framing"
          options={[
            ["fill", "Fill", "Covers the frame, which shows a part of the picture"],
            ...(FINDS_FACES && !onThumbnail(project) ? [["follow", "Follow", "Covers the frame, and keeps the speaker's face in it"] as const] : []),
            ["whole", "Whole", "All of the picture, over a blurred copy"],
          ]}
          value={follows ? "follow" : filled ? "fill" : whole ? "whole" : null}
          // From following, it stays on what shows now.
          onPick={(as) => (as === "follow" ? onFollow(ids(clips)) : set(as === "fill" ? { as, x: 0.5, y: 0.5, ...(follows && { [along]: 0.5 - now[along] / (along === "x" ? width : height) }) } : { as }))}
        />
      </Row>
      {following !== null && (
        <Row label="">
          <span role="status">Finding the face… {Math.floor(following * 100)}%</span>
          <button onClick={() => onFollow(null)}>Stop</button>
        </Row>
      )}
      {filled && (
        <>
          {follows ? (
            <p className="insp-help">Holds still while the face is near the middle, and moves when it leaves. To put a moment right, drag the picture beside the preview.</p>
          ) : (
            <Row label="Shows">
              <Choices label="Shows" options={SHOWN[along]} value={part} onPick={(at) => set({ as: "fill", x: 0.5, y: 0.5, [along]: at })} />
            </Row>
          )}
          <p className="insp-help">Filling enlarges the picture, so 1080p footage looks softer than 4K.</p>
        </>
      )}
    </>
  );
}

function Picture({ project, clips, note, tried, onTry, onPlace, following, onFollow, onEdit }: { project: Project; clips: Clip[]; note: string | null } & Pick<Props, "tried" | "onTry" | "onPlace" | "following" | "onFollow" | "onEdit">) {
  const { settings: frame } = project;
  const [clip] = clips;
  const now = (tried?.clip === clip.id && tried.placement) || clip.placement;
  /// The footage that doesn't have the frame's shape.
  const unlike = clips.filter((c) => !isDrawn(c) && fillScale(shapeOf(project, c), frame.width / frame.height) > 1.001);
  const set = (change: PlacementChange) => onPlace(ids(clips), change);
  const attempt = (change: PlacementChange | null) =>
    onTry(clip.id, change && { ...clip.placement, ...change, crop: { ...clip.placement.crop, ...change.crop } });
  /// A part of the placement: what the preview shows as it's changed, and
  /// the edit when it's let go.
  const part = (read: (p: Placement) => number, change: (v: number) => PlacementChange) => ({
    value: read(clip.placement),
    tried: read(now),
    onTry: (v: number | null) => attempt(v === null ? null : change(v)),
    onSet: (v: number) => set(change(v)),
  });
  // Over time, it can go all the way round, and again.
  const most = clip.keys?.rotation ? 720 : 180;
  const far = { x: frame.width * 4, y: frame.height * 4 };
  return (
    <Section name="Picture" icon="picture" note={note} onReset={clips.every((c) => samePlacement(c.placement, FILLING) && !animated(c, PICTURE_PROPS)) ? undefined : () => onPlace(ids(clips), {}, true)}>
      {unlike.length > 0 && <Frame project={project} clips={unlike} now={unlike[0] === clip ? now : unlike[0].placement} following={following} onFollow={onFollow} onEdit={onEdit} />}
      <Row label="Position" keys={["x", "y"]}>
        <Amount label="X" prefix="X" home={0} min={-far.x} max={far.x} step={1} {...part((p) => p.x * frame.width, (v) => ({ x: v / frame.width }))} />
        <Amount label="Y" prefix="Y" home={0} min={-far.y} max={far.y} step={1} {...part((p) => p.y * frame.height, (v) => ({ y: v / frame.height }))} />
      </Row>
      {/* Even steps are even ratios, so small sizes get as much room. */}
      <Slide
        label="Size"
        keys={["scale"]}
        unit="%"
        digits={1}
        home={100}
        min={SMALLEST * 100}
        max={LARGEST * 100}
        step={0.5}
        from={(v) => 10 ** v}
        to={Math.log10}
        {...part((p) => p.scale * 100, (v) => ({ scale: v / 100 }))}
      />
      <Slide label="Turn" keys={["rotation"]} unit="°" digits={1} home={0} min={-most} max={most} step={0.5} {...part((p) => p.rotation, (rotation) => ({ rotation }))} />
      <Slide label="Opacity" keys={["opacity"]} unit="%" home={100} min={0} max={100} step={0.5} {...part((p) => p.opacity * 100, (v) => ({ opacity: v / 100 }))} />
      <Row label="Crop" keys={["cropLeft", "cropTop", "cropRight", "cropBottom"]}>
        <div className="insp-four">
          {SIDES.map(([side, name]) => (
            <Amount
              key={side}
              label={`Crop ${name.toLowerCase()}`}
              prefix={name}
              unit="%"
              digits={1}
              home={0}
              min={0}
              max={99}
              step={0.2}
              {...part((p) => p.crop[side] * 100, (v) => ({ crop: { [side]: v / 100 } }))}
            />
          ))}
        </div>
      </Row>
    </Section>
  );
}

/// Has what a picture is of stand alone, without what is behind it.
function CutOut({ project, clips, note, finding, onCutOut, onEdit }: { project: Project; clips: Clip[]; note: string | null } & Pick<Props, "finding" | "onCutOut" | "onEdit">) {
  const [clip] = clips;
  const cut = clip.cutOut;
  const [missing, setMissing] = useState(false);
  // Another frame may have nothing in it to cut out.
  useEffect(() => {
    setMissing(false);
    if (!cut) return;
    let current = true;
    invoke<boolean>("cut_out_finds", { clip: clip.id }).then(
      (found) => current && setMissing(!found),
      () => {},
    );
    return () => void (current = false);
  }, [clip.id, clip.media, clip.sourceIn, !cut]);
  const set = (change: { outline?: number; color?: string }) => onEdit({ kind: "cutOut", clips: ids(clips), on: true, ...change });
  return (
    <Section name="Cut-out" icon="person" note={note} onReset={clips.some((c) => c.cutOut) ? () => onEdit({ kind: "cutOut", clips: ids(clips), on: false }) : undefined}>
      <Check label="Cut out the subject" checked={!!cut} onChange={(on) => (on ? onCutOut(clip.id, { kind: "cutOut", clips: ids(clips), on }) : onEdit({ kind: "cutOut", clips: ids(clips), on }))} />
      {finding && (
        <p className="insp-help" role="status">
          Finding the subject…
        </p>
      )}
      {cut && missing && <p className="insp-help missing">Nothing in this picture stands out enough to cut out, so none of it shows. Pick another frame.</p>}
      {cut && <Slide label="Outline" unit="%" min={0} max={100} home={0} step={1} value={cut.outline * 2000} onSet={(v) => set({ outline: v / 2000 })} />}
      {cut && cut.outline > 0 && <Swatch label="Its colour" value={cut.color} onChange={(color) => set({ color })} />}
      {!cut && onThumbnail(project) && <p className="insp-help">To have words go behind the subject, press Subject in front, above the layers.</p>}
    </Section>
  );
}

/// Kept from one selection to the next.
let moveAlong = true;

function Speed({ clips, onEdit }: { clips: Clip[]; onEdit: (edit: Edit) => void }) {
  const [ripple, setRipple] = useState(moveAlong);
  const now = speedOf(clips[0]);
  const set = (change: { speed?: number; reverse?: boolean }) => onEdit({ kind: "setSpeed", clips: ids(clips), ripple, ...change });
  return (
    <Section name="Speed" icon="speed" onReset={now === 1 ? undefined : () => set({ speed: 1, reverse: false })}>
      <Choices label="Speed" options={SPEEDS} value={Math.abs(now)} onPick={(speed) => set({ speed })} />
      <Slide
        label="Speed"
        unit="%"
        digits={1}
        home={100}
        min={10}
        max={1000}
        step={1}
        from={(v) => 10 ** v}
        to={Math.log10}
        value={Math.abs(now) * 100}
        onSet={(v) => set({ speed: v / 100 })}
      />
      <Check label="Play backwards" checked={now < 0} onChange={(reverse) => set({ reverse })} />
      <Check label="Move what follows along" checked={ripple} onChange={(on) => setRipple((moveAlong = on))} />
    </Section>
  );
}

function Sound({ clips, tracks, onEdit }: { clips: Clip[]; tracks: Track[]; onEdit: (edit: Edit) => void }) {
  const { level, duration } = clips[0];
  const set = (change: { gain?: number; fadeIn?: number; fadeOut?: number }) => onEdit({ kind: "setLevel", clips: ids(clips), at: position().time, ...change });
  const duck = (duck: number) => onEdit({ kind: "setTrack", track: tracks[0].id, duck });
  const longest = Math.max(0.1, secs(duration));
  const changed = clips.some((c) => c.level.gain || c.keys?.gain || c.level.fadeIn || c.level.fadeOut);
  return (
    <Section name="Sound" icon="sound" onReset={changed ? () => onEdit({ kind: "setLevel", clips: ids(clips), gain: 0, fadeIn: 0, fadeOut: 0 }) : undefined}>
      <Slide label="Volume" keys={["gain"]} digits={1} home={0} min={SILENT} max={LOUDEST} step={0.1} say={decibels} value={level.gain} onSet={(gain) => set({ gain })} />
      <Slide label="Fade in" unit=" s" digits={2} home={0} min={0} max={longest} step={0.02} value={secs(level.fadeIn)} onSet={(fadeIn) => set({ fadeIn })} />
      <Slide label="Fade out" unit=" s" digits={2} home={0} min={0} max={longest} step={0.02} value={secs(level.fadeOut)} onSet={(fadeOut) => set({ fadeOut })} />
      {/* The whole track's, and not something to set on several at once. */}
      {tracks.length === 1 && (
        <>
          <Check label={`Lower all of ${tracks[0].name} under other sound`} checked={!!tracks[0].duck} onChange={(on) => duck(on ? DUCK : 0)} />
          {!!tracks[0].duck && <Slide label="Lower by" unit=" dB" digits={0} home={DUCK} min={1} max={MOST_DUCK} step={1} value={tracks[0].duck} onSet={duck} />}
        </>
      )}
    </Section>
  );
}

function Transitions({ picked, onEdit, asked }: { picked: Picked } & Pick<Props, "onEdit" | "asked">) {
  const [{ clip, track }] = picked;
  const root = useRef<HTMLDivElement>(null);
  const [folded, setFolded] = useFolded();
  // Pressing a transition on the timeline unfolds them.
  useEffect(() => {
    if (asked?.clip === clip.id && folded.includes("Transitions")) setFolded(folded.filter((n) => n !== "Transitions"));
  }, [asked]);
  useEffect(() => {
    if (asked?.clip === clip.id) root.current?.querySelector(`[data-edge="${asked.edge}"]`)?.scrollIntoView({ block: "nearest" });
  }, [asked, clip.id, folded]);
  const clips = picked.map((p) => p.clip);
  return (
    <Section name="Transitions" icon="transition">
      <div ref={root}>
        {(["start", "end"] as const).map((edge) => (
          <Edge key={edge} {...{ track, clip, clips, edge, onEdit }} asked={asked?.clip === clip.id && asked.edge === edge} />
        ))}
      </div>
    </Section>
  );
}

const KINDS = [
  ["none", "Cut"],
  ["dissolve", "Dissolve"],
  ["dip", "Dip to colour"],
  ["wipe", "Wipe"],
  ["push", "Push"],
] as const;

/// How the clips come on, or go off.
function Edge({ track, clip, clips, edge, asked, onEdit }: { track: Track; clip: Clip; clips: Clip[]; edge: ClipEdge; asked: boolean; onEdit: (edit: Edit) => void }) {
  const now = transitionAt(track, clip, edge);
  const sound = track.kind === "audio";
  const set = (change: Partial<Transition> | null) =>
    onEdit({
      kind: "setTransition",
      clips: ids(clips),
      edge,
      transition: change && {
        kind: change.kind ?? now?.kind ?? "dissolve",
        length: change.length ?? (now && secs(now.length)),
        direction: change.direction ?? now?.direction,
        color: change.color ?? now?.color,
      },
    });
  // Sound has no edge to wipe or push.
  const kinds = sound ? KINDS.slice(0, 3) : KINDS;
  const label = edge === "start" ? "Start" : "End";
  return (
    <div className={`insp-edge${asked ? " asked" : ""}`} data-edge={edge}>
      <Row label={label}>
        <select aria-label={`${label} transition`} value={now?.kind ?? "none"} onChange={(e) => set(e.currentTarget.value === "none" ? null : { kind: e.currentTarget.value as Transition["kind"] })}>
          {kinds.map(([kind, name]) => (
            <option key={kind} value={kind}>
              {sound && kind === "dissolve" ? "Crossfade" : sound && kind === "dip" ? "Dip to silence" : name}
            </option>
          ))}
        </select>
        {now && (
          <Amount label={`${label} length`} unit=" s" digits={2} home={secs(now.length)} min={0.01} max={30} step={0.02} value={secs(now.length)} onSet={(length) => set({ length })} />
        )}
      </Row>
      {(now?.kind === "wipe" || now?.kind === "push") && <Choices label={`${label} direction`} options={DIRECTIONS} value={now.direction} onPick={(direction) => set({ direction })} />}
      {now?.kind === "dip" && !sound && <Choices label={`${label} colour`} options={DIPS} value={now.color} onPick={(color) => set({ color })} />}
    </div>
  );
}
