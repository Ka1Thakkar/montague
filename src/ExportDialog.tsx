import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Dialog } from "./Dialog";
import { EXPORT_FORMATS, EXPORT_LOUDNESS, type ExportFormat, type ExportLoudness, type ExportOptions, type ExportQuality, type ExportSubtitles, useExportPrefs } from "./exports";
import { Icon } from "./Icon";
import { clock, formatTime, type Settings } from "./project";
import { position } from "./playback";
import { useMoment } from "./thumbnails";

const QUALITIES: { id: ExportQuality; name: string }[] = [
  { id: "high", name: "High" },
  { id: "good", name: "Good" },
  { id: "small", name: "Small file" },
];
const SUBTITLES: Record<ExportSubtitles, { name: string; about: string }> = {
  off: { name: "Off", about: "The video has none, and no file is saved." },
  picture: { name: "In the picture", about: "Always visible. Best for shorts, which many people watch without sound." },
  file: { name: ".srt file", about: "Saved beside the video, to upload to YouTube, where viewers can turn them on or off." },
};
const SIDES = [2160, 1440, 1080, 720, 480];
const even = (v: number) => 2 * Math.round(v / 2);

/// A timeline that can be exported: the full video has no id.
type Video = { id: number | null; name: string; open: boolean; settings: Settings; subtitles: boolean; duration: number };

/// What to export, and as what.
export function ExportDialog({
  videos,
  pictures,
  fps,
  marks,
  onExport,
  onClose,
}: {
  /// The one that is open, and the others with something on them.
  videos: Video[];
  /// All that how they look depends on.
  pictures: string;
  fps: number;
  marks: { in: number | null; out: number | null };
  /// With `all`, every short, and not the timeline that is open.
  onExport: (options: ExportOptions, all: boolean) => void;
  onClose: () => void;
}) {
  const [prefs, setPrefs] = useExportPrefs();
  const [formats, setFormats] = useState<ExportFormat[] | null>(null);
  useEffect(() => {
    invoke<ExportFormat[]>("export_formats")
      .then(setFormats)
      .catch(() => setFormats(["h264"]));
  }, []);
  const [all, setAll] = useState(false);
  const open = videos.find((v) => v.open)!;
  const shorts = videos.filter((v) => v.id !== null && v.duration > 0);
  const { settings, duration } = all ? shorts[0] : open;
  const subtitles = all ? shorts.some((s) => s.subtitles) : open.subtitles;
  const [side, setSide] = useState<number | null>(null);
  const [from, to] = [Math.min(marks.in ?? 0, duration), Math.min(marks.out ?? duration, duration)];
  const marked = (marks.in !== null || marks.out !== null) && to > from;
  const [range, setRange] = useState(marked);
  // One picked before may not be available here.
  const format = !formats || formats.includes(prefs.format) ? prefs.format : (formats[0] ?? "h264");
  const { picture, about } = EXPORT_FORMATS[format];
  const own = Math.min(settings.width, settings.height);
  const size = (s: number) =>
    s === own ? `${settings.width & ~1}×${settings.height & ~1}` : `${even((settings.width * s) / own)}×${even((settings.height * s) / own)}`;
  const ranged = marked && range && !all;
  // The moment on screen, as it is the one that was last looked at.
  const [shown] = useState(() => position().time);
  const poster = useMoment(pictures, all ? shorts[0].id : open.id, null, all || shown >= duration ? duration / 3 : shown, 480);
  const goes = (v: Video) => (all ? v.id !== null : v.open);
  return (
    <Dialog
      title="Export"
      onClose={onClose}
      beside={
        <>
          <div className="poster" style={{ aspectRatio: `${settings.width} / ${settings.height}` }}>
            {poster && <img src={poster} alt="" draggable={false} />}
          </div>
          <p>
            <b>{all ? `${shorts.length} ${shorts.length === 1 ? "short" : "shorts"}` : open.name}</b>
            <span>
              {all ? "Each to a file named after it" : clock(ranged ? to - from : duration)}
              {picture && ` at ${size(side ?? own)}`}
            </span>
          </p>
          {videos.length > 1 && (
            <ul aria-label="What is exported">
              {videos.map((v) => (
                <li key={v.id ?? "full"} className={goes(v) ? "goes" : undefined}>
                  <Icon name={v.id === null ? "media" : "short"} />
                  <span>{v.name}</span>
                  <small>{clock(v.duration)}</small>
                </li>
              ))}
            </ul>
          )}
        </>
      }
    >
      {shorts.length > 0 && (
        <div className="setrow">
          <Icon name="edit" />
          <span>What</span>
          <span className="segments cut" role="group" aria-label="What">
            <button type="button" aria-pressed={!all} onClick={() => setAll(false)}>
              This timeline
            </button>
            <button type="button" aria-pressed={all} onClick={() => setAll(true)}>
              All shorts ({shorts.length})
            </button>
          </span>
        </div>
      )}
      <div className="setrow">
        <Icon name="media" />
        <span>
          Format
          <div className="help">{about}</div>
        </span>
        <select aria-label="Format" value={format} onChange={(e) => setPrefs({ ...prefs, format: e.currentTarget.value as ExportFormat })}>
          {([true, false] as const).map((video) => (
            <optgroup key={String(video)} label={video ? "Video" : "Sound only"}>
              {(formats ?? [format])
                .filter((f) => EXPORT_FORMATS[f].picture === video)
                .map((f) => (
                  <option key={f} value={f}>
                    {EXPORT_FORMATS[f].name}
                  </option>
                ))}
            </optgroup>
          ))}
        </select>
      </div>
      {picture && (
        <>
          <div className="setrow">
            <Icon name="picture" />
            <span>
              Size
              {side !== null && side > own && <div className="help">Bigger than the project: footage is enlarged.</div>}
            </span>
            <select aria-label="Size" value={side ?? ""} onChange={(e) => setSide(Number(e.currentTarget.value) || null)}>
              <option value="">Same as the project ({size(own)})</option>
              {SIDES.filter((s) => s !== own).map((s) => (
                <option key={s} value={s}>
                  {size(s)}
                </option>
              ))}
            </select>
          </div>
          <div className="setrow">
            <Icon name="eye" />
            <span>Quality</span>
            <span className="segments cut" role="group" aria-label="Quality">
              {QUALITIES.map((q) => (
                <button key={q.id} type="button" aria-pressed={prefs.quality === q.id} onClick={() => setPrefs({ ...prefs, quality: q.id })}>
                  {q.name}
                </button>
              ))}
            </span>
          </div>
          {subtitles && (
            <div className="setrow">
              <Icon name="subtitles" />
              <span>
                Subtitles
                <div className="help">{SUBTITLES[prefs.subtitles].about}</div>
              </span>
              <span className="segments cut" role="group" aria-label="Subtitles">
                {(Object.keys(SUBTITLES) as ExportSubtitles[]).map((s) => (
                  <button key={s} type="button" aria-pressed={prefs.subtitles === s} onClick={() => setPrefs({ ...prefs, subtitles: s })}>
                    {SUBTITLES[s].name}
                  </button>
                ))}
              </span>
            </div>
          )}
        </>
      )}
      <div className="setrow">
        <Icon name="sound" />
        <span>
          Loudness
          <div className="help">{EXPORT_LOUDNESS[prefs.loudness].about}</div>
        </span>
        <span className="segments cut" role="group" aria-label="Loudness">
          {(Object.keys(EXPORT_LOUDNESS) as ExportLoudness[]).map((l) => (
            <button key={l} type="button" aria-pressed={prefs.loudness === l} onClick={() => setPrefs({ ...prefs, loudness: l })}>
              {EXPORT_LOUDNESS[l].name}
            </button>
          ))}
        </span>
      </div>
      {!all && <div className="setrow">
        <Icon name="ripple" />
        <span>
          Range
          <div className="help">{marked ? `${formatTime(ranged ? from : 0, fps)} to ${formatTime(ranged ? to : duration, fps)}` : "Mark a part with I and O to export only that."}</div>
        </span>
        <span className="segments cut" role="group" aria-label="Range">
          <button type="button" aria-pressed={!ranged} onClick={() => setRange(false)}>
            Everything
          </button>
          <button type="button" aria-pressed={ranged} disabled={!marked} onClick={() => setRange(true)}>
            Marked part
          </button>
        </span>
      </div>}
      <div className="dialog-actions">
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button
          className="primary"
          disabled={!formats?.length}
          onClick={() =>
            onExport({ format, quality: prefs.quality, shortSide: picture ? side : null, from: ranged ? from : null, to: ranged ? to : null, subtitles: picture && subtitles ? prefs.subtitles : "off", loudness: prefs.loudness }, all)
          }
        >
          <Icon name="export" /> {all ? "Choose a folder…" : "Choose where…"}
        </button>
      </div>
    </Dialog>
  );
}
