//! The agent conversations in the app: each has its own log, its own
//! changeset (proposals go under its author name), and at most one run going
//! at a time, while other conversations run alongside it.

use serde::Serialize;

use crate::adapter::AgentEvent;

/// Most events kept per conversation; the oldest go first.
const LOG_LIMIT: usize = 5000;

/// Most conversations kept; the oldest idle ones go first.
const MAX_CONVERSATIONS: usize = 20;

/// The author name the first conversation's changesets go under.
pub const AGENT_NAME: &str = "Agent";

/// An event from run `run` of a conversation, as the UI receives it.
#[derive(Clone, Debug, Serialize)]
pub struct RunEvent {
    pub conversation: u64,
    pub run: u64,
    /// Counts up across all conversations: a window that fetched a log skips
    /// events it already has.
    pub seq: u64,
    #[serde(flatten)]
    pub event: AgentEvent,
}

/// How a conversation's last run went.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum State {
    /// Nothing asked yet.
    New,
    Working,
    Done,
    /// Stopped by the user.
    Stopped,
    Failed { error: String },
}

/// A conversation as the list shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: u64,
    /// The first thing asked, shortened.
    pub title: String,
    /// Who its changesets are from.
    pub author: String,
    #[serde(flatten)]
    pub state: State,
    /// The run going now.
    pub running: Option<u64>,
}

struct Conversation {
    id: u64,
    title: String,
    author: String,
    /// The CLI's session id, to continue the conversation.
    resume: Option<String>,
    /// The agent connection that session belongs to.
    connection: Option<String>,
    events: Vec<RunEvent>,
    state: State,
    running: Option<u64>,
}

impl Conversation {
    fn summary(&self) -> Summary {
        Summary { id: self.id, title: self.title.clone(), author: self.author.clone(), state: self.state.clone(), running: self.running }
    }
}

/// Every conversation, oldest first. Always holds at least one.
pub struct Conversations {
    list: Vec<Conversation>,
    next_id: u64,
    next_run: u64,
    next_seq: u64,
}

impl Default for Conversations {
    fn default() -> Self {
        let mut c = Conversations { list: Vec::new(), next_id: 1, next_run: 1, next_seq: 0 };
        c.create();
        c
    }
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    NoSuchConversation,
    StillWorking,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::NoSuchConversation => "that conversation has been closed",
            Refused::StillWorking => "the agent is still working on this; stop it first",
        })
    }
}

/// `text` cut to `max` characters at a word, with an ellipsis if cut.
fn title_from(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', '.', ';', ':']);
    format!("{cut}…")
}

impl Conversations {
    /// Starts an empty conversation and returns its id. Its changesets go
    /// under a name of its own, so conversations don't share one.
    pub fn create(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let author = if id == 1 { AGENT_NAME.to_string() } else { format!("{AGENT_NAME} {id}") };
        self.list.push(Conversation { id, title: String::new(), author, resume: None, connection: None, events: Vec::new(), state: State::New, running: None });
        // Forget the oldest conversations that aren't working.
        while self.list.len() > MAX_CONVERSATIONS {
            match self.list.iter().position(|c| c.running.is_none() && c.id != id) {
                Some(i) => {
                    self.list.remove(i);
                }
                None => break,
            }
        }
        id
    }

    /// Closes a conversation that isn't working. The last one left is
    /// replaced by a fresh one.
    pub fn close(&mut self, id: u64) -> Result<(), Refused> {
        let i = self.list.iter().position(|c| c.id == id).ok_or(Refused::NoSuchConversation)?;
        if self.list[i].running.is_some() {
            return Err(Refused::StillWorking);
        }
        self.list.remove(i);
        if self.list.is_empty() {
            self.create();
        }
        Ok(())
    }

    fn get(&self, id: u64) -> Result<&Conversation, Refused> {
        self.list.iter().find(|c| c.id == id).ok_or(Refused::NoSuchConversation)
    }

    fn get_mut(&mut self, id: u64) -> Result<&mut Conversation, Refused> {
        self.list.iter_mut().find(|c| c.id == id).ok_or(Refused::NoSuchConversation)
    }

    /// Begins a run in conversation `id`: returns the run's id, the author
    /// its proposals go under, and the session to continue: none when the
    /// conversation moves to another connection, whose CLI can't open it.
    pub fn begin(&mut self, id: u64, prompt: &str, connection: &str) -> Result<(u64, String, Option<String>), Refused> {
        let run = self.next_run;
        let c = self.get_mut(id)?;
        if c.running.is_some() {
            return Err(Refused::StillWorking);
        }
        if c.title.is_empty() {
            c.title = title_from(prompt, 48);
        }
        if c.connection.as_deref() != Some(connection) {
            c.connection = Some(connection.to_string());
            c.resume = None;
        }
        c.running = Some(run);
        c.state = State::Working;
        let started = (run, c.author.clone(), c.resume.clone());
        self.next_run += 1;
        Ok(started)
    }

    /// Keeps `event` from run `run` in its conversation's log, and returns
    /// it numbered to send to the windows. `None` if the conversation has
    /// been closed.
    pub fn record(&mut self, id: u64, run: u64, event: AgentEvent) -> Option<RunEvent> {
        let seq = self.next_seq;
        let c = self.get_mut(id).ok()?;
        if let AgentEvent::Started { session, .. } = &event {
            c.resume = Some(session.clone());
        }
        let event = RunEvent { conversation: id, run, seq, event };
        if c.events.len() >= LOG_LIMIT {
            c.events.remove(0);
        }
        c.events.push(event.clone());
        self.next_seq += 1;
        Some(event)
    }

    /// Ends run `run`: how it went becomes the conversation's state.
    pub fn end(&mut self, id: u64, run: u64, outcome: State) {
        if let Ok(c) = self.get_mut(id)
            && c.running == Some(run)
        {
            c.running = None;
            c.state = outcome;
        }
    }

    /// Conversation `id`'s events so far and its run going now.
    pub fn log(&self, id: u64) -> Result<(Vec<RunEvent>, Option<u64>), Refused> {
        let c = self.get(id)?;
        Ok((c.events.clone(), c.running))
    }

    /// The title of conversation `id`, or "" if it has none (or is gone).
    pub fn title(&self, id: u64) -> String {
        self.get(id).map(|c| c.title.clone()).unwrap_or_default()
    }

    pub fn summaries(&self) -> Vec<Summary> {
        self.list.iter().map(Conversation::summary).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> AgentEvent {
        AgentEvent::Text { text: t.into() }
    }

    #[test]
    fn conversations_run_side_by_side_with_changesets_of_their_own() {
        let mut c = Conversations::default();
        let first = c.summaries()[0].id;
        assert_eq!(c.summaries()[0].state, State::New);
        let second = c.create();

        let (run_a, author_a, resume_a) = c.begin(first, "Cut the silences", "c1").unwrap();
        let (run_b, author_b, _) = c.begin(second, "Add a title card at the start", "c1").unwrap();
        assert_ne!(run_a, run_b);
        assert_eq!(author_a, AGENT_NAME);
        assert_ne!(author_a, author_b, "each conversation proposes into its own changeset");
        assert_eq!(resume_a, None);
        // One run at a time in each.
        assert_eq!(c.begin(first, "again", "c1"), Err(Refused::StillWorking));

        c.record(first, run_a, AgentEvent::Started { session: "s-1".into(), model: None }).unwrap();
        let a = c.record(first, run_a, text("cutting")).unwrap();
        let b = c.record(second, run_b, text("adding")).unwrap();
        assert!(b.seq > a.seq, "numbered across conversations");
        assert_eq!(c.log(first).unwrap().0.len(), 2);
        assert_eq!(c.log(second).unwrap().0.len(), 1);

        c.end(first, run_a, State::Done);
        c.end(second, run_b, State::Failed { error: "no network".into() });
        let s = c.summaries();
        assert_eq!((s[0].title.as_str(), &s[0].state, s[0].running), ("Cut the silences", &State::Done, None));
        assert_eq!(s[1].state, State::Failed { error: "no network".into() });

        // The next run continues the first conversation's session, and its
        // title stays the first thing asked.
        let (_, _, resume) = c.begin(first, "Now tighten the pauses", "c1").unwrap();
        assert_eq!(resume.as_deref(), Some("s-1"));
        assert_eq!(c.title(first), "Cut the silences");

        // Another connection's CLI can't open that session: start afresh.
        let running = c.summaries()[0].running.unwrap();
        c.end(first, running, State::Done);
        let (_, _, resume) = c.begin(first, "Try it with Codex", "c2").unwrap();
        assert_eq!(resume, None);
    }

    #[test]
    fn a_late_end_or_event_from_an_old_run_changes_nothing() {
        let mut c = Conversations::default();
        let id = c.summaries()[0].id;
        let (old, _, _) = c.begin(id, "one", "c1").unwrap();
        c.end(id, old, State::Stopped);
        let (new, _, _) = c.begin(id, "two", "c1").unwrap();
        c.end(id, old, State::Done);
        assert_eq!(c.summaries()[0].running, Some(new), "the old run's end doesn't end the new one");
        assert_eq!(c.summaries()[0].state, State::Working);
    }

    #[test]
    fn closing_keeps_working_conversations_and_always_leaves_one() {
        let mut c = Conversations::default();
        let id = c.summaries()[0].id;
        let (run, _, _) = c.begin(id, "busy", "c1").unwrap();
        assert_eq!(c.close(id), Err(Refused::StillWorking));
        c.end(id, run, State::Done);
        c.close(id).unwrap();
        let left = c.summaries();
        assert_eq!(left.len(), 1, "a fresh one replaces the last");
        assert_ne!(left[0].id, id);
        assert_eq!(c.record(id, run, text("late")).map(|e| e.seq), None, "a closed conversation takes no events");
        assert_eq!(c.close(id), Err(Refused::NoSuchConversation));
    }

    #[test]
    fn only_idle_conversations_are_forgotten_past_the_limit() {
        let mut c = Conversations::default();
        let busy = c.summaries()[0].id;
        c.begin(busy, "keep me", "c1").unwrap();
        for _ in 0..MAX_CONVERSATIONS + 5 {
            c.create();
        }
        let s = c.summaries();
        assert_eq!(s.len(), MAX_CONVERSATIONS);
        assert_eq!(s[0].id, busy, "the working one stays");
    }

    #[test]
    fn titles_are_the_first_words_asked() {
        assert_eq!(title_from("  cut   the\nsilences ", 48), "cut the silences");
        assert_eq!(title_from("Remove every long pause, then add captions to the whole thing", 30), "Remove every long pause, then…");
    }
}
