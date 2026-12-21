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

Video preview on macOS and Linux using FFmpeg decoding and wgpu, shown
beneath the Tauri webview: on macOS a native surface, on Linux a GTK drawing
area that the renderer draws into offscreen. Frames stay in Rust; the UI
receives playback state and timing statistics. Includes open/drop, play/pause,
J/K/L shuttle (up to 8× either way), scrubbing, and frame stepping. Audio plays through the default output device
and drives playback timing, with short audio snippets while scrubbing and a
volume control; recently decoded frames are cached so stepping and
scrubbing backward stay fast on long-GOP footage.

Basic editing works: import video and audio, a multi-track timeline, split,
delete and ripple delete, trimming and moving clips by dragging (with
snapping), detaching a clip's sound, undo and redo, and saving and opening
`.montague` project folders. Unsaved changes are copied aside every couple
of seconds, and offered back after a crash. During playback the next clip is opened and
positioned ahead of each cut. File → Export renders the timeline to an MP4
(H.264 and AAC) in the background. Video taller than 540 pixels gets a
small all-keyframe proxy in the background, and the preview switches to it
when it is ready, so seeking into long-GOP 4K footage stays quick; export
always reads the originals.

Agents edit through an MCP server on localhost: they read the timeline,
transcripts, silences and shots, look at frames as pictures (and note down
what they saw, so later sessions search their notes instead of looking again),
and their changes arrive as changesets you apply or reject. Claude Code runs
from the agent panel, in as many conversations as you like at once, each with
its own changeset and a state at a glance (working, waiting for you, done or
failed). The panel can pop out into a window of its own, as can the preview,
which goes full screen on any display with optional safe-area guides.
Window layouts are remembered for each arrangement of displays, and windows
on a display you unplug move to one that's still there.
Montague notifies you when an agent finishes in the background. Other MCP
apps can connect with a token. Speech is transcribed locally with
whisper.cpp, with word-level times, once you download a speech model from the
Speech dialog; agents can read and search the transcripts.

## Research basis and references

Local transcription uses
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) (through the
`whisper-rs` crate), a C/C++ implementation of OpenAI's Whisper model described
in Radford et al.,
[Robust Speech Recognition via Large-Scale Weak Supervision (2022)](https://arxiv.org/abs/2212.04356).
Montague uses Whisper through that dependency rather than implementing the
paper itself. Captions and transcript editing are planned.

## Development

Prerequisites: [Rust](https://rustup.rs), Node 22+, FFmpeg, and CMake (to
build whisper.cpp), plus the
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
skip when it is unavailable. The transcription test also needs macOS's `say`
and a whisper.cpp model: set `MONTAGUE_WHISPER_MODEL` to a GGML file (the tiny
one is enough), or it is skipped. The renderer tests need a GPU, or a software
one such as Mesa's lavapipe on Linux. The Linux drawing-area test needs a
display (`xvfb-run` will do) and is skipped without one. The end-to-end test (`tests/end_to_end.rs`) imports a generated talk, has an
agent cut its silences over the MCP server, applies the changeset, saves,
reopens and exports, then checks the file frame by frame and the sound
against the picture. A 36-second version runs with the other tests. The full
version, a 20-minute 4K talk, and one that hands the job to the real Claude
Code (using your sign-in) run only when asked:

```sh
cargo test --release --manifest-path src-tauri/Cargo.toml --test end_to_end -- --ignored long
MONTAGUE_E2E_AGENT=claude cargo test --manifest-path src-tauri/Cargo.toml --test end_to_end -- --ignored claude
```

To benchmark decoding and seeking without a window:

```sh
cargo run --release --manifest-path src-tauri/Cargo.toml --bin preview-bench -- /path/to/clip.mp4
```
