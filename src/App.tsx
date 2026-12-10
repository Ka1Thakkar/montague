import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";

type Loaded = {
  path: string;
  duration: number;
  width: number;
  height: number;
  fps: number;
  codec: string;
  pixelFormat: string;
  audioCodec: string | null;
};
type Position = { time: number; playing: boolean };
type Stats = { fps: number; uploadMs: number; backend: string };
type SeekTiming = {
  target: number;
  ms: number;
  decodedFrames: number;
  exact: boolean;
  cached: boolean;
};

const VIDEO_EXTENSIONS = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "mxf"];

type AudioPrefs = { volume: number; muted: boolean };
const AUDIO_PREFS_KEY = "montague.audio";

function loadAudioPrefs(): AudioPrefs {
  try {
    const saved = JSON.parse(localStorage.getItem(AUDIO_PREFS_KEY) ?? "null");
    if (saved && typeof saved.volume === "number" && typeof saved.muted === "boolean") {
      return { volume: Math.min(1, Math.max(0, saved.volume)), muted: saved.muted };
    }
  } catch {
    // Storage unavailable or corrupt: fall back to defaults.
  }
  return { volume: 1, muted: false };
}

function formatTime(t: number, fps = 30) {
  const total = Math.max(0, t);
  const m = Math.floor(total / 60);
  const s = Math.floor(total % 60);
  const f = Math.floor((total % 1) * fps);
  return `${m}:${String(s).padStart(2, "0")}:${String(f).padStart(2, "0")}`;
}

function App() {
  const holeRef = useRef<HTMLDivElement>(null);
  const [media, setMedia] = useState<Loaded | null>(null);
  const [position, setPosition] = useState<Position>({ time: 0, playing: false });
  const [stats, setStats] = useState<Stats | null>(null);
  const [seek, setSeek] = useState<SeekTiming | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [audio, setAudio] = useState<AudioPrefs>(loadAudioPrefs);

  // The backend only knows one number: mute is volume 0.
  useEffect(() => {
    invoke("preview_set_volume", { volume: audio.muted ? 0 : audio.volume }).catch((e) =>
      setError(String(e)),
    );
    try {
      localStorage.setItem(AUDIO_PREFS_KEY, JSON.stringify(audio));
    } catch {
      // Not remembered across launches; still applied.
    }
  }, [audio]);

  // Unmuting from a volume of 0 would stay silent, so restore full volume.
  const toggleMute = useCallback(
    () => setAudio((a) => (a.volume === 0 ? { volume: 1, muted: false } : { ...a, muted: !a.muted })),
    [],
  );

  // Keep the native preview view glued to the transparent hole in the page.
  useLayoutEffect(() => {
    const hole = holeRef.current;
    if (!hole) return;
    const send = () => {
      const r = hole.getBoundingClientRect();
      invoke("preview_set_rect", {
        x: r.left,
        y: r.top,
        width: r.width,
        height: r.height,
        scale: window.devicePixelRatio,
      }).catch((e) => setError(String(e)));
    };
    const observer = new ResizeObserver(send);
    observer.observe(hole);
    window.addEventListener("resize", send);
    send();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", send);
    };
  }, []);

  useEffect(() => {
    const unlisten = [
      listen<Loaded>("preview://loaded", (e) => {
        setMedia(e.payload);
        setError(null);
      }),
      listen<Position>("preview://position", (e) => setPosition(e.payload)),
      listen<Stats>("preview://stats", (e) => setStats(e.payload)),
      listen<SeekTiming>("preview://seek", (e) => setSeek(e.payload)),
      listen<string>("preview://error", (e) => setError(e.payload)),
      getCurrentWebview().onDragDropEvent((e) => {
        if (e.payload.type === "drop" && e.payload.paths[0]) {
          invoke("preview_open", { path: e.payload.paths[0] });
        }
      }),
    ];
    return () => unlisten.forEach((p) => p.then((f) => f()));
  }, []);

  const openFile = useCallback(async () => {
    const path = await open({
      multiple: false,
      filters: [{ name: "Video", extensions: VIDEO_EXTENSIONS }],
    });
    if (typeof path === "string") await invoke("preview_open", { path });
  }, []);

  const togglePlay = useCallback(() => {
    if (!media) return;
    invoke(position.playing ? "preview_pause" : "preview_play");
  }, [media, position.playing]);

  const seekTo = useCallback(
    (time: number) => {
      if (!media) return;
      const t = Math.min(Math.max(0, time), media.duration);
      setPosition((p) => ({ ...p, time: t }));
      invoke("preview_seek", { time: t });
    },
    [media],
  );

  // Keyboard shortcuts read the latest state through a ref, so the listener is
  // attached once instead of on every position update.
  const latest = useRef({ media, position, togglePlay, seekTo, toggleMute });
  latest.current = { media, position, togglePlay, seekTo, toggleMute };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { media, position, togglePlay, seekTo, toggleMute } = latest.current;
      if (e.code === "KeyM" && !(e.target instanceof HTMLInputElement && e.target.type === "text")) {
        // Holding M would otherwise flip mute on every key repeat.
        if (!e.repeat) toggleMute();
        return;
      }
      if (!media || e.target instanceof HTMLInputElement) return;
      // Step from the exact frame start so repeated presses never skip.
      const frame = 1 / media.fps;
      const current = Math.round(position.time * media.fps) / media.fps;
      if (e.code === "Space") {
        e.preventDefault();
        togglePlay();
      } else if (e.code === "ArrowLeft") {
        seekTo(current - (e.shiftKey ? 1 : frame));
      } else if (e.code === "ArrowRight") {
        seekTo(current + (e.shiftKey ? 1 : frame));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const name = media?.path.split("/").pop();

  return (
    <div className="app">
      <header className="bar">
        <button onClick={openFile}>Open video…</button>
        <span className="title">{name ?? "Montague · preview spike"}</span>
        {media && (
          <span className="meta">
            {media.codec} · {media.width}×{media.height} · {media.fps.toFixed(2)} fps ·{" "}
            {media.pixelFormat} · {media.audioCodec ? `audio ${media.audioCodec}` : "no audio"}
          </span>
        )}
        <span className="spacer" />
        {stats && (
          <span className="meta mono">
            {stats.backend} · {stats.fps} fps drawn · upload {stats.uploadMs.toFixed(2)} ms
          </span>
        )}
        {seek && (
          <span className="meta mono">
            seek {seek.ms.toFixed(0)} ms (
            {seek.cached ? "cached" : `${seek.decodedFrames} decoded`}
            {seek.exact ? "" : ", approx"})
          </span>
        )}
      </header>

      {/* Transparent: the wgpu view below the webview shows through here. */}
      <div className="preview-hole" ref={holeRef}>
        {!media && (
          <div className="empty">
            <p>Drop a video here, or open one.</p>
            <p className="hint">
              Space play/pause · ←/→ step a frame · Shift+←/→ one second · M mute
            </p>
          </div>
        )}
        {error && <div className="error">{error}</div>}
      </div>

      <footer className="bar controls">
        <button onClick={togglePlay} disabled={!media}>
          {position.playing ? "Pause" : "Play"}
        </button>
        <span className="mono time">{formatTime(position.time, media?.fps)}</span>
        <input
          className="scrubber"
          type="range"
          min={0}
          max={media?.duration ?? 0}
          step="any"
          value={position.time}
          disabled={!media}
          onChange={(e) => seekTo(Number(e.currentTarget.value))}
        />
        <span className="mono time">{formatTime(media?.duration ?? 0, media?.fps)}</span>
        <button className="mute" onClick={toggleMute} title="Mute (M)">
          {audio.muted || audio.volume === 0 ? "Unmute" : "Mute"}
        </button>
        <input
          className="volume"
          type="range"
          min={0}
          max={1}
          step={0.01}
          aria-label="Volume"
          value={audio.muted ? 0 : audio.volume}
          onChange={(e) => setAudio({ volume: Number(e.currentTarget.value), muted: false })}
        />
      </footer>
    </div>
  );
}

export default App;
