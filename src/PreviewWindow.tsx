import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { currentMonitor, getCurrentWindow } from "@tauri-apps/api/window";
import { nextShuttleRate } from "./shuttle";
import { Guides, GuidesMenu } from "./Guides";
import { useView } from "./view";
import { useSafeAreas } from "./prefs";
import type { Snapshot } from "./project";
import { onThumbnail, videoLength } from "./thumbnails";

type Display = { name: string; width: number; height: number };

/// How long the controls stay after the pointer stops, ms.
const CONTROLS_LINGER = 2000;

/// The preview in a window of its own: just the picture, for a second
/// screen or a full-screen reference monitor. Controls show while the
/// pointer moves. Closing the window puts the picture back in the main one.
export function PreviewWindow() {
  const self = getCurrentWindow();
  const holeRef = useRef<HTMLDivElement>(null);
  const [hosting, setHosting] = useState(false);
  const [displays, setDisplays] = useState<Display[]>([]);
  const [display, setDisplay] = useState(0);
  const [fullscreen, setFullscreen] = useState(false);
  const [controls, setControls] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [safe, setSafe] = useSafeAreas();
  /// The timeline's frame size, for fitting the guides to the picture.
  const [frame, setFrame] = useState<{ width: number; height: number } | null>(null);
  /// The full video's, when it shows a thumbnail, which there's no playing.
  const [length, setLength] = useState<string>();
  const still = length !== undefined;
  const { view, toggle: toggleZoom } = useView(holeRef, frame, hosting);
  const playing = useRef({ playing: false, rate: 1 });
  const fail = (e: unknown) => setError(String(e));

  useEffect(() => {
    const host = listen<string>("preview://host", (e) => setHosting(e.payload === self.label));
    host.then(() => invoke("preview_host_here")).catch(fail);
    const resized = self.onResized(() => self.isFullscreen().then(setFullscreen));
    const size = (s: Snapshot) => {
      const settings = s.project?.settings;
      if (settings) setFrame({ width: settings.width, height: settings.height });
      setLength(onThumbnail(s.project) ? videoLength(s.project) : undefined);
    };
    const changes = listen<Snapshot>("project://changed", (e) => size(e.payload));
    changes
      .then(() => invoke<Snapshot>("project_snapshot"))
      .then(size)
      .catch(fail);
    const position = listen<{ playing: boolean; rate: number }>("preview://position", (e) => {
      playing.current = { playing: e.payload.playing, rate: e.payload.rate };
    });
    Promise.all([invoke<Display[]>("preview_displays"), currentMonitor()])
      .then(([all, here]) => {
        setDisplays(all);
        const i = all.findIndex((d) => d.name === here?.name);
        if (i >= 0) setDisplay(i);
      })
      .catch(fail);
    return () => {
      host.then((f) => f());
      resized.then((f) => f());
      position.then((f) => f());
      changes.then((f) => f());
    };
    // `self` is the same window for the page's life.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Keep the picture over the whole window once it is here.
  useLayoutEffect(() => {
    const hole = holeRef.current;
    if (!hole || !hosting) return;
    const send = () => {
      const r = hole.getBoundingClientRect();
      invoke("preview_set_rect", { x: r.left, y: r.top, width: r.width, height: r.height, scale: window.devicePixelRatio, pageHeight: window.innerHeight }).catch(fail);
    };
    const observer = new ResizeObserver(send);
    observer.observe(hole);
    send();
    return () => observer.disconnect();
  }, [hosting]);

  useEffect(() => {
    if (!controls) return;
    const t = setTimeout(() => setControls(false), CONTROLS_LINGER);
    return () => clearTimeout(t);
  }, [controls]);

  const toggleFullscreen = () => invoke("preview_fullscreen", { display: fullscreen ? null : display }).catch(fail);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && fullscreen) invoke("preview_fullscreen", { display: null }).catch(fail);
      else if (e.key === "f" && !e.metaKey && !e.ctrlKey) toggleFullscreen();
      else if (e.key === "g" && !e.metaKey && !e.ctrlKey) setSafe(!safe);
      else if (e.key === "z" && !e.metaKey && !e.ctrlKey) toggleZoom();
      else if (still) return;
      else if (e.code === "Space") {
        e.preventDefault();
        invoke(playing.current.playing ? "preview_pause" : "preview_play").catch(fail);
      } else if ((e.code === "KeyJ" || e.code === "KeyL") && !e.repeat && !e.metaKey && !e.ctrlKey) {
        const { playing: on, rate } = playing.current;
        invoke("preview_shuttle", { rate: nextShuttleRate(on, rate, e.code === "KeyL" ? 1 : -1) }).catch(fail);
      } else if (e.code === "KeyK" && playing.current.playing) invoke("preview_pause").catch(fail);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  return (
    <div
      className={`preview-window${controls ? "" : " idle"}`}
      onMouseMove={() => setControls(true)}
      onDoubleClick={toggleFullscreen}
    >
      {/* Transparent: the picture below the webview shows through. */}
      <div className={`preview-hole${view.zoom > 1 ? " zoomed" : ""}`} ref={holeRef}>
        {!hosting && <div className="empty">Moving the picture here…</div>}
        {hosting && frame && <Guides width={frame.width} height={frame.height} view={view} length={length} />}
      </div>
      <div className="preview-window-controls" onDoubleClick={(e) => e.stopPropagation()}>
        {displays.length > 1 && !fullscreen && (
          <select value={display} onChange={(e) => setDisplay(Number(e.target.value))} title="The display to fill">
            {displays.map((d, i) => (
              <option key={i} value={i}>
                {d.name} ({d.width}×{d.height})
              </option>
            ))}
          </select>
        )}
        <GuidesMenu thumbnail={still} />
        <button onClick={toggleZoom} title="Fit the picture, or see it pixel for pixel (Z). Pinch to zoom, drag to move around.">
          {view.zoom > 1 ? `${Math.round(view.zoom * 100)}%` : "Fit"}
        </button>
        <button onClick={toggleFullscreen} title="F, or double-click the picture">
          {fullscreen ? "Exit full screen" : "Full screen"}
        </button>
        <button onClick={() => invoke("preview_attach").catch(fail)} title="Put the preview back in the main window">
          Back to main window
        </button>
        {error && (
          <span className="error-inline" onClick={() => setError(null)}>
            {error}
          </span>
        )}
      </div>
    </div>
  );
}
