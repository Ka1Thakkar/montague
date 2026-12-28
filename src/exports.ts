// What can be exported. Mirrors export.rs.

import { usePref } from "./prefs";

export type ExportFormat = "h264" | "hevc" | "proRes" | "m4a" | "mp3" | "wav";
export type ExportQuality = "high" | "good" | "small";
/// Not in the video, in its picture, or in an `.srt` file beside it.
export type ExportSubtitles = "off" | "picture" | "file";
/// How loud the whole is made. The first leaves it as it is.
export type ExportLoudness = "asMixed" | "online" | "podcast" | "tv";
export type ExportOptions = {
  format: ExportFormat;
  quality: ExportQuality;
  /// The picture's shorter side in pixels; the project's own when null.
  shortSide: number | null;
  /// Seconds on the timeline; null is its start and end.
  from: number | null;
  to: number | null;
  subtitles: ExportSubtitles;
  loudness: ExportLoudness;
};

export const EXPORT_LOUDNESS: Record<ExportLoudness, { name: string; about: string }> = {
  online: { name: "Online", about: "−14 LUFS, what YouTube and most video and music sites play at." },
  podcast: { name: "Podcast", about: "−16 LUFS, what podcast apps ask for." },
  tv: { name: "TV", about: "−23 LUFS, the European broadcast standard." },
  asMixed: { name: "As mixed", about: "As loud as it is on the timeline." },
};

export const EXPORT_FORMATS: Record<ExportFormat, { name: string; extension: string; picture: boolean; about: string }> = {
  h264: { name: "MP4 (H.264)", extension: "mp4", picture: true, about: "Plays anywhere." },
  hevc: { name: "MP4 (HEVC)", extension: "mp4", picture: true, about: "Smaller files. Some older players can't open them." },
  proRes: { name: "MOV (ProRes 422)", extension: "mov", picture: true, about: "Very big files, for editing further." },
  m4a: { name: "M4A (AAC)", extension: "m4a", picture: false, about: "Small, and plays anywhere." },
  mp3: { name: "MP3", extension: "mp3", picture: false, about: "Small, and plays anywhere." },
  wav: { name: "WAV", extension: "wav", picture: false, about: "Uncompressed, 24 bits." },
};

type Prefs = { format: ExportFormat; quality: ExportQuality; subtitles: ExportSubtitles; loudness: ExportLoudness };
const parse = (raw: string | null): Prefs => {
  const [format, quality, subtitles, loudness] = (raw ?? "").split(" ");
  return {
    format: format in EXPORT_FORMATS ? (format as ExportFormat) : "h264",
    quality: quality === "good" || quality === "small" ? quality : "high",
    subtitles: subtitles === "off" || subtitles === "file" ? subtitles : "picture",
    loudness: loudness in EXPORT_LOUDNESS ? (loudness as ExportLoudness) : "online",
  };
};
const show = (p: Prefs) => `${p.format} ${p.quality} ${p.subtitles} ${p.loudness}`;
export const useExportPrefs = () => usePref("montague.export", parse, show);
