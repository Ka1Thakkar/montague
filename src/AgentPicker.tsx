// Which agent answers: one button showing the account and model, opening a
// popover with the accounts down its side (two subscriptions to one CLI sit
// next to each other, told apart by their initials), a search across every
// account's models, ⌘1–⌘9 for the first nine, and the effort underneath.
// Accounts start with their own default model; any other is typed in by its
// id once, then offered like the rest.

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CliMark } from "./CliMark";
import { connectionName, effortName, modelName, type Listed, type Listing } from "./agentConnections";

const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

type Row = { connection: Listed; model: string; name: string; typed?: boolean };

/** The letter that tells two accounts of one CLI apart. */
function initial(c: Listed): string {
  return c.label === c.cliName ? "" : (c.label.trim()[0] ?? "").toLocaleUpperCase();
}

function Mark({ connection, badge }: { connection: Listed; badge: boolean }) {
  const letter = badge ? initial(connection) : "";
  return (
    <span className="picker-mark">
      <CliMark cli={connection.cli} />
      {letter && (
        <span className="picker-badge" aria-hidden>
          {letter}
        </span>
      )}
    </span>
  );
}

export function AgentPicker({
  listing,
  disabled,
  onError,
  onSettings,
}: {
  listing: Listing | null;
  disabled?: boolean;
  onError: (e: string) => void;
  /** Opens Settings › Agents, to add an account. */
  onSettings?: () => void;
}) {
  const usable = useMemo(() => listing?.connections.filter((c) => c.installed) ?? [], [listing]);
  const current = usable.find((c) => c.id === listing?.selected);
  const [open, setOpen] = useState(false);
  const [railId, setRailId] = useState<string | undefined>();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listId = useId();

  // An initial is only worth showing when a CLI has more than one account.
  const shared = useMemo(() => {
    const counts = new Map<string, number>();
    for (const c of usable) counts.set(c.cli, (counts.get(c.cli) ?? 0) + 1);
    return (c: Listed) => (counts.get(c.cli) ?? 0) > 1;
  }, [usable]);

  useEffect(() => {
    if (!open) return;
    search.current?.focus();
    const away = (e: PointerEvent) => {
      if (!box.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", away);
    return () => window.removeEventListener("pointerdown", away);
  }, [open]);

  const railed = usable.find((c) => c.id === railId) ?? current ?? usable[0];
  const q = query.trim().toLocaleLowerCase();
  const rows: Row[] = q
    ? usable.flatMap((connection) =>
        connection.allModels
          .filter(([id, name]) => `${name} ${id}`.toLocaleLowerCase().includes(q))
          .map(([model, name]) => ({ connection, model, name })),
      )
    : (railed?.allModels ?? []).map(([model, name]) => ({ connection: railed!, model, name }));
  // Any other model by its id, for the account on the rail.
  const typed = query.trim();
  if (typed && railed && !/\s/.test(typed) && !railed.allModels.some(([id]) => id === typed)) {
    rows.push({ connection: railed, model: typed, name: `Use “${typed}”`, typed: true });
  }

  const indexIn = (c: Listed | undefined) => Math.max(0, c?.allModels.findIndex(([id]) => id === c.model) ?? 0);

  function show(next: boolean) {
    if (next) {
      const start = current ?? usable[0];
      setRailId(start?.id);
      setQuery("");
      setActive(indexIn(start));
    }
    setOpen(next);
  }

  const choose = (id: string, model: string, effort: string | null) =>
    invoke("agent_choose", { id, model, effort }).catch((e) => onError(String(e)));

  function pick(row: Row | undefined) {
    if (!row) return;
    setOpen(false);
    if (row.connection.id !== current?.id || row.model !== current.model) choose(row.connection.id, row.model, row.connection.effort);
  }

  function move(to: number) {
    const next = Math.min(Math.max(to, 0), rows.length - 1);
    setActive(next);
    list.current?.querySelector<HTMLElement>(`[data-index="${next}"]`)?.scrollIntoView({ block: "nearest" });
  }

  function onKeyDown(e: KeyboardEvent) {
    // Keep the editor's shortcuts out of it.
    e.stopPropagation();
    if ((e.metaKey || e.ctrlKey) && /^[1-9]$/.test(e.key)) {
      e.preventDefault();
      pick(rows[Number(e.key) - 1]);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      move(active + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      move(active - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      pick(rows[active]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      setOpen(false);
    }
  }

  const effort = current && current.efforts.length ? current.effort : null;
  const model = current ? modelName(current, current.model) : "Choose an agent";
  const title = current ? `${connectionName(current)}, ${model}${effort ? `, ${effortName(effort)} effort` : ""}` : "No agent installed";

  return (
    <div className="picker" ref={box}>
      <button
        type="button"
        className="picker-trigger"
        disabled={disabled || usable.length === 0}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`Answer with: ${title}`}
        title={title}
        onClick={() => show(!open)}
      >
        {current && <Mark connection={current} badge={shared(current)} />}
        <span className="picker-model">
          {current ? model : usable.length ? "Choose an agent" : "No agent installed"}
          {effort && <span className="dim"> · {effortName(effort)}</span>}
        </span>
        <svg className="i" viewBox="0 0 16 16" aria-hidden>
          <path d="M4.5 6.5 8 10l3.5-3.5" />
        </svg>
      </button>
      {open && (
        <div className="picker-pop" role="dialog" aria-label="Answer with" onKeyDown={onKeyDown}>
          {usable.length > 1 && (
            <div className="picker-rail" role="group" aria-label="Accounts">
              {usable.map((c) => (
                <button
                  type="button"
                  key={c.id}
                  aria-pressed={!q && c.id === railed?.id}
                  data-current={c.id === current?.id ? "" : undefined}
                  aria-label={connectionName(c)}
                  title={connectionName(c)}
                  onClick={() => {
                    setRailId(c.id);
                    setQuery("");
                    setActive(indexIn(c));
                  }}
                >
                  <Mark connection={c} badge={shared(c)} />
                </button>
              ))}
            </div>
          )}
          <div className="picker-main">
            <input
              ref={search}
              className="picker-search"
              type="text"
              role="combobox"
              aria-expanded="true"
              aria-controls={listId}
              aria-autocomplete="list"
              aria-activedescendant={rows[active] ? `${listId}-${active}` : undefined}
              aria-label="Search models"
              placeholder="Search, or type a model id…"
              value={query}
              onChange={(e) => {
                setQuery(e.currentTarget.value);
                setActive(0);
              }}
            />
            {!q && railed && <p className="picker-heading">{connectionName(railed)}</p>}
            <div ref={list} id={listId} className="picker-list" role="listbox" aria-label="Models" tabIndex={-1}>
              {rows.map((row, i) => {
                const chosen = row.connection.id === current?.id && row.model === current.model;
                return (
                  <div
                    key={`${row.connection.id}\u0000${row.model}`}
                    id={`${listId}-${i}`}
                    role="option"
                    aria-selected={chosen}
                    data-index={i}
                    data-active={i === active ? "" : undefined}
                    className="picker-option"
                    title={row.model}
                    onMouseMove={() => active !== i && setActive(i)}
                    onClick={() => pick(row)}
                  >
                    {q && <Mark connection={row.connection} badge={shared(row.connection)} />}
                    <span className="picker-option-text">
                      <span>{row.name}</span>
                      {row.typed ? (
                        <small>A model id for {connectionName(row.connection)}</small>
                      ) : (
                        q && usable.length > 1 && <small>{connectionName(row.connection)}</small>
                      )}
                    </span>
                    {chosen && (
                      <svg className="i picker-check" viewBox="0 0 16 16" aria-hidden>
                        <path d="M3.5 8.5 6.5 11.5 12.5 5" />
                      </svg>
                    )}
                    {i < 9 && <kbd aria-hidden>{MAC ? "⌘" : "Ctrl "}{i + 1}</kbd>}
                  </div>
                );
              })}
              {!rows.length && <p className="picker-empty">No models match “{typed}”.</p>}
            </div>
            {current && current.efforts.length > 0 && (
              <div className="picker-effort" role="radiogroup" aria-label={`Effort for ${model}`}>
                <span aria-hidden>Effort</span>
                {[null, ...current.efforts].map((level) => (
                  <button
                    type="button"
                    key={level ?? "auto"}
                    role="radio"
                    aria-checked={effort === level}
                    title={level ? `${effortName(level)} effort` : "The model's own default"}
                    onClick={() => effort !== level && choose(current.id, current.model, level)}
                  >
                    {level ? effortName(level) : "Auto"}
                  </button>
                ))}
              </div>
            )}
            {onSettings && (
              <button
                type="button"
                className="picker-more"
                onClick={() => {
                  setOpen(false);
                  onSettings();
                }}
              >
                Add an account…
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
