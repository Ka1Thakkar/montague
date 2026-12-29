// Above the timeline while a voice-over is made: the microphone, how loud it
// is, and Record. The timeline plays as it records, and what was said goes on
// an audio track where it was said.

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icon } from "./Icon";
import { onTime, position, usePlayback } from "./playback";
import { useVoiceInput, useVoiceMute } from "./prefs";
import { clock } from "./project";
import { useShared } from "./shared";

/// Asks the bar to record, or to stop.
export const VOICE = "voice://record";

/// A recording being made or counted in to, which nothing else may disturb.
/// `from` is where on the timeline it starts, seconds; `count` is how many
/// seconds are left before it does.
export type Voicing = { from: number; count: number; mute: boolean; window: string };
export const useVoicing = () => useShared<Voicing | null>("voice.recording", null);

export type Input = { id: string; name: string; default: boolean };
type Take = { clip: number; at: number };

const COUNT = 3;
/// The bottom of the level's scale, dB below full scale.
const FLOOR = -60;
/// How far along the scale a peak is, 0 to 1.
export const levelOf = (peak: number) => 1 - (peak > 0 ? Math.max(FLOOR, 20 * Math.log10(peak)) : FLOOR) / FLOOR;
/// Not a sound for this long, ms: it isn't a quiet room, it isn't on.
const DEAD = 2500;

// Opening and closing the microphone, one after the other in the order they
// were asked for, so it's never left open.
let turn: Promise<unknown> = Promise.resolve();
export const inTurn = (ask: () => Promise<unknown>) => (turn = turn.then(ask, ask));

export function VoiceBar({
  fps,
  end,
  has,
  onReady,
  onSeek,
  onTake,
  onClose,
  onError,
}: {
  fps: number;
  /// Where the timeline ends, seconds.
  end: number;
  /// Whether a clip is still on the timeline.
  has: (clip: number) => boolean;
  /// Brings back the timeline as it is; false if it was away.
  onReady: () => boolean;
  onSeek: (time: number) => void;
  /// A recording has become this clip.
  onTake: (clip: number) => void;
  onClose: () => void;
  onError: (e: unknown) => void;
}) {
  const [inputs, setInputs] = useState<Input[]>([]);
  const [input, setInput] = useVoiceInput();
  const [mute, setMute] = useVoiceMute();
  const [voicing, setVoicing] = useVoicing();
  /// The microphone is open; or why not.
  const [ready, setReady] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [dead, setDead] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [take, setTake] = useState<Take | null>(null);
  const [saving, setSaving] = useState(false);
  /// The last recording was taken away to record this one in its place.
  const again = useRef(false);
  const level = useRef<HTMLElement>(null);
  const time = useRef<HTMLSpanElement>(null);
  const playing = usePlayback((p) => p.playing);
  const recording = voicing?.count === 0;

  const look = useCallback(() => {
    invoke<Input[]>("voice_inputs").then(setInputs, () => setInputs([]));
  }, []);

  useEffect(() => {
    let current = true;
    setReady(false);
    setProblem(null);
    inTurn(() => invoke("voice_open", { input })).then(
      () => {
        if (!current) return;
        setReady(true);
        // They only have names once Montague may listen.
        look();
      },
      (e) => {
        if (!current) return;
        setProblem(String(e));
        look();
      },
    );
    return () => {
      current = false;
      inTurn(() => invoke("voice_close"));
    };
  }, [input, attempt, look]);

  const stop = useCallback(
    async (keep: boolean) => {
      const { voicing, saving } = latest.current;
      if (!voicing || saving) return;
      if (voicing.count > 0) {
        setVoicing(null);
        // Never started, so what it was to replace comes back.
        if (again.current) invoke("project_undo").catch(onError);
        return;
      }
      setSaving(true);
      try {
        const clip = await invoke<number | null>("voice_stop", { keep });
        if (clip !== null) {
          setTake({ clip, at: voicing.from });
          onTake(clip);
        }
      } catch (e) {
        onError(e);
      }
      setSaving(false);
      setVoicing(null);
    },
    [setVoicing, onTake, onError],
  );

  const record = async (at: number, instead?: number) => {
    if (voicing || saving || !ready || !onReady()) return;
    if (position().playing) await invoke("preview_pause").catch(onError);
    again.current = instead !== undefined;
    if (instead !== undefined) {
      try {
        await invoke("project_edit", { edit: { kind: "delete", clips: [instead], ripple: false } });
      } catch (e) {
        return onError(e);
      }
    }
    setTake(null);
    const from = Math.round(at * fps) / fps;
    onSeek(from);
    setVoicing({ from, count: COUNT, mute, window: getCurrentWindow().label });
  };

  const latest = useRef({ voicing, saving, stop, record });
  latest.current = { voicing, saving, stop, record };

  // Counts in, then starts.
  useEffect(() => {
    if (!voicing || voicing.count === 0) return;
    const timer = setTimeout(() => {
      if (voicing.count > 1) return setVoicing({ ...voicing, count: voicing.count - 1 });
      setVoicing({ ...voicing, count: 0 });
      invoke("voice_start", { at: voicing.from }).catch((e) => {
        setVoicing(null);
        if (again.current) invoke("project_undo").catch(onError);
        onError(e);
      });
    }, 1000);
    return () => clearTimeout(timer);
  }, [voicing, setVoicing, onError]);

  // Paused from elsewhere, such as the preview's own window. At the end of
  // the timeline there is still something to say.
  const played = useRef(false);
  useEffect(() => {
    if (!recording) played.current = false;
    else if (playing) played.current = true;
    else if (played.current && position().time < end - 2 / fps) stop(true);
  }, [recording, playing, end, fps, stop]);

  useEffect(() => {
    if (!recording) return;
    const started = performance.now();
    const show = () => time.current && (time.current.textContent = clock(Math.floor((performance.now() - started) / 1000)));
    show();
    const timer = setInterval(show, 200);
    return () => clearInterval(timer);
  }, [recording]);

  // While it counts in and records, the keys are for stopping it.
  const busy = voicing !== null;
  useEffect(() => {
    if (!busy) return;
    const key = (e: KeyboardEvent) => {
      e.stopPropagation();
      if (!["Space", "Enter", "NumpadEnter", "Escape"].includes(e.code)) return;
      e.preventDefault();
      if (!e.repeat) latest.current.stop(true);
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [busy]);

  useEffect(() => {
    let sound = performance.now();
    const heard = [
      listen<number>("voice://level", ({ payload: peak }) => {
        const now = performance.now();
        if (peak > 0) sound = now;
        setDead(now - sound > DEAD);
        if (!level.current) return;
        level.current.style.transform = `scaleX(${levelOf(peak)})`;
        level.current.classList.toggle("loud", peak >= 0.99);
      }),
      listen<string>("voice://lost", ({ payload }) => {
        // What there is of it is kept.
        latest.current.stop(true);
        setReady(false);
        setProblem(payload);
      }),
      listen(VOICE, () => {
        const { voicing, stop, record } = latest.current;
        if (voicing) stop(true);
        else record(position().time);
      }),
    ];
    return () => {
      heard.forEach((h) => h.then((f) => f()));
      // Taken off the page: what was being recorded is kept.
      const { voicing } = latest.current;
      if (!voicing) return;
      if (voicing.count === 0) invoke("voice_stop", { keep: true }).catch(() => {});
      setVoicing(null);
    };
  }, [setVoicing]);

  const own = inputs.find((i) => i.default);
  const known = input === null || inputs.some((i) => i.id === input);
  return (
    <div className={`review-bar voice-bar${busy ? " busy" : ""}`} role="group" aria-label="Voice-over">
      <Icon name="speech" />
      <select aria-label="Microphone" value={input ?? ""} disabled={busy} onPointerDown={look} onChange={(e) => setInput(e.currentTarget.value || null)}>
        <option value="">{own ? `System default (${own.name})` : "System default"}</option>
        {inputs.map((i) => (
          <option key={i.id} value={i.id}>
            {i.name}
          </option>
        ))}
        {!known && <option value={input!}>Not connected</option>}
      </select>
      <span className="voice-level" title="How loud the microphone is. Aim for about two thirds." aria-hidden>
        <i ref={level} />
      </span>
      <label className="insp-check" title="Without headphones the microphone would pick the timeline's sound up">
        <input type="checkbox" checked={mute} disabled={busy} onChange={(e) => setMute(e.currentTarget.checked)} /> Mute the timeline while recording
      </label>
      <span className="review-what" role="status">
        {problem ? (
          <span className="warn">{problem}</span>
        ) : saving ? (
          <span className="dim">Saving…</span>
        ) : recording ? (
          <b className="voice-time">
            <i /> <span ref={time} />
          </b>
        ) : busy ? (
          <b>Recording in {voicing.count}</b>
        ) : ready && dead ? (
          <span className="warn" title="Check that it isn't muted, and on a Mac that Montague may use it: System Settings › Privacy & Security › Microphone">
            Nothing is coming from this microphone
          </span>
        ) : null}
      </span>
      <span className="spacer" />
      {problem && !busy && <button onClick={() => setAttempt((n) => n + 1)}>Try again</button>}
      {!busy && take && has(take.clip) && (
        <button onClick={() => record(take.at, take.clip)} disabled={!ready} title="Take the last one off the timeline and record it again from the same place. Its file stays in the project.">
          Record again
        </button>
      )}
      {busy ? (
        <button className="voice-record on" onClick={() => stop(true)} disabled={saving} title={recording ? "Stop and put it on the timeline (Space)" : "Don't record (Space)"}>
          {recording ? "Stop" : "Cancel"}
        </button>
      ) : (
        <button className="voice-record" onClick={() => record(position().time)} disabled={!ready || saving} title="Record from the playhead while the timeline plays (⇧⌘R)">
          <i /> Record
        </button>
      )}
      <button className="ghost icon" onClick={onClose} disabled={busy} aria-label="Close" title="Close, and turn the microphone off">
        <Icon name="close" />
      </button>
    </div>
  );
}

/// What has been recorded so far, over the timeline.
export function Recorded({ from, pps, left }: { from: number; pps: number; left: number }) {
  const span = useRef<HTMLDivElement>(null);
  useEffect(
    () =>
      onTime((time) => {
        if (span.current) span.current.style.width = `${Math.max(0, time - from) * pps}px`;
      }),
    [from, pps],
  );
  return <div className="tl-recorded" ref={span} style={{ left: left + from * pps }} />;
}
