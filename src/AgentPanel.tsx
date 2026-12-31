import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { BeforeAfter } from "./BeforeAfter";
import { canMake, clock, keepShort, makes, type Changeset, type Project } from "./project";
import { useThumbnail } from "./thumbnails";
import { Icon, Lozenge, type IconName, type Standing } from "./Icon";
import { toolWords } from "./agentTools";
import { showProposal } from "./review";
import { AgentPicker } from "./AgentPicker";
import { useAgentConnections } from "./agentConnections";

/// What an agent run reports (see `AgentEvent` in adapter.rs).
type AgentEvent =
  | { kind: "prompt"; text: string }
  | { kind: "started"; session: string; model: string | null }
  | { kind: "text"; text: string }
  | { kind: "toolCall"; id: string; tool: string; input: unknown }
  | { kind: "toolResult"; id: string; error: boolean; summary: string }
  | { kind: "finished"; error: string | null; costUsd: number | null };
type RunEvent = AgentEvent & { conversation: number; run: number; seq: number };

/// A conversation as the backend lists it (see `Summary` in conversations.rs).
type Conversation = {
  id: number;
  title: string;
  /// Who its changesets are from.
  author: string;
  running: number | null;
} & ({ state: "new" | "working" | "done" | "stopped" } | { state: "failed"; error: string });

/// What the list shows for a conversation. A finished one with proposals
/// still to apply or reject is waiting for the user.
function status(c: Conversation, changesets: Changeset[]): { key: string; label: string; standing: Standing } {
  if (c.state === "working") return { key: "working", label: "Working", standing: "hollow" };
  if (changesets.some((cs) => cs.author === c.author && cs.proposals.length)) return { key: "waiting", label: "Waiting for you", standing: "half" };
  switch (c.state) {
    case "failed":
      return { key: "failed", label: "Failed", standing: "need" };
    case "stopped":
      return { key: "stopped", label: "Stopped", standing: "hollow" };
    case "done":
      return { key: "done", label: "Done", standing: "full" };
    default:
      return { key: "new", label: "New", standing: "hollow" };
  }
}

/// To start from, before anything has been asked.
const STARTS: [IconName, string][] = [
  ["split", "Cut the silences"],
  ["colour", "Match the colour of the clips"],
  ["subtitles", "Add subtitles"],
  ["thumb", "Suggest thumbnails"],
  ["short", "Find shorts"],
];

type Entry =
  | { kind: "user"; text: string }
  | { kind: "text"; text: string }
  | { kind: "tool"; id: string; tool: string; input: unknown; result?: { error: boolean; summary: string } }
  | { kind: "error"; text: string };


/// The log with one more event in it.
function addEvent(log: Entry[], e: RunEvent): Entry[] {
  switch (e.kind) {
    case "prompt":
      return [...log, { kind: "user", text: e.text }];
    case "text":
      return [...log, { kind: "text", text: e.text }];
    case "toolCall":
      return [...log, { kind: "tool", id: e.id, tool: e.tool, input: e.input }];
    case "toolResult":
      return log.map((x) => (x.kind === "tool" && x.id === e.id ? { ...x, result: { error: e.error, summary: e.summary } } : x));
    case "finished":
      return e.error ? [...log, { kind: "error", text: e.error }] : log;
    default:
      return log;
  }
}

/// A tool call's arguments in a few words.
function brief(input: unknown) {
  if (!input || typeof input !== "object") return "";
  const parts = Object.entries(input as Record<string, unknown>)
    .filter(([k]) => k !== "label")
    .map(([k, v]) => `${k} ${Array.isArray(v) ? `${v.length} item${v.length === 1 ? "" : "s"}` : JSON.stringify(v)}`);
  return parts.join(", ");
}

/// Something the agent did, with what it asked for and got on hover.
function Did({ tool, input, result }: Extract<Entry, { kind: "tool" }>) {
  const [icon, words] = toolWords(tool);
  return (
    <div className={`agent-tool${result?.error ? " failed" : ""}`} title={[tool, brief(input), result?.summary].filter(Boolean).join("\n")}>
      <Icon name={icon} />
      <span>{words}</span>
      <small>{!result ? "…" : result.error ? "didn't work" : ""}</small>
    </div>
  );
}

const isIdea = (c: Changeset) => !!c.makes?.thumbnail && canMake(c);

/// Thumbnails the agent proposes, to pick from by their pictures.
function Ideas({ changesets, onError }: { changesets: Changeset[]; onError: (e: unknown) => void }) {
  const [picked, setPicked] = useState<number | null>(null);
  const shown = changesets.find((c) => c.id === picked) ?? changesets[0];
  return (
    <NewShort changeset={shown} onError={onError}>
      <div className="answers">
        {changesets.map((c) => (
          <button
            key={c.id}
            className="idea"
            aria-pressed={c === shown}
            aria-label={c.makes!.name}
            title="Pick it, and show it in the preview"
            onClick={() => {
              setPicked(c.id);
              showProposal({ changeset: c.id, proposal: null });
            }}
          >
            <Pictured changeset={c} />
          </button>
        ))}
      </div>
    </NewShort>
  );
}

/// A short the agent proposes: what it is and why, to keep or turn down.
/// With `children`, it is the one picked of them.
function NewShort({ changeset, onError, children }: { changeset: Changeset; onError: (e: unknown) => void; children?: ReactNode }) {
  const { name, length, firstLine, thumbnail } = changeset.makes!;
  const fits = canMake(changeset);
  const reason = changeset.proposals.find(makes)?.label;
  const lost = changeset.proposals.filter((p) => p.conflict).length;
  return (
    <div className="changeset new-short">
      <div className="changeset-head">
        <Lozenge state="half" />
        <button className="changeset-title" disabled={!fits} onClick={() => showProposal({ changeset: changeset.id, proposal: null })} title={thumbnail ? "Show it in the preview" : "Show it on the timeline and play it"}>
          {name}
        </button>
        <span className="meta">
          {thumbnail ? "thumbnail" : `short, ${clock(length)}`}, {changeset.author}
        </span>
      </div>
      {children ?? (thumbnail && fits && <div className="new-picture"><Pictured changeset={changeset} /></div>)}
      {firstLine && <p className="first-line">“{firstLine}”</p>}
      {reason && <p className="meta">{reason}</p>}
      {!fits ? (
        <p className="warn">What it is made of is no longer in the {thumbnail ? "project" : "full video"}.</p>
      ) : (
        lost > 0 && <p className="warn">{lost === 1 ? "One change to it no longer fits and is" : `${lost} changes to it no longer fit and are`} left out.</p>
      )}
      <div className="changeset-actions">
        <button className="primary" disabled={!fits} onClick={() => keepShort(changeset).catch(onError)} title="Add it to the project, as one undo step">
          {children ? "Keep this one" : "Keep"}
        </button>
        <button onClick={() => invoke("changeset_reject", { id: changeset.id }).catch(onError)}>{children ? "Reject this one" : "Reject"}</button>
      </div>
    </div>
  );
}

/// The thumbnail a changeset would make.
function Pictured({ changeset: { id, makes, proposals } }: { changeset: Changeset }) {
  const picture = useThumbnail(JSON.stringify(proposals), makes!.id, id, 480);
  return picture && <img src={picture} alt="" draggable={false} />;
}

export function AgentPanel({
  project,
  changesets,
  session,
  shown,
  onError,
  onDetach,
  onFold,
  head,
  grip,
  onSettings,
}: {
  project: Project | null;
  changesets: Changeset[];
  /// The open project's session; ticks belong to it.
  session: number | null;
  /// Hidden rather than unmounted, so a run and its log carry on.
  shown: boolean;
  onError: (e: unknown) => void;
  /// Opens the panel in a window of its own; absent when it is in one.
  onDetach?: () => void;
  /// Folds the panel to the rail beside it; absent in a window of its own.
  onFold?: () => void;
  /// Tabs to show in place of its name.
  head?: ReactNode;
  /// Moves the panel.
  grip?: ReactNode;
  /// Opens Settings › Agents; absent in a window of its own.
  onSettings?: () => void;
}) {
  const [agents] = useAgentConnections((e) => onError(e));
  const agent = agents?.connections.find((c) => c.id === agents.selected && c.installed);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [conversations, setConversations] = useState<Conversation[]>([]);
  /// The conversation shown; the newest when none is chosen.
  const [chosen, setChosen] = useState<number | null>(null);
  const current = conversations.find((c) => c.id === chosen) ?? conversations[conversations.length - 1] ?? null;
  const selected = current?.id ?? null;
  const running = current?.running ?? null;
  const [prompt, setPrompt] = useState("");
  /// Proposals left unticked, by id; everything else is applied.
  const [skipped, setSkipped] = useState<Set<number>>(new Set());
  const logRef = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  useEffect(() => setSkipped(new Set()), [session]);

  // Conversations live in the backend, so a panel opened later (or in
  // another window) shows them all.
  useEffect(() => {
    const updates = listen<Conversation[]>("agent://conversations", (e) => setConversations(e.payload));
    updates
      .then(() => invoke<Conversation[]>("agent_conversations"))
      .then(setConversations)
      .catch(onError);
    return () => {
      updates.then((f) => f());
    };
  }, [onError]);

  // One started from elsewhere in the app, such as the Script page.
  useEffect(() => {
    const opened = listen<number>("agent://show", (e) => setChosen(e.payload));
    return () => {
      opened.then((f) => f());
    };
  }, []);

  // The shown conversation's log: fetch it, then follow new events, skipping
  // any the fetch already had.
  useEffect(() => {
    setEntries([]);
    if (selected === null) return;
    let seen: number | null = null;
    const early: RunEvent[] = [];
    const take = (e: RunEvent) => {
      if (e.conversation !== selected || (seen !== null && e.seq <= seen)) return;
      seen = e.seq;
      setEntries((log) => addEvent(log, e));
    };
    const events = listen<RunEvent>("agent://event", ({ payload }) => (seen === null ? early.push(payload) : take(payload)));
    events
      .then(() => invoke<{ events: RunEvent[]; running: number | null }>("agent_log", { conversation: selected }))
      .then(({ events: all }) => {
        setEntries(all.reduce(addEvent, []));
        seen = all.length ? all[all.length - 1].seq : -1;
        early.forEach(take);
      })
      // A conversation closed in another window: the list moves on.
      .catch(() => {});
    return () => {
      events.then((f) => f());
    };
  }, [selected]);

  useEffect(() => {
    logRef.current?.scrollTo({ top: logRef.current.scrollHeight });
  }, [entries, shown, changesets.length]);

  const send = async () => {
    const text = prompt.trim();
    if (!text || running !== null || selected === null) return;
    setPrompt("");
    try {
      // The prompt comes back as the run's first event.
      await invoke<number>("agent_start", { conversation: selected, prompt: text });
    } catch (e) {
      setEntries((log) => [...log, { kind: "error", text: String(e) }]);
    }
  };

  const newConversation = () => {
    invoke<number>("agent_new_conversation").then(setChosen).catch(onError);
  };

  const apply = (c: Changeset) => {
    // Always the ids shown ticked: the changeset may gain proposals between
    // this render and the apply, and those weren't chosen.
    const only = c.proposals.filter((p) => !skipped.has(p.id)).map((p) => p.id);
    if (!only.length) return;
    invoke("changeset_apply", { id: c.id, only }).catch(onError);
  };

  const toggle = (id: number) =>
    setSkipped((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  return (
    <aside className={onDetach ? "agent" : "agent standalone"} hidden={!shown}>
      <div className="agent-head" data-tauri-drag-region={onDetach ? undefined : true}>
        {head ?? <span className="agent-title">Agent</span>}
        <span className="spacer" />
        <button className="ghost icon" onClick={newConversation} aria-label="New conversation" title="Start another conversation; others carry on">
          <Icon name="plus" />
        </button>
        {onDetach && (
          <button className="ghost icon" onClick={onDetach} aria-label="Pop out" title="Open the agent panel in a window of its own, for another screen (⇧⌥⌘3)">
            <Icon name="pop" />
          </button>
        )}
        {onFold && (
          <button className="ghost icon" onClick={onFold} aria-label="Hide" title="Hide this panel">
            <Icon name="close" />
          </button>
        )}
        {grip}
      </div>

      {conversations.length > 1 && (
        <ul className="agent-runs" aria-label="Conversations">
          {conversations.map((c) => {
            const st = status(c, changesets);
            return (
              <li key={c.id} className={c.id === selected ? "chosen" : undefined}>
                <button className="agent-run" onClick={() => setChosen(c.id)} title={c.state === "failed" ? c.error : c.author}>
                  <span className={`run-stand ${st.key}`}>
                    <Lozenge state={st.standing} />
                  </span>
                  <span className="run-title">{c.title || "New conversation"}</span>
                  <span className="meta run-state">{st.label}</span>
                </button>
                {c.state !== "working" && (
                  <button
                    className="run-close"
                    aria-label={`Close ${c.title || "conversation"}`}
                    title="Close this conversation"
                    onClick={() => invoke("agent_close_conversation", { conversation: c.id }).catch(onError)}
                  >
                    <Icon name="close" />
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}

      <div className="agent-log" ref={logRef}>
        {entries.length === 0 && !changesets.length && (
          <>
            <p className="agent-empty">
              Ask {agent?.cliName ?? "an agent"} for an edit. You don't need a script. Its changes arrive below, for you to apply or reject.
            </p>
            <div className="agent-starts">
              {STARTS.map(([icon, text]) => (
                <button
                  key={text}
                  className="ghost"
                  onClick={() => {
                    setPrompt(text);
                    input.current?.focus();
                  }}
                  title="Put this in the box below, to add to or send"
                >
                  <Icon name={icon} /> {text}
                </button>
              ))}
            </div>
          </>
        )}
        {entries.map((e, i) =>
          e.kind === "tool" ? (
            <Did key={i} {...e} />
          ) : (
            <div key={i} className={`agent-${e.kind}`}>
              {e.text}
            </div>
          ),
        )}
        {running !== null && <div className="meta agent-working">Working…</div>}
        {changesets.length > 0 && (
          <div className="proposed">
            {changesets.map((c) => {
              // Several thumbnails by one agent go together, where the first is.
              const ideas = isIdea(c) ? changesets.filter((o) => isIdea(o) && o.author === c.author) : [];
              if (ideas.length > 1) return c === ideas[0] && <Ideas key={`ideas-${c.author}`} changesets={ideas} onError={onError} />;
              if (c.makes) return <NewShort key={c.id} changeset={c} onError={onError} />;
              const blocked = c.proposals.some((p) => p.conflict && !skipped.has(p.id));
              const chosen = c.proposals.filter((p) => !skipped.has(p.id)).length;
              return (
                <div key={c.id} className="changeset">
                  <div className="changeset-head">
                    <Lozenge state="half" />
                    <button className="changeset-title" onClick={() => showProposal({ changeset: c.id, proposal: null })} title="Show all of these on the timeline">
                      {c.title}
                    </button>
                    <span className="meta">{c.author}</span>
                  </div>
                  {project && <BeforeAfter changeset={c} project={project} />}
                  {c.proposals.map((p) => (
                    <div key={p.id} className={`proposal${p.conflict ? " conflict" : ""}`}>
                      <input type="checkbox" aria-label={`Include “${p.label}”`} checked={!skipped.has(p.id)} onChange={() => toggle(p.id)} />
                      <button
                        disabled={!!p.conflict}
                        onClick={() => showProposal({ changeset: c.id, proposal: p.id })}
                        title={p.conflict ?? "Show just this on the timeline"}
                      >
                        {p.label}
                      </button>
                      {p.conflict && <span className="proposal-conflict">no longer fits</span>}
                    </div>
                  ))}
                  <div className="changeset-actions">
                    <button
                      className="primary"
                      onClick={() => apply(c)}
                      disabled={blocked || chosen === 0}
                      title={blocked ? "Untick the proposals that no longer fit" : "Apply as one undo step"}
                    >
                      {chosen === c.proposals.length ? "Apply" : `Apply ${chosen}`}
                    </button>
                    <button onClick={() => invoke("changeset_reject", { id: c.id }).catch(onError)}>Reject</button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <div className="agent-input">
        <textarea
          ref={input}
          value={prompt}
          placeholder={running !== null ? "Working…" : "Ask for an edit"}
          rows={2}
          onChange={(e) => setPrompt(e.currentTarget.value)}
          onKeyDown={(e) => {
            // Keep Space, S and the rest from reaching the editor's shortcuts.
            e.stopPropagation();
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              send();
            }
          }}
        />
        <div className="agent-input-bar">
          <AgentPicker listing={agents} disabled={running !== null} onError={onError} onSettings={onSettings} />
          {running !== null ? (
            <button onClick={() => invoke("agent_stop", { conversation: selected }).catch(onError)}>Stop</button>
          ) : (
            <button className="primary" onClick={send} disabled={!prompt.trim() || !agent}>
              Send
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
