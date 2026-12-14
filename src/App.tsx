import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { duration as projectDuration, fps as rateFps, projectName, Snapshot, type Edit } from "./project";
import { Timeline } from "./Timeline";
import "./App.css";

type Position = { time: number; playing: boolean };
type Exported = { path: string; frames: number; width: number; height: number; encoder: string };
type Stats = { fps: number; uploadMs: number; backend: string };
type SeekTiming = {
  target: number;
  ms: number;
  decodedFrames: number;
  exact: boolean;
  cached: boolean;
};
const MEDIA_EXTENSIONS = [
  "mp4", "mov", "m4v", "mkv", "webm", "avi", "mxf",
  "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff",
];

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

function formatTime(t: number, fps: number) {
  const total = Math.max(0, t);
  const m = Math.floor(total / 60);
  const s = Math.floor(total % 60);
  const f = Math.floor((total % 1) * fps + 1e-6);
  return `${m}:${String(s).padStart(2, "0")}:${String(f).padStart(2, "0")}`;
}

function App() {
  const holeRef = useRef<HTMLDivElement>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [selection, setSelection] = useState<Set<number>>(new Set());
  const [position, setPosition] = useState<Position>({ time: 0, playing: false });
  const [stats, setStats] = useState<Stats | null>(null);
  const [seek, setSeek] = useState<SeekTiming | null>(null);
  const [error, setError] = useState<string | null>(null);
  /// Fraction done of the export running in the background, if any.
  const [exporting, setExporting] = useState<number | null>(null);
  const [exported, setExported] = useState<Exported | null>(null);
  const [audio, setAudio] = useState<AudioPrefs>(loadAudioPrefs);

  const project = snapshot?.project;
  const fps = project ? rateFps(project.settings.rate) : 30;
  const duration = project ? projectDuration(project) : 0;
  const hasClips = duration > 0;
  const name = projectName(snapshot?.path ?? null);

  const fail = useCallback((e: unknown) => setError(String(e)), []);
  useEffect(() => {
    if (!error) return;
    const timer = setTimeout(() => setError(null), 6000);
    return () => clearTimeout(timer);
  }, [error]);

  // Snapshots can arrive out of order (the first fetch races the change
  // events): keep only the newest. A different project starts with nothing
  // selected, even if its clip ids happen to match the old one's.
  const applySnapshot = useCallback((next: Snapshot) => {
    setSnapshot((current) => {
      if (current && next.seq < current.seq) return current;
      if (!current || current.session !== next.session) setSelection(new Set());
      return next;
    });
  }, []);

  // Drop selected clips that an edit (or undo) removed.
  useEffect(() => {
    if (!project) return;
    const ids = new Set(project.tracks.flatMap((t) => t.clips.map((c) => c.id)));
    setSelection((s) => {
      const kept = new Set([...s].filter((id) => ids.has(id)));
      return kept.size === s.size ? s : kept;
    });
  }, [project]);

  useEffect(() => {
    getCurrentWindow()
      .setTitle(`${name}${snapshot?.dirty ? " (edited)" : ""} — Montague`)
      .catch(() => {});
  }, [name, snapshot?.dirty]);

  // The backend only knows one number: mute is volume 0.
  useEffect(() => {
    invoke("preview_set_volume", { volume: audio.muted ? 0 : audio.volume }).catch(fail);
    try {
      localStorage.setItem(AUDIO_PREFS_KEY, JSON.stringify(audio));
    } catch {
      // Not remembered across launches; still applied.
    }
  }, [audio, fail]);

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
      }).catch(fail);
    };
    const observer = new ResizeObserver(send);
    observer.observe(hole);
    window.addEventListener("resize", send);
    send();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", send);
    };
  }, [fail]);

  /// Asks before throwing away unsaved changes.
  const confirmDiscard = useCallback(async () => {
    if (!latest.current.snapshot?.dirty) return true;
    return ask("Your changes to this project haven't been saved. Discard them?", {
      title: "Unsaved changes",
      kind: "warning",
      okLabel: "Discard",
      cancelLabel: "Cancel",
    });
  }, []);

  const newProject = useCallback(async () => {
    if (await confirmDiscard()) await invoke("project_new").catch(fail);
  }, [confirmDiscard, fail]);

  const openProjectAt = useCallback(
    async (path: string) => {
      if (await confirmDiscard()) await invoke("project_open", { path }).catch(fail);
    },
    [confirmDiscard, fail],
  );

  const openProject = useCallback(async () => {
    const path = await open({ directory: true, title: "Open a .montague project folder" });
    if (typeof path === "string") await openProjectAt(path);
  }, [openProjectAt]);

  const saveAs = useCallback(async () => {
    const path = await save({ title: "Save Project", defaultPath: `${latest.current.name}.montague` });
    if (path) await invoke("project_save", { path }).catch(fail);
  }, [fail]);

  const saveProject = useCallback(async () => {
    if (latest.current.snapshot?.path) await invoke("project_save", { path: null }).catch(fail);
    else await saveAs();
  }, [saveAs, fail]);

  const importPaths = useCallback(
    (paths: string[]) => invoke("project_import", { paths }).catch(fail),
    [fail],
  );

  const importMedia = useCallback(async () => {
    const paths = await open({
      multiple: true,
      title: "Import Media",
      filters: [{ name: "Video and audio", extensions: MEDIA_EXTENSIONS }],
    });
    if (paths && paths.length) await importPaths(paths);
  }, [importPaths]);

  const exportVideo = useCallback(async () => {
    if (!latest.current.hasClips || latest.current.exporting !== null) return;
    const path = await save({
      title: "Export",
      defaultPath: `${latest.current.name}.mp4`,
      filters: [{ name: "MP4 video", extensions: ["mp4"] }],
    });
    if (!path) return;
    setExported(null);
    setExporting(0);
    await invoke("project_export", { path: path.endsWith(".mp4") ? path : `${path}.mp4` }).catch((e) => {
      setExporting(null);
      fail(e);
    });
  }, [fail]);

  const edit = useCallback((edit: Edit) => invoke("project_edit", { edit }).catch(fail), [fail]);
  const selected = () => [...latest.current.selection];
  const split = () => edit({ kind: "split", at: latest.current.position.time, clips: selected() });
  const remove = (ripple: boolean) => {
    if (latest.current.selection.size) edit({ kind: "delete", clips: selected(), ripple });
  };
  const detachSound = () => edit({ kind: "detachSound", clips: selected() });
  const undo = () => invoke("project_undo").catch(fail);
  const redo = () => invoke("project_redo").catch(fail);

  const togglePlay = useCallback(() => {
    if (!latest.current.hasClips) return;
    invoke(latest.current.position.playing ? "preview_pause" : "preview_play").catch(fail);
  }, [fail]);

  const seekTo = useCallback(
    (time: number) => {
      const t = Math.min(Math.max(0, time), latest.current.duration);
      setPosition((p) => ({ ...p, time: t }));
      invoke("preview_seek", { time: t }).catch(fail);
    },
    [fail],
  );

  // Handlers read the latest state through a ref, so listeners are attached
  // once instead of on every position update.
  const actions: Record<string, () => unknown> = {
    new: newProject,
    open: openProject,
    save: saveProject,
    save_as: saveAs,
    import: importMedia,
    export: exportVideo,
    undo,
    redo,
    split,
    delete: () => remove(false),
    ripple_delete: () => remove(true),
    detach_sound: detachSound,
  };
  const latest = useRef({ snapshot, selection, position, duration, hasClips, fps, name, actions, togglePlay, seekTo, toggleMute, openProjectAt, importPaths, exporting });
  latest.current = { snapshot, selection, position, duration, hasClips, fps, name, actions, togglePlay, seekTo, toggleMute, openProjectAt, importPaths, exporting };

  useEffect(() => {
    const changes = listen<Snapshot>("project://changed", (e) => applySnapshot(e.payload));
    // Fetch once listening, so no change falls between the two.
    changes.then(() => invoke<Snapshot>("project_snapshot")).then(applySnapshot).catch(fail);
    const unlisten = [
      changes,
      listen<Position>("preview://position", (e) => setPosition(e.payload)),
      listen<Stats>("preview://stats", (e) => setStats(e.payload)),
      listen<SeekTiming>("preview://seek", (e) => setSeek(e.payload)),
      listen<string>("preview://error", (e) => setError(e.payload)),
      listen<string>("menu", (e) => latest.current.actions[e.payload]?.()),
      listen<{ fraction: number }>("export://progress", (e) => setExporting(e.payload.fraction)),
      listen<Exported>("export://done", (e) => {
        setExporting(null);
        setExported(e.payload);
      }),
      listen("export://cancelled", () => setExporting(null)),
      listen<string>("export://failed", (e) => {
        setExporting(null);
        setError(e.payload);
      }),
      getCurrentWebview().onDragDropEvent((e) => {
        if (e.payload.type !== "drop") return;
        const paths = e.payload.paths;
        const project = paths.find((p) => /\.montague\/?$/.test(p));
        if (project) latest.current.openProjectAt(project);
        else if (paths.length) latest.current.importPaths(paths);
      }),
      getCurrentWindow().onCloseRequested(async (e) => {
        if (latest.current.snapshot?.dirty) {
          const discard = await ask("Your changes to this project haven't been saved. Quit anyway?", {
            title: "Unsaved changes",
            kind: "warning",
            okLabel: "Quit",
            cancelLabel: "Cancel",
          });
          if (!discard) e.preventDefault();
        }
      }),
    ];
    return () => unlisten.forEach((p) => p.then((f) => f()));
  }, [fail, applySnapshot]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { position, togglePlay, seekTo, toggleMute, actions, fps, duration } = latest.current;
      if (e.target instanceof HTMLInputElement && e.target.type === "text") return;
      // Modified keys belong to the menu.
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.code === "KeyM") {
        // Holding M would otherwise flip mute on every key repeat.
        if (!e.repeat) toggleMute();
        return;
      }
      // Step from the exact frame start so repeated presses never skip.
      const frame = 1 / fps;
      const current = Math.round(position.time * fps) / fps;
      switch (e.code) {
        case "Space":
          e.preventDefault();
          togglePlay();
          break;
        case "ArrowLeft":
          e.preventDefault();
          seekTo(current - (e.shiftKey ? 1 : frame));
          break;
        case "ArrowRight":
          e.preventDefault();
          seekTo(current + (e.shiftKey ? 1 : frame));
          break;
        case "Home":
          seekTo(0);
          break;
        case "End":
          seekTo(duration);
          break;
        case "KeyS":
          if (!e.repeat && !e.shiftKey) actions.split();
          break;
        case "Backspace":
        case "Delete":
          e.preventDefault();
          if (!e.repeat) (e.shiftKey ? actions.ripple_delete : actions.delete)();
          break;
        case "Escape":
          setSelection(new Set());
          break;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const selectedVideoWithSound = useMemo(() => {
    if (!project) return false;
    return project.tracks.some(
      (t) =>
        t.kind === "video" &&
        t.clips.some((c) => selection.has(c.id) && c.sound && project.media[String(c.media)]?.hasAudio),
    );
  }, [project, selection]);

  return (
    <div className="app">
      <header className="bar">
        <button onClick={newProject} title="New Project (⌘N)">New</button>
        <button onClick={openProject} title="Open Project (⌘O)">Open…</button>
        <button onClick={saveProject} title="Save (⌘S)">Save</button>
        <button onClick={importMedia} title="Import Media (⌘I)">Import…</button>
        <span className="title">
          {name}
          {snapshot?.dirty && <span className="dirty" title="Unsaved changes"> •</span>}
        </span>
        {project && hasClips && (
          <span className="meta">
            {project.settings.width}×{project.settings.height} · {Number(fps.toFixed(3))} fps
          </span>
        )}
        <span className="spacer" />
        {exporting !== null && (
          <span className="exporting">
            <span className="meta">Exporting {Math.floor(exporting * 100)}%</span>
            <progress max={1} value={exporting} />
            <button onClick={() => invoke("export_cancel").catch(fail)}>Cancel</button>
          </span>
        )}
        {stats && (
          <span className="meta mono">
            {stats.backend} · {stats.fps} fps drawn · upload {stats.uploadMs.toFixed(2)} ms
          </span>
        )}
        {seek && (
          <span className="meta mono">
            seek {seek.ms.toFixed(0)} ms ({seek.cached ? "cached" : `${seek.decodedFrames} decoded`}
            {seek.exact ? "" : ", approx"})
          </span>
        )}
      </header>

      {/* Transparent: the wgpu view below the webview shows through here. */}
      <div className="preview-hole" ref={holeRef}>
        {snapshot && !hasClips && (
          <div className="empty">
            <p>Drop video or audio here, or import it.</p>
            <p className="hint">
              Space play/pause · ←/→ frame · Shift+←/→ second · S split · ⌫ delete · Shift+⌫ ripple
              delete · M mute
            </p>
          </div>
        )}
        {exported && (
          <div className="notice">
            <span>
              Exported {exported.width}×{exported.height} to {exported.path.split(/[\\/]/).pop()}
            </span>
            <button onClick={() => revealItemInDir(exported.path).catch(fail)}>
              {navigator.userAgent.includes("Mac") ? "Show in Finder" : "Show in Folder"}
            </button>
            <button onClick={() => setExported(null)} aria-label="Dismiss">
              ×
            </button>
          </div>
        )}
        {error && (
          <div className="error" onClick={() => setError(null)}>
            {error}
          </div>
        )}
      </div>

      <div className="bar controls">
        <button onClick={togglePlay} disabled={!hasClips} className="play">
          {position.playing ? "Pause" : "Play"}
        </button>
        <span className="mono time">
          {formatTime(position.time, fps)} / {formatTime(duration, fps)}
        </span>
        <span className="divider" />
        <button onClick={split} disabled={!hasClips} title="Split at the playhead (S)">
          Split
        </button>
        <button onClick={() => remove(false)} disabled={!selection.size} title="Delete, leaving a gap (⌫)">
          Delete
        </button>
        <button
          onClick={() => remove(true)}
          disabled={!selection.size}
          title="Delete and close the gap on every track (Shift+⌫)"
        >
          Ripple Delete
        </button>
        <button
          onClick={detachSound}
          disabled={!selectedVideoWithSound}
          title="Move the clip's sound to an audio track"
        >
          Detach Sound
        </button>
        <span className="divider" />
        <button onClick={undo} disabled={!snapshot?.undo} title={snapshot?.undo ? `Undo ${snapshot.undo} (⌘Z)` : "Undo (⌘Z)"}>
          Undo
        </button>
        <button onClick={redo} disabled={!snapshot?.redo} title={snapshot?.redo ? `Redo ${snapshot.redo} (⇧⌘Z)` : "Redo (⇧⌘Z)"}>
          Redo
        </button>
        <span className="spacer" />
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
      </div>

      {project && (
        <Timeline
          project={project}
          duration={duration}
          fps={fps}
          time={position.time}
          playing={position.playing}
          selection={selection}
          onSelect={setSelection}
          onSeek={seekTo}
          onEdit={edit}
          fitKey={snapshot?.path ?? ""}
        />
      )}
    </div>
  );
}

export default App;
