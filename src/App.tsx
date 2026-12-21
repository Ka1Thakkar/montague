import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { duration as projectDuration, fps as rateFps, projectName, Snapshot, type Edit } from "./project";
import { Timeline } from "./Timeline";
import { AgentPanel } from "./AgentPanel";
import { Speech } from "./Speech";
import { nextShuttleRate } from "./shuttle";
import { SafeAreas } from "./SafeAreas";
import { ScriptPage } from "./ScriptPage";
import { editorUndo } from "./ScriptEditor";
import "./App.css";

/// Where playback is. `rate` is its speed: 1 normally, 2 for twice as
/// fast, negative backwards (J/K/L).
type Position = { time: number; playing: boolean; rate: number };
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

/// A media file's proxy, as `proxy://status` reports it.
type ProxyStatus =
  | { state: "queued" }
  | { state: "building"; fraction: number }
  | { state: "ready" }
  | { state: "notNeeded" }
  | { state: "failed"; error: string };
type ProxyEvent = ProxyStatus & { original: string };
const PROXIES_KEY = "montague.proxies";
const PAGE_KEY = "montague.page";
type Page = "script" | "edit";
/// Menu actions that act on the timeline; on the Script page they'd change
/// something out of sight, so they wait for the Edit page.
const TIMELINE_ACTIONS = new Set(["split", "delete", "ripple_delete", "detach_sound", "mark_in", "mark_out", "clear_marks", "go_in", "go_out", "toggle_loop", "toggle_safe_areas"]);

function loadProxiesEnabled(): boolean {
  try {
    return localStorage.getItem(PROXIES_KEY) !== "off";
  } catch {
    return true;
  }
}

const AGENT_KEY = "montague.agentPanel";

function loadAgentShown(): boolean {
  try {
    return localStorage.getItem(AGENT_KEY) !== "off";
  } catch {
    return true;
  }
}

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

/// A typed timecode as timeline seconds. Accepts the displayed form
/// (`m:ss:ff`, or `h:mm:ss:ff`, `ss:ff`), plain seconds (`12.5`), and
/// seconds relative to `now` (`+2`, `-0.5`). `null` if it doesn't parse.
function parseTimecode(text: string, fps: number, now: number): number | null {
  const t = text.trim();
  if (/^[+-]\d+(\.\d+)?$/.test(t)) return now + Number(t);
  if (/^\d+(\.\d+)?$/.test(t)) return Number(t);
  if (!/^\d+(:\d+){1,3}$/.test(t)) return null;
  const parts = t.split(":").map(Number).reverse();
  const [frames, seconds = 0, minutes = 0, hours = 0] = parts;
  if (frames >= Math.ceil(fps) || (parts.length > 2 && seconds >= 60) || (parts.length > 3 && minutes >= 60)) return null;
  return hours * 3600 + minutes * 60 + seconds + frames / fps;
}

type RecoverySlot = { id: string; origin: string | null; written: number };

/// Asked once per launch (StrictMode runs effects twice in development).
let recoveryOffered = false;

/// Offers the copies of unsaved work that earlier runs left behind, newest
/// first, until one is restored. Declined copies are thrown away.
async function offerRecovery() {
  if (recoveryOffered) return;
  recoveryOffered = true;
  const slots = await invoke<RecoverySlot[]>("recovery_list");
  for (const slot of slots) {
    const name = slot.origin ? (slot.origin.split("/").pop() ?? slot.origin).replace(/\.montague\/?$/, "") : "an unsaved project";
    const when = new Date(slot.written).toLocaleString();
    const restore = await ask(
      `Montague closed unexpectedly with unsaved changes to ${slot.origin ? `“${name}”` : name} (copied ${when}). Restore them?`,
      { title: "Restore unsaved changes", kind: "warning", okLabel: "Restore", cancelLabel: "Discard" },
    );
    if (restore) {
      await invoke("recovery_restore", { id: slot.id });
      return;
    }
    await invoke("recovery_discard", { id: slot.id });
  }
}

function App() {
  const holeRef = useRef<HTMLDivElement>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [selection, setSelection] = useState<Set<number>>(new Set());
  const [position, setPosition] = useState<Position>({ time: 0, playing: false, rate: 1 });
  const [stats, setStats] = useState<Stats | null>(null);
  const [seek, setSeek] = useState<SeekTiming | null>(null);
  const [error, setError] = useState<string | null>(null);
  /// Fraction done of the export running in the background, if any.
  const [exporting, setExporting] = useState<number | null>(null);
  const [exported, setExported] = useState<Exported | null>(null);
  /// Range marks (timeline seconds) and whether playback loops over them.
  const [marks, setMarks] = useState<{ in: number | null; out: number | null }>({ in: null, out: null });
  const [looping, setLooping] = useState(false);
  /// Safe-area guides over the preview.
  const [guides, setGuides] = useState(false);
  /// The timecode being typed, while the time display is being edited.
  const [typedTime, setTypedTime] = useState<string | null>(null);
  const [audio, setAudio] = useState<AudioPrefs>(loadAudioPrefs);
  /// Proxy status by media file path, and whether the preview uses them.
  const [proxies, setProxies] = useState<Record<string, ProxyStatus>>({});
  const [useProxies, setUseProxies] = useState(loadProxiesEnabled);
  const [agentShown, setAgentShown] = useState(loadAgentShown);
  /// The agent panel is in a window of its own.
  const [agentDetached, setAgentDetached] = useState(false);
  /// The window the preview picture is in.
  const [previewHost, setPreviewHost] = useState("main");
  const [page, setPage] = useState<Page>(() => (localStorage.getItem(PAGE_KEY) === "script" ? "script" : "edit"));
  useEffect(() => localStorage.setItem(PAGE_KEY, page), [page]);
  const changesets = snapshot?.changesets ?? [];

  useEffect(() => {
    try {
      localStorage.setItem(AGENT_KEY, agentShown ? "on" : "off");
    } catch {
      // Not saved; the panel still toggles.
    }
  }, [agentShown]);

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
      if (!current || current.session !== next.session) {
        setSelection(new Set());
        setMarks({ in: null, out: null });
      }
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

  // Loop over the marked range, or the whole timeline when unmarked.
  useEffect(() => {
    const start = marks.in ?? 0;
    const end = Math.min(marks.out ?? duration, duration);
    const range = looping && end > start ? [start, end] : null;
    invoke("preview_set_loop", { range }).catch(fail);
  }, [looping, marks, duration, fail]);

  useEffect(() => {
    invoke("proxy_set_enabled", { enabled: useProxies }).catch(fail);
    try {
      localStorage.setItem(PROXIES_KEY, useProxies ? "on" : "off");
    } catch {
      // Not remembered across launches; still applied.
    }
  }, [useProxies, fail]);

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

  useEffect(() => {
    const host = listen<string>("preview://host", (e) => setPreviewHost(e.payload));
    host
      .then(() => invoke<string>("preview_host"))
      .then(setPreviewHost)
      .catch(fail);
    const agentClosed = listen("agent-window://closed", () => setAgentDetached(false));
    // The remembered window layout may open the agent's window at startup.
    const agentOpened = listen("agent-window://opened", () => setAgentDetached(true));
    Promise.all([agentClosed, agentOpened])
      .then(() => invoke<boolean>("agent_detached"))
      .then(setAgentDetached)
      .catch(fail);
    return () => {
      host.then((f) => f());
      agentClosed.then((f) => f());
      agentOpened.then((f) => f());
    };
  }, [fail]);

  const detachAgent = useCallback(() => {
    invoke("agent_detach")
      .then(() => setAgentDetached(true))
      .catch(fail);
  }, [fail]);

  // Keep the native preview view glued to the transparent hole in the page,
  // while the picture is in this window.
  useLayoutEffect(() => {
    if (previewHost !== "main") return;
    const scale = window.devicePixelRatio;
    if (page === "script") {
      // The page has no hole for it; shrink it to nothing until it's back.
      invoke("preview_set_rect", { x: 0, y: 0, width: 0, height: 0, scale }).catch(fail);
      if (latest.current.position.playing) invoke("preview_pause").catch(fail);
      return;
    }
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
        pageHeight: window.innerHeight,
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
  }, [fail, previewHost, page]);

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
    await invoke("project_export", { path: /\.mp4$/i.test(path) ? path : `${path}.mp4` }).catch((e) => {
      setExporting(null);
      fail(e);
    });
  }, [fail]);

  // Marks snap to the frame on screen. A start after the end (or the
  // reverse) clears the other mark, as in other editors.
  const frameTime = () => Math.round(latest.current.position.time * latest.current.fps) / latest.current.fps;
  const markIn = () => {
    const t = frameTime();
    setMarks((m) => ({ in: t, out: m.out !== null && m.out > t ? m.out : null }));
  };
  const markOut = () => {
    const t = frameTime();
    setMarks((m) => ({ out: t, in: m.in !== null && m.in < t ? m.in : null }));
  };
  const clearMarks = () => setMarks({ in: null, out: null });
  const goToMark = (which: "in" | "out") => {
    const t = latest.current.marks[which];
    if (t !== null) latest.current.seekTo(t);
  };

  const commitTypedTime = () => {
    const { typedTime, fps, position } = latest.current;
    setTypedTime(null);
    if (typedTime === null) return;
    const t = parseTimecode(typedTime, fps, position.time);
    if (t === null) setError(`"${typedTime}" isn't a timecode; try 1:23:12 or 83.4`);
    else latest.current.seekTo(t);
  };

  const edit = useCallback((edit: Edit) => invoke("project_edit", { edit }).catch(fail), [fail]);
  const selected = () => [...latest.current.selection];
  const split = () => edit({ kind: "split", at: latest.current.position.time, clips: selected() });
  const remove = (ripple: boolean) => {
    if (latest.current.selection.size) edit({ kind: "delete", clips: selected(), ripple });
  };
  const detachSound = () => edit({ kind: "detachSound", clips: selected() });
  // While the script editor has focus, Undo and Redo are its own: finer
  // steps than the project's, and they never touch the timeline.
  const undo = () => editorUndo("undo") || invoke("project_undo").catch(fail);
  const redo = () => editorUndo("redo") || invoke("project_redo").catch(fail);

  const togglePlay = useCallback(() => {
    if (!latest.current.hasClips) return;
    invoke(latest.current.position.playing ? "preview_pause" : "preview_play").catch(fail);
  }, [fail]);

  // J and L play backwards and forwards, faster on each press; K stops.
  const shuttle = useCallback(
    (direction: 1 | -1) => {
      const { hasClips, position } = latest.current;
      if (!hasClips) return;
      invoke("preview_shuttle", { rate: nextShuttleRate(position.playing, position.rate, direction) }).catch(fail);
    },
    [fail],
  );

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
    mark_in: markIn,
    mark_out: markOut,
    clear_marks: clearMarks,
    go_in: () => goToMark("in"),
    go_out: () => goToMark("out"),
    toggle_loop: () => setLooping((l) => !l),
    toggle_proxies: () => setUseProxies((p) => !p),
    toggle_safe_areas: () => setGuides((g) => !g),
  };
  const latest = useRef({ snapshot, selection, position, duration, hasClips, fps, name, actions, togglePlay, shuttle, seekTo, toggleMute, openProjectAt, importPaths, exporting, marks, typedTime, page });
  latest.current = { snapshot, selection, position, duration, hasClips, fps, name, actions, togglePlay, shuttle, seekTo, toggleMute, openProjectAt, importPaths, exporting, marks, typedTime, page };

  useEffect(() => {
    const changes = listen<Snapshot>("project://changed", (e) => applySnapshot(e.payload));
    // Fetch once listening, so no change falls between the two.
    changes
      .then(() => invoke<Snapshot>("project_snapshot"))
      .then(applySnapshot)
      .then(offerRecovery)
      .catch(fail);
    const proxyEvents = listen<ProxyEvent>("proxy://status", (e) => {
      const { original, ...status } = e.payload;
      setProxies((p) => ({ ...p, [original]: status }));
    });
    proxyEvents
      .then(() => invoke<ProxyEvent[]>("proxy_statuses"))
      .then((all) => {
        const fetched = Object.fromEntries(all.map(({ original, ...status }) => [original, status as ProxyStatus]));
        // Events that came in meanwhile are at least as new.
        setProxies((p) => ({ ...fetched, ...p }));
      })
      .catch(fail);
    const unlisten = [
      changes,
      listen<Position>("preview://position", (e) => setPosition(e.payload)),
      listen<Stats>("preview://stats", (e) => setStats(e.payload)),
      listen<SeekTiming>("preview://seek", (e) => setSeek(e.payload)),
      listen<string>("preview://error", (e) => setError(e.payload)),
      listen<string>("menu", (e) => {
        if (latest.current.page === "script" && TIMELINE_ACTIONS.has(e.payload)) return;
        latest.current.actions[e.payload]?.();
      }),
      proxyEvents,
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
        if (latest.current.exporting !== null) {
          const stop = await ask("An export is still running. Quitting stops it and leaves no file. Quit anyway?", {
            title: "Export running",
            kind: "warning",
            okLabel: "Quit",
            cancelLabel: "Cancel",
          });
          if (!stop) {
            e.preventDefault();
            return;
          }
        }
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
      const { position, togglePlay, shuttle, seekTo, toggleMute, actions, fps, duration } = latest.current;
      // Keys typed into the script, a field or anything editable are text.
      if (latest.current.page === "script") return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest('input[type="text"], input[type="number"], textarea, [contenteditable="true"], .cm-editor')) return;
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
        case "KeyJ":
          if (!e.repeat) shuttle(-1);
          break;
        case "KeyK":
          if (!e.repeat && position.playing) invoke("preview_pause").catch(() => {});
          break;
        case "KeyL":
          if (!e.repeat) shuttle(1);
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
        case "KeyI":
          if (!e.repeat) (e.shiftKey ? actions.go_in : actions.mark_in)();
          break;
        case "KeyO":
          if (!e.repeat) (e.shiftKey ? actions.go_out : actions.mark_out)();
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

  // Proxies still to make for this project's media, and how far along.
  const proxyWork = useMemo(() => {
    const pending = Object.values(project?.media ?? {})
      .map((m) => proxies[m.path])
      .filter((s) => s?.state === "queued" || s?.state === "building");
    if (!pending.length) return null;
    const building = pending.find((s) => s.state === "building");
    return { count: pending.length, fraction: building?.state === "building" ? building.fraction : 0 };
  }, [project, proxies]);
  const proxyFailures = useMemo(
    () =>
      Object.values(project?.media ?? {}).flatMap((m) => {
        const s = proxies[m.path];
        return s?.state === "failed" ? [`${m.path.split(/[\\/]/).pop()}: ${s.error}`] : [];
      }),
    [project, proxies],
  );

  const speechMedia = useMemo(() => Object.values(project?.media ?? {}), [project]);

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
        <nav className="pages" role="tablist" aria-label="Pages">
          {(["script", "edit"] as const).map((p) => (
            <button key={p} role="tab" aria-selected={page === p} className={page === p ? "on" : undefined} onClick={() => setPage(p)}>
              {p === "script" ? "Script" : "Edit"}
            </button>
          ))}
        </nav>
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
        {useProxies && proxyWork && (
          <span className="exporting" title="Making small copies of the footage so the preview plays smoothly">
            <span className="meta">
              Proxies: {proxyWork.count} to go{proxyWork.fraction > 0 ? ` · ${Math.floor(proxyWork.fraction * 100)}%` : ""}
            </span>
            <progress max={1} value={proxyWork.fraction} />
          </span>
        )}
        <button
          onClick={() => setUseProxies((p) => !p)}
          aria-pressed={useProxies}
          className={useProxies ? "on" : undefined}
          title={
            (useProxies
              ? "Previewing from small copies of the footage where they are ready. Export always uses the originals."
              : "Previewing from the original footage.") +
            (proxyFailures.length ? `\nCould not make proxies for ${proxyFailures.join("; ")}` : "")
          }
        >
          Proxies{proxyFailures.length ? " ⚠" : ""}
        </button>
        <Speech media={speechMedia} onError={fail} />
        <button
          onClick={() => (previewHost === "main" ? invoke("preview_detach") : invoke("preview_attach")).catch(fail)}
          aria-pressed={previewHost !== "main"}
          className={previewHost !== "main" ? "on" : undefined}
          title={
            previewHost === "main"
              ? "Open the preview in a window of its own, for another screen or full screen"
              : "Put the preview back in this window"
          }
        >
          Pop out preview
        </button>
        <button
          onClick={() => (agentDetached ? detachAgent() : setAgentShown((a) => !a))}
          aria-pressed={agentShown || agentDetached}
          className={agentShown || agentDetached ? "on" : undefined}
          title={agentDetached ? "Bring the agent window forward" : "Show or hide the agent panel"}
        >
          Agent{!agentShown && !agentDetached && changesets.length ? ` · ${changesets.length}` : ""}
        </button>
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

      <div className="stage">
        {page === "script" ? (
          <ScriptPage scripts={project?.scripts ?? []} session={snapshot?.session ?? null} onSave={saveProject} onError={fail} />
        ) : (
        /* Transparent: the wgpu view below the webview shows through here. */
        <div className="preview-hole" ref={holeRef}>
          {guides && hasClips && previewHost === "main" && project && (
            <SafeAreas width={project.settings.width} height={project.settings.height} />
          )}
          {previewHost !== "main" && (
            <div className="away">
              <p>The preview is in its own window.</p>
              <button onClick={() => invoke("preview_attach").catch(fail)}>Bring it back</button>
            </div>
          )}
          {snapshot && !hasClips && (
            <div className="empty">
              <p>Drop video or audio here, or import it.</p>
              <p className="hint">
                Space play/pause · J/K/L shuttle · ←/→ frame · Shift+←/→ second · S split · ⌫ delete · Shift+⌫ ripple
                delete · I/O mark range · ⌘L loop · M mute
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
        </div>
        )}
        {error && (
          <div className="error" onClick={() => setError(null)}>
            {error}
          </div>
        )}
        <AgentPanel
          changesets={changesets}
          session={snapshot?.session ?? null}
          shown={agentShown && !agentDetached}
          onError={fail}
          onDetach={detachAgent}
        />
      </div>

      {page === "edit" && (
      <div className="bar controls">
        <button onClick={togglePlay} disabled={!hasClips} className="play" title="Play or pause (Space); J, K and L shuttle">
          {position.playing ? "Pause" : "Play"}
        </button>
        <span className="mono time">
          {typedTime === null ? (
            <button
              className="timecode"
              disabled={!hasClips}
              title="Type a timecode to jump to it"
              onClick={() => setTypedTime(formatTime(position.time, fps))}
            >
              {formatTime(position.time, fps)}
            </button>
          ) : (
            <input
              className="timecode"
              type="text"
              autoFocus
              aria-label="Go to timecode"
              value={typedTime}
              onFocus={(e) => e.currentTarget.select()}
              onChange={(e) => setTypedTime(e.currentTarget.value)}
              onBlur={() => setTypedTime(null)}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitTypedTime();
                else if (e.key === "Escape") setTypedTime(null);
              }}
            />
          )}{" "}
          / {formatTime(duration, fps)}
        </span>
        {position.playing && position.rate !== 1 && (
          <span className="mono shuttle" title="J and L change the speed; K stops">
            {position.rate < 0 ? "◀" : "▶"} {Math.abs(position.rate)}×
          </span>
        )}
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
        <button
          onClick={() => setLooping((l) => !l)}
          disabled={!hasClips}
          aria-pressed={looping}
          className={looping ? "on" : undefined}
          title={`Loop playback over the marked range, or the whole timeline (⌘L)${
            marks.in !== null || marks.out !== null ? "" : "; mark a range with I and O"
          }`}
        >
          Loop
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

      )}

      {page === "edit" && project && (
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
          marks={marks}
          fitKey={snapshot?.path ?? ""}
        />
      )}
    </div>
  );
}

export default App;
