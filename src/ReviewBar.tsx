// Above the timeline while proposals wait: which ones it's showing, what
// they'd do, and a switch between the timeline now and as they'd leave it.

import { clock, type Changeset } from "./project";
import { Icon } from "./Icon";
import type { Focus, Review } from "./review";

const length = (seconds: number) => (seconds >= 60 ? clock(seconds) : `${seconds.toFixed(1)} s`);

export function ReviewBar({
  review,
  proposed,
  onProposed,
  onShow,
  onHide,
}: {
  review: Review;
  /// Whether the timeline shows how it would be, rather than how it is.
  proposed: boolean;
  onProposed: (on: boolean) => void;
  onShow: (focus: Focus) => void;
  onHide: () => void;
}) {
  const { changeset, focus, removed, added, rearranged, adjusted, lengths, withEarlier } = review;
  const all = changeset.proposals;
  const index = all.findIndex((p) => p.id === focus.proposal);
  // All of them together, then each that still fits.
  const stops = [null, ...all.filter((p) => !p.conflict).map((p) => p.id)];
  const step = (by: number) =>
    onShow({ changeset: changeset.id, proposal: stops[(stops.indexOf(focus.proposal) + by + stops.length) % stops.length] });
  const [before, after] = lengths;
  const parts = [
    removed.length && `${removed.length} ${removed.length === 1 ? "part" : "parts"} removed`,
    added.length && `${added.length} added`,
    rearranged && "clips rearranged",
    adjusted && `${adjusted} ${adjusted === 1 ? "clip" : "clips"} adjusted`,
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
      <div className="seg cut" role="radiogroup" aria-label="Timeline shown">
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

/// In its place while a short that was proposed is shown: there is no timeline
/// as it is to compare with, only whether to keep it.
export function NewShortBar({ changeset, onKeep, onReject, onHide }: { changeset: Changeset; onKeep: () => void; onReject: () => void; onHide: () => void }) {
  const { name, length: seconds, thumbnail } = changeset.makes!;
  return (
    <div className="review-bar">
      <span className="dot wait" aria-hidden />
      <span className="review-what">
        <b>{name}</b>
        <span className="dim"> proposed {thumbnail ? "thumbnail" : `short · ${length(seconds)}`}</span>
      </span>
      <span className="spacer" />
      <button onClick={onReject} title="Drop it; the full video stays as it is">
        Reject
      </button>
      <button className="primary" onClick={onKeep} title="Add it to the project, as one undo step">
        Keep
      </button>
      <button className="ghost icon" onClick={onHide} aria-label="Back to the timeline" title="Back to the timeline; it stays in the tabs and the agent panel">
        <Icon name="close" />
      </button>
    </div>
  );
}
