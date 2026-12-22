//! Which agent answers: the agent CLIs signed in on this computer, each
//! account as a connection of its own (two subscriptions to one CLI sit
//! side by side, each with its own folder), with the model and effort it
//! runs at. Kept in the app's config folder.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

/// An agent CLI Montague can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cli {
    Claude,
    Codex,
    Antigravity,
}

pub const ALL: [Cli; 3] = [Cli::Claude, Cli::Codex, Cli::Antigravity];

/// The model a connection runs when it hasn't chosen one: the account's own.
pub const DEFAULT_MODEL: &str = "default";

impl Cli {
    /// The command it's installed as.
    pub fn program(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::Codex => "codex",
            Cli::Antigravity => "agy",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Cli::Claude => "Claude Code",
            Cli::Codex => "Codex",
            Cli::Antigravity => "Antigravity",
        }
    }

    /// Where it keeps an account when no other folder is given.
    pub fn default_folder(self) -> &'static str {
        match self {
            Cli::Claude => "~/.claude",
            Cli::Codex => "~/.codex",
            Cli::Antigravity => "~/.gemini",
        }
    }

    /// How hard the model may think, where the CLI lets Montague say.
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Cli::Claude | Cli::Codex => &["low", "medium", "high"],
            // Not settable over the Agent Client Protocol.
            Cli::Antigravity => &[],
        }
    }
}

/// One signed-in account of one CLI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub cli: Cli,
    /// What the user calls it, such as "Work" or "Personal".
    pub label: String,
    /// The account's folder when it isn't the CLI's usual one.
    #[serde(default)]
    pub folder: Option<PathBuf>,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
    /// Models beyond the account's default: ones the CLI reported, for
    /// CLIs that say, and ones the user typed in by id.
    #[serde(default)]
    pub models: Vec<(String, String)>,
}

impl Connection {
    /// The folder with `~` worked out, if one was given.
    pub fn folder(&self) -> Option<PathBuf> {
        let folder = self.folder.as_ref()?;
        match (folder.strip_prefix("~"), std::env::var_os("HOME")) {
            (Ok(rest), Some(home)) => Some(Path::new(&home).join(rest)),
            _ => Some(folder.clone()),
        }
    }

    /// Every model it can run, as (id, name).
    pub fn all_models(&self) -> Vec<(String, String)> {
        let mut out = vec![(DEFAULT_MODEL.to_string(), "Account default".to_string())];
        for m in &self.models {
            if !out.iter().any(|(id, _)| *id == m.0) {
                out.push(m.clone());
            }
        }
        out
    }

    /// The effort to pass, if the CLI takes one and one was chosen.
    pub fn effort(&self) -> Option<&str> {
        self.effort.as_deref().filter(|e| self.cli.efforts().contains(e))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    connections: Vec<Connection>,
    selected: Option<String>,
    /// CLIs given a connection of their own once, so one the user removed
    /// doesn't come back.
    #[serde(default)]
    offered: Vec<Cli>,
}

pub struct Connections {
    file: PathBuf,
    saved: Mutex<Saved>,
}

/// What the picker shows.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub connections: Vec<Listed>,
    pub selected: Option<String>,
    /// CLIs found on this computer.
    pub installed: Vec<Cli>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(flatten)]
    pub connection: Connection,
    /// Its CLI's name, and the folder it uses.
    pub cli_name: String,
    pub default_folder: String,
    pub installed: bool,
    pub all_models: Vec<(String, String)>,
    pub efforts: Vec<String>,
}

fn new_id() -> String {
    format!("c{}", crate::mcp::new_token().unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).take(10).collect::<String>())
}

impl Connections {
    pub fn load(file: PathBuf) -> Self {
        let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Connections { file, saved: Mutex::new(saved) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn store(&self, saved: &Saved) -> Result<(), String> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(saved).map_err(|e| e.to_string())?;
        std::fs::write(&self.file, bytes).map_err(|e| e.to_string())
    }

    /// Every connection, with one for each installed CLI that has none yet,
    /// so a fresh install works without setting anything up.
    pub fn listing(&self, installed: &[Cli]) -> Listing {
        let mut saved = self.lock();
        let mut changed = false;
        for &cli in installed {
            if !saved.offered.contains(&cli) && !saved.connections.iter().any(|c| c.cli == cli) {
                saved.connections.push(Connection {
                    id: new_id(),
                    cli,
                    label: cli.name().into(),
                    folder: None,
                    model: DEFAULT_MODEL.into(),
                    effort: None,
                    models: Vec::new(),
                });
                changed = true;
            }
            if !saved.offered.contains(&cli) {
                saved.offered.push(cli);
                changed = true;
            }
        }
        if saved.selected.as_ref().is_none_or(|s| !saved.connections.iter().any(|c| &c.id == s)) {
            let first = saved.connections.iter().find(|c| installed.contains(&c.cli)).or(saved.connections.first());
            saved.selected = first.map(|c| c.id.clone());
            changed = true;
        }
        if changed {
            let _ = self.store(&saved);
        }
        Listing {
            connections: saved
                .connections
                .iter()
                .map(|c| Listed {
                    connection: c.clone(),
                    cli_name: c.cli.name().into(),
                    default_folder: c.cli.default_folder().into(),
                    installed: installed.contains(&c.cli),
                    all_models: c.all_models(),
                    efforts: c.cli.efforts().iter().map(|e| e.to_string()).collect(),
                })
                .collect(),
            selected: saved.selected.clone(),
            installed: installed.to_vec(),
        }
    }

    /// The connection runs use now.
    pub fn selected(&self) -> Option<Connection> {
        let saved = self.lock();
        let id = saved.selected.as_ref()?;
        saved.connections.iter().find(|c| &c.id == id).cloned()
    }

    fn update(&self, f: impl FnOnce(&mut Saved) -> Result<(), String>) -> Result<(), String> {
        let mut saved = self.lock();
        let mut next = saved.clone();
        f(&mut next)?;
        self.store(&next)?;
        *saved = next;
        Ok(())
    }

    /// Makes connection `id`, at `model` and `effort`, the one that answers.
    pub fn choose(&self, id: &str, model: String, effort: Option<String>) -> Result<(), String> {
        self.update(|s| {
            let c = s.connections.iter_mut().find(|c| c.id == id).ok_or("that connection has been removed")?;
            // A model typed in by id is kept, to offer again.
            if !c.all_models().iter().any(|(m, _)| *m == model) {
                c.models.push((model.clone(), model.clone()));
            }
            c.model = model;
            c.effort = effort.filter(|e| c.cli.efforts().contains(&e.as_str()));
            s.selected = Some(id.to_string());
            Ok(())
        })
    }

    /// Remembers models a CLI reported for a connection.
    pub fn learn_models(&self, id: &str, models: Vec<(String, String)>) {
        let _ = self.update(|s| {
            if let Some(c) = s.connections.iter_mut().find(|c| c.id == id) {
                let mut next = models;
                // Ones typed in by id stay too.
                for m in &c.models {
                    if !next.iter().any(|n| n.0 == m.0) {
                        next.push(m.clone());
                    }
                }
                c.models = next;
            }
            Ok(())
        });
    }
}

/// CLIs found on this computer. Looking takes a moment (a login shell, at
/// worst), so it's done off the main thread.
pub fn installed() -> Vec<Cli> {
    ALL.into_iter().filter(|cli| crate::adapter::find_cli(cli.program()).is_some()).collect()
}

pub fn publish(app: &AppHandle) {
    let _ = app.emit("agent://connections", ());
}

#[tauri::command]
pub async fn agent_connections(connections: State<'_, Connections>) -> Result<Listing, String> {
    let found = tauri::async_runtime::spawn_blocking(installed).await.map_err(|e| e.to_string())?;
    Ok(connections.listing(&found))
}

/// Adds a connection (with no id) or changes one.
#[tauri::command]
pub fn agent_connection_save(app: AppHandle, connections: State<'_, Connections>, mut connection: Connection) -> Result<String, String> {
    connection.label = connection.label.trim().to_string();
    if connection.label.is_empty() {
        connection.label = connection.cli.name().into();
    }
    connection.folder = connection.folder.filter(|f| !f.as_os_str().is_empty());
    if connection.id.is_empty() {
        connection.id = new_id();
    }
    let id = connection.id.clone();
    connections.update(|s| {
        match s.connections.iter_mut().find(|c| c.id == connection.id) {
            Some(c) => {
                // What the CLI reported stays.
                connection.models = std::mem::take(&mut c.models);
                *c = connection;
            }
            None => s.connections.push(connection),
        }
        Ok(())
    })?;
    publish(&app);
    Ok(id)
}

#[tauri::command]
pub fn agent_connection_remove(app: AppHandle, connections: State<'_, Connections>, id: String) -> Result<(), String> {
    connections.update(|s| {
        s.connections.retain(|c| c.id != id);
        if s.selected.as_deref() == Some(&id) {
            s.selected = None;
        }
        Ok(())
    })?;
    publish(&app);
    Ok(())
}

/// Makes a connection, at a model and effort, the one that answers.
#[tauri::command]
pub fn agent_choose(app: AppHandle, connections: State<'_, Connections>, id: String, model: String, effort: Option<String>) -> Result<(), String> {
    connections.choose(&id, model, effort)?;
    publish(&app);
    Ok(())
}

pub fn setup(app: &AppHandle) -> Result<(), String> {
    let file = app.path().app_config_dir().map_err(|e| e.to_string())?.join("agents.json");
    app.manage(Connections::load(file));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("montague-connections-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("agents.json")
    }

    #[test]
    fn each_installed_cli_gets_a_connection_and_the_first_is_chosen() {
        let file = temp("fresh");
        let c = Connections::load(file.clone());
        let listing = c.listing(&[Cli::Codex, Cli::Claude]);
        let clis: Vec<Cli> = listing.connections.iter().map(|l| l.connection.cli).collect();
        assert_eq!(clis, vec![Cli::Codex, Cli::Claude]);
        assert_eq!(listing.selected, Some(listing.connections[0].connection.id.clone()));
        // Kept: loading again finds the same ones.
        let again = Connections::load(file).listing(&[Cli::Codex, Cli::Claude]);
        assert_eq!(again.connections.len(), 2);
        assert_eq!(again.selected, listing.selected);

        // One the user removes stays removed.
        let codex = listing.connections[0].connection.id.clone();
        c.update(|s| {
            s.connections.retain(|x| x.id != codex);
            Ok(())
        })
        .unwrap();
        let after = c.listing(&[Cli::Codex, Cli::Claude]);
        assert_eq!(after.connections.len(), 1);
        assert_eq!(after.connections[0].connection.cli, Cli::Claude, "and the choice moves to one that's left");
        assert_eq!(after.selected, Some(after.connections[0].connection.id.clone()));
    }

    #[test]
    fn a_second_account_keeps_its_own_folder_and_effort_only_where_it_counts() {
        let c = Connections::load(temp("second"));
        c.listing(&[Cli::Claude]);
        let work = Connection {
            id: "work".into(),
            cli: Cli::Claude,
            label: "Work".into(),
            folder: Some("~/.claude-work".into()),
            model: DEFAULT_MODEL.into(),
            effort: None,
            models: Vec::new(),
        };
        c.update(|s| {
            s.connections.push(work.clone());
            s.selected = Some("work".into());
            Ok(())
        })
        .unwrap();
        let chosen = c.selected().unwrap();
        assert_eq!(chosen.label, "Work");
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(chosen.folder(), Some(Path::new(&home).join(".claude-work")));
        }
        // A model typed in by id is offered again, and a CLI's report keeps it.
        c.choose("work", "some-model".into(), Some("high".into())).unwrap();
        let ids = |c: &Connections| c.selected().unwrap().all_models().into_iter().map(|m| m.0).collect::<Vec<_>>();
        assert_eq!(ids(&c), ["default", "some-model"]);
        assert_eq!(c.selected().unwrap().effort(), Some("high"));
        c.learn_models("work", vec![("reported".into(), "Reported".into())]);
        assert_eq!(ids(&c), ["default", "reported", "some-model"]);

        let agy = Connection { cli: Cli::Antigravity, effort: Some("high".into()), ..work };
        assert_eq!(agy.effort(), None, "Antigravity takes no effort over ACP");
    }
}
