import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ask } from "@tauri-apps/plugin-dialog";
import { baseName, Media } from "./project";
import { Icon } from "./Icon";

/// A media file's transcript, as `transcript://status` reports it.
type TranscriptStatus =
  | { state: "queued" }
  | { state: "working"; fraction: number }
  | { state: "ready" }
  | { state: "noSound" }
  | { state: "needsModel" }
  | { state: "failed"; error: string };
type TranscriptEvent = { media: string } & TranscriptStatus;

type SpeechModel = { name: string; label: string; bytes: number; note: string; installed: boolean };
type SpeechModels = { models: SpeechModel[]; current: string | null; downloading: string | null };

const megabytes = (bytes: number) => `${Math.round(bytes / 1_000_000)} MB`;

/// The header's transcription status, and the dialog for speech models.
export function Speech({ media, onError }: { media: Media[]; onError: (e: unknown) => void }) {
  const [statuses, setStatuses] = useState<Record<string, TranscriptStatus>>({});
  const [models, setModels] = useState<SpeechModels | null>(null);
  const [download, setDownload] = useState<{ name: string; fraction: number } | null>(null);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    const events = [
      listen<TranscriptEvent>("transcript://status", (e) =>
        setStatuses((s) => ({ ...s, [e.payload.media]: e.payload })),
      ),
      listen<{ name: string; fraction: number }>("speech-model://progress", (e) => setDownload(e.payload)),
      listen<{ name: string; error: string | null }>("speech-model://done", (e) => {
        setDownload(null);
        if (e.payload.error && e.payload.error !== "cancelled") onError(`Couldn't download the speech model: ${e.payload.error}`);
        invoke<SpeechModels>("speech_models").then(setModels).catch(onError);
      }),
    ];
    // Ask once listening, so nothing falls between.
    Promise.all(events)
      .then(() =>
        Promise.all([invoke<TranscriptEvent[]>("transcript_statuses"), invoke<SpeechModels>("speech_models")] as const),
      )
      .then(([all, models]) => {
        setStatuses((s) => Object.fromEntries([...all.map((e) => [e.media, e] as const), ...Object.entries(s)]));
        setModels(models);
        if (models.downloading) setDownload((d) => d ?? { name: models.downloading!, fraction: 0 });
      })
      .catch(onError);
    return () => events.forEach((p) => p.then((f) => f()));
  }, [onError]);

  // This project's files with sound, and where their transcripts are.
  const work = useMemo(() => {
    const files = media.filter((m) => m.hasAudio);
    const of = (state: TranscriptStatus["state"]) => files.filter((m) => statuses[m.path]?.state === state);
    const working = files.map((m) => statuses[m.path]).find((s) => s?.state === "working");
    return {
      files,
      pending: of("queued").length + of("working").length,
      fraction: working?.state === "working" ? working.fraction : 0,
      needsModel: of("needsModel").length > 0,
      failed: of("failed"),
    };
  }, [media, statuses]);

  const startDownload = async (model: SpeechModel) => {
    const go = await ask(
      `Download the ${model.label} speech model (${megabytes(model.bytes)}) from Hugging Face? Transcription then runs on this computer; nothing is uploaded.`,
      { title: "Download speech model", okLabel: "Download", cancelLabel: "Cancel" },
    );
    if (!go) return;
    setDownload({ name: model.name, fraction: 0 });
    invoke<SpeechModels>("speech_model_download", { name: model.name })
      .then(setModels)
      .catch((e) => {
        setDownload(null);
        onError(e);
      });
  };

  const label = work.pending
    ? `Transcribing ${work.pending}${work.fraction > 0 ? ` · ${Math.floor(work.fraction * 100)}%` : ""}`
    : "Speech";
  const warn = (work.needsModel && work.files.length > 0) || work.failed.length > 0;

  return (
    <>
      <button
        onClick={() => setOpen(true)}
        className={warn ? "ghost warn" : "ghost"}
        title={
          work.needsModel
            ? "Download a speech model to transcribe this project's sound"
            : "Transcripts of what is said, for searching and for the agent"
        }
      >
        <Icon name="speech" /> {label}
        {warn ? " ⚠" : ""}
      </button>
      {open && (
        <div className="dialog-backdrop" onClick={() => setOpen(false)}>
          <div className="dialog" onClick={(e) => e.stopPropagation()} role="dialog" aria-label="Speech">
            <h2>Speech</h2>
            <p className="meta">
              Montague transcribes what is said in your media on this computer, so you and the agent can find and cut by
              words. Pick a model to download; bigger ones are more accurate and slower.
            </p>
            <ul className="model-list">
              {models?.models.map((m) => {
                const current = models.current === m.name;
                const downloading = download?.name === m.name;
                return (
                  <li key={m.name} className={current ? "current" : undefined}>
                    <div>
                      <strong>{m.label}</strong> <span className="meta">· {megabytes(m.bytes)}</span>
                      <div className="meta">{m.note}</div>
                    </div>
                    {downloading ? (
                      <span className="exporting">
                        <progress max={1} value={download.fraction} />
                        <button onClick={() => invoke("speech_model_cancel").catch(onError)}>Cancel</button>
                      </span>
                    ) : current ? (
                      <span className="meta">In use</span>
                    ) : m.installed ? (
                      <button onClick={() => invoke<SpeechModels>("speech_model_use", { name: m.name }).then(setModels).catch(onError)}>
                        Use
                      </button>
                    ) : (
                      <button onClick={() => startDownload(m)} disabled={download !== null}>
                        Download
                      </button>
                    )}
                  </li>
                );
              })}
            </ul>
            {work.files.length > 0 && (
              <>
                <h3>This project</h3>
                <ul className="transcript-list">
                  {work.files.map((m) => (
                    <li key={m.id}>
                      <span>{baseName(m.path)}</span>
                      <span className="meta">{describe(statuses[m.path])}</span>
                    </li>
                  ))}
                </ul>
              </>
            )}
            <div className="changeset-actions">
              <button onClick={() => setOpen(false)}>Done</button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

function describe(status: TranscriptStatus | undefined) {
  switch (status?.state) {
    case undefined:
    case "queued":
      return "Waiting";
    case "working":
      return `Transcribing ${Math.floor(status.fraction * 100)}%`;
    case "ready":
      return "Transcribed";
    case "noSound":
      return "No sound";
    case "needsModel":
      return "Needs a speech model";
    case "failed":
      return `Failed: ${status.error}`;
  }
}
