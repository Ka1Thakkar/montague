// Above the timeline while proposals wait: which ones it's showing, what
// they'd do, and a switch between the timeline now and as they'd leave it.

import { duration, type Project } from "./project";
import { Icon } from "./Icon";
import type { Focus, Review } from "./review";

const length = (seconds: number) => (seconds >= 60 ? `${Math.floor(seconds / 60)}:${String(Math.round(seconds % 60)).padStart(2, "0")}` : `${seconds.toFixed(1)} s`);

export function ReviewBar({
  project,
  review,
  proposed,
  onProposed,
  onShow,
  onHide,
}: {
  project: Project;
  review: Review;
  /// Whether the timeline shows how it would be, rather than how it is.
  proposed: boolean;
  onProposed: (on: boolean) => void;
  onShow: (focus: Focus) => void;
  onHide: () => void;
}) {
  const { changeset, focus, removed, added, rearranged, withEarlier } = review;
  const all = changeset.proposals;
  const index = all.findIndex((p) => p.id === focus.proposal);
  // One before the first is all of them together.
  const step = (by: number) => {
    const next = ((index + 1 + by + all.length + 1) % (all.length + 1)) - 1;
    onShow({ changeset: changeset.id, proposal: next < 0 ? null : all[next].id });
  };
  const [before, after] = [duration(project), duration(review.after)];
  const parts = [
    removed.length && `${removed.length} ${removed.length === 1 ? "part" : "parts"} removed`,
    added.length && `${added.length} added`,
    rearranged && "clips rearranged",
  ].filter(Boolean);
  return (
    <div className="review-bar">
      <span className="dot wait" aria-hidden />
      {all.length > 1 && (
        <span className="review-step">
          <button className="ghost icon" onClick={() => step(-1)} aria-label="Previous suggestion">
            <Icon name="back" />
          </button>
          <button className="ghost icon" onClick={() => step(1)} aria-label="Next suggestion">
            <Icon name="forward" />
          </button>
        </span>
      )}
      <span className="review-what">
        <b>{index < 0 ? changeset.title : all[index].label}</b>
        <span className="dim">
          {" "}
          {all.length > 1 && (index < 0 ? `all ${all.length} suggestions · ` : `${index + 1} of ${all.length} · `)}
          {parts.length ? parts.join(", ") : "nothing changes on the timeline"}
          {Math.abs(after - before) > 0.01 && ` · ${length(before)} → ${length(after)}`}
          {withEarlier && " · shown with the ones it builds on"}
        </span>
      </span>
      <span className="spacer" />
      <div className="seg" role="radiogroup" aria-label="Timeline shown">
        <button role="radio" aria-checked={!proposed} onClick={() => onProposed(false)} title="The timeline as it is, with what would go marked">
          Current
        </button>
        <button role="radio" aria-checked={proposed} onClick={() => onProposed(true)} title="The timeline as it would be, with what's new marked">
          Proposed
        </button>
      </div>
      <button className="ghost icon" onClick={onHide} aria-label="Hide suggestions" title="Hide on the timeline; they stay in the agent panel">
        <Icon name="close" />
      </button>
    </div>
  );
}
