# Montague

An open-source, local-first agentic video editor. Drop in your footage, say
what you want, and review what the agent did before anything renders.

Montague doesn't ship its own AI. It drives the coding-agent CLI you already
have installed and signed in to (Claude Code, Codex, Gemini CLI), and gives it
a set of editing tools through a local MCP server. The CLI supplies the model;
Montague supplies the editor, the tools, and the taste.

## What it should do

- **Long-form YouTube:** tighten talking-head footage, cut silences and filler
  words, edit by editing the transcript, add captions, chapters, B-roll,
  music with ducking.
- **Motion graphics:** titles, lower thirds, animated callouts, illustrations
  and transitions, generated as editable vector scenes rather than baked
  pixels.
- **Short-form vertical:** find the best moments in a long video and turn them
  into 9:16 clips with reframing and burned-in captions.
- **Product demos and guides:** record your screen, mic and webcam, then
  polish the recording with automatic zooms on clicks, a smoothed cursor,
  spotlights and blurred sensitive details. Add a voiceover from a script
  (your own voice with a teleprompter, or text-to-speech from a provider you
  choose), translate it into other languages, and turn the same recording
  into a written step-by-step guide.
- **Thumbnails:** compose thumbnails from frames, cut-outs, text and
  illustrations.
- **Review, then render:** every agent action is a diff on the timeline that
  you accept or reject. Export MP4, or OpenTimelineIO for finishing in
  DaVinci Resolve, Premiere or Final Cut.

## Status

Milestone 0 preview spike: macOS video preview using FFmpeg decoding and a
native wgpu surface beneath the Tauri webview. Frames stay in Rust; the UI
receives playback state and timing statistics. Includes open/drop, play/pause,
scrubbing, and frame stepping. Audio plays through the default output device
and drives playback timing, with short audio snippets while scrubbing and a
volume control; recently decoded frames are cached so stepping and
scrubbing backward stay fast on long-GOP footage.

Basic editing works: import video and audio, a multi-track timeline, split,
delete and ripple delete, trimming and moving clips by dragging (with
snapping), detaching a clip's sound, undo and redo, and saving and opening
`.montague` project folders. During playback the next clip is opened and
positioned ahead of each cut. File → Export renders the timeline to an MP4
(H.264 and AAC) in the background. Video taller than 540 pixels gets a
small all-keyframe proxy in the background, and the preview switches to it
when it is ready, so seeking into long-GOP 4K footage stays quick; export
always reads the originals. Agent integration and transcription are not
implemented yet, and preview on other operating systems is not implemented
yet.

## Research basis and references

Planned local transcription, captions, and transcript editing will use
[whisper.cpp](https://github.com/ggml-org/whisper.cpp), a C/C++ implementation
of OpenAI's Whisper model described in Radford et al.,
[Robust Speech Recognition via Large-Scale Weak Supervision (2022)](https://arxiv.org/abs/2212.04356).
This integration is not implemented yet. Montague plans to use Whisper through
that dependency, rather than implement the paper itself.

## Development

Prerequisites: [Rust](https://rustup.rs), Node 22+, and FFmpeg, plus the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```sh
npm install
npm run tauri dev
```

Headless checks (no app window):

```sh
npm run build
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

Decoder integration tests generate temporary footage with the FFmpeg CLI and
skip when it is unavailable. To benchmark decoding and seeking without a window:

```sh
cargo run --release --manifest-path src-tauri/Cargo.toml --bin preview-bench -- /path/to/clip.mp4
```
