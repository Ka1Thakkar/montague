//! Helpers shared by the tests that talk to the MCP server over HTTP.

#![allow(dead_code)]

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use montague_lib::index::Index;
use montague_lib::index::transcript::Transcripts;
use montague_lib::mcp::{Changed, Desk};
use montague_lib::project::session::Session;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The app's side of the MCP server, without the app: a session, an index,
/// and a count of the times an agent changed something.
#[derive(Default)]
pub struct TestDesk {
    pub session: Mutex<Session>,
    pub index: Index,
    pub transcripts: Option<Arc<Transcripts>>,
    pub changes: AtomicUsize,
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

pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// One JSON-RPC call over HTTP/1.1. Returns the status and the body.
pub async fn post(addr: std::net::SocketAddr, token: Option<&str>, extra: &[(&str, &str)], body: Value) -> (u16, String) {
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
pub async fn call(addr: std::net::SocketAddr, token: &str, tool: &str, args: Value) -> Result<Value, String> {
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
