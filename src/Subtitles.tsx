// The subtitles, line by line: what is said, to put right.

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { position, usePlayback } from "./playback";
import { FLICKS_PER_SECOND, secs, type Clip, type Edit, type Project } from "./project";
import type { Speech } from "./Speech";
import { useLive } from "./TitleLook";

/// How the lines and the cut compare (see `Status` in subtitles.rs).
type Status = { changed: number; added: number; waiting: number[] };

/// Asked again whenever the project or what is transcribed changes.
function useStatus(project: Project, transcribed: number, onError: (e: unknown) => void) {
  const [status, setStatus] = useState<Status | null>(null);
  useEffect(() => {
    let current = true;
    // Typing changes the project with every letter.
    const timer = setTimeout(() => {
      invoke<Status>("subtitles_status")
        .then((s) => current && setStatus(s))
        .catch((e) => current && onError(e));
    }, 200);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [project, transcribed, onError]);
  return status;
}

const lines = (n: number) => `${n} line${n === 1 ? "" : "s"}`;
const words = (text: string) => text.split(/\s+/).filter(Boolean).length;
/// "1:04.5"; the lines are too short for whole seconds.
const moment = (t: number) => {
  const tenths = Math.round(t * 10);
  return `${Math.floor(tenths / 600)}:${String(Math.floor(tenths / 10) % 60).padStart(2, "0")}.${tenths % 10}`;
};
const covers = (clip: Clip, time: number) => {
  const at = Math.round(time * FLICKS_PER_SECOND);
  return at >= clip.start && at < clip.start + clip.duration;
};

export function Subtitles({
  project,
  selection,
  speech,
  onSelect,
  onSeek,
  onEdit,
  onUpdate,
  onSpeech,
  onError,
}: {
  project: Project;
  selection: Set<number>;
  speech: Speech;
  onSelect: (selection: Set<number>) => void;
  onSeek: (time: number) => void;
  onEdit: (edit: Edit) => void;
  /// Makes them, or brings them up to date with the cut.
  onUpdate: () => Promise<void>;
  /// Opens the settings for speech.
  onSpeech: () => void;
  onError: (e: unknown) => void;
}) {
  const track = project.tracks.find((t) => t.subtitles);
  const clips = track?.clips ?? [];
  const locked = track?.locked ?? false;
  const transcribed = Object.values(speech.statuses).filter((s) => s.state === "ready").length;
  const status = useStatus(project, transcribed, onError);
  const [updating, setUpdating] = useState(false);
  const update = () => {
    setUpdating(true);
    onUpdate().finally(() => setUpdating(false));
  };

  const under = usePlayback((p) => clips.find((c) => covers(c, p.time))?.id ?? null);
  const selected = clips.filter((c) => selection.has(c.id));
  // With none selected, the buttons are for the one on screen.
  const chosen = selected.length ? selected : clips.filter((c) => c.id === under);
  const first = chosen[0];
  const next = first && clips[clips.indexOf(first) + 1];

  /// Where the cursor was last, as words before it.
  const cursor = useRef<{ clip: number; words: number } | null>(null);
  const split = () => {
    const all = words(first.title!.text);
    const before = cursor.current?.clip === first.id ? cursor.current.words : 0;
    const keep = before > 0 && before < all ? before : Math.ceil(all / 2);
    invoke("subtitle_split", { clip: first.id, words: keep }).catch(onError);
  };

  // What plays, or was picked on the timeline, comes into view, but not
  // while a line is being written.
  const list = useRef<HTMLDivElement>(null);
  const picked = selected[0]?.id ?? null;
  const show = (id: number | null) => {
    if (id === null || list.current?.contains(document.activeElement)) return;
    list.current?.querySelector(`[data-line="${id}"]`)?.scrollIntoView({ block: "nearest" });
  };
  useEffect(() => show(under), [under]);
  useEffect(() => show(picked), [picked]);

  const now = useRef({ onSelect, onSeek, onEdit });
  now.current = { onSelect, onSeek, onEdit };
  const act = useMemo<Act>(
    () => ({
      enter: (clip) => {
        now.current.onSelect(new Set([clip.id]));
        if (!covers(clip, position().time)) now.current.onSeek(secs(clip.start));
      },
      write: (clip, text) => now.current.onEdit({ kind: "setTitle", clips: [clip.id], change: { text } }),
      cursor: (clip, before) => (cursor.current = { clip: clip.id, words: before }),
    }),
    [],
  );

  // The media still without a transcript, and why.
  const waiting = (status?.waiting ?? []).map((id) => speech.statuses[project.media[String(id)]?.path ?? ""]?.state);
  const working = waiting.filter((s) => s === "queued" || s === "working").length;
  const needsModel = waiting.includes("needsModel");
  const wait = needsModel ? (
    <div className="sub-note">
      <span>Some speech isn't transcribed: that needs a speech model.</span>
      <button onClick={onSpeech}>Choose one…</button>
    </div>
  ) : (
    working > 0 && (
      <div className="sub-note dim">
        <span>Still transcribing {working === 1 ? "1 file" : `${working} files`}…</span>
      </div>
    )
  );

  if (!clips.length) {
    // Lines that were all deleted come back when they are made again.
    const ready = status !== null && (status.added > 0 || track !== undefined);
    return (
      <>
        {wait}
        <div className="sub-empty">
          <p>Subtitles come from what is said in your clips. You can put any word right, and bring them up to date when the cut changes.</p>
          <button className="primary" onClick={update} disabled={!ready || updating || locked}>
            Make Subtitles
          </button>
          {status && !ready && !working && !needsModel && <p className="faint">Nothing is said on the timeline yet.</p>}
        </div>
      </>
    );
  }
  return (
    <>
      {status && (status.changed > 0 || status.added > 0) && (
        <div className="sub-note">
          <span>{status.changed ? `The cut changed under ${lines(status.changed)}.` : `Some speech has no subtitles: ${lines(status.added)} to add.`}</span>
          <button onClick={update} disabled={updating || locked} title="Bring them up to date with the cut. Words you put right stay.">
            Update
          </button>
        </div>
      )}
      {wait}
      <div className="sub-list" ref={list}>
        {clips.map((clip) => (
          <Line key={clip.id} clip={clip} on={selection.has(clip.id)} playing={clip.id === under} locked={locked} act={act} />
        ))}
      </div>
      <div className="bin-actions">
        <button onClick={split} disabled={locked || !first || words(first.title!.text) < 2} title="Split this line in two where the cursor is, or in the middle">
          Split
        </button>
        <button
          onClick={() => onEdit({ kind: "joinSubtitles", clips: chosen.length > 1 ? chosen.map((c) => c.id) : [first.id, next.id] })}
          disabled={locked || !first || (chosen.length < 2 && !next)}
          title={chosen.length > 1 ? "Make the selected lines one" : "Make this line and the one after it one"}
        >
          {chosen.length > 1 ? "Join" : "Join next"}
        </button>
        <span className="spacer" />
        <button className="ghost" onClick={() => onEdit({ kind: "delete", clips: chosen.map((c) => c.id), ripple: false })} disabled={locked || !first} title="Delete it. Updating won't bring it back.">
          Delete
        </button>
      </div>
    </>
  );
}

type Act = {
  enter: (clip: Clip) => void;
  write: (clip: Clip, text: string) => void;
  cursor: (clip: Clip, words: number) => void;
};

const Line = memo(function Line({ clip, on, playing, locked, act }: { clip: Clip; on: boolean; playing: boolean; locked: boolean; act: Act }) {
  const [text, write] = useLive(clip.title!.text, (text) => act.write(clip, text));
  const start = moment(secs(clip.start));
  return (
    <label className={`sub-line${on ? " on" : ""}${playing ? " playing" : ""}`} data-line={clip.id}>
      <time>{start}</time>
      {/* A copy of the words behind makes the field as tall as they are. */}
      <span className="sub-text" data-text={`${text} `}>
        <textarea
          rows={1}
          maxLength={2000}
          aria-label={`Line at ${start}`}
          value={text}
          readOnly={locked}
          onFocus={() => act.enter(clip)}
          onChange={(e) => write(e.currentTarget.value)}
          onSelect={(e) => act.cursor(clip, words(e.currentTarget.value.slice(0, e.currentTarget.selectionStart)))}
          onKeyDown={(e) => e.key === "Escape" && e.currentTarget.blur()}
        />
      </span>
    </label>
  );
});
