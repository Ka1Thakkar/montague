import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Dialog } from "./Dialog";
import { EXPORT_FORMATS, EXPORT_LOUDNESS, type ExportFormat, type ExportLoudness, type ExportOptions, type ExportQuality, type ExportSubtitles, useExportPrefs } from "./exports";
import { formatTime, type Settings } from "./project";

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

/// What to export, and as what.
export function ExportDialog({
  settings: open,
  fps,
  duration,
  marks,
  subtitles: subtitled,
  timeline,
  shorts,
  onExport,
  onClose,
}: {
  /// Which is open, when there is more than one.
  timeline?: string;
  /// The shorts with something on them.
  shorts: { settings: Settings; subtitles: boolean }[];
  settings: Settings;
  fps: number;
  duration: number;
  marks: { in: number | null; out: number | null };
  /// Whether there are any.
  subtitles: boolean;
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
  const settings = all ? shorts[0].settings : open;
  const subtitles = all ? shorts.some((s) => s.subtitles) : subtitled;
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
  return (
    <Dialog title="Export" onClose={onClose}>
      {timeline && <p className="help">{all ? "Exporting each short to a file named after it." : `Exporting ${timeline}.`}</p>}
      {shorts.length > 0 && (
        <div className="setrow">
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
          {all ? "Choose a folder…" : "Choose where…"}
        </button>
      </div>
    </Dialog>
  );
}
