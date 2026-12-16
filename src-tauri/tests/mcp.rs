//! The MCP server over real HTTP: tokens are required, reads are free, and
//! changes become proposals in the caller's own changeset. Footage is
//! generated with the `ffmpeg` CLI; the tests are skipped when it isn't
//! installed.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use montague_lib::index::Index;
use montague_lib::index::transcript::{Segment, Status, Transcript, Transcripts, Word};
use montague_lib::mcp::{self, Callers, Changed, Desk};
use montague_lib::preview::decode;
use montague_lib::project::session::Session;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Default)]
struct TestDesk {
    session: Mutex<Session>,
    index: Index,
    transcripts: Option<Arc<Transcripts>>,
    changes: AtomicUsize,
}

impl Desk for TestDesk {
    fn with_session(&self, f: &mut dyn FnMut(&mut Session) -> Changed) {
        if f(&mut self.session.lock().unwrap()) != Changed::Nothing {
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn index(&self) -> &Index {
        &self.index
    }

    fn transcripts(&self) -> Option<&Transcripts> {
        self.transcripts.as_deref()
    }
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// 6 s: a tone, quiet from 2 to 3.5 s, a tone, quiet from 5 s.
/// Made once and shared: tests run in parallel, and rewriting the file under
/// another test changes it as far as the index is concerned.
fn footage() -> std::path::PathBuf {
    static MADE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    MADE.get_or_init(make_footage).clone()
}

fn make_footage() -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-mcp-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("talk.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc=size=160x120:rate=25", "-t", "6"])
        .args(["-f", "lavfi", "-i", "aevalsrc=if(lt(t\\,2)+between(t\\,3.5\\,5)\\,0.5*sin(2*PI*300*t)\\,0):s=48000", "-t", "6"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success());
    path
}

/// One JSON-RPC call over HTTP/1.1. Returns the status and the body.
async fn post(addr: std::net::SocketAddr, token: Option<&str>, extra: &[(&str, &str)], body: Value) -> (u16, String) {
    let body = body.to_string();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(t) = token {
        request.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    for (k, v) in extra {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&body);
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let status = response[9..12].parse().unwrap();
    let body = response.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

/// Calls a tool and returns its result (structured content), or the error
/// text when the tool refused.
async fn call(addr: std::net::SocketAddr, token: &str, tool: &str, args: Value) -> Result<Value, String> {
    let (status, body) =
        post(addr, Some(token), &[], json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}})).await;
    assert_eq!(status, 200, "{body}");
    let reply: Value = serde_json::from_str(body.trim()).unwrap_or_else(|e| panic!("{e}: {body}"));
    let result = &reply["result"];
    assert!(result.is_object(), "{reply}");
    if result["isError"] == json!(true) {
        Err(result["content"][0]["text"].as_str().unwrap_or_default().to_string())
    } else {
        Ok(result["structuredContent"].clone())
    }
}

#[tokio::test]
async fn an_agent_reads_finds_silences_and_proposes_cuts() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
    let before = desk.session.lock().unwrap().project().clone();

    let callers = Arc::new(Callers::default());
    callers.allow("secret-a", "Claude Code");
    callers.allow("secret-b", "Other agent");
    let server = mcp::serve(desk.clone(), callers.clone(), 0).await.unwrap();
    let addr = server.addr;
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}});

    // No token, a wrong token, or a browser: turned away.
    assert_eq!(post(addr, None, &[], init.clone()).await.0, 401);
    assert_eq!(post(addr, Some("secret-c"), &[], init.clone()).await.0, 401);
    assert_ne!(post(addr, Some("secret-a"), &[("Origin", "http://evil.example")], init.clone()).await.0, 200);
    let (status, body) = post(addr, Some("secret-a"), &[], init).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("montague"), "{body}");

    let (_, tools) = post(addr, Some("secret-a"), &[], json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    for name in ["get_timeline", "find_silences", "cut_media_ranges", "split_clips", "delete_clips", "trim_clip", "move_clips", "name_changeset"] {
        assert!(tools.contains(name), "{name} missing from {tools}");
    }

    let timeline = call(addr, "secret-a", "get_timeline", json!({})).await.unwrap();
    let media = timeline["media"][0]["id"].as_u64().unwrap();
    assert_eq!(timeline["changeset"], Value::Null);
    assert!((timeline["duration"].as_f64().unwrap() - 6.0).abs() < 0.05, "{timeline}");

    let found = call(addr, "secret-a", "find_silences", json!({"media": media, "padding": 0.0})).await.unwrap();
    let silences = found["silences"].as_array().unwrap();
    assert_eq!(silences.len(), 2, "{found}");
    assert!((silences[0]["start"].as_f64().unwrap() - 2.0).abs() < 0.05, "{found}");
    assert!(call(addr, "secret-a", "find_silences", json!({"media": 12345})).await.is_err());

    // Proposing changes nothing until the user applies it.
    let ranges: Vec<Value> = silences.iter().map(|s| json!({"start": s["start"], "end": s["end"]})).collect();
    let proposed = call(addr, "secret-a", "cut_media_ranges", json!({"media": media, "ranges": ranges, "label": "Cut 2 silences"})).await.unwrap();
    call(addr, "secret-a", "name_changeset", json!({"title": "Cut the silences"})).await.unwrap();
    assert_eq!(desk.session.lock().unwrap().project(), &before);
    assert_eq!(desk.changes.load(Ordering::SeqCst), 2);

    // The agent sees the timeline as it would be, and its changeset.
    let staged = call(addr, "secret-a", "get_timeline", json!({})).await.unwrap();
    assert!((staged["duration"].as_f64().unwrap() - 3.5).abs() < 0.1, "{staged}");
    assert_eq!(staged["changeset"]["title"], "Cut the silences");
    assert_eq!(staged["changeset"]["proposals"][0]["label"], "Cut 2 silences");
    assert_eq!(staged["changeset"]["id"], proposed["changeset"]);

    // Another caller has its own changeset and doesn't see the first one's.
    let other = call(addr, "secret-b", "get_timeline", json!({})).await.unwrap();
    assert_eq!(other["changeset"], Value::Null);
    assert!((other["duration"].as_f64().unwrap() - 6.0).abs() < 0.05);
    let refused = call(addr, "secret-b", "trim_clip", json!({"clip": 999, "edge": "end", "to": 1.0})).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(desk.session.lock().unwrap().changesets().len(), 1, "a refused first proposal leaves no empty changeset");

    {
        let mut session = desk.session.lock().unwrap();
        let c = session.changesets()[0].clone();
        assert_eq!((c.author.as_str(), c.title.as_str()), ("Claude Code", "Cut the silences"));
        session.apply_changeset(c.id, None).unwrap();
        assert!((session.project().duration().as_secs_f64() - 3.5).abs() < 0.1);
    }

    // A revoked token stops working.
    callers.revoke("secret-a");
    assert_eq!(post(addr, Some("secret-a"), &[], json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).await.0, 401);
    server.stop();
}

fn word(start: f64, end: f64, text: &str) -> Word {
    Word { start, end, text: text.into(), p: 0.9 }
}

#[tokio::test]
async fn an_agent_reads_and_searches_what_is_said() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    // A transcript already on disk, so no speech model is needed.
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-mcp-transcripts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    let transcript = Transcript {
        language: "en".into(),
        model: "cached".into(),
        segments: vec![
            Segment { start: 0.2, end: 1.8, text: " Hello there, welcome.".into(), words: vec![word(0.2, 0.6, " Hello"), word(0.6, 1.0, " there,"), word(1.1, 1.8, " welcome.")] },
            Segment { start: 3.6, end: 4.9, text: " Welcome back.".into(), words: vec![word(3.6, 4.1, " Welcome"), word(4.2, 4.9, " back.")] },
        ],
    };
    let key = montague_lib::index::cache_key(&path).unwrap();
    std::fs::write(cache.join(format!("{key}.cached.json")), serde_json::to_vec(&Some(&transcript)).unwrap()).unwrap();
    let transcripts = Transcripts::start(cache.clone(), |_| {});

    let desk = Arc::new(TestDesk { transcripts: Some(transcripts.clone()), ..TestDesk::default() });
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Claude Code");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let media = call(addr, "secret", "get_timeline", json!({})).await.unwrap()["media"][0]["id"].as_u64().unwrap();

    // Without a model, the agent hears why and what to tell the user.
    let refused = call(addr, "secret", "get_transcript", json!({"media": media})).await.unwrap_err();
    assert!(refused.contains("speech model"), "{refused}");
    let searched = call(addr, "secret", "search_transcript", json!({"phrase": "welcome"})).await.unwrap();
    assert_eq!(searched["matches"], json!([]));
    assert_eq!(searched["notTranscribed"][0]["media"], media);

    // With one, it's read from disk.
    transcripts.set_model(Some(("cached".into(), "/nowhere/model.bin".into())));
    assert_eq!(transcripts.wait(&path, std::time::Duration::from_secs(10)), Some(Status::Ready));

    let got = call(addr, "secret", "get_transcript", json!({"media": media, "start": 3.0})).await.unwrap();
    assert_eq!(got["language"], "en");
    assert_eq!(got["segments"], json!([{ "start": 3.6, "end": 4.9, "text": "Welcome back." }]));
    let with_words = call(addr, "secret", "get_transcript", json!({"media": media, "words": true})).await.unwrap();
    assert_eq!(with_words["segments"][0]["words"][1], json!({ "start": 0.6, "end": 1.0, "text": "there," }));

    let found = call(addr, "secret", "search_transcript", json!({"phrase": "WELCOME"})).await.unwrap();
    let starts: Vec<f64> = found["matches"].as_array().unwrap().iter().map(|m| m["start"].as_f64().unwrap()).collect();
    assert_eq!(starts, vec![1.1, 3.6], "{found}");
    assert_eq!(found["matches"][1]["sentence"], "Welcome back.");
    assert_eq!(found["notTranscribed"], json!([]));
    let phrase = call(addr, "secret", "search_transcript", json!({"phrase": "there welcome", "media": media})).await.unwrap();
    assert_eq!(phrase["matches"][0]["text"], "there, welcome.");
    assert!(call(addr, "secret", "search_transcript", json!({"phrase": "hi", "media": 12345})).await.is_err());

    server.stop();
    transcripts.stop();
    let _ = std::fs::remove_dir_all(&cache);
}

/// A tool call's whole result, pictures included.
async fn call_raw(addr: std::net::SocketAddr, token: &str, tool: &str, args: Value) -> Value {
    let (status, body) =
        post(addr, Some(token), &[], json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}})).await;
    assert_eq!(status, 200, "{body}");
    let reply: Value = serde_json::from_str(body.trim()).unwrap_or_else(|e| panic!("{e}: {body}"));
    reply["result"].clone()
}

#[tokio::test]
async fn an_agent_finds_shots_and_looks_at_frames() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Claude Code");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let media = call(addr, "secret", "get_timeline", json!({})).await.unwrap()["media"][0]["id"].as_u64().unwrap();

    // The test pattern moves but never cuts: one shot.
    let found = call(addr, "secret", "find_shots", json!({"media": media})).await.unwrap();
    let shots = found["shots"].as_array().unwrap();
    assert_eq!(shots.len(), 1, "{found}");
    assert_eq!(shots[0]["start"], 0.0);

    // Two timeline frames: a caption and a JPEG each.
    let result = call_raw(addr, "secret", "get_frames", json!({"times": [0.5, 3.0], "width": 256})).await;
    assert_ne!(result["isError"], json!(true), "{result}");
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 4, "{result}");
    assert_eq!(content[0]["text"], "timeline 0.500 s");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/jpeg");
    // Base64 of a JPEG's FF D8 FF start.
    assert!(content[1]["data"].as_str().unwrap().starts_with("/9j/"), "{}", &content[1]["data"].to_string()[..40]);
    assert_ne!(content[1]["data"], content[3]["data"], "the pattern moves, so the frames differ");

    // Inside the media file, and the limits.
    let inside = call_raw(addr, "secret", "get_frames", json!({"times": [1.0], "media": media})).await;
    assert_eq!(inside["content"][0]["text"], "media time 1.000 s");
    let too_many = call(addr, "secret", "get_frames", json!({"times": [0, 1, 2, 3, 4, 5, 5.5]})).await.unwrap_err();
    assert!(too_many.contains("between 1 and 6"), "{too_many}");
    assert!(call(addr, "secret", "get_frames", json!({"times": [-1]})).await.is_err());

    // What it saw, written down and found again.
    call(addr, "secret", "describe_media", json!({"media": media, "start": 0.0, "end": 6.0, "text": "A colourful test pattern with a moving counter"}))
        .await
        .unwrap();
    let found = call(addr, "secret", "search_descriptions", json!({"words": "test pattern"})).await.unwrap();
    assert_eq!(found["matches"][0]["media"], media, "{found}");
    assert_eq!(found["matches"][0]["author"], "Claude Code");
    let listed = call(addr, "secret", "get_descriptions", json!({"media": media})).await.unwrap();
    assert_eq!(listed["descriptions"].as_array().unwrap().len(), 1, "{listed}");
    assert!(call(addr, "secret", "describe_media", json!({"media": media, "start": 3.0, "end": 1.0, "text": "x"})).await.is_err());
}
