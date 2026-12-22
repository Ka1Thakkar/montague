//! Running an agent CLI headless, with Montague's MCP tools as its only
//! tools, and turning what it prints into [`AgentEvent`]s. One adapter per
//! CLI, since flags and output differ: Claude Code and Codex here, and
//! Antigravity over the Agent Client Protocol (see [`crate::acp`]).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

use crate::connections::{Connection, DEFAULT_MODEL};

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

pub const PROMPT: &str = "You are editing a video in Montague, a video editor. Your only tools are Montague's: \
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
/// `workdir` (an empty folder), so no project settings come along; the
/// connection's folder picks the account.
pub fn claude_command(
    cli: &Path,
    connection: &Connection,
    prompt: &str,
    mcp_config: &Path,
    resume: Option<&str>,
    workdir: &Path,
) -> Command {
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
    c.env_remove("CLAUDE_CONFIG_DIR");
    if let Some(folder) = connection.folder() {
        c.env("CLAUDE_CONFIG_DIR", folder);
    }
    if connection.model != DEFAULT_MODEL {
        c.args(["--model", &connection.model]);
    }
    if let Some(effort) = connection.effort() {
        c.args(["--effort", effort]);
    }
    if let Some(session) = resume {
        c.args(["--resume", session]);
    }
    // Last, after `--`, so a prompt starting with "-" isn't read as an option.
    c.arg("--").arg(prompt);
    c
}

/// A TOML string, for Codex's `-c key=value`: JSON's escaping is TOML's.
fn toml(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The environment variable Codex reads Montague's token from.
pub const CODEX_TOKEN_VAR: &str = "MONTAGUE_MCP_TOKEN";

/// Codex, headless: its shell, web search, apps and the rest off, none of
/// the user's own config, MCP servers or rules, and only Montague's server,
/// its tools approved without asking. The prompt goes on stdin (with the
/// instructions first, on a new session), so it's never read as a flag.
/// Returns the command and what to write to its stdin.
pub fn codex_command(cli: &Path, connection: &Connection, prompt: &str, url: &str, resume: Option<&str>, workdir: &Path) -> (Command, String) {
    let mut c = Command::new(cli);
    c.current_dir(workdir).arg("exec");
    if let Some(session) = resume {
        c.args(["resume", session]);
    }
    c.args(["--json", "--skip-git-repo-check", "--ignore-user-config", "--ignore-rules"]);
    let mut set = |key: &str, value: String| {
        c.arg("-c").arg(format!("{key}={value}"));
    };
    set("sandbox_mode", toml("read-only"));
    set("approval_policy", toml("never"));
    set("forced_login_method", toml("chatgpt"));
    set("project_doc_max_bytes", "0".into());
    set("web_search", toml("disabled"));
    for feature in [
        "shell_tool",
        "code_mode",
        "code_mode_only",
        "apps",
        "browser_use",
        "computer_use",
        "multi_agent",
        "multi_agent_v2",
    ] {
        set(&format!("features.{feature}"), "false".into());
    }
    set("skills.include_instructions", "false".into());
    set("mcp_servers", "{}".into());
    set(&format!("mcp_servers.{SERVER_NAME}.url"), toml(url));
    set(&format!("mcp_servers.{SERVER_NAME}.bearer_token_env_var"), toml(CODEX_TOKEN_VAR));
    // Codex asks before each MCP tool by default, and "never" would refuse them.
    set(&format!("mcp_servers.{SERVER_NAME}.default_tools_approval_mode"), toml("approve"));
    if let Some(effort) = connection.effort() {
        set("model_reasoning_effort", toml(effort));
    }
    if connection.model != DEFAULT_MODEL {
        c.args(["--model", &connection.model]);
    }
    c.arg("-").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.env_remove("CODEX_HOME");
    if let Some(folder) = connection.folder() {
        c.env("CODEX_HOME", folder);
    }
    let input = if resume.is_some() { prompt.to_string() } else { format!("{PROMPT}\n\n{prompt}") };
    (c, input)
}

/// The events in one line of `codex exec --json` output.
pub fn codex_events(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let text = |v: &Value| v.as_str().map(str::to_string);
    let item = &v["item"];
    match (v["type"].as_str(), item["type"].as_str()) {
        (Some("thread.started"), _) => {
            text(&v["thread_id"]).map(|session| AgentEvent::Started { session, model: None }).into_iter().collect()
        }
        (Some("item.started"), Some("mcp_tool_call")) => vec![AgentEvent::ToolCall {
            id: text(&item["id"]).unwrap_or_default(),
            tool: text(&item["tool"]).unwrap_or_default(),
            input: item["arguments"].clone(),
        }],
        (Some("item.completed"), Some("mcp_tool_call")) => {
            let error = item["error"]["message"].as_str().or(item["error"].as_str());
            let content = item["result"]["content"]
                .as_array()
                .map(|parts| parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default();
            vec![AgentEvent::ToolResult {
                id: text(&item["id"]).unwrap_or_default(),
                error: error.is_some() || item["status"] == "failed" || item["result"]["isError"] == true,
                summary: shorten(error.unwrap_or(&content), 300),
            }]
        }
        (Some("item.completed"), Some("agent_message")) => {
            text(&item["text"]).filter(|t| !t.trim().is_empty()).map(|text| AgentEvent::Text { text }).into_iter().collect()
        }
        (Some("turn.completed"), _) => vec![AgentEvent::Finished { error: None, cost_usd: None }],
        (Some("turn.failed"), _) => vec![AgentEvent::Finished {
            error: Some(text(&v["error"]["message"]).unwrap_or_else(|| "Codex couldn't finish".into())),
            cost_usd: None,
        }],
        _ => Vec::new(),
    }
}

pub(crate) fn shorten(text: &str, max: usize) -> String {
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
    use crate::connections::Cli;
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

    fn connection(cli: Cli, model: &str, effort: Option<&str>) -> Connection {
        Connection {
            id: "c1".into(),
            cli,
            label: "Work".into(),
            folder: Some("/accounts/work".into()),
            model: model.into(),
            effort: effort.map(str::to_string),
            models: Vec::new(),
        }
    }

    fn args(c: &Command) -> Vec<String> {
        c.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn env(c: &Command, key: &str) -> Option<String> {
        c.get_envs().find(|(k, _)| *k == key).and_then(|(_, v)| v).map(|v| v.to_string_lossy().into_owned())
    }

    #[test]
    fn the_prompt_is_never_read_as_an_option() {
        let conn = connection(Cli::Claude, DEFAULT_MODEL, None);
        let c = claude_command(Path::new("/bin/claude"), &conn, "-remove the ums", Path::new("/tmp/c.json"), Some("abc"), Path::new("/tmp"));
        let a = args(&c);
        assert_eq!(&a[a.len() - 2..], ["--", "-remove the ums"]);
        assert_eq!(a.iter().filter(|a| *a == "-remove the ums").count(), 1);
        assert!(!a.contains(&"--model".to_string()), "the CLI's own default");
    }

    #[test]
    fn a_claude_connection_brings_its_account_model_and_effort() {
        let conn = connection(Cli::Claude, "some-model", Some("high"));
        let c = claude_command(Path::new("/bin/claude"), &conn, "cut", Path::new("/tmp/c.json"), None, Path::new("/tmp"));
        let joined = args(&c).join(" ");
        assert!(joined.contains("--model some-model") && joined.contains("--effort high"), "{joined}");
        assert_eq!(env(&c, "CLAUDE_CONFIG_DIR").as_deref(), Some("/accounts/work"));

        // An effort the CLI doesn't take isn't passed.
        let conn = connection(Cli::Claude, DEFAULT_MODEL, Some("turbo"));
        let c = claude_command(Path::new("/bin/claude"), &conn, "cut", Path::new("/tmp/c.json"), None, Path::new("/tmp"));
        assert!(!args(&c).contains(&"--effort".to_string()));
    }

    #[test]
    fn codex_gets_only_montague_and_the_prompt_on_stdin() {
        let conn = connection(Cli::Codex, "some-model", Some("low"));
        let (c, input) = codex_command(Path::new("/bin/codex"), &conn, "-cut the ums", "http://127.0.0.1:1/mcp", None, Path::new("/tmp"));
        let a = args(&c);
        assert_eq!(&a[..1], ["exec"]);
        assert_eq!(a.last().map(String::as_str), Some("-"), "the prompt comes on stdin");
        assert!(!a.iter().any(|a| a.contains("cut the ums")));
        assert!(input.starts_with(PROMPT) && input.ends_with("-cut the ums"));
        let joined = a.join(" ");
        for expected in [
            "sandbox_mode=\"read-only\"",
            "mcp_servers={}",
            "mcp_servers.montague.url=\"http://127.0.0.1:1/mcp\"",
            "mcp_servers.montague.bearer_token_env_var=\"MONTAGUE_MCP_TOKEN\"",
            "features.shell_tool=false",
            "model_reasoning_effort=\"low\"",
            "--model some-model",
            "--ignore-user-config",
        ] {
            assert!(joined.contains(expected), "missing {expected} in {joined}");
        }
        assert_eq!(env(&c, "CODEX_HOME").as_deref(), Some("/accounts/work"));

        // Continuing: the session's id, and the prompt alone.
        let (c, input) = codex_command(Path::new("/bin/codex"), &conn, "again", "http://x", Some("t-1"), Path::new("/tmp"));
        assert_eq!(&args(&c)[..3], ["exec", "resume", "t-1"]);
        assert_eq!(input, "again");
    }

    #[test]
    fn codex_events_become_agent_events() {
        let started = r#"{"type":"thread.started","thread_id":"t-1"}"#;
        assert_eq!(codex_events(started), vec![AgentEvent::Started { session: "t-1".into(), model: None }]);
        let call = r#"{"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"montague","tool":"find_silences","arguments":{"media":7},"status":"in_progress"}}"#;
        assert_eq!(codex_events(call), vec![AgentEvent::ToolCall { id: "i1".into(), tool: "find_silences".into(), input: json!({"media": 7}) }]);
        let result = r#"{"type":"item.completed","item":{"id":"i1","type":"mcp_tool_call","tool":"find_silences","status":"completed","result":{"content":[{"type":"text","text":"3 found"}]}}}"#;
        assert_eq!(codex_events(result), vec![AgentEvent::ToolResult { id: "i1".into(), error: false, summary: "3 found".into() }]);
        let failed = r#"{"type":"item.completed","item":{"id":"i2","type":"mcp_tool_call","status":"failed","error":{"message":"no such media"}}}"#;
        assert_eq!(codex_events(failed), vec![AgentEvent::ToolResult { id: "i2".into(), error: true, summary: "no such media".into() }]);
        let said = r#"{"type":"item.completed","item":{"id":"i3","type":"agent_message","text":"Proposed two cuts."}}"#;
        assert_eq!(codex_events(said), vec![AgentEvent::Text { text: "Proposed two cuts.".into() }]);
        assert_eq!(codex_events(r#"{"type":"turn.completed","usage":{}}"#), vec![AgentEvent::Finished { error: None, cost_usd: None }]);
        let turn_failed = r#"{"type":"turn.failed","error":{"message":"usage limit"}}"#;
        assert_eq!(codex_events(turn_failed), vec![AgentEvent::Finished { error: Some("usage limit".into()), cost_usd: None }]);
        assert!(codex_events("not json").is_empty());
    }

    #[test]
    fn long_results_are_shortened_on_a_character_boundary() {
        let s = shorten(&"é".repeat(400), 300);
        assert_eq!(s.chars().count(), 301);
        assert!(s.ends_with('…'));
    }
}
