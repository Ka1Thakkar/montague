//! Running an agent CLI headless, with Montague's MCP tools as its only
//! tools, and turning what it prints into [`AgentEvent`]s. One adapter per
//! CLI, since flags and output differ; Claude Code is the first.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

/// What an agent run reports, the same for every CLI.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AgentEvent {
    /// What the user asked for. Montague's own, never parsed from a CLI.
    Prompt { text: String },
    /// The run started; `session` continues the conversation next time.
    Started { session: String, model: Option<String> },
    /// Something the agent said.
    Text { text: String },
    /// The agent called a tool. `tool` has the server prefix taken off.
    ToolCall { id: String, tool: String, input: Value },
    /// A tool's answer, shortened.
    ToolResult { id: String, error: bool, summary: String },
    /// The run ended.
    Finished { error: Option<String>, cost_usd: Option<f64> },
}

/// The name Montague's server goes by in the agent's config.
pub const SERVER_NAME: &str = "montague";

const PROMPT: &str = "You are editing a video in Montague, a video editor. Your only tools are Montague's: \
read the timeline and media with them, and propose changes. Proposals go into a changeset the user reviews; \
nothing changes until they apply it. Name your changeset after what it does. Keep replies short: say what you \
proposed and anything the user should check.";

/// Where `name` is installed. Apps started from the Finder don't get the
/// shell's PATH, so the usual places are tried, then a login shell.
pub fn find_cli(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join(name)).collect())
        .unwrap_or_default();
    if let Some(home) = &home {
        candidates.push(home.join(".local/bin").join(name));
        candidates.push(home.join(".claude/local").join(name));
        candidates.push(home.join(".npm-global/bin").join(name));
    }
    candidates.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].iter().map(|d| Path::new(d).join(name)));
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let out = Command::new(shell).args(["-lc", &format!("command -v {name}")]).output().ok()?;
    let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    path.is_file().then_some(path)
}

/// The MCP config that points the agent at Montague, with its token.
pub fn mcp_config(url: &str, token: &str) -> Value {
    serde_json::json!({
        "mcpServers": {
            SERVER_NAME: { "type": "http", "url": url, "headers": { "Authorization": format!("Bearer {token}") } }
        }
    })
}

/// Claude Code, headless: no built-in tools, only Montague's server, its
/// tools allowed without asking and everything else refused. Runs in
/// `workdir` (an empty folder), so no project settings come along.
pub fn claude_command(cli: &Path, prompt: &str, mcp_config: &Path, resume: Option<&str>, workdir: &Path) -> Command {
    let mut c = Command::new(cli);
    c.current_dir(workdir)
        .args(["-p", "--output-format", "stream-json", "--verbose"])
        .args(["--tools", ""])
        .arg("--strict-mcp-config")
        .arg("--mcp-config")
        .arg(mcp_config)
        .args(["--allowedTools", &format!("mcp__{SERVER_NAME}__*")])
        .args(["--permission-mode", "dontAsk"])
        .args(["--setting-sources", "project"])
        .args(["--append-system-prompt", PROMPT])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(session) = resume {
        c.args(["--resume", session]);
    }
    // Last, after `--`, so a prompt starting with "-" isn't read as an option.
    c.arg("--").arg(prompt);
    c
}

fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// The events in one line of Claude Code's `stream-json` output. Lines it
/// doesn't know give none.
pub fn claude_events(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let text = |v: &Value| v.as_str().map(str::to_string);
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => match text(&v["session_id"]) {
            Some(session) => vec![AgentEvent::Started { session, model: text(&v["model"]) }],
            None => Vec::new(),
        },
        Some("assistant") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => text(&block["text"]).filter(|t| !t.trim().is_empty()).map(|text| AgentEvent::Text { text }),
                Some("tool_use") => {
                    let name = text(&block["name"]).unwrap_or_default();
                    let prefix = format!("mcp__{SERVER_NAME}__");
                    Some(AgentEvent::ToolCall {
                        id: text(&block["id"]).unwrap_or_default(),
                        tool: name.strip_prefix(&prefix).unwrap_or(&name).to_string(),
                        input: block["input"].clone(),
                    })
                }
                _ => None,
            })
            .collect(),
        Some("user") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "tool_result")
            .map(|block| {
                let content = match &block["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => String::new(),
                };
                AgentEvent::ToolResult {
                    id: text(&block["tool_use_id"]).unwrap_or_default(),
                    error: block["is_error"] == true,
                    summary: shorten(&content, 300),
                }
            })
            .collect(),
        Some("result") => {
            let failed = v["is_error"] == true || v["subtype"].as_str().is_some_and(|s| s != "success");
            let error = failed.then(|| {
                text(&v["result"])
                    .or_else(|| v["errors"].as_array().and_then(|e| e.first()).and_then(|e| e.as_str()).map(str::to_string))
                    .unwrap_or_else(|| v["subtype"].as_str().unwrap_or("failed").replace('_', " "))
            });
            vec![AgentEvent::Finished { error, cost_usd: v["total_cost_usd"].as_f64() }]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_stream_json_becomes_events() {
        let init = r#"{"type":"system","subtype":"init","session_id":"abc","model":"claude-opus-5-5","tools":["mcp__montague__get_timeline"]}"#;
        assert_eq!(claude_events(init), vec![AgentEvent::Started { session: "abc".into(), model: Some("claude-opus-5-5".into()) }]);

        let assistant = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","id":"t1","name":"mcp__montague__find_silences","input":{"media":7}}]}}"#;
        assert_eq!(
            claude_events(assistant),
            vec![
                AgentEvent::Text { text: "Looking.".into() },
                AgentEvent::ToolCall { id: "t1".into(), tool: "find_silences".into(), input: json!({"media": 7}) },
            ]
        );

        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"{\"total\":3.2}"}]}]}}"#;
        assert_eq!(claude_events(result), vec![AgentEvent::ToolResult { id: "t1".into(), error: false, summary: "{\"total\":3.2}".into() }]);

        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","session_id":"abc","total_cost_usd":0.12}"#;
        assert_eq!(claude_events(done), vec![AgentEvent::Finished { error: None, cost_usd: Some(0.12) }]);
        let failed = r#"{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"abc"}"#;
        assert_eq!(claude_events(failed), vec![AgentEvent::Finished { error: Some("error max turns".into()), cost_usd: None }]);

        assert!(claude_events("not json").is_empty());
        assert!(claude_events(r#"{"type":"stream_event"}"#).is_empty());
    }

    #[test]
    fn the_prompt_is_never_read_as_an_option() {
        let c = claude_command(Path::new("/bin/claude"), "-remove the ums", Path::new("/tmp/c.json"), Some("abc"), Path::new("/tmp"));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(&args[args.len() - 2..], ["--", "-remove the ums"]);
        assert_eq!(args.iter().filter(|a| *a == "-remove the ums").count(), 1);
    }

    #[test]
    fn long_results_are_shortened_on_a_character_boundary() {
        let s = shorten(&"é".repeat(400), 300);
        assert_eq!(s.chars().count(), 301);
        assert!(s.ends_with('…'));
    }
}
