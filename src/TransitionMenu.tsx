import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { NumberField } from "./NumberField";
import { secs, type Clip, type Edit, type Project, type Transition } from "./project";
import { transitionAt } from "./transitions";

const KINDS: [Transition["kind"], string, string][] = [
  ["dissolve", "Dissolve", "One picture fades into the other"],
  ["dip", "Dip", "Fades to a colour, then from it"],
  ["wipe", "Wipe", "An edge crosses the frame, with the new picture behind it"],
  ["push", "Push", "The new picture pushes the old one out"],
];
const DIRECTIONS: [Transition["direction"], string][] = [
  ["left", "Left"],
  ["right", "Right"],
  ["up", "Up"],
  ["down", "Down"],
];
export type ClipEdge = "start" | "end";

/// How the selected clips come on or go off. With several selected it starts
/// from the first.
export function TransitionMenu({
  project,
  clips,
  edge,
  onEdge,
  onEdit,
}: {
  project: Project | undefined;
  clips: Clip[];
  edge: ClipEdge;
  onEdge: (edge: ClipEdge) => void;
  onEdit: (edit: Edit) => void;
}) {
  const clip = clips[0];
  const track = project?.tracks.find((t) => t.clips.some((c) => c.id === clip?.id));
  const now = track && transitionAt(track, clip, edge);
  const set = (change: Partial<Transition> | null) =>
    onEdit({
      kind: "setTransition",
      clips: clips.map((c) => c.id),
      edge,
      transition: change && {
        kind: change.kind ?? now?.kind ?? "dissolve",
        length: change.length ?? (now && secs(now.length)),
        direction: change.direction ?? now?.direction,
        color: change.color ?? now?.color,
      },
    });
  // Sound has no edge to wipe or push.
  const kinds = track?.kind === "audio" ? KINDS.slice(0, 2) : KINDS;
  return (
    <Menu
      label={
        <>
          <Icon name="transition" /> Transition
        </>
      }
      title="How the selected clips come on and go off"
      disabled={!track}
      align="left"
      role="dialog"
    >
      {() =>
        track && (
          <div className="sound-panel picture-panel title-panel">
            <div className="title-row" role="group" aria-label="Where">
              <button aria-pressed={edge === "start"} onClick={() => onEdge("start")}>
                At the start
              </button>
              <button aria-pressed={edge === "end"} onClick={() => onEdge("end")}>
                At the end
              </button>
            </div>
            <hr />
            <div className="title-row" role="group" aria-label="Transition">
              <button aria-pressed={!now} onClick={() => set(null)} title="All at once">
                Cut
              </button>
              {kinds.map(([kind, name, what]) => (
                <button key={kind} aria-pressed={now?.kind === kind} onClick={() => set({ kind })} title={what}>
                  {track.kind === "audio" && kind === "dissolve" ? "Crossfade" : name}
                </button>
              ))}
            </div>
            {now && (
              <>
                <NumberField label="Length" unit="s" digits={2} step={0.1} min={0.01} max={30} value={secs(now.length)} onSet={(length) => set({ length })} />
                {(now.kind === "wipe" || now.kind === "push") && (
                  <div className="title-row" role="group" aria-label="Direction">
                    {DIRECTIONS.map(([direction, name]) => (
                      <button key={direction} aria-pressed={now.direction === direction} onClick={() => set({ direction })}>
                        {name}
                      </button>
                    ))}
                  </div>
                )}
                {now.kind === "dip" && track.kind === "video" && (
                  <div className="title-row" role="group" aria-label="Colour">
                    {[
                      ["#000000", "Black"],
                      ["#ffffff", "White"],
                    ].map(([color, name]) => (
                      <button key={color} aria-pressed={now.color === color} onClick={() => set({ color })}>
                        {name}
                      </button>
                    ))}
                  </div>
                )}
              </>
            )}
            {clips.length > 1 && <p className="faint">For {clips.length} clips</p>}
          </div>
        )
      }
    </Menu>
  );
}
