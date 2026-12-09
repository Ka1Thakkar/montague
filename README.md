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
- **Thumbnails:** compose thumbnails from frames, cut-outs, text and
  illustrations.
- **Review, then render:** every agent action is a diff on the timeline that
  you accept or reject. Export MP4, or OpenTimelineIO for finishing in
  DaVinci Resolve, Premiere or Final Cut.

## Status

Early scaffold.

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
