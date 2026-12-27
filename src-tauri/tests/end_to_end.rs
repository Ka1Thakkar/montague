//! Milestone 1 from start to finish, without a window: import a talk, have
//! an agent find the silences and propose cutting them over the MCP server,
//! apply its changeset, save and reopen the project, export, and check the
//! file that comes out.
//!
//! The talk is generated with the `ffmpeg` CLI. Every frame shows its own
//! frame number as 16 black or white stripes, so the export can be checked
//! frame by frame against the source, and the sound is tone where the talk
//! "speaks" and faint noise elsewhere.
//!
//! - `a_short_talk_loses_its_silences` runs with the other tests (36 s at
//!   320×180) and is skipped without `ffmpeg`.
//! - `a_long_4k_talk_loses_its_silences` is the milestone's own check (20
//!   minutes at 3840×2160). It takes a while, so it is ignored by default:
//!   `cargo test --release --test end_to_end -- --ignored long`.
//! - `claude_code_cuts_the_silences` hands the job to the real Claude Code
//!   with the prompt "Cut the silences." It uses your sign-in, so it runs
//!   only when asked: `MONTAGUE_E2E_AGENT=claude cargo test --test
//!   end_to_end -- --ignored claude_code_cuts`.
//! - `a_real_agent_makes_the_cards_a_script_asks_for` has it build a first cut
//!   of the script in `MONTAGUE_E2E_SCRIPT`, read out word for word.
//! - `a_real_agent_finds_three_shorts` has it find shorts in the same.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use common::{TestDesk, call, ffmpeg_available, post};
use montague_lib::adapter::{self, AgentEvent};
use montague_lib::connections::{Cli, Connection, DEFAULT_MODEL};
use montague_lib::export::{Options, export};
use montague_lib::index::loudness;
use montague_lib::index::transcript::{Segment, Status, Transcript, Transcripts, Word};
use montague_lib::mcp::{self, Callers};
use montague_lib::preview::VideoFrame;
use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;
use montague_lib::project::session::Session;
use serde_json::{Value, json};

mod common;

const FPS: f64 = 30.0;
/// The talk repeats every 12 s: quiet for a second, then speech with a long
/// pause and a short one between, then quiet to the end of the 12 s.
const PERIOD: f64 = 12.0;
const SPEECH: [(f64, f64); 3] = [(1.0, 4.0), (5.2, 7.2), (7.5, 10.5)];
/// Stripes per frame: enough for 65 536 frames, 36 minutes at 30 fps.
const BITS: u32 = 16;
/// What find_silences uses unless told otherwise.
const THRESHOLD_DB: f32 = -40.0;
const MIN_SILENCE: f64 = 0.5;
const PADDING: f64 = 0.1;

struct Talk {
    path: PathBuf,
    duration: f64,
    width: u32,
    height: u32,
}

impl Talk {
    /// Where it speaks, seconds.
    fn speech(&self) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut base = 0.0;
        while base < self.duration {
            for (a, b) in SPEECH {
                if base + a < self.duration {
                    out.push((base + a, (base + b).min(self.duration)));
                }
            }
            base += PERIOD;
        }
        out
    }

    fn speaking(&self, t: f64) -> bool {
        self.speech().iter().any(|&(a, b)| t >= a && t < b)
    }

    /// The silences find_silences should report with its defaults: the
    /// quiet stretches of half a second or more, shrunk by the padding
    /// except at the ends of the file. The short pause stays.
    fn expected_silences(&self) -> Vec<(f64, f64)> {
        let mut quiet = Vec::new();
        let mut from = 0.0;
        for (a, b) in self.speech() {
            if a > from {
                quiet.push((from, a));
            }
            from = b;
        }
        if from < self.duration {
            quiet.push((from, self.duration));
        }
        quiet
            .into_iter()
            .filter(|(a, b)| b - a >= MIN_SILENCE)
            .map(|(a, b)| {
                let a = if a == 0.0 { a } else { a + PADDING };
                let b = if b >= self.duration { b } else { b - PADDING };
                (a, b)
            })
            .collect()
    }
}

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a talk of `duration` seconds at `width`×`height`, 30 fps, H.264
/// with a long GOP and AAC sound, as a camera would.
fn make_talk(name: &str, duration: f64, width: u32, height: u32) -> Talk {
    let path = dir().join(format!("{name}.mp4"));
    let speech: Vec<String> = SPEECH.iter().map(|(a, b)| format!("between(mod(t,{PERIOD}),{a},{b})")).collect();
    // Speech: a tone with a syllable-like wobble. Elsewhere: noise near
    // -50 dBFS, like a quiet room, so silence isn't digital zero.
    let sound = format!(
        "aevalsrc='0.005*(2*random(0)-1)+if({},0.5*sin(2*PI*220*t)*(0.65+0.35*sin(2*PI*4*t)),0)':s=48000:c=mono:d={duration}",
        speech.join("+")
    );
    // The frame number in binary, stripe k (from the left) being bit k:
    // drawn small and scaled up without smoothing, which is quick at 4K.
    let picture = format!(
        "color=c=black:size=64x36:rate={FPS}:duration={duration},format=yuv420p,\
         geq=lum='if(mod(floor(N/pow(2,floor(X*{BITS}/W))),2),235,16)':cb=128:cr=128,\
         scale={width}:{height}:flags=neighbor"
    );
    let started = Instant::now();
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "300", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-b:a", "128k", "-t", &duration.to_string()])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    eprintln!("made {} in {:.1} s", path.display(), started.elapsed().as_secs_f64());
    Talk { path, duration, width, height }
}

/// The frame number a frame shows, read from the middle of each stripe.
fn frame_number(frame: &VideoFrame) -> u64 {
    let y = &frame.planes[0];
    let row = y.height / 2;
    (0..BITS)
        .filter(|k| {
            let x = (2 * k + 1) * y.width / (2 * BITS);
            y.data[(row * y.stride + x) as usize] > 125
        })
        .map(|k| 1u64 << k)
        .sum()
}

/// What the agent did, as the tests see it afterwards.
struct Agent {
    /// The silences it was told about, when the test played the agent.
    silences: Option<Vec<(f64, f64)>>,
}

/// Imports the talk, lets `agent` work through the MCP server, applies the
/// changeset it leaves, saves, reopens, exports and checks the result.
async fn cut_the_silences<F, Fut>(talk: &Talk, agent: F) -> PathBuf
where
    F: FnOnce(std::net::SocketAddr, &'static str) -> Fut,
    Fut: std::future::Future<Output = Agent>,
{
    decode::init().unwrap();
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&talk.path).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    const TOKEN: &str = "e2e-token";
    callers.allow(TOKEN, "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();

    let started = Instant::now();
    let did = agent(server.addr, TOKEN).await;
    eprintln!("agent done in {:.1} s", started.elapsed().as_secs_f64());
    server.stop();

    // The user applies the agent's changeset.
    let applied = {
        let mut session = desk.session.lock().unwrap();
        let changesets = session.changesets().to_vec();
        assert_eq!(changesets.len(), 1, "one changeset from the agent");
        assert!(!changesets[0].proposals.is_empty(), "the changeset proposes something");
        session.apply_changeset(changesets[0].id, None).unwrap();
        assert!(session.changesets().is_empty(), "applied changesets leave the list");
        session.project().clone()
    };

    // Saved and opened again, the project is the same.
    let saved = desk.session.lock().unwrap().save(Some(&dir().join(format!("{}.montague", stem(talk))))).unwrap();
    let reopened = Session::open(&saved).unwrap().project().clone();
    assert_eq!(reopened, applied, "the project survives saving and opening");

    let out = dir().join(format!("{}-cut.mp4", stem(talk)));
    let started = Instant::now();
    let exported = export(Arc::new(reopened), &out, &Options::default(), &mut |_| true).unwrap();
    eprintln!("exported {} frames with {} in {:.1} s", exported.frames, exported.encoder, started.elapsed().as_secs_f64());
    assert_eq!((exported.width, exported.height), (talk.width, talk.height));

    check_export(talk, &out, Some(exported.frames), did.silences.as_deref());
    out
}

fn stem(talk: &Talk) -> String {
    talk.path.file_stem().unwrap().to_string_lossy().into_owned()
}

/// Checks the exported file against the talk:
/// - every frame of speech is there, once and in order;
/// - nothing is left of the silences beyond the room tone kept next to the
///   speech, and no silence of half a second or more remains;
/// - the sound plays with the picture: loud exactly where the frame on
///   screen is one of speech.
fn check_export(talk: &Talk, out: &Path, frames: Option<u64>, silences: Option<&[(f64, f64)]>) {
    let started = Instant::now();
    let (mut source, info) = FrameSource::open(out).unwrap();
    assert_eq!((info.width, info.height), (talk.width, talk.height));
    let mut shown = vec![frame_number(&source.seek(0.0).unwrap().expect("a first frame").frame)];
    while let Some(f) = source.next(None).unwrap() {
        shown.push(frame_number(&f));
    }
    eprintln!("read {} frames back in {:.1} s", shown.len(), started.elapsed().as_secs_f64());
    if let Some(frames) = frames {
        assert_eq!(shown.len() as u64, frames, "one frame in the file per frame exported");
    }

    // In order, each source frame at most once.
    if let Some(w) = shown.windows(2).find(|w| w[1] <= w[0]) {
        panic!("source frame {} follows {}", w[1], w[0]);
    }
    // Every frame of speech, leaving a frame's slack at each edge.
    let speech = talk.speech();
    for &(a, b) in &speech {
        let (first, last) = ((a * FPS).ceil() as u64 + 1, (b * FPS).floor() as u64 - 1);
        for n in first..=last {
            assert!(shown.binary_search(&n).is_ok(), "speech frame {n} ({:.2} s) is missing", n as f64 / FPS);
        }
    }
    // What stays of the quiet: the short pauses and some room tone at each
    // edge of the speech, no more.
    let pauses = talk.duration / PERIOD * (SPEECH[2].0 - SPEECH[1].1);
    let spoken: f64 = speech.iter().map(|(a, b)| b - a).sum();
    let allowed = spoken + pauses + 2.0 * (PADDING + 0.05) * speech.len() as f64;
    let length = shown.len() as f64 / FPS;
    assert!(length <= allowed, "{length:.2} s exported, at most {allowed:.2} s expected");

    if let Some(silences) = silences {
        // Exactly what cutting those silences leaves.
        let cut: f64 = silences.iter().map(|(a, b)| b - a).sum();
        let expected = talk.duration - cut;
        let slack = (silences.len() as f64 + 1.0) / FPS;
        assert!((length - expected).abs() <= slack, "{length:.3} s exported, {expected:.3} s expected");
        for &n in &shown {
            let t = n as f64 / FPS;
            assert!(!silences.iter().any(|&(a, b)| t > a + 1.0 / FPS && t < b - 1.0 / FPS), "frame {n} ({t:.2} s) was in a cut silence");
        }
    }

    // The sound, in the 10 ms windows that find_silences uses.
    let db = loudness::measure(out, &mut |_| true).unwrap().expect("the export has sound");
    let left = db.silences(THRESHOLD_DB, MIN_SILENCE, 0.0);
    assert!(left.is_empty(), "silences left in the export: {left:?}");
    let window = loudness::WINDOW_SECS;
    let mut checked = 0;
    let mut wrong = Vec::new();
    for (w, level) in db.db.iter().enumerate() {
        let t = (w as f64 + 0.5) * window;
        let i = (t * FPS) as usize;
        if i == 0 || i + 1 >= shown.len() {
            continue;
        }
        // Skip the frames either side of a cut, where sound and picture
        // change together.
        if shown[i - 1] + 1 != shown[i] || shown[i] + 1 != shown[i + 1] {
            continue;
        }
        let s = shown[i] as f64 / FPS + (t - i as f64 / FPS);
        // And the edges of speech in the source, where the level ramps.
        if speech.iter().any(|&(a, b)| (s - a).abs() < 0.05 || (s - b).abs() < 0.05) {
            continue;
        }
        checked += 1;
        let loud = *level > -35.0;
        let quiet = *level < THRESHOLD_DB;
        if talk.speaking(s) && !loud || !talk.speaking(s) && !quiet {
            wrong.push(format!("{t:.2} s (source {s:.2} s): {level:.1} dB"));
        }
    }
    assert!(checked as f64 > length / window * 0.5, "only {checked} windows checked");
    assert!(wrong.is_empty(), "sound out of step with the picture at {} of {checked} windows: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

/// The agent's steps for "cut the silences", as a script: read the
/// timeline, find the silences, propose cutting them all, name the
/// changeset. Checks what the tools report on the way.
async fn scripted_agent(talk: &Talk, addr: std::net::SocketAddr, token: &str) -> Agent {
    let timeline = call(addr, token, "get_timeline", json!({})).await.unwrap();
    assert!((timeline["duration"].as_f64().unwrap() - talk.duration).abs() < 0.05, "{timeline}");
    let media = timeline["media"][0]["id"].as_u64().unwrap();

    let found = call(addr, token, "find_silences", json!({"media": media})).await.unwrap();
    let silences: Vec<(f64, f64)> =
        found["silences"].as_array().unwrap().iter().map(|s| (s["start"].as_f64().unwrap(), s["end"].as_f64().unwrap())).collect();
    let expected = talk.expected_silences();
    assert_eq!(silences.len(), expected.len(), "found {silences:?}, expected {expected:?}");
    for (got, want) in silences.iter().zip(&expected) {
        assert!((got.0 - want.0).abs() < 0.05 && (got.1 - want.1).abs() < 0.05, "found {got:?}, expected {want:?}");
    }

    let ranges: Vec<Value> = silences.iter().map(|(a, b)| json!({"start": a, "end": b})).collect();
    let label = format!("Cut {} silences", silences.len());
    call(addr, token, "cut_media_ranges", json!({"media": media, "ranges": ranges, "label": label})).await.unwrap();
    call(addr, token, "name_changeset", json!({"title": "Cut the silences"})).await.unwrap();

    let staged = call(addr, token, "get_timeline", json!({})).await.unwrap();
    assert_eq!(staged["changeset"]["title"], "Cut the silences");
    Agent { silences: Some(silences) }
}

#[tokio::test]
async fn a_short_talk_loses_its_silences() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let talk = make_talk("short-talk", 3.0 * PERIOD, 320, 180);
    cut_the_silences(&talk, |addr, token| scripted_agent(&talk, addr, token)).await;
}

/// Makes a damaged copy of `from` with the `ffmpeg` CLI.
fn damage(from: &Path, name: &str, args: &[&str]) -> PathBuf {
    let path = dir().join(name);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args.iter().map(|a| if *a == "IN" { from.as_os_str() } else { std::ffi::OsStr::new(a) }))
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    path
}

/// The check isn't a rubber stamp: a good export passes, and copies of it
/// with the silences left in, the sound out of step, or speech missing fail.
#[tokio::test]
async fn the_check_turns_down_a_bad_export() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let talk = make_talk("check-talk", 3.0 * PERIOD, 320, 180);
    let good = cut_the_silences(&talk, |addr, token| scripted_agent(&talk, addr, token)).await;
    let late_sound = damage(&good, "late-sound.mp4", &["-i", "IN", "-itsoffset", "0.25", "-i", "IN", "-map", "0:v", "-map", "1:a", "-c", "copy"]);
    let gap = "between(t,8,9)";
    let filter = format!("[0:v]select='not({gap})',setpts=N/30/TB[v];[0:a]aselect='not({gap})',asetpts=N/SR/TB[a]");
    let missing = damage(&good, "missing-speech.mp4", &["-i", "IN", "-filter_complex", &filter, "-map", "[v]", "-map", "[a]", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"]);
    for (what, bad) in [("the silences left in", talk.path.clone()), ("the sound late", late_sound), ("speech missing", missing)] {
        let refused = std::panic::catch_unwind(|| check_export(&talk, &bad, None, None));
        assert!(refused.is_err(), "an export with {what} passed the check");
    }
}

#[tokio::test]
#[ignore = "20 minutes of 4K: run with --ignored, in release"]
async fn a_long_4k_talk_loses_its_silences() {
    assert!(ffmpeg_available(), "needs ffmpeg");
    let talk = make_talk("long-talk", 100.0 * PERIOD, 3840, 2160);
    cut_the_silences(&talk, |addr, token| scripted_agent(&talk, addr, token)).await;
}

/// The model a live agent test runs, from `MONTAGUE_E2E_MODEL`; the
/// account's default when unset.
fn chosen_model() -> String {
    std::env::var("MONTAGUE_E2E_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into())
}

/// Its effort, from `MONTAGUE_E2E_EFFORT`.
fn chosen_effort() -> Option<String> {
    std::env::var("MONTAGUE_E2E_EFFORT").ok()
}

#[tokio::test]
#[ignore = "runs the real Claude Code: set MONTAGUE_E2E_AGENT=claude and pass --ignored"]
async fn claude_code_cuts_the_silences() {
    if std::env::var("MONTAGUE_E2E_AGENT").as_deref() != Ok("claude") {
        eprintln!("skipping: set MONTAGUE_E2E_AGENT=claude to run Claude Code");
        return;
    }
    assert!(ffmpeg_available(), "needs ffmpeg");
    let cli = adapter::find_cli("claude").expect("Claude Code is installed");
    let talk = make_talk("agent-talk", 3.0 * PERIOD, 320, 180);
    cut_the_silences(&talk, |addr, token| async move {
        let work = dir().join("agent-workdir");
        std::fs::create_dir_all(&work).unwrap();
        let config = dir().join("agent-mcp.json");
        let url = format!("http://{addr}/mcp");
        std::fs::write(&config, adapter::mcp_config(&url, token).to_string()).unwrap();
        let events = tokio::task::spawn_blocking(move || {
            let connection = Connection {
                id: "e2e".into(),
                cli: Cli::Claude,
                label: "Claude Code".into(),
                folder: None,
                model: chosen_model(),
                effort: chosen_effort(),
                models: Vec::new(),
            };
            let mut child = adapter::claude_command(&cli, &connection, "Cut the silences.", &config, None, &work).spawn().expect("start claude");
            let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut events = Vec::new();
            for line in stdout.lines() {
                for event in adapter::claude_events(&line.unwrap()) {
                    eprintln!("{event:?}");
                    events.push(event);
                }
            }
            let mut stderr = String::new();
            std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
            assert!(child.wait().unwrap().success(), "claude failed: {stderr}");
            events
        })
        .await
        .unwrap();
        match events.last() {
            Some(AgentEvent::Finished { error: None, .. }) => {}
            other => panic!("the run didn't finish cleanly: {other:?}"),
        }
        let used = |tool: &str| events.iter().any(|e| matches!(e, AgentEvent::ToolCall { tool: t, .. } if t == tool));
        assert!(used("find_silences"), "the agent looked for silences");
        Agent { silences: None }
    })
    .await;
}

#[tokio::test]
#[ignore = "runs the real Codex: set MONTAGUE_E2E_AGENT=codex and pass --ignored"]
async fn codex_cuts_the_silences() {
    if std::env::var("MONTAGUE_E2E_AGENT").as_deref() != Ok("codex") {
        eprintln!("skipping: set MONTAGUE_E2E_AGENT=codex to run Codex");
        return;
    }
    assert!(ffmpeg_available(), "needs ffmpeg");
    let cli = adapter::find_cli("codex").expect("Codex is installed");
    let talk = make_talk("codex-talk", 3.0 * PERIOD, 320, 180);
    cut_the_silences(&talk, |addr, token| {
        let token = token.to_string();
        async move {
            let work = dir().join("codex-workdir");
            std::fs::create_dir_all(&work).unwrap();
            let url = format!("http://{addr}/mcp");
            let events = tokio::task::spawn_blocking(move || {
                let connection = Connection {
                    id: "e2e".into(),
                    cli: Cli::Codex,
                    label: "Codex".into(),
                    folder: None,
                    model: chosen_model(),
                    effort: chosen_effort().or(Some("low".into())),
                    models: Vec::new(),
                };
                let (mut command, input) = adapter::codex_command(&cli, &connection, "Cut the silences.", &url, None, &work);
                let mut child = command.env(adapter::CODEX_TOKEN_VAR, &token).spawn().expect("start codex");
                std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
                let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
                let mut events = Vec::new();
                for line in stdout.lines() {
                    let line = line.unwrap();
                    let parsed = adapter::codex_events(&line);
                    if parsed.is_empty() {
                        eprintln!("(unread) {line}");
                    }
                    for event in parsed {
                        eprintln!("{event:?}");
                        events.push(event);
                    }
                }
                let mut stderr = String::new();
                std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
                assert!(child.wait().unwrap().success(), "codex failed: {stderr}");
                events
            })
            .await
            .unwrap();
            match events.last() {
                Some(AgentEvent::Finished { error: None, .. }) => {}
                other => panic!("the run didn't finish cleanly: {other:?}"),
            }
            assert!(matches!(events.first(), Some(AgentEvent::Started { .. })), "the session's id came first");
            let used = |tool: &str| events.iter().any(|e| matches!(e, AgentEvent::ToolCall { tool: t, .. } if t == tool));
            assert!(used("find_silences"), "the agent looked for silences");
            Agent { silences: None }
        }
    })
    .await;
}

/// A plain picture and a quiet tone, `duration` seconds long.
fn make_backdrop(name: &str, duration: f64) -> PathBuf {
    let path = dir().join(format!("{name}.mp4"));
    let picture = format!("color=c=0x3a4a5a:size=640x360:rate=25:duration={duration}");
    let sound = format!("sine=frequency=220:sample_rate=48000:duration={duration}");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    path
}

/// The script read out word for word: 0.35 s a word, and a breath after each
/// sentence.
fn read_out(script: &montague_lib::script::Script) -> Transcript {
    let mut segments: Vec<Segment> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut t = 0.5;
    for (i, w) in script.words.iter().enumerate() {
        words.push(Word { start: t, end: t + 0.3, text: format!(" {}", w.text), p: 0.95 });
        t += 0.35;
        let ends = w.text.trim_end_matches(['"', '”', '*', ')']).ends_with(['.', '!', '?', '…']);
        if ends || i + 1 == script.words.len() {
            let words = std::mem::take(&mut words);
            let text = words.iter().map(|w| w.text.as_str()).collect();
            segments.push(Segment { start: words[0].start, end: words[words.len() - 1].end, text, words });
            t += 0.7;
        }
    }
    Transcript { language: "en".into(), model: "cached".into(), segments }
}

/// A project with only a script being read out in it, and the server that lets
/// an agent at it.
struct ReadOut {
    name: &'static str,
    desk: Arc<TestDesk>,
    transcript: Transcript,
    transcripts: Arc<Transcripts>,
    server: mcp::Server,
}

const TOKEN: &str = "e2e-token";

impl ReadOut {
    async fn start(name: &'static str, source: &str) -> Self {
        let transcript = read_out(&montague_lib::script::parse(source));
        decode::init().unwrap();
        let path = make_backdrop(&format!("{name}-read-out"), transcript.segments.last().expect("something spoken").end + 1.0);
        let cache = dir().join(format!("{name}-transcripts"));
        std::fs::create_dir_all(&cache).unwrap();
        let key = montague_lib::index::cache_key(&path).unwrap();
        std::fs::write(cache.join(format!("{key}.cached.json")), serde_json::to_vec(&Some(&transcript)).unwrap()).unwrap();
        let transcripts = Transcripts::start(cache, |_| {});
        transcripts.set_model(Some(("cached".into(), "/nowhere/model.bin".into())));
        let desk = Arc::new(TestDesk { transcripts: Some(transcripts.clone()), ..TestDesk::default() });
        desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
        transcripts.request(&path);
        assert_eq!(transcripts.wait(&path, std::time::Duration::from_secs(10)), Some(Status::Ready));
        let callers = Arc::new(Callers::default());
        callers.allow(TOKEN, "Agent");
        let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
        Self { name, desk, transcript, transcripts, server }
    }

    /// Runs the real agent with `prompt` until it is done.
    async fn ask(&self, prompt: String) {
        let cli = adapter::find_cli("claude").expect("Claude Code is installed");
        let work = dir().join(format!("{}-agent-workdir", self.name));
        std::fs::create_dir_all(&work).unwrap();
        let config = dir().join(format!("{}-agent-mcp.json", self.name));
        std::fs::write(&config, adapter::mcp_config(&format!("http://{}/mcp", self.server.addr), TOKEN).to_string()).unwrap();
        let last = tokio::task::spawn_blocking(move || {
            let connection = Connection {
                id: "e2e".into(),
                cli: Cli::Claude,
                label: "Claude Code".into(),
                folder: None,
                model: chosen_model(),
                effort: chosen_effort(),
                models: Vec::new(),
            };
            let mut child = adapter::claude_command(&cli, &connection, &prompt, &config, None, &work).spawn().expect("start claude");
            let mut last = None;
            for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
                for event in adapter::claude_events(&line.unwrap()) {
                    eprintln!("{event:?}");
                    last = Some(event);
                }
            }
            let mut stderr = String::new();
            std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
            assert!(child.wait().unwrap().success(), "claude failed: {stderr}");
            last
        })
        .await
        .unwrap();
        assert!(matches!(last, Some(AgentEvent::Finished { error: None, .. })), "the run didn't finish cleanly: {last:?}");
    }

    fn stop(self) {
        self.server.stop();
        self.transcripts.stop();
    }
}

/// Milestone check for cue cards: one run of the real agent, asked for a
/// first cut as the app asks, leaves a card for every text and card cue of
/// the script in `MONTAGUE_E2E_SCRIPT`, and lists the scenes it drew. With
/// `MONTAGUE_E2E_OUT`, frames of each are left in that folder as base64 JPEG.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs a real agent: set MONTAGUE_E2E_AGENT and MONTAGUE_E2E_SCRIPT, and pass --ignored"]
async fn a_real_agent_makes_the_cards_a_script_asks_for() {
    let (Ok("claude"), Ok(script)) = (std::env::var("MONTAGUE_E2E_AGENT").as_deref(), std::env::var("MONTAGUE_E2E_SCRIPT")) else {
        eprintln!("skipping: set MONTAGUE_E2E_AGENT and MONTAGUE_E2E_SCRIPT=<file>");
        return;
    };
    assert!(ffmpeg_available(), "needs ffmpeg");
    let source = std::fs::read_to_string(script).expect("the script");
    let read_out = ReadOut::start("cue", &source).await;
    let desk = &read_out.desk;
    let id = desk.session.lock().unwrap().add_script("Launch", &source).unwrap();
    let addr = read_out.server.addr;

    // As the app's "Build first cut" asks.
    let prompt = format!(
        "Build a first cut from the script “Launch” (id {}).\n\nRead it and say what each cue is. Line it up with the takes, choose the best take of every line, and assemble them in script order. Make a card for each text and card cue, and draw a scene for each illustration cue that text and shapes can show. Then tell me which lines have no good take, which shots I still need to supply, and anything else you weren't sure about.",
        id.0
    );
    read_out.ask(prompt).await;

    // Applied as the user would, then read back.
    {
        let mut session = desk.session.lock().unwrap();
        for change in session.changesets().iter().map(|c| c.id).collect::<Vec<_>>() {
            session.apply_changeset(change, None).unwrap();
        }
    }
    let timeline = call(addr, TOKEN, "get_timeline", json!({})).await.unwrap();
    let clips: Vec<&Value> = timeline["tracks"].as_array().unwrap().iter().flat_map(|t| t["clips"].as_array().unwrap()).collect();
    let read = call(addr, TOKEN, "read_script", json!({ "script": id.0 })).await.unwrap();
    let mut without = Vec::new();
    let mut wanted = 0;
    for cue in read["cues"].as_array().unwrap() {
        let cards = cue["cards"].as_array().unwrap();
        eprintln!("cue {} [{}] {}: cards {cards:?}", cue["number"], cue["type"], cue["text"]);
        if cue["type"] == "text" || cue["type"] == "card" {
            wanted += 1;
            if cards.is_empty() {
                without.push(cue["number"].clone());
            }
        }
        for card in cards {
            let clip = clips.iter().find(|c| c["id"] == *card).expect("the card is on the timeline");
            let drawn = !clip["scene"].is_null();
            let shows = if drawn { call(addr, TOKEN, "get_scene", json!({ "clip": card })).await.unwrap()["scene"].clone() } else { clip["card"].clone() };
            eprintln!("    {} to {}: {shows}", clip["start"], clip["end"]);
            if let Ok(out) = std::env::var("MONTAGUE_E2E_OUT") {
                let (start, end) = (clip["start"].as_f64().unwrap(), clip["end"].as_f64().unwrap());
                let parts: &[f64] = if drawn { &[0.2, 0.4, 0.6, 0.85] } else { &[0.8] };
                let args = json!({ "times": parts.iter().map(|p| start + (end - start) * p).collect::<Vec<_>>(), "width": 960 });
                let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_frames", "arguments": args}});
                let reply: Value = serde_json::from_str(post(addr, Some(TOKEN), &[], body).await.1.trim()).unwrap();
                for i in 0..parts.len() {
                    let picture = reply["result"]["content"][i * 2 + 1]["data"].as_str().unwrap_or_else(|| panic!("no frame: {reply}"));
                    std::fs::write(Path::new(&out).join(format!("cue-{}-{i}.b64", cue["number"])), picture).unwrap();
                }
            }
        }
    }
    read_out.stop();
    assert!(wanted > 0, "the agent found text and card cues");
    assert!(without.is_empty(), "of {wanted} text and card cues, these have no card: {without:?}");
}

/// Milestone check for finding shorts: one run of the real agent, asked as the
/// app asks, proposes three shorts under a minute that hold only whole
/// sentences of the script in `MONTAGUE_E2E_SCRIPT`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs a real agent: set MONTAGUE_E2E_AGENT and MONTAGUE_E2E_SCRIPT, and pass --ignored"]
async fn a_real_agent_finds_three_shorts() {
    let (Ok("claude"), Ok(script)) = (std::env::var("MONTAGUE_E2E_AGENT").as_deref(), std::env::var("MONTAGUE_E2E_SCRIPT")) else {
        eprintln!("skipping: set MONTAGUE_E2E_AGENT and MONTAGUE_E2E_SCRIPT=<file>");
        return;
    };
    assert!(ffmpeg_available(), "needs ffmpeg");
    let read_out = ReadOut::start("shorts", &std::fs::read_to_string(script).expect("the script")).await;
    // The app's own prompt, so that it is what is checked.
    let app = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/App.tsx")).unwrap();
    let prompt = app.split_once("const FIND_SHORTS = `").and_then(|(_, rest)| rest.split_once('`')).expect("the prompt").0;
    read_out.ask(prompt.into()).await;

    {
        let session = read_out.desk.session.lock().unwrap();
        let proposed: Vec<_> = session.changesets().iter().filter(|c| c.makes.is_some()).collect();
        for c in &proposed {
            let short = c.makes.as_ref().unwrap();
            let project = session.staged(c.id).unwrap();
            let clips: Vec<_> = project.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.sound).collect();
            let heard = |w: &Word| clips.iter().any(|c| (c.source_in.as_secs_f64()..c.source_out().as_secs_f64()).contains(&((w.start + w.end) / 2.0)));
            eprintln!("{} ({:.1} s): {}", short.name, short.length, c.proposals.iter().map(|p| p.label.as_str()).collect::<Vec<_>>().join("; "));
            assert!(short.length > 5.0 && short.length < 60.0, "{} is {} s", short.name, short.length);
            assert!(c.proposals.iter().all(|p| p.conflict.is_none()));
            assert!(project.subtitles().is_some(), "{} has subtitles", short.name);
            for s in &read_out.transcript.segments {
                let said = s.words.iter().filter(|w| heard(w)).count();
                assert!(said == 0 || said == s.words.len(), "{} has part of a sentence: {}", short.name, s.text);
                if said > 0 {
                    eprintln!("   {}", s.text);
                }
            }
        }
        assert_eq!(proposed.len(), 3, "three shorts");
    }
    read_out.stop();
}
