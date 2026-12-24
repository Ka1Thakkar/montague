// What can be exported. Mirrors export.rs.

import { usePref } from "./prefs";

export type ExportFormat = "h264" | "hevc" | "proRes" | "m4a" | "mp3" | "wav";
export type ExportQuality = "high" | "good" | "small";
/// Not in the video, in its picture, or in an `.srt` file beside it.
export type ExportSubtitles = "off" | "picture" | "file";
export type ExportOptions = {
  format: ExportFormat;
  quality: ExportQuality;
  /// The picture's shorter side in pixels; the project's own when null.
  shortSide: number | null;
  /// Seconds on the timeline; null is its start and end.
  from: number | null;
  to: number | null;
  subtitles: ExportSubtitles;
};

export const EXPORT_FORMATS: Record<ExportFormat, { name: string; extension: string; picture: boolean; about: string }> = {
  h264: { name: "MP4 (H.264)", extension: "mp4", picture: true, about: "Plays anywhere." },
  hevc: { name: "MP4 (HEVC)", extension: "mp4", picture: true, about: "Smaller files. Some older players can't open them." },
  proRes: { name: "MOV (ProRes 422)", extension: "mov", picture: true, about: "Very big files, for editing further." },
  m4a: { name: "M4A (AAC)", extension: "m4a", picture: false, about: "Small, and plays anywhere." },
  mp3: { name: "MP3", extension: "mp3", picture: false, about: "Small, and plays anywhere." },
  wav: { name: "WAV", extension: "wav", picture: false, about: "Uncompressed, 24 bits." },
};

type Prefs = { format: ExportFormat; quality: ExportQuality; subtitles: ExportSubtitles };
const parse = (raw: string | null): Prefs => {
  const [format, quality, subtitles] = (raw ?? "").split(" ");
  return {
    format: format in EXPORT_FORMATS ? (format as ExportFormat) : "h264",
    quality: quality === "good" || quality === "small" ? quality : "high",
    subtitles: subtitles === "off" || subtitles === "file" ? subtitles : "picture",
  };
};
const show = (p: Prefs) => `${p.format} ${p.quality} ${p.subtitles}`;
export const useExportPrefs = () => usePref("montague.export", parse, show);
