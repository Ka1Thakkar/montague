// What a changeset does to the picture, as pictures: a few moments, each one
// half as it is and half as it would be.

import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { sameMoment, showProposal } from "./review";
import { secs, timelines, type Changeset, type Clip, type Project } from "./project";
import { useMoment } from "./thumbnails";

/// The most moments shown.
const MOST = 3;

/// All that decides how a clip's picture looks.
const looks = (c: Clip) => JSON.stringify([c.placement, c.grade, c.mount, c.cutOut, c.zooms, c.cursor, c.title, c.card, c.scene, { ...c.keys, gain: undefined }]);

type Moment = { clip: number; before: number; after: number };

/// The middle of the clips that look different, spread over them all.
function moments(before: Project, after: Project): Moment[] {
  const then = new Map(after.tracks.flatMap((t) => t.clips.map((c) => [c.id, c])));
  const changed = before.tracks
    .filter((t) => t.kind === "video" && !t.hidden)
    .flatMap((t) => t.clips)
    .filter((c) => then.has(c.id) && looks(then.get(c.id)!) !== looks(c))
    .sort((a, b) => a.start - b.start);
  const some = changed.length <= MOST ? changed : Array.from({ length: MOST }, (_, i) => changed[Math.round((i * (changed.length - 1)) / (MOST - 1))]);
  return some.map((c) => {
    const at = secs(c.start + c.duration / 2);
    return { clip: c.id, before: at, after: sameMoment(before, after, at) };
  });
}

export function BeforeAfter({ changeset, project }: { changeset: Changeset; project: Project }) {
  const { id, on, proposals } = changeset;
  const [after, setAfter] = useState<Project | null>(null);
  useEffect(() => {
    let current = true;
    invoke<{ project: Project }>("changeset_preview", { id, proposal: null })
      .then((p) => current && setAfter(p.project))
      // The card says what no longer fits.
      .catch(() => current && setAfter(null));
    return () => {
      current = false;
    };
  }, [id, proposals, project]);
  const shown = useMemo(() => {
    const tracks = timelines(project).find((t) => t.id === on)?.tracks;
    return after && tracks ? moments({ ...project, tracks }, after) : [];
  }, [project, after, on]);
  if (!shown.length) return null;
  // Drawn again for whatever is changed on either side.
  const key = JSON.stringify([project.tracks, proposals]);
  return (
    <div className="answers">
      {shown.map((m) => (
        <Compared key={m.clip} drawn={key} changeset={id} on={on} {...m} />
      ))}
    </div>
  );
}

function Compared({ drawn, changeset, on, before, after }: { drawn: string; changeset: number; on: number | null } & Moment) {
  const old = useMoment(drawn, on, null, before, 480);
  const next = useMoment(drawn, on, changeset, after, 480);
  return (
    <button
      className="compared"
      aria-label="Before and after"
      title="Before on the left, after on the right. Move across to compare; press to show it in the preview."
      onClick={() => showProposal({ changeset, proposal: null })}
      onPointerMove={(e) => {
        const { left, width } = e.currentTarget.getBoundingClientRect();
        e.currentTarget.style.setProperty("--at", `${((e.clientX - left) / width) * 100}%`);
      }}
      onPointerLeave={(e) => e.currentTarget.style.removeProperty("--at")}
    >
      {next && <img src={next} alt="" draggable={false} />}
      {old && next && <img className="old" src={old} alt="" draggable={false} />}
    </button>
  );
}
