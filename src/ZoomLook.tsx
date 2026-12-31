// The inspector's parts for zooms, backgrounds and the cursor.

import { Check, Choices, Dials, Row, Section, Slide } from "./controls";
import { position } from "./playback";
import { baseName, clock, FLICKS_PER_SECOND, secs, type Clip, type Cursor, type Edit, type Ground, type Mount, type MountChange, type Project, type Zoom } from "./project";
import { CURSOR, GROUNDS, LEAST, MOST, MOUNT, sameGround, setZooms, swapped, USUAL, withNew, zoomsOf, type Click, type PickedZoom } from "./zooms";

/// Of these, the one the playhead is over, which is the one to try things on.
const under = (clips: Clip[]) => {
  const now = position().time * FLICKS_PER_SECOND;
  return clips.find((c) => now >= c.start && now < c.start + c.duration) ?? clips[0];
};

/// The zoom picked on the timeline.
export function ZoomLook({ project, clip, index, zoom, clicks, onTry, onEdit, onPick }: { project: Project; clip: Clip; index: number; zoom: Zoom; clicks: Click[] | undefined; onTry: (clip: number, zooms: Zoom[] | null) => void; onEdit: (edit: Edit & { clips: number[] }) => void; onPick: (zoom: PickedZoom | null) => void }) {
  const zooms = zoomsOf(clip);
  const edit = (next: Zoom[]) => setZooms(project, clip, next);
  const set = (change: Partial<Zoom>) => onEdit(edit(swapped(zooms, index, { ...zoom, ...change })));
  const attempt = (change: Partial<Zoom> | null) => {
    const { clips } = edit(zooms);
    const over = under(project.tracks.flatMap((t) => t.clips.filter((c) => clips.includes(c.id))));
    onTry(over.id, change && swapped(zooms, index, { ...zoom, ...change }));
  };
  const part = (name: "by" | "x" | "y", times: number) => ({
    value: zoom[name] * times,
    onTry: (v: number | null) => attempt(v === null ? null : { [name]: v / times }),
    onSet: (v: number) => set({ [name]: v / times }),
  });
  return (
    <Section name="Zoom" icon="zoom" note={`${clock(secs(zoom.from))} to ${clock(secs(zoom.to))}`}>
      <Slide label="Amount" unit="×" digits={1} min={LEAST} max={MOST} home={USUAL} step={0.1} {...part("by", 1)} />
      {clicks && (
        <Row label="Looks at">
          <Choices
            label="Looks at"
            options={[
              ["follow", "The pointer", "Moves along with the pointer", "pointer"],
              ["stay", "One place", "Stays on one part of the picture", "place"],
            ]}
            value={zoom.follow ? "follow" : "stay"}
            onPick={(to) => set({ follow: to === "follow" })}
          />
        </Row>
      )}
      {!(zoom.follow && clicks) && (
        <>
          <Slide label="Across" unit="%" min={0} max={100} home={50} step={1} {...part("x", 100)} />
          <Slide label="Down" unit="%" min={0} max={100} home={50} step={1} {...part("y", 100)} />
        </>
      )}
      <p className="insp-help">Its times are in the footage. Drag it or its ends on the timeline to change when it is on.</p>
      <div className="insp-pair">
        <button
          onClick={() => {
            onEdit(edit(zooms.filter((_, i) => i !== index)));
            onPick(null);
          }}
        >
          Remove
        </button>
        <button onClick={() => onPick(null)}>Done</button>
      </div>
    </Section>
  );
}

/// A clip's zooms, all together.
export function Zooms({ project, clip, clicks, fps, onEdit, onPick, onClicks }: { project: Project; clip: Clip; clicks: Click[] | undefined; fps: number; onEdit: (edit: Edit) => void; onPick: (zoom: PickedZoom | null) => void; onClicks: (clips: number[]) => void }) {
  const zooms = zoomsOf(clip);
  const add = () => {
    const now = Math.min(secs(clip.start + clip.duration) - 1 / fps, Math.max(secs(clip.start), position().time));
    const made = withNew(project, clip, now, fps, clicks);
    if (!made) return;
    onEdit(setZooms(project, clip, made.zooms));
    onPick({ clip: clip.id, index: made.index });
  };
  return (
    <Section name="Zooms" icon="zoom">
      <div className="insp-pair">
        {clicks && (
          <button onClick={() => onClicks(setZooms(project, clip, []).clips)} title="Zooms in on what is clicked, in place of the zooms there are">
            {zooms.length ? "Zoom on clicks again" : "Zoom on clicks"}
          </button>
        )}
        <button onClick={add} title="Zooms in at the playhead">
          Add a zoom
        </button>
        {zooms.length > 0 && <button onClick={() => onEdit(setZooms(project, clip, []))}>Remove all</button>}
      </div>
      {zooms.length > 0 && <p className="insp-help">Click a zoom on the timeline to change it, or an empty place on its lane to add one.</p>}
    </Section>
  );
}

/// What footage is set on, and how.
export function Background({ project, clips, note, onTry, onEdit }: { project: Project; clips: Clip[]; note: string | null; onTry: (clip: number, mount: Mount | null) => void; onEdit: (edit: Edit & { clips: number[] }) => void }) {
  const now = clips[0].mount;
  const ids = clips.map((c) => c.id);
  const same = clips.every((c) => (c.mount && now ? sameGround(c.mount.ground, now.ground) : c.mount === now));
  const set = (change: MountChange) => onEdit({ kind: "mount", clips: ids, on: true, change });
  const images = Object.values(project.media).filter((m) => m.still);
  const part = (name: "space" | "corners" | "shadow") => ({
    value: (now ?? MOUNT)[name] * 100,
    home: MOUNT[name] * 100,
    onTry: (v: number | null) => {
      const clip = under(clips);
      onTry(clip.id, v === null ? null : { ...(clip.mount ?? MOUNT), [name]: v / 100 });
    },
    onSet: (v: number) => set({ [name]: v / 100 }),
  });
  const ground = now?.ground;
  return (
    <Section name="Background" icon="ground" note={note} onReset={clips.some((c) => c.mount) ? () => onEdit({ kind: "mount", clips: ids, on: false }) : undefined}>
      <div className="grounds" role="group" aria-label="Background">
        <button aria-pressed={same && !now} onClick={() => onEdit({ kind: "mount", clips: ids, on: false })}>
          <i className="none" />
          None
        </button>
        {GROUNDS.map(([name, from, to]) => {
          const blend: Ground = { kind: "blend", from, to };
          return (
            <button key={name} aria-pressed={same && !!ground && sameGround(ground, blend)} onClick={() => set({ ground: blend })}>
              <i style={{ background: `linear-gradient(to bottom right, ${from}, ${to})` }} />
              {name}
            </button>
          );
        })}
      </div>
      {now && ground && (
        <>
          <Row label="Behind it">
            <select
              aria-label="Behind it"
              value={ground.kind === "picture" ? ground.media : ground.kind}
              onChange={(e) => {
                const to = e.currentTarget.value;
                set({ ground: to === "blend" ? MOUNT.ground : to === "none" ? { kind: "none" } : { kind: "picture", media: Number(to) } });
              }}
            >
              <option value="blend">Two colours</option>
              <option value="none">The tracks below</option>
              {images.map((m) => (
                <option key={m.id} value={m.id}>
                  {baseName(m.path)}
                </option>
              ))}
            </select>
          </Row>
          {ground.kind === "blend" && (
            <Row label="Colours">
              <input type="color" aria-label="Top left colour" value={ground.from} onChange={(e) => set({ ground: { ...ground, from: e.currentTarget.value } })} />
              <input type="color" aria-label="Bottom right colour" value={ground.to} onChange={(e) => set({ ground: { ...ground, to: e.currentTarget.value } })} />
            </Row>
          )}
          <Dials>
            <Slide label="Space" unit="%" digits={1} min={0} max={15} step={0.5} {...part("space")} />
            <Slide label="Corners" unit="%" digits={1} min={0} max={10} step={0.1} {...part("corners")} />
            <Slide label="Shadow" unit="%" min={0} max={100} step={1} {...part("shadow")} />
          </Dials>
        </>
      )}
    </Section>
  );
}

/// How the pointer is drawn over recordings.
export function Pointer({ clips, note, onTry, onEdit }: { clips: Clip[]; note: string | null; onTry: (clip: number, cursor: Cursor | null) => void; onEdit: (edit: Edit & { clips: number[] }) => void }) {
  const now = clips[0].cursor ?? CURSOR;
  const set = (change: Partial<Cursor>) => onEdit({ kind: "setCursor", clips: clips.map((c) => c.id), change });
  const part = (name: "size" | "smooth", times: number) => ({
    value: now[name] * times,
    home: CURSOR[name] * times,
    onTry: (v: number | null) => {
      const clip = under(clips);
      onTry(clip.id, v === null ? null : { ...(clip.cursor ?? CURSOR), [name]: v / times });
    },
    onSet: (v: number) => set({ [name]: v / times }),
  });
  return (
    <Section name="Cursor" icon="pointer" note={note} onReset={clips.some((c) => c.cursor) ? () => set(CURSOR) : undefined}>
      <Check label="Show the cursor" checked={now.shown} onChange={(shown) => set({ shown })} />
      {now.shown && (
        <>
          <Slide label="Size" unit="×" digits={1} min={1} max={4} step={0.1} {...part("size", 1)} />
          <Slide label="Smoothing" unit="%" min={0} max={100} step={1} {...part("smooth", 100)} />
          <Check label="Show clicks" checked={now.clicks} onChange={(clicks) => set({ clicks })} />
          <Check label="Hide it while it rests" checked={now.hides} onChange={(hides) => set({ hides })} />
        </>
      )}
    </Section>
  );
}
