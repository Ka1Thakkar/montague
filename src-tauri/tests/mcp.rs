//! The MCP server over real HTTP: tokens are required, reads are free, and
//! changes become proposals in the caller's own changeset. Footage is
//! generated with the `ffmpeg` CLI; the tests are skipped when it isn't
//! installed.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::{TestDesk, call, ffmpeg_available, post};
use montague_lib::index::transcript::{Segment, Status, Transcript, Transcripts, Word};
use montague_lib::mcp::{self, Callers};
use montague_lib::preview::decode;
use serde_json::{Value, json};

mod common;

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

    // Markers, slips and moved cuts are proposals too, here someone else's.
    call(addr, "secret-b", "add_marker", json!({"media": media, "at": 3.0, "name": "Quiet"})).await.unwrap();
    let seen = call(addr, "secret-b", "get_timeline", json!({})).await.unwrap();
    assert_eq!((&seen["markers"][0]["label"], &seen["changeset"]["proposals"][0]["label"]), (&json!("Quiet"), &json!("Mark “Quiet”")));
    assert!(call(addr, "secret-b", "add_marker", json!({"media": media, "at": 300.0, "name": "Late"})).await.is_err());
    call(addr, "secret-b", "remove_marker", json!({"marker": seen["markers"][0]["id"]})).await.unwrap();
    call(addr, "secret-b", "split_clips", json!({"at": 2.0})).await.unwrap();
    let split = call(addr, "secret-b", "get_timeline", json!({})).await.unwrap();
    let first = split["tracks"].as_array().unwrap().iter().find_map(|t| t["clips"].get(0)).unwrap()["id"].clone();
    call(addr, "secret-b", "slip_clips", json!({"clips": [first], "by": 1.0})).await.unwrap();
    call(addr, "secret-b", "roll_cut", json!({"clip": first, "to": 2.5})).await.unwrap();
    {
        let mut session = desk.session.lock().unwrap();
        let theirs = session.changesets()[0].id;
        session.reject_changeset(theirs).unwrap();
        assert_eq!(session.project(), &before);
    }
    desk.changes.store(0, Ordering::SeqCst);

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

    // What was cut is listed, and can be proposed back.
    let cut = call(addr, "secret-a", "get_timeline", json!({})).await.unwrap()["cuts"][0].clone();
    assert!((cut["from"].as_f64().unwrap() - 2.0).abs() < 0.05, "{cut}");
    call(addr, "secret-a", "restore_cut", json!({"media": media, "from": cut["from"], "to": cut["to"], "at": cut["timeline"]})).await.unwrap();
    let back = call(addr, "secret-a", "get_timeline", json!({})).await.unwrap();
    assert!((back["duration"].as_f64().unwrap() - 5.0).abs() < 0.1, "{back}");
    assert!(call(addr, "secret-a", "restore_cut", json!({"media": media, "from": 0.0, "to": 1.0})).await.is_err());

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

    // Subtitles from it, corrected before the user has applied any of it.
    assert!(call(addr, "secret", "get_subtitles", json!({})).await.unwrap_err().contains("make_subtitles"));
    call(addr, "secret", "make_subtitles", json!({})).await.unwrap();
    assert!(call(addr, "secret", "make_subtitles", json!({})).await.unwrap_err().contains("already match"));
    let lines = call(addr, "secret", "get_subtitles", json!({})).await.unwrap()["lines"].clone();
    let texts: Vec<&str> = lines.as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Hello there, welcome.", "Welcome back."]);
    let (first, second) = (lines[0]["id"].clone(), lines[1]["id"].clone());
    call(addr, "secret", "fix_subtitles", json!({"lines": [{"id": second, "text": "Welcome, Beck."}]})).await.unwrap();
    call(addr, "secret", "split_subtitle", json!({"id": first, "words": 2})).await.unwrap();
    call(addr, "secret", "set_title", json!({"clips": [first], "look": {"size": 0.07}})).await.unwrap();
    call(addr, "secret", "cut_media_ranges", json!({"media": media, "ranges": [{"start": 2.2, "end": 3.0}]})).await.unwrap();
    assert!(call(addr, "secret", "make_subtitles", json!({})).await.unwrap_err().contains("already match"), "a cut between lines moves them along");
    let lines = call(addr, "secret", "get_subtitles", json!({"from": 0.0})).await.unwrap()["lines"].clone();
    let texts: Vec<&str> = lines.as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Hello there,", "welcome.", "Welcome, Beck."]);
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let track = &timeline["tracks"][0];
    assert_eq!((&track["subtitles"]["lines"], &track["subtitles"]["look"]["size"], &track["clips"]), (&json!(3), &json!(0.07), &json!([])));
    assert_eq!(track["subtitles"]["colourWords"], false);
    call(addr, "secret", "colour_words", json!({"on": true})).await.unwrap();
    assert!(call(addr, "secret", "colour_words", json!({"on": true})).await.unwrap_err().contains("already coloured"));
    assert_eq!(call(addr, "secret", "get_timeline", json!({})).await.unwrap()["tracks"][0]["subtitles"]["colourWords"], true);
    let id = desk.session.lock().unwrap().changesets()[0].id;
    desk.session.lock().unwrap().apply_changeset(id, None).unwrap();
    assert_eq!(desk.session.lock().unwrap().project().subtitles().unwrap().0.clips.len(), 3);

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

#[tokio::test]
async fn an_agent_reads_the_script() {
    let desk = Arc::new(TestDesk::default());
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Claude Code");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;

    let none = call(addr, "secret", "read_script", json!({})).await;
    assert!(none.is_err(), "{none:?}");

    let source = "# Launch\n\nHi, I'm Kavan. _{wave at camera}_ This is the app.\n\n## Demo\n\nOpen it. [CHECK: which build?]\n";
    let id = desk.session.lock().unwrap().add_script("Launch script", source).unwrap();
    let before = desk.session.lock().unwrap().project().clone();

    let listed = call(addr, "secret", "list_scripts", json!({})).await.unwrap();
    assert_eq!(listed["scripts"][0]["id"], id.0);
    assert_eq!(listed["scripts"][0]["words"], 9);

    let read = call(addr, "secret", "read_script", json!({"script": id.0, "words": true})).await.unwrap();
    assert_eq!(read["title"], "Launch");
    assert_eq!(read["sections"][0]["spoken"], "Hi, I'm Kavan. This is the app.");
    assert_eq!(read["sections"][1]["heading"], "Demo");
    let cue = &read["cues"][0];
    assert_eq!(cue["text"], "wave at camera");
    assert_eq!((cue["afterWord"].as_u64(), cue["beforeWord"].as_u64()), (Some(2), Some(3)));
    assert_eq!(cue["after"], "Hi, I'm Kavan.");
    assert_eq!(read["notes"][0]["text"], "which build?");
    assert_eq!(read["notes"][0]["after"], "This is the app. Open it.");
    assert_eq!(read["spokenWords"][3], "This");

    // The first script is the default, and reading changes nothing.
    assert_eq!(call(addr, "secret", "read_script", json!({})).await.unwrap()["id"], id.0);
    assert!(call(addr, "secret", "read_script", json!({"script": 999})).await.is_err());
    assert_eq!(desk.session.lock().unwrap().project(), &before);
    server.stop();
}

#[tokio::test]
async fn an_agent_lines_the_script_up_with_its_takes() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-mcp-align-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    // Two goes at the first line (the first stumbles), one at the second,
    // and nothing of the third.
    let said = [
        (0.0, "Hi,"), (0.3, "I'm"), (0.6, "uh"), (0.9, "Kavan."),
        (2.0, "Hi,"), (2.3, "I'm"), (2.6, "Kavan."),
        (3.5, "This"), (3.8, "is"), (4.1, "the"), (4.4, "app."),
    ];
    let words: Vec<Word> = said.iter().map(|&(t, w)| word(t, t + 0.25, &format!(" {w}"))).collect();
    let transcript = Transcript {
        language: "en".into(),
        model: "cached".into(),
        segments: vec![Segment { start: 0.0, end: 4.65, text: " Hi, I'm uh Kavan. Hi, I'm Kavan. This is the app.".into(), words }],
    };
    let key = montague_lib::index::cache_key(&path).unwrap();
    std::fs::write(cache.join(format!("{key}.cached.json")), serde_json::to_vec(&Some(&transcript)).unwrap()).unwrap();
    let transcripts = Transcripts::start(cache.clone(), |_| {});
    transcripts.set_model(Some(("cached".into(), "/nowhere/model.bin".into())));

    let desk = Arc::new(TestDesk { transcripts: Some(transcripts.clone()), ..TestDesk::default() });
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Claude Code");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;

    assert!(call(addr, "secret", "align_script", json!({})).await.unwrap_err().contains("no scripts"));
    let source = "Hi, I'm Kavan. _{wave}_ This is the app.\n\nAnd this was never recorded.";
    desk.session.lock().unwrap().add_script("Launch", source).unwrap();
    assert!(call(addr, "secret", "align_script", json!({})).await.unwrap_err().contains("footage"));
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
    transcripts.request(&path);
    assert_eq!(transcripts.wait(&path, std::time::Duration::from_secs(10)), Some(Status::Ready));
    let before = desk.session.lock().unwrap().project().clone();

    let aligned = call(addr, "secret", "align_script", json!({})).await.unwrap();
    let sentences = aligned["sentences"].as_array().unwrap();
    assert_eq!(sentences.len(), 3, "{aligned}");
    let first = &sentences[0];
    assert_eq!(first["text"], "Hi, I'm Kavan.");
    assert_eq!(first["cuesAfter"], json!([1]));
    let takes = first["takes"].as_array().unwrap();
    assert_eq!(takes.len(), 2, "{first}");
    assert_eq!(takes[0]["start"], 0.0);
    assert!(takes[0]["flags"].as_array().unwrap().iter().any(|f| f == "adds: uh"), "{}", takes[0]);
    assert_eq!(takes[1]["start"], 2.0);
    // The clean second go is the one to use.
    assert_eq!(first["best"], takes[1]["take"]);
    assert_eq!(sentences[1]["takes"][0]["end"], 4.65);
    assert_eq!(aligned["unsaid"], json!([2]));
    assert_eq!(aligned["notTranscribed"], json!([]));
    assert_eq!(desk.session.lock().unwrap().project(), &before, "lining up changes nothing");

    // A take that isn't one of the sentence's is refused, and nothing is proposed.
    let wrong = json!({ "picks": [{ "sentence": 0, "take": sentences[1]["takes"][0]["take"] }] });
    assert!(call(addr, "secret", "assemble", wrong).await.unwrap_err().contains("isn't a take of sentence 0"));
    assert!(desk.session.lock().unwrap().changesets().is_empty());

    // The clean take of the first line, then the second line; given in any order.
    let picks = json!({ "picks": [
        { "sentence": 1, "take": sentences[1]["takes"][0]["take"] },
        { "sentence": 0, "take": takes[1]["take"], "reason": "no stumble" },
    ] });
    let done = call(addr, "secret", "assemble", picks).await.unwrap();
    assert_eq!(done["proposed"], 2, "{done}");
    assert_eq!(done["skipped"], json!([2]));
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    assert_eq!(timeline["changeset"]["title"], "First cut of Launch");
    let labels: Vec<&str> = timeline["changeset"]["proposals"].as_array().unwrap().iter().map(|p| p["label"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["“Hi, I'm Kavan.” from 0:02.0 · no stumble", "“This is the app.” from 0:03.5"]);
    // After the footage already there (0–6 s): each take trimmed to its
    // words with 0.2 s either side, and the 0.65 s pause between them
    // closed up, so they're two clips.
    let clips = timeline["tracks"][0]["clips"].as_array().unwrap();
    let shown: Vec<(f64, f64, f64)> = clips[1..]
        .iter()
        .map(|c| (c["start"].as_f64().unwrap(), c["sourceIn"].as_f64().unwrap(), c["sourceOut"].as_f64().unwrap()))
        .collect();
    let near = |a: f64, b: f64| (a - b).abs() <= 0.04 + 1e-9;
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(near(shown[0].0, 6.0) && near(shown[0].1, 1.8) && near(shown[0].2, 3.05), "{shown:?}");
    assert!(near(shown[1].0, 6.0 + 1.25) && near(shown[1].1, 3.3) && near(shown[1].2, 4.85), "{shown:?}");
    // The cue after "Kavan." is marked where it was said (2.85 s into the
    // file), and shows wherever a clip plays that moment: in the footage
    // already there, and in the first placed take.
    let markers = timeline["markers"].as_array().unwrap();
    assert_eq!(markers.len(), 1, "{markers:?}");
    assert_eq!(markers[0]["label"], "wave");
    assert_eq!(markers[0]["cue"]["number"], 1);
    assert!(near(markers[0]["at"].as_f64().unwrap(), 2.85));
    let at: Vec<f64> = markers[0]["timeline"].as_array().unwrap().iter().map(|t| t.as_f64().unwrap()).collect();
    assert!(at.len() == 2 && near(at[0], 2.85) && near(at[1], 6.0 + 1.05), "{at:?}");

    // Called a beat, the cue keeps a second of silence after "Kavan.": as
    // much as there is before "This" at 3.5 s, so the two lines run on
    // in one clip.
    let id = desk.session.lock().unwrap().changesets()[0].id;
    desk.session.lock().unwrap().reject_changeset(id).unwrap();
    let wrong = json!({ "cues": [{ "number": 1, "type": "text", "plan": "Hi", "hold": 1.0 }] });
    assert!(call(addr, "secret", "set_cues", wrong).await.unwrap_err().contains("only pacing"));
    let beat = json!({ "cues": [{ "number": 1, "type": "pacing", "plan": "Hold a second", "hold": 1.0 }] });
    call(addr, "secret", "set_cues", beat).await.unwrap();
    let read = call(addr, "secret", "read_script", json!({})).await.unwrap();
    assert_eq!(read["cues"][0]["type"], "pacing", "{read}");
    assert_eq!(read["cues"][0]["hold"], 1.0);
    let picks = json!({ "picks": [
        { "sentence": 0, "take": takes[1]["take"] },
        { "sentence": 1, "take": sentences[1]["takes"][0]["take"] },
    ] });
    call(addr, "secret", "assemble", picks).await.unwrap();
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let clips = timeline["tracks"][0]["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2, "{clips:?}");
    assert!(near(clips[1]["sourceIn"].as_f64().unwrap(), 1.8) && near(clips[1]["sourceOut"].as_f64().unwrap(), 4.85), "{clips:?}");
    // Nothing is applied until the user says so.
    assert!(desk.session.lock().unwrap().project().cues.is_empty());

    // Called a screen recording, the cue wants a shot: assembling the line
    // again leaves a placeholder for it, on a new track above the footage.
    let screen = json!({ "cues": [{ "number": 1, "type": "screen", "plan": "Needs a recording from you", "length": 1.0 }] });
    call(addr, "secret", "set_cues", screen).await.unwrap();
    let list = call(addr, "secret", "get_shot_list", json!({})).await.unwrap();
    assert_eq!(list["shots"][0]["placeholders"], json!([]), "{list}");
    call(addr, "secret", "assemble", json!({ "picks": [{ "sentence": 0, "take": takes[1]["take"] }] })).await.unwrap();
    let list = call(addr, "secret", "get_shot_list", json!({})).await.unwrap();
    let shot = &list["shots"][0];
    assert_eq!((shot["cue"].clone(), shot["type"].clone(), shot["length"].clone()), (json!(1), json!("screen"), json!(1.0)), "{list}");
    let slots = shot["placeholders"].as_array().unwrap();
    assert_eq!(slots.len(), 1, "{list}");
    assert_eq!(slots[0]["filled"], false);
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    assert_eq!(timeline["tracks"][0]["name"], "V2", "{timeline}");
    // The talking footage can't fill its own placeholder.
    let own = json!({ "marker": slots[0]["marker"], "media": timeline["media"][0]["id"] });
    call(addr, "secret", "fill_shot", own).await.unwrap();
    let list = call(addr, "secret", "get_shot_list", json!({})).await.unwrap();
    assert_eq!(list["shots"][0]["placeholders"][0]["filled"], false);

    server.stop();
    transcripts.stop();
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn an_agent_lays_a_picture_on_top_and_places_it() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let logo = path.with_file_name("logo.png");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=white:size=64x64", "-frames:v", "1", "-update", "1"])
        .arg(&logo)
        .status()
        .unwrap();
    assert!(status.success());
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap(), decode::probe(&logo).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let still = timeline["media"].as_array().unwrap().iter().find(|m| m["still"] == true).unwrap().clone();
    assert_eq!(still["aspect"], 1.0, "{still}");
    let looks = |content: &Value| content["content"][1]["data"].as_str().unwrap().to_string();
    let bare = looks(&call_raw(addr, "secret", "get_frames", json!({"times": [1.0], "width": 160})).await);

    call(addr, "secret", "place_on_top", json!({"media": still["id"], "at": 0.5, "length": 2.0})).await.unwrap();
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let clip = timeline["tracks"][0]["clips"][0].clone();
    assert_eq!((clip["start"].clone(), clip["end"].clone(), clip["picture"].clone()), (json!(0.52), json!(2.52), Value::Null), "{timeline}");
    let placed = json!({"clips": [clip["id"]], "x": 0.35, "y": -0.3, "scale": 0.25, "crop": {"left": 0.1}});
    call(addr, "secret", "set_picture", placed).await.unwrap();
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let picture = &timeline["tracks"][0]["clips"][0]["picture"];
    assert_eq!((picture["x"].clone(), picture["scale"].clone(), picture["crop"]["left"].clone()), (json!(0.35), json!(0.25), json!(0.1)), "{picture}");
    // The agent sees the two together.
    let both = call_raw(addr, "secret", "get_frames", json!({"times": [1.0], "width": 160})).await;
    assert_ne!(both["isError"], json!(true), "{both}");
    assert_ne!(looks(&both), bare);
    // Colour, seen in the picture too.
    let id = clip["id"].clone();
    call(addr, "secret", "set_colour", json!({"clips": [id], "exposure": -2.0, "saturation": 0.3})).await.unwrap();
    call(addr, "secret", "set_colour", json!({"clips": [id], "exposure": -3.0, "reset": true})).await.unwrap();
    let timeline = call(addr, "secret", "get_timeline", json!({})).await.unwrap();
    let colour = &timeline["tracks"][0]["clips"][0]["colour"];
    assert_eq!((colour["exposure"].clone(), colour["saturation"].clone()), (json!(-3.0), json!(0.0)), "{timeline}");
    assert_ne!(looks(&call_raw(addr, "secret", "get_frames", json!({"times": [1.0], "width": 160})).await), looks(&both));
    // A clip that isn't there is refused; nothing is applied yet.
    assert!(call(addr, "secret", "set_picture", json!({"clips": [999], "x": 0.1})).await.is_err());
    assert_eq!(desk.session.lock().unwrap().project().tracks.iter().filter(|t| t.name.starts_with('V')).count(), 1);
    server.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_put_words_on_screen() {
    let desk = Arc::new(TestDesk::default());
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let asked = json!({"text": "Kavan", "at": 1.0, "style": "lowerThird", "look": {"color": "#ff8800", "align": "right"}});
    call(addr, "secret", "add_title", asked).await.unwrap();
    let title_of = |timeline: &Value| timeline["tracks"].as_array().unwrap().iter().flat_map(|t| t["clips"].as_array().unwrap().clone()).find(|c| !c["title"].is_null()).unwrap();
    let clip = title_of(&call(addr, "secret", "get_timeline", json!({})).await.unwrap());
    assert_eq!((clip["media"].clone(), clip["start"].clone(), clip["end"].clone()), (Value::Null, json!(1.0), json!(5.0)), "{clip}");
    let title = &clip["title"];
    assert_eq!((title["text"].clone(), title["detail"].clone(), title["color"].clone(), title["align"].clone()), (json!("Kavan"), json!(""), json!("#ff8800"), json!("right")));

    call(addr, "secret", "set_title", json!({"clips": [clip["id"]], "detail": "Editor", "look": {"size": 0.08}})).await.unwrap();
    let title = title_of(&call(addr, "secret", "get_timeline", json!({})).await.unwrap())["title"].clone();
    assert_eq!((title["text"].clone(), title["detail"].clone(), title["size"].clone()), (json!("Kavan"), json!("Editor"), json!(0.08)));
    let refused = call(addr, "secret", "set_title", json!({"clips": [clip["id"]], "look": {"color": "orange"}})).await;
    assert!(refused.is_err(), "{refused:?}");
    let seen = call_raw(addr, "secret", "get_frames", json!({"times": [2.0], "width": 160})).await;
    assert_ne!(seen["isError"], json!(true), "{seen}");

    // It fades in, then not.
    let asked = json!({"clips": [clip["id"]], "edge": "start", "kind": "dissolve", "length": 1.0});
    call(addr, "secret", "set_transition", asked).await.unwrap();
    let faded = title_of(&call(addr, "secret", "get_timeline", json!({})).await.unwrap());
    let expected = json!({"kind": "dissolve", "start": 1.0, "end": 2.0, "betweenClips": false, "direction": null, "color": null});
    assert_eq!((&faded["transitionIn"], &faded["transitionOut"]), (&expected, &Value::Null));
    call(addr, "secret", "set_transition", json!({"clips": [clip["id"]], "edge": "start", "kind": "cut"})).await.unwrap();
    assert_eq!(title_of(&call(addr, "secret", "get_timeline", json!({})).await.unwrap())["transitionIn"], Value::Null);
    server.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_makes_the_cards_a_script_asks_for() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-mcp-cards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    let said = "Here is how. One question. One single line. Nothing else.";
    let words: Vec<Word> = said.split_whitespace().enumerate().map(|(i, w)| word(i as f64 * 0.5, i as f64 * 0.5 + 0.4, &format!(" {w}"))).collect();
    let transcript = Transcript { language: "en".into(), model: "cached".into(), segments: vec![Segment { start: 0.0, end: 5.0, text: said.into(), words }] };
    let key = montague_lib::index::cache_key(&path).unwrap();
    std::fs::write(cache.join(format!("{key}.cached.json")), serde_json::to_vec(&Some(&transcript)).unwrap()).unwrap();
    let transcripts = Transcripts::start(cache.clone(), |_| {});
    transcripts.set_model(Some(("cached".into(), "/nowhere/model.bin".into())));

    let desk = Arc::new(TestDesk { transcripts: Some(transcripts.clone()), ..TestDesk::default() });
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let ask = |tool: &'static str, args: Value| call(addr, "secret", tool, args);
    {
        let mut session = desk.session.lock().unwrap();
        session.add_script("Launch", "Here is how. _{list: the steps}_ One question. One single line. Nothing else.\n\n_{end card}_").unwrap();
        session.import(&[decode::probe(&path).unwrap()]).unwrap();
    }
    transcripts.request(&path);
    assert_eq!(transcripts.wait(&path, std::time::Duration::from_secs(10)), Some(Status::Ready));

    let templates = ask("list_templates", json!({})).await.unwrap();
    assert_eq!(templates["templates"].as_array().unwrap().len(), 7);

    // A cue that isn't in the cut has no place of its own.
    let steps = json!({ "template": "list", "text": "One question\nOne single line\nNothing else", "detail": "How", "cue": 1 });
    assert!(ask("add_card", steps.clone()).await.unwrap_err().contains("isn't in the cut"));
    let aligned = ask("align_script", json!({})).await.unwrap();
    let picks: Vec<Value> = (0..4).map(|i| json!({ "sentence": i, "take": aligned["sentences"][i]["best"] })).collect();
    ask("assemble", json!({ "picks": picks })).await.unwrap();

    let made = ask("add_card", steps.clone()).await.unwrap();
    assert_eq!(made["partsComeOn"], json!({ "asSaid": 3, "notHeard": [] }), "{made}");
    assert!((made["at"].as_f64().unwrap() - 7.45).abs() < 0.06, "after “how”, in the cut and not the recording before it: {made}");
    assert!(made["length"].as_f64().unwrap() > 5.0, "until after the last is said: {made}");
    assert_eq!(made["cueAlsoAt"].as_array().unwrap().len(), 1, "the footage is there twice: {made}");
    let card_of = |timeline: &Value| timeline["tracks"].as_array().unwrap().iter().flat_map(|t| t["clips"].as_array().unwrap().clone()).find(|c| !c["card"].is_null()).unwrap();
    let timeline = ask("get_timeline", json!({})).await.unwrap();
    assert_eq!(timeline["timeline"], "the full video");
    let clip = card_of(&timeline);
    assert_eq!((&clip["card"]["beats"], &clip["cue"]["number"]), (&json!([7.5, 8.5, 10.0]), &json!(1)), "{clip}");
    assert_eq!((&made["clip"], clip.get("title")), (&clip["id"], None));
    // Made once.
    assert!(ask("add_card", steps).await.unwrap_err().contains("already has a card"));
    let read = ask("read_script", json!({})).await.unwrap();
    assert_eq!((&read["cues"][0]["cards"], &read["cues"][1]["cards"]), (&json!([clip["id"]]), &json!([])));

    // Changed, and timed by hand or not at all.
    let id = clip["id"].clone();
    let set = |change: Value| {
        let mut args = json!({ "clips": [id] });
        args.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        ask("set_card", args)
    };
    set(json!({ "motion": "snappy", "beats": [8.0, 9.0, 10.5] })).await.unwrap();
    let card = card_of(&ask("get_timeline", json!({})).await.unwrap())["card"].clone();
    assert_eq!((&card["motion"], &card["beats"]), (&json!("snappy"), &json!([8.0, 9.0, 10.5])));
    assert!(set(json!({ "beats": [2.0, 3.0] })).await.unwrap_err().contains("3 parts"));
    assert!(set(json!({ "beats": [2.0, 1.0, 3.0] })).await.unwrap_err().contains("no earlier"));
    set(json!({ "timing": "own" })).await.unwrap();
    assert_eq!(card_of(&ask("get_timeline", json!({})).await.unwrap())["card"]["beats"], Value::Null);
    assert!(set(json!({ "text": "x".repeat(301) })).await.unwrap_err().contains("300"));

    // Anything else says where it goes, and what isn't said has its own pace.
    let end = json!({ "template": "text", "text": "Leaflogue\nOut now", "at": 5.0 });
    let made = ask("add_card", end).await.unwrap();
    assert!(made["partsComeOn"].as_str().unwrap().contains("none of it is said"), "{made}");
    assert!(made["forNoCue"].as_str().unwrap().contains("made for no cue"), "{made}");
    assert!(ask("add_card", json!({ "template": "text", "text": "Hi" })).await.is_err());
    assert!(ask("add_card", json!({ "template": "text", "text": "Hi", "cue": 9 })).await.unwrap_err().contains("no cue 9"));

    ask("set_look", json!({ "style": "paper", "accent": "#aa3311" })).await.unwrap();
    assert!(ask("set_look", json!({})).await.is_err());
    let look = ask("get_timeline", json!({})).await.unwrap()["settings"]["cardLook"].clone();
    assert_eq!((&look["style"], &look["accent"]), (&json!("paper"), &json!("#aa3311")));
    // A scene for the cue that has nothing yet, looked at and put right.
    let layers = json!([
        { "name": "bar", "kind": "rectangle", "width": 400, "height": 20, "fill": "accent", "keys": { "width": [{ "at": 0, "value": 0 }, { "at": 9, "value": 400 }] } },
        { "name": "word", "kind": "text", "text": "Out now", "y": -80 }
    ]);
    let asked = json!({ "name": "End", "layers": layers, "backdrop": "panel", "length": 3, "cue": 2, "at": 7.0 });
    let made = ask("add_scene", asked.clone()).await.unwrap();
    assert_eq!((&made["changesAfterItEnds"], &made["at"]), (&json!(["bar"]), &json!(7.0)), "{made}");
    assert_eq!(made["forNoCue"], Value::Null);
    assert_eq!(made["textOverTheEdge"], json!([]));
    assert!(ask("add_scene", asked).await.unwrap_err().contains("already has a scene"));
    let timeline = ask("get_timeline", json!({})).await.unwrap();
    let clip = timeline["tracks"].as_array().unwrap().iter().flat_map(|t| t["clips"].as_array().unwrap()).find(|c| !c["scene"].is_null()).unwrap();
    assert_eq!((&clip["scene"], &clip["media"]), (&json!({ "name": "End", "layers": ["bar", "word"] }), &Value::Null));
    let id = clip["id"].clone();
    assert_eq!(made["clip"], id);
    let full = ask("get_scene", json!({ "clip": id })).await.unwrap();
    assert_eq!(full["scene"]["layers"][1]["text"], "Out now", "{full}");
    let changed = ask("set_scene", json!({ "clip": id, "remove": ["bar"], "put": [{ "name": "word", "kind": "text", "text": "Out over the edge", "x": 850 }], "no_backdrop": true })).await.unwrap();
    assert_eq!((&changed["changesAfterItEnds"], &changed["textOverTheEdge"]), (&json!([]), &json!(["word"])));
    let full = ask("get_scene", json!({ "clip": id })).await.unwrap();
    assert_eq!((&full["scene"]["backdrop"], full["scene"]["layers"].as_array().unwrap().len()), (&Value::Null, 1));
    assert!(ask("set_scene", json!({ "clip": id, "put": [{ "name": "dot", "kind": "ellipse", "fill": "ink" }] })).await.unwrap_err().contains("“dot”: it needs a width and a height"));
    assert!(ask("get_scene", json!({ "clip": 1 })).await.is_err());
    // All of it waits for the user, and applies.
    assert!(desk.session.lock().unwrap().project().tracks.iter().all(|t| t.clips.iter().all(|c| c.card.is_none())));
    let mut session = desk.session.lock().unwrap();
    let change = session.changesets()[0].id;
    session.apply_changeset(change, None).unwrap();
    assert_eq!(session.project().tracks.iter().flat_map(|t| &t.clips).filter(|c| c.card.is_some()).count(), 2);
    drop(session);
    server.stop();
    transcripts.stop();
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn an_agent_proposes_shorts() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let path = footage();
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("montague-mcp-shorts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    let transcript = Transcript {
        language: "en".into(),
        model: "cached".into(),
        segments: vec![
            Segment { start: 0.2, end: 1.9, text: " Never start mid sentence.".into(), words: vec![word(0.2, 0.5, " Never"), word(0.6, 0.9, " start"), word(1.0, 1.3, " mid"), word(1.4, 1.9, " sentence.")] },
            Segment { start: 3.6, end: 4.9, text: " This works alone.".into(), words: vec![word(3.6, 3.9, " This"), word(4.0, 4.4, " works"), word(4.5, 4.9, " alone.")] },
        ],
    };
    let key = montague_lib::index::cache_key(&path).unwrap();
    std::fs::write(cache.join(format!("{key}.cached.json")), serde_json::to_vec(&Some(&transcript)).unwrap()).unwrap();
    let transcripts = Transcripts::start(cache.clone(), |_| {});
    transcripts.set_model(Some(("cached".into(), "/nowhere/model.bin".into())));
    transcripts.request(&path);
    assert_eq!(transcripts.wait(&path, std::time::Duration::from_secs(10)), Some(Status::Ready));

    let desk = Arc::new(TestDesk { transcripts: Some(transcripts.clone()), ..TestDesk::default() });
    desk.session.lock().unwrap().import(&[decode::probe(&path).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Claude Code");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let ask = |tool: &'static str, args: Value| async move { call(addr, "secret", tool, args).await };
    let media = ask("get_timeline", json!({})).await.unwrap()["media"][0]["id"].as_u64().unwrap();

    // Moved to whole words, with a little room around them, and subtitled.
    let good = ask("make_short", json!({"name": "Works alone", "reason": "It makes sense by itself", "parts": [{"media": media, "start": 3.7, "end": 4.7}]})).await.unwrap();
    assert_eq!((&good["says"], &good["subtitles"], &good["brokenSentences"]), (&json!("This works alone."), &json!(true), &json!([])), "{good}");
    let length = good["length"].as_f64().unwrap();
    assert!((1.6..1.8).contains(&length), "{good}");
    // One that starts and ends inside a sentence says so.
    let bad = ask("make_short", json!({"name": "Broken", "reason": "", "subtitles": false, "parts": [{"media": media, "start": 0.7, "end": 1.5}]})).await.unwrap();
    assert_eq!(bad["brokenSentences"], json!([{ "part": 0, "startsAfter": "Never" }, { "part": 0, "endsBefore": "sentence." }]), "{bad}");
    assert_eq!(bad["subtitles"], false);
    for parts in [json!([]), json!([{"media": media, "start": 3.0, "end": 2.0}]), json!([{"media": media, "start": 50.0, "end": 60.0}]), json!([{"media": 999, "start": 1.0, "end": 2.0}])] {
        assert!(ask("make_short", json!({"name": "No", "reason": "", "parts": parts})).await.is_err());
    }
    assert_eq!(desk.session.lock().unwrap().changesets().len(), 2);

    let shorts = ask("list_shorts", json!({})).await.unwrap()["shorts"].clone();
    let names: Vec<(&str, bool)> = shorts.as_array().unwrap().iter().map(|s| (s["name"].as_str().unwrap(), s["proposed"].as_bool().unwrap())).collect();
    assert_eq!(names, [("Works alone", true), ("Broken", true)]);
    assert_eq!(ask("remove_short", json!({"short": bad["short"]})).await.unwrap()["takenBack"], bad["short"]);
    assert_eq!(desk.session.lock().unwrap().changesets().len(), 1);

    // The full video is still the usual one; `short` and clips reach the other.
    assert_eq!(ask("get_timeline", json!({})).await.unwrap()["timeline"], "the full video");
    let short = good["short"].clone();
    let timeline = ask("get_timeline", json!({"short": short})).await.unwrap();
    assert_eq!((&timeline["timeline"], &timeline["short"], &timeline["changeset"]["title"]), (&json!("Works alone"), &short, &json!("Works alone")));
    let framed = ask("set_framing", json!({"clips": [good["clips"][0]["id"]], "framing": "fill", "x": 0.2})).await.unwrap();
    assert_eq!((&framed["changeset"], &framed["timeline"]), (&good["changeset"], &json!("Works alone")));
    // Nobody is in it, and only a Mac can look.
    assert!(ask("set_framing", json!({"clips": [good["clips"][0]["id"]], "framing": "follow"})).await.unwrap_err().contains("face"));
    let cut = ask("cut_media_ranges", json!({"media": media, "ranges": [{"start": 2.2, "end": 3.0}]})).await.unwrap();
    assert_eq!(cut["timeline"], "the full video");
    assert_ne!(cut["changeset"], good["changeset"]);
    let lines = ask("get_subtitles", json!({"short": short})).await.unwrap()["lines"].clone();
    ask("fix_subtitles", json!({"lines": [{"id": lines[0]["id"], "text": "This works by itself."}]})).await.unwrap();
    assert!(ask("get_timeline", json!({"short": 12345})).await.unwrap_err().contains("list_shorts"));
    let frames = call_raw(addr, "secret", "get_frames", json!({"times": [0.5], "short": short, "width": 256})).await;
    assert_ne!(frames["isError"], json!(true), "{frames}");

    // Kept, it is one of the project's; deleting it is for the user.
    let id = good["changeset"].as_u64().unwrap();
    desk.session.lock().unwrap().apply_changeset(id, None).unwrap();
    let shorts = ask("list_shorts", json!({})).await.unwrap()["shorts"].clone();
    assert_eq!((&shorts[0]["id"], &shorts[0]["proposed"], &shorts[0]["open"]), (&short, &json!(false), &json!(true)));
    assert_eq!(ask("get_subtitles", json!({"short": short})).await.unwrap()["lines"][0]["text"], "This works by itself.");
    let removing = ask("remove_short", json!({"short": short})).await.unwrap();
    assert_eq!(removing["timeline"], "the full video");
    assert_eq!(desk.session.lock().unwrap().project().shorts.len(), 1);

    server.stop();
    transcripts.stop();
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_proposes_thumbnails() {
    if !ffmpeg_available() {
        return;
    }
    decode::init().unwrap();
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&footage()).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let ask = |tool: &'static str, args: Value| async move { call(addr, "secret", tool, args).await };
    let media = ask("get_timeline", json!({})).await.unwrap()["media"][0]["id"].as_u64().unwrap();

    // A frame or a copy, not both or neither, and nothing is left behind.
    for from in [json!({}), json!({"media": media}), json!({"media": media, "at": 1.0, "like": 1}), json!({"like": 12345}), json!({"media": 999, "at": 1.0})] {
        let mut args = json!({"name": "No", "reason": ""});
        args.as_object_mut().unwrap().extend(from.as_object().unwrap().clone());
        assert!(ask("make_thumbnail", args).await.is_err(), "{from}");
    }
    assert!(desk.session.lock().unwrap().changesets().is_empty());

    let made = ask("make_thumbnail", json!({"name": "Close up", "reason": "Their face says it", "media": media, "at": 1.0})).await.unwrap();
    let short = made["short"].clone();
    let words = ask("add_title", json!({"text": "Gone", "style": "title", "at": made["moment"], "short": short})).await.unwrap();
    assert_eq!((&words["changeset"], &words["timeline"]), (&made["changeset"], &json!("Close up")), "{words}");
    let picked = ask("pick_frame", json!({"clip": made["clips"][0], "at": 2.0})).await.unwrap();
    assert_eq!(picked["changeset"], made["changeset"]);
    let frames = call_raw(addr, "secret", "get_frames", json!({"times": [made["moment"]], "short": short, "width": 168})).await;
    assert_ne!(frames["isError"], json!(true), "{frames}");

    // Listed apart from the shorts, and copied only once it is kept.
    assert_eq!(ask("list_shorts", json!({})).await.unwrap()["shorts"], json!([]));
    let listed = ask("list_thumbnails", json!({})).await.unwrap()["thumbnails"].clone();
    assert_eq!((&listed[0]["id"], &listed[0]["proposed"]), (&short, &json!(true)));
    let like = json!({"name": "Close up, no words", "reason": "", "like": short});
    assert!(ask("make_thumbnail", like.clone()).await.unwrap_err().contains("keeps it"));
    desk.session.lock().unwrap().apply_changeset(made["changeset"].as_u64().unwrap(), None).unwrap();
    let copy = ask("make_thumbnail", like).await.unwrap();
    assert_eq!(copy["clips"].as_array().unwrap().len(), 2);
    assert_eq!(ask("remove_short", json!({"short": copy["short"]})).await.unwrap()["takenBack"], copy["short"]);
    assert_eq!(ask("list_thumbnails", json!({})).await.unwrap()["thumbnails"].as_array().unwrap().len(), 1);
    server.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cuts_the_person_out() {
    decode::init().unwrap();
    let face = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures/face.jpg");
    let desk = Arc::new(TestDesk::default());
    desk.session.lock().unwrap().import(&[decode::probe(&face).unwrap()]).unwrap();
    let callers = Arc::new(Callers::default());
    callers.allow("secret", "Agent");
    let server = mcp::serve(desk.clone(), callers, 0).await.unwrap();
    let addr = server.addr;
    let ask = |tool: &'static str, args: Value| async move { call(addr, "secret", tool, args).await };
    let media = ask("get_timeline", json!({})).await.unwrap()["media"][0]["id"].as_u64().unwrap();
    let made = ask("make_thumbnail", json!({"name": "Face", "reason": "", "media": media, "at": 0.0})).await.unwrap();
    let (short, clip) = (&made["short"], &made["clips"][0]);
    assert!(ask("cut_out", json!({"clip": 12345, "how": "cut"})).await.is_err());
    assert!(ask("cut_out", json!({"clip": clip, "how": "cut", "outlineColor": "red"})).await.unwrap_err().contains("colour"));
    let front = ask("cut_out", json!({"clip": clip, "how": "front"})).await;
    if !cfg!(target_os = "macos") {
        assert!(front.unwrap_err().contains("Mac"));
        server.stop();
        return;
    }
    assert_eq!(front.unwrap()["changeset"], made["changeset"]);
    let clips = |timeline: Value| timeline["tracks"].as_array().unwrap().iter().flat_map(|t| t["clips"].as_array().unwrap().clone()).collect::<Vec<_>>();
    let now = clips(ask("get_timeline", json!({"short": short})).await.unwrap());
    assert_eq!((now.len(), &now[0]["cutOut"]["outline"], &now[1]["id"], &now[1]["cutOut"]), (2, &json!(0.0), clip, &Value::Null));
    ask("cut_out", json!({"clip": now[0]["id"], "how": "cut", "outline": 0.01, "outlineColor": "#ffcc00"})).await.unwrap();
    let now = clips(ask("get_timeline", json!({"short": short})).await.unwrap());
    assert_eq!(now[0]["cutOut"], json!({"outline": 0.01, "color": "#ffcc00"}));
    ask("cut_out", json!({"clip": now[0]["id"], "how": "undo"})).await.unwrap();
    assert_eq!(clips(ask("get_timeline", json!({"short": short})).await.unwrap())[0]["cutOut"], Value::Null);
    server.stop();
}
