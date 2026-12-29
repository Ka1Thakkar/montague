// Before the screen is recorded: with which microphone, and what else. macOS
// then asks which screen or window, and once it records, Montague is out of
// the way unless it is what is recorded.

import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Dialog } from "./Dialog";
import { inTurn, levelOf, type Input } from "./VoiceBar";
import { useScreenHide, useScreenSound, useScreenVoice, useVoiceInput } from "./prefs";
import { clock } from "./project";

/// Being asked about, chosen, counted in to (how many seconds are left),
/// recorded, or put on the timeline.
type Stage = "asking" | "choosing" | number | "recording" | "saving";

export function RecordScreen({ onBusy, onClose, onError }: { onBusy: (busy: boolean) => void; onClose: () => void; onError: (e: unknown) => void }) {
  const [stage, setStage] = useState<Stage>("asking");
  const [voice, setVoice] = useScreenVoice();
  const [input, setInput] = useVoiceInput();
  const [sound, setSound] = useScreenSound();
  const [hide, setHide] = useScreenHide();
  const [inputs, setInputs] = useState<Input[]>([]);
  /// Why the microphone can't be used, or the screen recorded.
  const [silent, setSilent] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const level = useRef<HTMLElement>(null);
  const time = useRef<HTMLElement>(null);
  const asking = stage === "asking";

  // Open while it is asked about, to show how loud it is.
  useEffect(() => {
    if (!asking || !voice) return;
    let current = true;
    setSilent(null);
    const look = () => invoke<Input[]>("voice_inputs").then((all) => current && setInputs(all), () => {});
    inTurn(() => invoke("voice_open", { input })).then(look, (e) => {
      if (current) setSilent(String(e));
      look();
    });
    const heard = listen<number>("voice://level", ({ payload }) => {
      if (level.current) level.current.style.transform = `scaleX(${levelOf(payload)})`;
    });
    return () => {
      current = false;
      heard.then((f) => f());
      inTurn(() => invoke("voice_close"));
    };
  }, [asking, voice, input]);

  const latest = useRef({ onBusy, onClose, onError });
  latest.current = { onBusy, onClose, onError };
  useEffect(() => {
    latest.current.onBusy(!asking);
  }, [asking]);
  useEffect(() => {
    const told = [
      listen<number>("screen://count", ({ payload }) => setStage(payload || "recording")),
      listen<{ trouble: string | null }>("screen://done", ({ payload }) => {
        latest.current.onBusy(false);
        latest.current.onClose();
        if (payload.trouble) latest.current.onError(payload.trouble);
      }),
    ];
    return () => told.forEach((t) => t.then((f) => f()));
  }, []);

  useEffect(() => {
    if (stage !== "recording") return;
    const started = performance.now();
    const show = () => time.current && (time.current.textContent = clock(Math.floor((performance.now() - started) / 1000)));
    show();
    const timer = setInterval(show, 250);
    return () => clearInterval(timer);
  }, [stage]);

  const record = async () => {
    setProblem(null);
    setStage("choosing");
    try {
      // The recorder opens the microphone itself.
      await inTurn(() => invoke("voice_close"));
      const recording = await invoke<boolean>("screen_record", { options: { voice, input, sound, hide } });
      if (!recording) setStage("asking");
    } catch (e) {
      setProblem(String(e));
      setStage("asking");
    }
  };
  const stop = () => {
    setStage("saving");
    invoke("screen_stop").catch(onError);
  };
  const close = () => {
    if (asking) onClose();
    else if (stage === "choosing" || typeof stage === "number") invoke("screen_cancel").catch(onError);
  };

  const own = inputs.find((i) => i.default);
  if (!asking) {
    return (
      <Dialog title="Record the screen" onClose={close}>
        <div className="screen-on" role="status">
          {stage === "choosing" ? (
            <p>Choose a screen or a window.</p>
          ) : stage === "recording" ? (
            <b className="voice-time">
              <i /> <span ref={time} />
            </b>
          ) : stage === "saving" ? (
            <p>Saving…</p>
          ) : (
            <b className="screen-count" key={stage}>
              {stage}
            </b>
          )}
        </div>
        <div className="dialog-actions">
          {stage === "recording" ? (
            <button type="button" className="voice-record on" onClick={stop}>
              Stop
            </button>
          ) : (
            <button type="button" onClick={close} disabled={stage === "saving"}>
              Cancel
            </button>
          )}
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Record the screen" onClose={close}>
      <p className="help">It goes at the end of the timeline when you stop.</p>
      <label className="insp-check">
        <input type="checkbox" checked={voice} onChange={(e) => setVoice(e.currentTarget.checked)} /> Record your voice
      </label>
      {voice && (
        <div className="screen-voice">
          <select aria-label="Microphone" value={input ?? ""} onChange={(e) => setInput(e.currentTarget.value || null)}>
            <option value="">{own ? `System default (${own.name})` : "System default"}</option>
            {inputs.map((i) => (
              <option key={i.id} value={i.id}>
                {i.name}
              </option>
            ))}
            {input !== null && !inputs.some((i) => i.id === input) && <option value={input}>Not connected</option>}
          </select>
          <span className="voice-level" title="How loud the microphone is. Aim for about two thirds." aria-hidden>
            <i ref={level} />
          </span>
          {silent && <p className="warn">{silent}</p>}
        </div>
      )}
      <label className="insp-check">
        <input type="checkbox" checked={sound} onChange={(e) => setSound(e.currentTarget.checked)} /> Record what the computer plays
      </label>
      <label className="insp-check" title="Leave this off to record Montague itself">
        <input type="checkbox" checked={hide} onChange={(e) => setHide(e.currentTarget.checked)} /> Hide Montague while recording
      </label>
      <p className="help">Where the pointer goes and clicks is kept beside the recording. What you type isn't. Stop from the menu bar.</p>
      {problem && (
        <p className="warn" role="alert">
          {problem}
        </p>
      )}
      <div className="dialog-actions">
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="primary" onClick={record} disabled={voice && silent !== null}>
          Choose and record
        </button>
      </div>
    </Dialog>
  );
}
