import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Changeset } from "./project";

/// What an agent run reports (see `AgentEvent` in adapter.rs).
type AgentEvent =
  | { kind: "prompt"; text: string }
  | { kind: "started"; session: string; model: string | null }
  | { kind: "text"; text: string }
  | { kind: "toolCall"; id: string; tool: string; input: unknown }
  | { kind: "toolResult"; id: string; error: boolean; summary: string }
  | { kind: "finished"; error: string | null; costUsd: number | null };
type RunEvent = AgentEvent & { run: number; seq: number };

type Entry =
  | { kind: "user"; text: string }
  | { kind: "text"; text: string }
  | { kind: "tool"; id: string; tool: string; input: unknown; result?: { error: boolean; summary: string } }
  | { kind: "error"; text: string };

type Connection = { url: string | null; token: string };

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
  return parts.join(" · ");
}

export function AgentPanel({
  changesets,
  session,
  shown,
  onError,
  onDetach,
}: {
  changesets: Changeset[];
  /// The open project's session; ticks belong to it.
  session: number | null;
  /// Hidden rather than unmounted, so a run and its log carry on.
  shown: boolean;
  onError: (e: unknown) => void;
  /// Opens the panel in a window of its own; absent when it is in one.
  onDetach?: () => void;
}) {
  const [entries, setEntries] = useState<Entry[]>([]);
  const [running, setRunning] = useState<number | null>(null);
  const [prompt, setPrompt] = useState("");
  const [connecting, setConnecting] = useState<Connection | null>(null);
  /// Proposals left unticked, by id; everything else is applied.
  const [skipped, setSkipped] = useState<Set<number>>(new Set());
  const logRef = useRef<HTMLDivElement>(null);
  useEffect(() => setSkipped(new Set()), [session]);

  // The conversation lives in the backend, so a panel opened later (or in
  // another window) shows all of it: fetch it, then follow new events,
  // skipping any the fetch already had.
  useEffect(() => {
    let seen: number | null = null;
    const early: RunEvent[] = [];
    const take = (e: RunEvent) => {
      if (seen !== null && e.seq <= seen) return;
      seen = e.seq;
      setEntries((log) => addEvent(log, e));
      if (e.kind === "prompt") setRunning(e.run);
      if (e.kind === "finished") setRunning((r) => (r === e.run ? null : r));
    };
    const events = listen<RunEvent>("agent://event", ({ payload }) => (seen === null ? early.push(payload) : take(payload)));
    const cleared = listen("agent://cleared", () => setEntries([]));
    events
      .then(() => invoke<{ events: RunEvent[]; running: number | null }>("agent_log"))
      .then(({ events: all, running }) => {
        setEntries(all.reduce(addEvent, []));
        setRunning(running);
        seen = all.length ? all[all.length - 1].seq : -1;
        early.forEach(take);
      })
      .catch(onError);
    return () => {
      events.then((f) => f());
      cleared.then((f) => f());
    };
  }, [onError]);

  useEffect(() => {
    logRef.current?.scrollTo({ top: logRef.current.scrollHeight });
  }, [entries, shown]);

  const send = async () => {
    const text = prompt.trim();
    if (!text || running !== null) return;
    setPrompt("");
    try {
      // The prompt comes back as the run's first event.
      await invoke<number>("agent_start", { prompt: text });
    } catch (e) {
      setEntries((log) => [...log, { kind: "error", text: String(e) }]);
    }
  };

  const newConversation = () => {
    invoke("agent_new_conversation").catch(onError);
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
      <div className="agent-head">
        <span className="agent-title">Agent</span>
        <span className="spacer" />
        <button onClick={newConversation} disabled={running !== null} title="Start a fresh conversation">
          New
        </button>
        <button
          onClick={() => invoke<Connection>("agent_connection").then(setConnecting).catch(onError)}
          title="Use Montague from another agent app"
        >
          Connect…
        </button>
        {onDetach && (
          <button onClick={onDetach} title="Open the agent panel in a window of its own, for another screen">
            Pop out
          </button>
        )}
      </div>

      <div className="agent-log" ref={logRef}>
        {entries.length === 0 && (
          <p className="meta agent-empty">
            Ask Claude Code for an edit, like “cut the silences”. Its changes arrive below as a proposal you apply or
            reject.
          </p>
        )}
        {entries.map((e, i) =>
          e.kind === "tool" ? (
            <div key={i} className={`agent-tool${e.result?.error ? " failed" : ""}`} title={e.result?.summary}>
              <span className="mono">{e.tool}</span> <span className="meta">{brief(e.input)}</span>
              {!e.result && <span className="meta"> …</span>}
            </div>
          ) : (
            <div key={i} className={`agent-${e.kind}`}>
              {e.text}
            </div>
          ),
        )}
        {running !== null && <div className="meta agent-working">Working…</div>}
      </div>

      {changesets.length > 0 && (
        <div className="proposed">
          {changesets.map((c) => {
            const blocked = c.proposals.some((p) => p.conflict && !skipped.has(p.id));
            const chosen = c.proposals.filter((p) => !skipped.has(p.id)).length;
            return (
              <div key={c.id} className="changeset">
                <div className="changeset-head">
                  <span className="changeset-title">{c.title}</span>
                  <span className="meta"> · {c.author}</span>
                </div>
                {c.proposals.map((p) => (
                  <label key={p.id} className={`proposal${p.conflict ? " conflict" : ""}`} title={p.conflict ?? undefined}>
                    <input type="checkbox" checked={!skipped.has(p.id)} onChange={() => toggle(p.id)} />
                    <span>{p.label}</span>
                    {p.conflict && <span className="proposal-conflict">no longer fits</span>}
                  </label>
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

      <div className="agent-input">
        <textarea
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
        {running !== null ? (
          <button onClick={() => invoke("agent_stop").catch(onError)}>Stop</button>
        ) : (
          <button className="primary" onClick={send} disabled={!prompt.trim()}>
            Send
          </button>
        )}
      </div>

      {connecting && <ConnectDialog connection={connecting} onClose={() => setConnecting(null)} />}
    </aside>
  );
}

function ConnectDialog({ connection, onClose }: { connection: Connection; onClose: () => void }) {
  const url = connection.url ?? "(the server hasn't started)";
  const claude = `claude mcp add --transport http montague ${url} --header "Authorization: Bearer ${connection.token}"`;
  const json = JSON.stringify(
    { mcpServers: { montague: { type: "http", url, headers: { Authorization: `Bearer ${connection.token}` } } } },
    null,
    2,
  );
  return (
    <div className="dialog-backdrop" onClick={onClose}>
      <div className="dialog" onClick={(e) => e.stopPropagation()} role="dialog" aria-label="Connect an agent">
        <h2>Connect an agent</h2>
        <p className="meta">
          Agent apps that speak MCP can edit in Montague while it's open. Their changes arrive as proposals here, like
          the built-in agent's. Montague can't turn off their own shell and file tools.
        </p>
        <Copyable label="Claude Code" text={claude} />
        <Copyable label="Other apps (MCP config)" text={json} />
        <p className="meta">Keep the token private: anything with it can propose edits.</p>
        <div className="changeset-actions">
          <button onClick={onClose}>Done</button>
        </div>
      </div>
    </div>
  );
}

function Copyable({ label, text }: { label: string; text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="copyable">
      <div className="copyable-head">
        <span>{label}</span>
        <button
          onClick={() =>
            navigator.clipboard.writeText(text).then(() => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            })
          }
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="mono">{text}</pre>
    </div>
  );
}
