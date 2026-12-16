//! Agents in the app: the MCP server they talk to, the token that lets
//! agent apps connect, and the changesets they propose, which the user
//! applies or rejects here.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::adapter::{self, AgentEvent};

use crate::index::Index;
use crate::index::transcript::Transcripts;
use crate::speech::Speech;
use crate::mcp::{self, Callers, Changed, Desk};
use crate::project::session::Session;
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

pub struct Agents {
    callers: Arc<Callers>,
    /// The token agent apps connect with, kept across launches.
    token: Mutex<String>,
    url: Mutex<Option<String>>,
    /// The agent running now, to stop it.
    running: Mutex<Option<Arc<Mutex<Option<Child>>>>>,
    /// The conversation to continue, from the last run.
    conversation: Mutex<Option<String>>,
    runs: AtomicU64,
    /// This conversation's events so far, so a panel opened later (in
    /// another window, say) shows the whole of it.
    log: Mutex<Log>,
}

#[derive(Default)]
struct Log {
    events: Vec<RunEvent>,
    next_seq: u64,
    /// The run going now.
    active: Option<u64>,
}

/// Most events kept in the log; the oldest go first.
const LOG_LIMIT: usize = 5000;

/// The conversation so far, as `agent_log` gives it.
#[derive(serde::Serialize)]
pub struct AgentLog {
    events: Vec<RunEvent>,
    running: Option<u64>,
}

/// Keeps `event` in the log and sends it to every window.
fn record(app: &AppHandle, run: u64, event: AgentEvent) {
    let agents = app.state::<Agents>();
    let mut log = lock(&agents.log);
    let seq = log.next_seq;
    log.next_seq += 1;
    let event = RunEvent { run, seq, event };
    if log.events.len() >= LOG_LIMIT {
        log.events.remove(0);
    }
    log.events.push(event.clone());
    // Sent with the log locked, so windows get events in the log's order.
    let _ = app.emit("agent://event", event);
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
        running: Mutex::new(None),
        conversation: Mutex::new(None),
        runs: AtomicU64::new(1),
        log: Mutex::default(),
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

#[tauri::command]
pub fn changeset_reject(app: AppHandle, workspace: State<'_, Workspace>, id: u64) -> Result<(), String> {
    let mut inner = workspace.lock();
    inner.session.reject_changeset(id).map_err(|e| e.to_string())?;
    inner.publish(&app, false)
}

/// An event from run `run`, as the UI receives it.
#[derive(Clone, serde::Serialize)]
struct RunEvent {
    run: u64,
    /// Counts up through the conversation: a window that fetched the log
    /// skips events it already has.
    seq: u64,
    #[serde(flatten)]
    event: AgentEvent,
}

/// Asks Claude Code to do `prompt`, continuing the conversation. Events
/// arrive as `agent://event`; the run ends with a `finished` one.
#[tauri::command]
pub fn agent_start(app: AppHandle, agents: State<'_, Agents>, prompt: String) -> Result<u64, String> {
    let prompt = prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("say what you'd like done".into());
    }
    let mut running = lock(&agents.running);
    if running.is_some() {
        return Err("the agent is still working; stop it first".into());
    }
    let cli = adapter::find_cli("claude").ok_or("Claude Code isn't installed, or isn't on the PATH (looked for `claude`)")?;
    let url = lock(&agents.url).clone().ok_or("Montague's MCP server isn't running")?;
    let run = agents.runs.fetch_add(1, Ordering::Relaxed);

    // A token for this run only, in a config only the user can read.
    let token = mcp::new_token().map_err(|e| e.to_string())?;
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("agents");
    let workdir = dir.join("workdir");
    std::fs::create_dir_all(&workdir).map_err(|e| e.to_string())?;
    let config = dir.join(format!("run-{run}.json"));
    write_private(&config, adapter::mcp_config(&url, &token).to_string().as_bytes())?;
    agents.callers.allow(&token, "Claude Code");
    let cleanup = {
        let (callers, token, config) = (agents.callers.clone(), token.clone(), config.clone());
        move || {
            callers.revoke(&token);
            let _ = std::fs::remove_file(&config);
        }
    };

    let resume = lock(&agents.conversation).clone();
    let mut child = match adapter::claude_command(&cli, &prompt, &config, resume.as_deref(), &workdir).spawn() {
        Ok(c) => c,
        Err(e) => {
            cleanup();
            return Err(format!("could not start Claude Code: {e}"));
        }
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let child = Arc::new(Mutex::new(Some(child)));
    *running = Some(child.clone());
    drop(running);
    lock(&agents.log).active = Some(run);
    record(&app, run, AgentEvent::Prompt { text: prompt });

    std::thread::Builder::new()
        .name(format!("montague-agent-{run}"))
        .spawn(move || {
            let emit = |event: AgentEvent| record(&app, run, event);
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
                for event in adapter::claude_events(&line) {
                    match &event {
                        AgentEvent::Started { session, .. } => *lock(&app.state::<Agents>().conversation) = Some(session.clone()),
                        AgentEvent::Finished { error, .. } => {
                            finished = true;
                            failure = error.clone();
                        }
                        AgentEvent::Text { text } => last_text = text.clone(),
                        _ => {}
                    }
                    emit(event);
                }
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
                    if tail.is_empty() { "Claude Code ended without an answer".into() } else { tail.join("\n") }
                };
                failure = Some(error.clone());
                emit(AgentEvent::Finished { error: Some(error), cost_usd: None });
            }
            cleanup();
            lock(&app.state::<Agents>().running).take();
            {
                let agents = app.state::<Agents>();
                let mut log = lock(&agents.log);
                if log.active == Some(run) {
                    log.active = None;
                }
            }
            if !stopped {
                tell_away_user(&app, failure.as_deref(), &last_text);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(run)
}

/// When Montague isn't in front, says that the agent is done: a system
/// notification, and the changesets waiting as a badge on the app's icon
/// (cleared when the window comes back to the front).
fn tell_away_user(app: &AppHandle, failure: Option<&str>, last_text: &str) {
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
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("[agents] couldn't show a notification: {e}");
    }
    if waiting > 0 {
        let _ = window.set_badge_count(Some(waiting as i64));
    }
}

/// Stops the agent's run, if one is going.
#[tauri::command]
pub fn agent_stop(agents: State<'_, Agents>) {
    stop(&agents);
}

/// Stops the agent's run and waits for its process to end; also used when
/// Montague quits, so no agent carries on without it.
pub fn stop(agents: &Agents) {
    if let Some(child) = lock(&agents.running).as_ref()
        && let Some(mut c) = lock(child).take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// The label of the agent panel's own window.
pub const AGENT_WINDOW: &str = "agent";

/// Opens the agent panel in a window of its own (or brings it forward). The
/// main window hears `agent-window://closed` when it goes.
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
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Starts the next prompt in a fresh conversation.
#[tauri::command]
pub fn agent_new_conversation(app: AppHandle, agents: State<'_, Agents>) {
    lock(&agents.conversation).take();
    let mut log = lock(&agents.log);
    log.events.clear();
    let _ = app.emit("agent://cleared", ());
}

/// The conversation so far, and the run going now.
#[tauri::command]
pub fn agent_log(agents: State<'_, Agents>) -> AgentLog {
    let log = lock(&agents.log);
    AgentLog { events: log.events.clone(), running: log.active }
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
