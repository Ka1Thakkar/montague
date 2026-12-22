//! Agents in the app: the MCP server they talk to, the token that lets
//! agent apps connect, and the changesets they propose, which the user
//! applies or rejects here.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::acp::{self, Acp};
use crate::adapter::{self, AgentEvent};
use crate::connections::{self, Cli, Connections};
use crate::conversations::{Conversations, State as Outcome, Summary};

use crate::index::Index;
use crate::index::transcript::Transcripts;
use crate::speech::Speech;
use crate::mcp::{self, Callers, Changed, Desk};
use crate::project::session::{Preview, Session};
use crate::workspace::Workspace;

/// Where agent apps find Montague, unless something else has the port.
const PORT: u16 = 47_731;

/// The name changesets from connected agent apps go under.
const EXTERNAL: &str = "Connected agent";

/// The tools' way into the open project.
struct AppDesk {
    app: AppHandle,
    index: Index,
}

impl Desk for AppDesk {
    fn with_session(&self, f: &mut dyn FnMut(&mut Session) -> Changed) {
        let workspace = self.app.state::<Workspace>();
        let mut inner = workspace.lock();
        if f(&mut inner.session) != Changed::Nothing {
            let _ = inner.publish(&self.app, false);
        }
    }

    fn index(&self) -> &Index {
        &self.index
    }

    fn transcripts(&self) -> Option<&Transcripts> {
        self.app.try_state::<Speech>().map(|s| &*s.inner().transcripts)
    }
}

/// How a run's output is read.
enum Driver {
    Claude,
    Codex,
    /// Antigravity, over the Agent Client Protocol: replies go back on stdin.
    Acp(Box<Acp<ChildStdin>>),
}

pub struct Agents {
    callers: Arc<Callers>,
    /// The token agent apps connect with, kept across launches.
    token: Mutex<String>,
    url: Mutex<Option<String>>,
    /// The conversations, with their logs, so a panel opened later (in
    /// another window, say) shows all of them.
    conversations: Mutex<Conversations>,
    /// The process of each run going now, by run id, to stop it.
    children: Mutex<HashMap<u64, Arc<Mutex<Option<Child>>>>>,
}

/// Keeps `event` in its conversation's log and sends it to every window.
fn record(app: &AppHandle, conversation: u64, run: u64, event: AgentEvent) {
    let agents = app.state::<Agents>();
    let mut all = lock(&agents.conversations);
    // Sent with the log locked, so windows get events in the log's order.
    if let Some(event) = all.record(conversation, run, event) {
        let _ = app.emit("agent://event", event);
    }
}

/// Tells every window the conversations' titles and states.
fn publish_conversations(app: &AppHandle) {
    let summaries = lock(&app.state::<Agents>().conversations).summaries();
    let _ = app.emit("agent://conversations", summaries);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the install's token, making one the first time. Only the user can
/// read the file.
fn install_token(dir: &Path) -> Result<String, String> {
    let path = dir.join("mcp-token");
    if let Ok(token) = std::fs::read_to_string(&path)
        && token.trim().len() >= 32
    {
        return Ok(token.trim().to_string());
    }
    new_install_token(dir)
}

/// Makes and keeps a new install token, replacing any old one.
fn new_install_token(dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let token = mcp::new_token().map_err(|e| e.to_string())?;
    write_private(&dir.join("mcp-token"), token.as_bytes())?;
    Ok(token)
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let config = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let token = install_token(&config)?;
    let callers = Arc::new(Callers::default());
    callers.allow(&token, EXTERNAL);
    app.manage(Agents {
        callers: callers.clone(),
        token: Mutex::new(token),
        url: Mutex::new(None),
        conversations: Mutex::default(),
        children: Mutex::default(),
    });

    let descriptions = app.path().app_data_dir().map_err(|e| e.to_string())?.join("descriptions");
    let desk: Arc<dyn Desk> = Arc::new(AppDesk { app: app.clone(), index: Index::with_descriptions_in(descriptions) });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let server = match mcp::serve(desk.clone(), callers.clone(), PORT).await {
            Ok(s) => Ok(s),
            Err(_) => {
                // Something else has the port, and agent apps set up for it
                // will send it the token. Make that token worthless: they
                // reconnect with a new one, on the port used instead.
                let agents = app.state::<Agents>();
                let rotated = new_install_token(&config).map(|new| {
                    let old = std::mem::replace(&mut *lock(&agents.token), new.clone());
                    callers.revoke(&old);
                    callers.allow(&new, EXTERNAL);
                });
                let message = match rotated {
                    Ok(()) => format!(
                        "Port {PORT} is in use by another program, so Montague is using another port and a new token. \
                         Reconnect agent apps from the agent panel's Connect…"
                    ),
                    Err(e) => format!("Port {PORT} is in use by another program, and a new agent token couldn't be saved: {e}"),
                };
                let _ = app.emit("preview://error", message);
                mcp::serve(desk, callers, 0).await
            }
        };
        match server {
            Ok(server) => {
                *lock(&app.state::<Agents>().url) = Some(server.url());
                // Runs for the life of the app.
                std::mem::forget(server);
            }
            Err(e) => eprintln!("[agents] could not start the MCP server: {e}"),
        }
    });
    Ok(())
}

/// How an agent app connects: the server's address and the token.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    url: Option<String>,
    token: String,
}

#[tauri::command]
pub fn agent_connection(agents: State<'_, Agents>) -> Connection {
    Connection { url: lock(&agents.url).clone(), token: lock(&agents.token).clone() }
}

/// Applies changeset `id`, all of it or only the proposals in `only`.
#[tauri::command]
pub fn changeset_apply(app: AppHandle, workspace: State<'_, Workspace>, id: u64, only: Option<Vec<u64>>) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.apply_changeset(id, only.as_deref()).map_err(|e| e.to_string())?;
    inner.publish(&app, true)
}

/// The project as changeset `id`, or one of its proposals, would leave it,
/// to show on the timeline before applying. Async to stay off the main thread.
#[tauri::command]
pub async fn changeset_preview(workspace: State<'_, Workspace>, id: u64, proposal: Option<u64>) -> Result<Preview, String> {
    workspace.lock().session.preview(id, proposal).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn changeset_reject(app: AppHandle, workspace: State<'_, Workspace>, id: u64) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.reject_changeset(id).map_err(|e| e.to_string())?;
    inner.publish(&app, false)
}

/// Asks the chosen agent to do `prompt` in `conversation`, continuing it.
/// Other conversations may be running meanwhile. Events arrive as
/// `agent://event`; the run ends with a `finished` one.
#[tauri::command]
pub fn agent_start(app: AppHandle, agents: State<'_, Agents>, conversation: u64, prompt: String) -> Result<u64, String> {
    let prompt = prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("say what you'd like done".into());
    }
    let connections = app.state::<Connections>();
    let connection = match connections.selected() {
        Some(c) => c,
        None => {
            connections.listing(&connections::installed());
            connections.selected().ok_or("no agent is set up: install Claude Code, Codex or Antigravity, then pick it in Settings")?
        }
    };
    let name = connection.cli.name();
    let program = connection.cli.program();
    let cli = adapter::find_cli(program).ok_or_else(|| format!("{name} isn't installed, or isn't on the PATH (looked for `{program}`)"))?;
    let url = lock(&agents.url).clone().ok_or("Montague's MCP server isn't running")?;
    let (run, author, resume) = lock(&agents.conversations).begin(conversation, &prompt, &connection.id).map_err(|e| e.to_string())?;
    let end = |outcome: Outcome| {
        lock(&app.state::<Agents>().conversations).end(conversation, run, outcome);
        publish_conversations(&app);
    };

    // A token for this run only; for Claude Code, in a config only the user can read.
    let prepared = (|| {
        let token = mcp::new_token().map_err(|e| e.to_string())?;
        let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("agents");
        let workdir = dir.join("workdir");
        std::fs::create_dir_all(&workdir).map_err(|e| e.to_string())?;
        let config = dir.join(format!("run-{run}.json"));
        if connection.cli == Cli::Claude {
            write_private(&config, adapter::mcp_config(&url, &token).to_string().as_bytes())?;
        }
        Ok::<_, String>((token, workdir, config))
    })();
    let (token, workdir, config) = match prepared {
        Ok(p) => p,
        Err(e) => {
            end(Outcome::Failed { error: e.clone() });
            return Err(e);
        }
    };
    agents.callers.allow(&token, &author);
    let cleanup = {
        let (callers, token, config) = (agents.callers.clone(), token.clone(), config.clone());
        move || {
            callers.revoke(&token);
            let _ = std::fs::remove_file(&config);
        }
    };

    let (mut command, input) = match connection.cli {
        Cli::Claude => (adapter::claude_command(&cli, &connection, &prompt, &config, resume.as_deref(), &workdir), None),
        Cli::Codex => {
            let (mut c, input) = adapter::codex_command(&cli, &connection, &prompt, &url, resume.as_deref(), &workdir);
            c.env(adapter::CODEX_TOKEN_VAR, &token);
            (c, Some(input))
        }
        Cli::Antigravity => (acp::command(&cli, &connection, &workdir), None),
    };
    let started = command.spawn().map_err(|e| format!("could not start {name}: {e}")).and_then(|mut child| {
        let stdin = child.stdin.take();
        let driver = match connection.cli {
            Cli::Claude => Driver::Claude,
            Cli::Codex => {
                // Written from a thread, so a full pipe can't hold this one up.
                if let (Some(mut stdin), Some(input)) = (stdin, input) {
                    std::thread::spawn(move || {
                        let _ = stdin.write_all(input.as_bytes());
                    });
                }
                Driver::Codex
            }
            Cli::Antigravity => {
                let Some(stdin) = stdin else {
                    let _ = child.kill();
                    return Err(format!("could not talk to {name}"));
                };
                let mut acp = Acp::new(stdin, &workdir, &url, &token, resume.clone(), &connection.model, &prompt, mcp::tool_names());
                if let Err(e) = acp.start() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("could not talk to {name}: {e}"));
                }
                Driver::Acp(Box::new(acp))
            }
        };
        Ok((child, driver))
    });
    let (mut child, mut driver) = match started {
        Ok(c) => c,
        Err(error) => {
            cleanup();
            end(Outcome::Failed { error: error.clone() });
            return Err(error);
        }
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let child = Arc::new(Mutex::new(Some(child)));
    lock(&agents.children).insert(run, child.clone());
    record(&app, conversation, run, AgentEvent::Prompt { text: prompt });
    publish_conversations(&app);
    let connection_id = connection.id.clone();

    std::thread::Builder::new()
        .name(format!("montague-agent-{run}"))
        .spawn(move || {
            let emit = |event: AgentEvent| record(&app, conversation, run, event);
            let errors = std::thread::spawn(move || {
                let mut text = String::new();
                if let Some(mut e) = stderr {
                    let _ = e.read_to_string(&mut text);
                }
                text
            });
            let mut finished = false;
            let mut failure: Option<String> = None;
            let mut last_text = String::new();
            for line in stdout.map(BufReader::new).into_iter().flat_map(|r| r.lines()).map_while(Result::ok) {
                let events = match &mut driver {
                    Driver::Claude => adapter::claude_events(&line),
                    Driver::Codex => adapter::codex_events(&line),
                    Driver::Acp(acp) => acp.on_line(&line),
                };
                for event in events {
                    match &event {
                        AgentEvent::Finished { error, .. } => {
                            finished = true;
                            failure = error.clone();
                        }
                        AgentEvent::Text { text } => last_text = text.clone(),
                        _ => {}
                    }
                    emit(event);
                }
                // An ACP agent keeps running for the next turn; this one is over.
                if let Driver::Acp(acp) = &driver
                    && acp.done
                {
                    if let Some(c) = lock(&child).as_mut() {
                        let _ = c.kill();
                    }
                    break;
                }
            }
            if let Driver::Acp(acp) = &mut driver
                && let Some(models) = acp.models.take()
            {
                app.state::<Connections>().learn_models(&connection_id, models);
                connections::publish(&app);
            }
            // Output ends when the process does (or is stopped).
            let status = lock(&child).take().map(|mut c| c.wait());
            let errors = errors.join().unwrap_or_default();
            let stopped = status.is_none();
            if !finished {
                let error = if stopped {
                    "stopped".to_string()
                } else {
                    let tail: Vec<&str> = errors.lines().rev().take(5).collect();
                    let tail: Vec<&str> = tail.into_iter().rev().collect();
                    if tail.is_empty() { format!("{name} ended without an answer") } else { tail.join("\n") }
                };
                failure = Some(error.clone());
                emit(AgentEvent::Finished { error: Some(error), cost_usd: None });
            }
            cleanup();
            lock(&app.state::<Agents>().children).remove(&run);
            let outcome = match (&failure, stopped) {
                (_, true) => Outcome::Stopped,
                (Some(error), false) => Outcome::Failed { error: error.clone() },
                (None, false) => Outcome::Done,
            };
            lock(&app.state::<Agents>().conversations).end(conversation, run, outcome);
            publish_conversations(&app);
            if !stopped {
                let title = lock(&app.state::<Agents>().conversations).title(conversation);
                tell_away_user(&app, &title, failure.as_deref(), &last_text);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(run)
}

/// When Montague isn't in front, says that the agent is done: a system
/// notification, and the changesets waiting as a badge on the app's icon
/// (cleared when the window comes back to the front).
fn tell_away_user(app: &AppHandle, conversation: &str, failure: Option<&str>, last_text: &str) {
    let Some(window) = app.get_webview_window("main") else { return };
    if window.is_focused().unwrap_or(true) {
        return;
    }
    let waiting = app.state::<Workspace>().lock().session.changesets().iter().map(|c| c.proposals.len()).sum::<usize>();
    let (title, body) = match failure {
        Some(error) => ("The agent stopped with an error".to_string(), error.lines().last().unwrap_or(error).to_string()),
        None if waiting > 0 => (
            "The agent is done".to_string(),
            format!("{waiting} proposed change{} to review", if waiting == 1 { "" } else { "s" }),
        ),
        None => ("The agent is done".to_string(), last_text.trim().to_string()),
    };
    let body: String = body.chars().take(180).collect();
    // Which conversation, when several may be going.
    let title = if conversation.is_empty() { title } else { format!("{title}: {conversation}") };
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("[agents] couldn't show a notification: {e}");
    }
    if waiting > 0 {
        let _ = window.set_badge_count(Some(waiting as i64));
    }
}

/// Stops the run going in `conversation`, if there is one.
#[tauri::command]
pub fn agent_stop(agents: State<'_, Agents>, conversation: u64) {
    let running = lock(&agents.conversations).log(conversation).ok().and_then(|(_, running)| running);
    let child = running.and_then(|run| lock(&agents.children).get(&run).cloned());
    if let Some(child) = child {
        kill(&child);
    }
}

fn kill(child: &Mutex<Option<Child>>) {
    if let Some(mut c) = lock(child).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Stops every run and waits for their processes to end; used when
/// Montague quits, so no agent carries on without it.
pub fn stop(agents: &Agents) {
    let children: Vec<_> = lock(&agents.children).values().cloned().collect();
    for child in children {
        kill(&child);
    }
}

/// The label of the agent panel's own window.
pub const AGENT_WINDOW: &str = "agent";

/// Opens the agent panel in a window of its own (or brings it forward). The
/// main window hears `agent-window://opened`, and `agent-window://closed`
/// when it goes.
#[tauri::command]
pub fn agent_detach(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(AGENT_WINDOW) {
        return window.set_focus().map_err(|e| e.to_string());
    }
    tauri::WebviewWindowBuilder::new(&app, AGENT_WINDOW, tauri::WebviewUrl::default())
        .title("Montague Agent")
        .inner_size(420.0, 720.0)
        .min_inner_size(320.0, 360.0)
        .build()
        .map_err(|e| e.to_string())?;
    let _ = app.emit("agent-window://opened", ());
    Ok(())
}

/// Whether the agent panel is in its own window, for the main window when
/// it starts: the window may have been reopened before the page loaded.
#[tauri::command]
pub fn agent_detached(app: AppHandle) -> bool {
    app.get_webview_window(AGENT_WINDOW).is_some()
}

/// Starts an empty conversation and returns its id.
#[tauri::command]
pub fn agent_new_conversation(app: AppHandle, agents: State<'_, Agents>) -> u64 {
    let id = lock(&agents.conversations).create();
    publish_conversations(&app);
    id
}

/// Closes a conversation that isn't working.
#[tauri::command]
pub fn agent_close_conversation(app: AppHandle, agents: State<'_, Agents>, conversation: u64) -> Result<(), String> {
    lock(&agents.conversations).close(conversation).map_err(|e| e.to_string())?;
    publish_conversations(&app);
    Ok(())
}

/// Every conversation, oldest first, with its state.
#[tauri::command]
pub fn agent_conversations(agents: State<'_, Agents>) -> Vec<Summary> {
    lock(&agents.conversations).summaries()
}

/// One conversation so far, as `agent_log` gives it.
#[derive(serde::Serialize)]
pub struct AgentLog {
    events: Vec<crate::conversations::RunEvent>,
    running: Option<u64>,
}

/// Conversation `conversation`'s events so far, and its run going now.
#[tauri::command]
pub fn agent_log(agents: State<'_, Agents>, conversation: u64) -> Result<AgentLog, String> {
    let (events, running) = lock(&agents.conversations).log(conversation).map_err(|e| e.to_string())?;
    Ok(AgentLog { events, running })
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path).and_then(|mut f| f.write_all(bytes)).map_err(|e| e.to_string())
}
