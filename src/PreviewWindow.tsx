import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { currentMonitor, getCurrentWindow } from "@tauri-apps/api/window";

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
  const playing = useRef(false);
  const fail = (e: unknown) => setError(String(e));

  useEffect(() => {
    const host = listen<string>("preview://host", (e) => setHosting(e.payload === self.label));
    host.then(() => invoke("preview_host_here")).catch(fail);
    const resized = self.onResized(() => self.isFullscreen().then(setFullscreen));
    const position = listen<{ playing: boolean }>("preview://position", (e) => {
      playing.current = e.payload.playing;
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
      invoke("preview_set_rect", { x: r.left, y: r.top, width: r.width, height: r.height, scale: window.devicePixelRatio }).catch(fail);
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
      else if (e.code === "Space") {
        e.preventDefault();
        invoke(playing.current ? "preview_pause" : "preview_play").catch(fail);
      }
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
      <div className="preview-hole" ref={holeRef}>
        {!hosting && <div className="empty">Moving the picture here…</div>}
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
