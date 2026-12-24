//! Antigravity, over the Agent Client Protocol (`agy acp`): JSON-RPC on
//! its stdin and stdout. Montague is the client. It gives the session
//! Montague's MCP server and no other, offers no file system or terminal of
//! its own, allows Montague's tools when asked and refuses everything else,
//! and turns the session's updates into [`AgentEvent`]s.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::adapter::{AgentEvent, PROMPT, SERVER_NAME, shorten};
use crate::connections::{Connection, DEFAULT_MODEL};

/// `agy acp`, run in `workdir` with the connection's account folder.
pub fn command(cli: &Path, connection: &Connection, workdir: &Path) -> Command {
    let mut c = Command::new(cli);
    c.current_dir(workdir).arg("acp");
    if let Some(folder) = connection.folder() {
        c.arg("--gemini-dir").arg(folder);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Initialize,
    NewSession,
    LoadSession,
    SetModel,
    Prompt,
}

/// One turn of a conversation with the agent.
pub struct Acp<W: Write> {
    out: W,
    cwd: PathBuf,
    url: String,
    token: String,
    /// The session to continue, if any.
    resume: Option<String>,
    model: String,
    prompt: String,
    /// An old session was continued, which has the instructions already.
    loaded: bool,
    /// Montague's tool names: the only tools allowed.
    tools: Vec<String>,
    session: Option<String>,
    next_id: u64,
    asked: HashMap<u64, Asked>,
    /// What the agent has said since the last tool call, in pieces.
    text: String,
    /// Updates before the prompt replay a loaded session: not news.
    prompted: bool,
    /// Models the agent offered, to remember for the picker.
    pub models: Option<Vec<(String, String)>>,
    /// The turn is over.
    pub done: bool,
}

impl<W: Write> Acp<W> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(out: W, cwd: &Path, url: &str, token: &str, resume: Option<String>, model: &str, prompt: &str, tools: Vec<String>) -> Self {
        Acp {
            out,
            cwd: cwd.to_path_buf(),
            url: url.into(),
            token: token.into(),
            resume,
            model: model.into(),
            prompt: prompt.into(),
            loaded: false,
            tools,
            session: None,
            next_id: 0,
            asked: HashMap::new(),
            text: String::new(),
            prompted: false,
            models: None,
            done: false,
        }
    }

    fn send(&mut self, message: Value) -> std::io::Result<()> {
        let mut line = message.to_string();
        line.push('\n');
        self.out.write_all(line.as_bytes())?;
        self.out.flush()
    }

    fn ask(&mut self, what: Asked, method: &str, params: Value) -> std::io::Result<()> {
        let id = self.next_id;
        self.next_id += 1;
        self.asked.insert(id, what);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    /// Opens the conversation. Everything after follows from the replies.
    pub fn start(&mut self) -> std::io::Result<()> {
        self.ask(
            Asked::Initialize,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
            }),
        )
    }

    fn servers(&self) -> Value {
        json!([{
            "type": "http",
            "name": SERVER_NAME,
            "url": self.url,
            "headers": [{ "name": "Authorization", "value": format!("Bearer {}", self.token) }],
        }])
    }

    fn new_session(&mut self) -> std::io::Result<()> {
        let params = json!({ "cwd": self.cwd, "mcpServers": self.servers() });
        self.ask(Asked::NewSession, "session/new", params)
    }

    fn prompt(&mut self) -> std::io::Result<()> {
        self.prompted = true;
        let text = if self.loaded { self.prompt.clone() } else { format!("{PROMPT}\n\n{}", self.prompt) };
        let params = json!({ "sessionId": self.session, "prompt": [{ "type": "text", "text": text }] });
        self.ask(Asked::Prompt, "session/prompt", params)
    }

    /// Once the session is open: the model, if one was chosen, then the prompt.
    fn session_open(&mut self, models: &Value) -> std::io::Result<Vec<AgentEvent>> {
        if let Some(list) = models["availableModels"].as_array() {
            let found: Vec<(String, String)> = list
                .iter()
                .filter_map(|m| {
                    let id = m["modelId"].as_str()?;
                    Some((id.to_string(), m["name"].as_str().unwrap_or(id).to_string()))
                })
                .collect();
            if !found.is_empty() {
                self.models = Some(found);
            }
        }
        let offered = self.models.as_ref().is_some_and(|m| m.iter().any(|(id, _)| *id == self.model));
        let started = AgentEvent::Started {
            session: self.session.clone().unwrap_or_default(),
            model: if offered { Some(self.model.clone()) } else { models["currentModelId"].as_str().map(str::to_string) },
        };
        if self.model != DEFAULT_MODEL && offered {
            let params = json!({ "sessionId": self.session, "modelId": self.model });
            self.ask(Asked::SetModel, "session/set_model", params)?;
        } else {
            self.prompt()?;
        }
        Ok(vec![started])
    }

    /// What the agent has said so far, as one event.
    fn flush(&mut self) -> Vec<AgentEvent> {
        let text = std::mem::take(&mut self.text);
        if text.trim().is_empty() { Vec::new() } else { vec![AgentEvent::Text { text }] }
    }

    fn finish(&mut self, error: Option<String>) -> Vec<AgentEvent> {
        self.done = true;
        let mut events = self.flush();
        events.push(AgentEvent::Finished { error, cost_usd: None });
        events
    }

    /// Montague's tool named in a tool call's title, if it is one.
    fn our_tool(&self, title: &str) -> Option<String> {
        let words: Vec<&str> = title.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).collect();
        self.tools
            .iter()
            .find(|t| words.iter().any(|w| w == t || w.strip_prefix(&format!("mcp__{SERVER_NAME}__")) == Some(t)))
            .cloned()
    }

    /// Handles one line from the agent, answering it where it asks
    /// something. A broken pipe ends the turn.
    pub fn on_line(&mut self, line: &str) -> Vec<AgentEvent> {
        match self.handle(line) {
            Ok(events) => events,
            Err(e) => self.finish(Some(format!("lost touch with Antigravity: {e}"))),
        }
    }

    fn handle(&mut self, line: &str) -> std::io::Result<Vec<AgentEvent>> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return Ok(Vec::new()) };
        match (v.get("method").and_then(Value::as_str), v.get("id")) {
            (Some(method), Some(id)) => self.request(method, id.clone(), &v["params"]),
            (Some("session/update"), None) => Ok(self.update(&v["params"]["update"])),
            (Some(_), None) => Ok(Vec::new()),
            (None, Some(id)) => self.response(id, &v),
            (None, None) => Ok(Vec::new()),
        }
    }

    /// The agent asks the client something: permission for a tool, or the
    /// file system and terminal, which Montague doesn't offer.
    fn request(&mut self, method: &str, id: Value, params: &Value) -> std::io::Result<Vec<AgentEvent>> {
        if method != "session/request_permission" {
            return self.send(json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": "Montague doesn't offer that" },
            }))
            .map(|_| Vec::new());
        }
        let call = &params["toolCall"];
        let title = call["title"].as_str().unwrap_or_default();
        let ours = self.our_tool(title).is_some();
        let options = params["options"].as_array().cloned().unwrap_or_default();
        let pick = |kinds: &[&str]| {
            kinds.iter().find_map(|k| options.iter().find(|o| o["kind"] == *k)).and_then(|o| o["optionId"].as_str()).map(str::to_string)
        };
        let choice = if ours { pick(&["allow_once", "allow_always"]) } else { pick(&["reject_once", "reject_always"]) };
        let outcome = match choice {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } }))?;
        Ok(Vec::new())
    }

    fn update(&mut self, update: &Value) -> Vec<AgentEvent> {
        if !self.prompted {
            return Vec::new();
        }
        let text = |v: &Value| v.as_str().map(str::to_string);
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(t) = update["content"]["text"].as_str() {
                    self.text.push_str(t);
                }
                Vec::new()
            }
            Some("tool_call") => {
                let title = update["title"].as_str().unwrap_or_default();
                let mut events = self.flush();
                events.push(AgentEvent::ToolCall {
                    id: text(&update["toolCallId"]).unwrap_or_default(),
                    tool: self.our_tool(title).unwrap_or_else(|| title.to_string()),
                    input: update["rawInput"].clone(),
                });
                events
            }
            Some("tool_call_update") => {
                let status = update["status"].as_str();
                if !matches!(status, Some("completed" | "failed")) {
                    return Vec::new();
                }
                let content = update["content"]
                    .as_array()
                    .map(|parts| parts.iter().filter_map(|p| p["content"]["text"].as_str()).collect::<Vec<_>>().join("\n"))
                    .filter(|t| !t.is_empty())
                    .or_else(|| update["rawOutput"].as_str().map(str::to_string))
                    .unwrap_or_default();
                vec![AgentEvent::ToolResult {
                    id: text(&update["toolCallId"]).unwrap_or_default(),
                    error: status == Some("failed"),
                    summary: shorten(&content, 300),
                }]
            }
            _ => Vec::new(),
        }
    }

    fn response(&mut self, id: &Value, v: &Value) -> std::io::Result<Vec<AgentEvent>> {
        let Some(asked) = id.as_u64().and_then(|id| self.asked.remove(&id)) else { return Ok(Vec::new()) };
        let result = &v["result"];
        let error = v.get("error").map(|e| e["message"].as_str().unwrap_or("Antigravity refused").to_string());
        match (asked, error) {
            (Asked::Initialize, Some(e)) => Ok(self.finish(Some(e))),
            (Asked::Initialize, None) => {
                let can_load = result["agentCapabilities"]["loadSession"] == true;
                match self.resume.clone() {
                    Some(session) if can_load => {
                        self.session = Some(session.clone());
                        let params = json!({ "sessionId": session, "cwd": self.cwd, "mcpServers": self.servers() });
                        self.ask(Asked::LoadSession, "session/load", params)?;
                    }
                    _ => self.new_session()?,
                }
                Ok(Vec::new())
            }
            // The old session is gone: start afresh.
            (Asked::LoadSession, Some(_)) => {
                self.session = None;
                self.new_session()?;
                Ok(Vec::new())
            }
            (Asked::LoadSession, None) => {
                self.loaded = true;
                self.session_open(&result["models"])
            }
            (Asked::NewSession, Some(e)) => Ok(self.finish(Some(e))),
            (Asked::NewSession, None) => {
                self.session = result["sessionId"].as_str().map(str::to_string);
                if self.session.is_none() {
                    return Ok(self.finish(Some("Antigravity didn't open a session".into())));
                }
                self.session_open(&result["models"])
            }
            // A model it won't switch to leaves the account's own.
            (Asked::SetModel, _) => {
                self.prompt()?;
                Ok(Vec::new())
            }
            (Asked::Prompt, Some(e)) => Ok(self.finish(Some(e))),
            (Asked::Prompt, None) => {
                let error = match result["stopReason"].as_str() {
                    Some("refusal") => Some("Antigravity refused".to_string()),
                    Some("cancelled") => Some("stopped".to_string()),
                    Some("max_tokens" | "max_turn_requests") => Some("Antigravity stopped at its limit".to_string()),
                    _ => None,
                };
                Ok(self.finish(error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(acp: &Acp<Vec<u8>>) -> Vec<Value> {
        String::from_utf8_lossy(&acp.out).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn acp(resume: Option<&str>, model: &str) -> Acp<Vec<u8>> {
        let tools = vec!["get_timeline".to_string(), "cut_media_ranges".to_string()];
        Acp::new(Vec::new(), Path::new("/tmp/work"), "http://127.0.0.1:9/mcp", "tok", resume.map(str::to_string), model, "cut the ums", tools)
    }

    #[test]
    fn a_turn_opens_a_session_with_only_montague_and_reports_what_happens() {
        let mut a = acp(None, "gemini-4-pro");
        a.start().unwrap();
        assert_eq!(sent(&a)[0]["method"], "initialize");
        assert_eq!(sent(&a)[0]["params"]["clientCapabilities"]["terminal"], false);

        a.on_line(r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}"#);
        let new = &sent(&a)[1];
        assert_eq!(new["method"], "session/new");
        let servers = new["params"]["mcpServers"].as_array().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["url"], "http://127.0.0.1:9/mcp");
        assert_eq!(servers[0]["headers"][0]["value"], "Bearer tok");

        let opened = a.on_line(
            r#"{"jsonrpc":"2.0","id":1,"result":{"sessionId":"s1","models":{"currentModelId":"gemini-4-flash","availableModels":[{"modelId":"gemini-4-flash","name":"Gemini 4 Flash"},{"modelId":"gemini-4-pro","name":"Gemini 4 Pro"}]}}}"#,
        );
        assert_eq!(opened, vec![AgentEvent::Started { session: "s1".into(), model: Some("gemini-4-pro".into()) }]);
        assert_eq!(a.models.as_ref().unwrap().len(), 2);
        // The chosen model first, then the prompt, with the instructions on a new session.
        assert_eq!(sent(&a)[2]["method"], "session/set_model");
        a.on_line(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#);
        let prompt = &sent(&a)[3];
        assert_eq!(prompt["method"], "session/prompt");
        let text = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(PROMPT) && text.ends_with("cut the ums"));

        // Talk, a tool call and its result, more talk, the end.
        let update = |u: &str| format!(r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{u}}}}}"#);
        assert!(a.on_line(&update(r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Looking at "}}"#)).is_empty());
        a.on_line(&update(r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"the timeline."}}"#));
        let call = a.on_line(&update(r#"{"sessionUpdate":"tool_call","toolCallId":"t1","title":"mcp__montague__get_timeline","status":"pending","rawInput":{}}"#));
        assert_eq!(call[0], AgentEvent::Text { text: "Looking at the timeline.".into() });
        assert_eq!(call[1], AgentEvent::ToolCall { id: "t1".into(), tool: "get_timeline".into(), input: json!({}) });
        let done = a.on_line(&update(
            r#"{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"{\"tracks\":[]}"}}]}"#,
        ));
        assert_eq!(done, vec![AgentEvent::ToolResult { id: "t1".into(), error: false, summary: "{\"tracks\":[]}".into() }]);
        a.on_line(&update(r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Proposed two cuts."}}"#));
        let end = a.on_line(r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#);
        assert_eq!(end, vec![AgentEvent::Text { text: "Proposed two cuts.".into() }, AgentEvent::Finished { error: None, cost_usd: None }]);
        assert!(a.done);
    }

    #[test]
    fn only_montagues_tools_are_allowed_and_nothing_else_is_offered() {
        let mut a = acp(None, DEFAULT_MODEL);
        let ask = |title: &str| {
            format!(
                r#"{{"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{{"sessionId":"s1","toolCall":{{"toolCallId":"t","title":"{title}"}},"options":[{{"optionId":"yes","kind":"allow_once","name":"Allow"}},{{"optionId":"no","kind":"reject_once","name":"Reject"}}]}}}}"#
            )
        };
        a.on_line(&ask("cut_media_ranges (montague)"));
        a.on_line(&ask("Run shell command: rm -rf ~"));
        a.on_line(&ask("Edit get_timeline_notes.md"));
        a.on_line(r#"{"jsonrpc":"2.0","id":"f","method":"fs/read_text_file","params":{"path":"/etc/passwd"}}"#);
        let replies = sent(&a);
        assert_eq!(replies[0]["result"]["outcome"]["optionId"], "yes");
        assert_eq!(replies[1]["result"]["outcome"]["optionId"], "no");
        // A whole tool name, not part of a word.
        assert_eq!(replies[2]["result"]["outcome"]["optionId"], "no");
        assert_eq!(replies[3]["error"]["code"], -32601);
    }

    #[test]
    fn a_session_is_continued_and_its_replay_is_not_news() {
        let mut a = acp(Some("s9"), DEFAULT_MODEL);
        a.start().unwrap();
        a.on_line(r#"{"jsonrpc":"2.0","id":0,"result":{"agentCapabilities":{"loadSession":true}}}"#);
        assert_eq!(sent(&a)[1]["method"], "session/load");
        assert_eq!(sent(&a)[1]["params"]["sessionId"], "s9");
        // The old conversation replays before the load answers.
        let replay = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s9","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}}}"#;
        assert!(a.on_line(replay).is_empty());
        let opened = a.on_line(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        assert_eq!(opened, vec![AgentEvent::Started { session: "s9".into(), model: None }]);
        let prompt = &sent(&a)[2];
        assert_eq!(prompt["params"]["prompt"][0]["text"], "cut the ums", "no instructions again");
        let end = a.on_line(r#"{"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}"#);
        assert_eq!(end, vec![AgentEvent::Finished { error: None, cost_usd: None }], "the replay isn't said again");
    }

    #[test]
    fn a_lost_session_starts_afresh_and_errors_end_the_turn() {
        let mut a = acp(Some("gone"), DEFAULT_MODEL);
        a.start().unwrap();
        a.on_line(r#"{"jsonrpc":"2.0","id":0,"result":{"agentCapabilities":{"loadSession":true}}}"#);
        a.on_line(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"no such session"}}"#);
        assert_eq!(sent(&a)[2]["method"], "session/new");
        let end = a.on_line(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Please sign in"}}"#);
        assert_eq!(end, vec![AgentEvent::Finished { error: Some("Please sign in".into()), cost_usd: None }]);
    }
}
