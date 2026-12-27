// The Script page: the project's scripts, the one being written, its outline
// with spoken lengths, and its cue sheet. Scripts live in the project, so
// they're saved, undone and read by agents with everything else.

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { ScriptEditor, revealInScript } from "./ScriptEditor";
import { ScriptRead, revealInRead } from "./ScriptRead";
import { usePaceFromTakes, useScriptView, useVim, useWpm } from "./prefs";
import { listen } from "@tauri-apps/api/event";
import { clock, filled, markerTimes, secs, timelines, type Clip, type Cue, type CueEntry, type Pace, type CueKind, type Parsed, type Project, type ScriptDoc } from "./project";
import { Icon } from "./Icon";
import { Splitter, type Sized } from "./Splitter";

const SCRIPT_KEY = "montague.script.current";


const KIND_NAMES: Record<CueKind, string> = {
  performance: "Performance",
  text: "Text",
  card: "Card",
  illustration: "Illustration",
  screen: "Screen",
  pacing: "Pacing",
  asset: "Asset",
};

/// What's still to happen for a cue of each kind.
const STATUS: Record<CueKind, [string, string]> = {
  performance: ["st-ok", "Ready"],
  pacing: ["st-ok", "Ready"],
  text: ["st-gen", "Will generate"],
  card: ["st-gen", "Will generate"],
  illustration: ["st-gen", "Will generate"],
  screen: ["st-need", "Needs footage"],
  asset: ["st-need", "Needs footage"],
};
const MADE: [string, string] = ["st-ok", "Made"];
const UNKNOWN: [string, string] = ["", "Not classified"];
/// Where a shot you supply stands in the cut.
const SHOT: Record<"placed" | "waiting" | "none", [string, string]> = {
  placed: ["st-ok", "Placed"],
  waiting: ["st-need", "Needs footage"],
  none: ["", "Not in the cut yet"],
};

/// Where a line is: in script `id`, characters of its source.
export type ScriptPlace = { id: number; from: number; to: number };

export function ScriptPage({
  scripts,
  project,
  cues,
  proposed,
  session,
  onSave,
  onError,
  onFirstCut,
  onJump,
  goTo,
  onWent,
  solo,
  onDetach,
  onEdit,
  layout,
  onResize,
}: {
  scripts: ScriptDoc[];
  /// For where cues' shots stand on the timeline.
  project: Project | null;
  /// What the project's cues have been classified as.
  cues: CueEntry[];
  /// Classifications agents have proposed, not yet applied.
  proposed: CueEntry[];
  /// Changes when another project is opened, which picks its first script.
  session: number | null;
  onSave: () => void;
  onError: (e: unknown) => void;
  /// Has the agent build a first cut from a script.
  onFirstCut: (script: ScriptDoc) => void;
  /// Shows a moment (timeline seconds) on the Edit page.
  onJump: (time: number) => void;
  /// A place in a script to show, and that it was.
  goTo: ScriptPlace | null;
  onWent: () => void;
  /// In a window of its own, whose title bar its headings are.
  solo?: boolean;
  onDetach?: () => void;
  /// Goes to the Edit page, when it's in the same window.
  onEdit?: () => void;
  /// How wide its side panels are.
  layout: Record<Sized, number>;
  onResize: (name: Sized, size: number, keep: boolean) => void;
}) {
  const drag = solo || undefined;
  const popOut = onDetach && (
    <button className="ghost icon" onClick={onDetach} aria-label="Pop out the script" title="Open the script in a window of its own, beside the timeline and preview (⇧⌥⌘6). Closing it puts it back.">
      <Icon name="pop" />
    </button>
  );
  const [current, setCurrent] = useState<number | null>(() => {
    const saved = Number(localStorage.getItem(SCRIPT_KEY));
    return Number.isFinite(saved) && saved > 0 ? saved : null;
  });
  const [parsed, setParsed] = useState<Parsed | null>(null);
  const [vimMode, setVimMode] = useVim();
  const [setWpmValue, setWpm] = useWpm();
  const [fromTakes] = usePaceFromTakes();
  const [pace, setPace] = useState<Pace | null>(null);
  const [renaming, setRenaming] = useState<number | null>(null);
  const [view, setView] = useScriptView();
  const readRef = useRef<HTMLDivElement>(null);
  /// Shows a place in the script, in whichever view is open.
  const show = (from: number, to: number) => (view === "read" ? revealInRead(readRef.current, from) : revealInScript(from, to));
  /// From the Read view to the same place in the Markdown, to change it.
  const edit = (from: number, to: number) => {
    setView("markdown");
    requestAnimationFrame(() => revealInScript(from, to));
  };


  // The script shown: the one picked, or the first if that one is gone.
  const script = scripts.find((s) => s.id === current) ?? scripts[0] ?? null;
  // The script first, then the place, once its page is there.
  const opened = script?.id;
  const unparsed = parsed === null;
  useEffect(() => {
    if (!goTo) return;
    if (opened !== goTo.id && scripts.some((s) => s.id === goTo.id)) return setCurrent(goTo.id);
    // There is nothing to read until it has been parsed.
    if (view === "read" && unparsed) return;
    const timer = setTimeout(() => {
      show(goTo.from, goTo.to);
      onWent();
    }, 60);
    return () => clearTimeout(timer);
  }, [goTo, opened, view, unparsed]);
  // How fast this script is spoken in its takes, measured again as
  // transcripts finish and as the script changes.
  const scriptId = script?.id ?? null;
  const source = script?.source ?? "";
  useEffect(() => {
    if (scriptId === null) return setPace(null);
    let alive = true;
    const measure = () =>
      invoke<Pace | null>("script_pace", { id: scriptId })
        .then((p) => alive && setPace(p))
        .catch(() => {});
    const timer = setTimeout(measure, 1200);
    const ready = listen<{ state: string }>("transcript://status", (e) => {
      if (e.payload.state === "ready") measure();
    });
    return () => {
      alive = false;
      clearTimeout(timer);
      ready.then((f) => f());
    };
  }, [scriptId, source]);
  const measured = fromTakes && pace ? Math.round(pace.wpm) : null;
  const wpm = measured ?? setWpmValue;
  useEffect(() => {
    if (script) localStorage.setItem(SCRIPT_KEY, String(script.id));
  }, [script]);
  useEffect(() => setParsed(null), [script?.id, session]);

  const newScript = async () => {
    const id = await invoke<number>("script_new", { name: nextName(scripts) }).catch(onError);
    if (typeof id === "number") setCurrent(id);
  };
  const importScript = async () => {
    const path = await open({ filters: [{ name: "Markdown", extensions: ["md", "markdown", "txt"] }] });
    if (typeof path !== "string") return;
    const id = await invoke<number>("script_import", { path }).catch(onError);
    if (typeof id === "number") setCurrent(id);
  };
  const exportScript = async () => {
    if (!script) return;
    const path = await save({ defaultPath: `${script.name}.md`, filters: [{ name: "Markdown", extensions: ["md"] }] });
    if (path) await invoke("script_export", { id: script.id, path }).catch(onError);
  };
  const removeScript = async (doc: ScriptDoc) => {
    const sure = await ask(`Delete “${doc.name}”? You can undo this.`, { title: "Delete script", kind: "warning", okLabel: "Delete", cancelLabel: "Cancel" });
    if (sure) await invoke("script_remove", { id: doc.id }).catch(onError);
  };
  const rename = (doc: ScriptDoc, name: string) => {
    setRenaming(null);
    if (name.trim() && name.trim() !== doc.name) invoke("script_rename", { id: doc.id, name }).catch(onError);
  };

  const outline = useMemo(() => {
    if (!parsed) return [];
    return parsed.sections.map((s, i) => {
      const words = s.words.end - s.words.start;
      const cues = parsed.cues.filter((c) => c.section === i).length;
      const name = s.heading?.text ?? (i === 0 ? "Opening" : "Untitled section");
      return { name, words, cues, seconds: (words / wpm) * 60, span: s.heading?.span ?? s.span };
    });
  }, [parsed, wpm]);

  /// What cue `i` of the open script is: as applied, or else as an agent
  /// proposes it.
  const classOf = (i: number): { entry: CueEntry | null; pending: boolean } => {
    const all = parsed?.cues ?? [];
    const cue = all[i];
    if (!cue || !script) return { entry: null, pending: false };
    const occurrence = all.slice(0, i).filter((c) => c.text === cue.text).length;
    const match = (e: CueEntry) => e.script === script.id && e.text === cue.text && e.occurrence === occurrence;
    const pending = proposed.find(match);
    const applied = cues.find(match);
    return pending ? { entry: pending, pending: true } : { entry: applied ?? null, pending: false };
  };
  const markersOf = (number: number) => project?.markers.filter((m) => m.cue?.script === script?.id && m.cue?.number === number) ?? [];
  /// Where cue `number`'s shot stands: no placeholder yet (null), waiting,
  /// or placed.
  const shotOf = (number: number): "waiting" | "placed" | null => {
    if (!project || !script) return null;
    const slots = markersOf(number).filter((m) => m.length != null);
    if (!slots.length) return null;
    const all = timelines(project);
    return slots.every((m) => all.some(({ tracks }) => filled({ ...project, tracks }, m))) ? "placed" : "waiting";
  };
  /// The first clip made for cue `i` in `tracks`, the open timeline's unless
  /// given, if there is one.
  const madeFor = (i: number, tracks = project?.tracks) => {
    const all = parsed?.cues ?? [];
    const occurrence = all.slice(0, i).filter((c) => c.text === all[i].text).length;
    const made = tracks?.flatMap((t) => t.clips).filter((c) => c.cue?.script === script?.id && c.cue?.text === all[i].text && c.cue.occurrence === occurrence) ?? [];
    return made.sort((a, b) => a.start - b.start)[0];
  };
  const [tab, setTab] = useState<"cues" | "shots">("cues");
  const shots = (parsed?.cues ?? [])
    .map((c, i) => ({ cue: c, ...classOf(i) }))
    .filter(({ entry }) => entry && (entry.kind === "screen" || entry.kind === "asset"));
  const copyShots = () => {
    const lines = shots.map(({ cue, entry }) => {
      const done = shotOf(cue.number) === "placed" ? "x" : " ";
      const length = entry!.length ? ` (${entry!.length} s)` : "";
      return `- [${done}] ${cue.number}. ${cue.text}${entry!.plan ? ` — ${entry!.plan}` : ""}${length}`;
    });
    navigator.clipboard.writeText(`Shots for ${script?.name ?? "the script"}\n\n${lines.join("\n")}\n`).catch(onError);
  };
  const sectionName = (i: number) => outline[i]?.name ?? "";
  /// The few spoken words before a word index, to say where a cue sits.
  const leadIn = (after: number | null) => {
    if (!parsed || after === null) return "at the start";
    const words = parsed.words.slice(Math.max(0, after - 3), after + 1).map((w) => w.text);
    return `after “${words.join(" ")}”`;
  };

  if (!script) {
    return (
      <div className="script-page empty-scripts" data-tauri-drag-region={drag}>
        <div className="empty-card">
          <h2>Start from a script</h2>
          <p>
            Write what you'll say. Paragraphs are spoken lines, <code>_{"{like this}"}_</code> is a cue for the edit,{" "}
            <code>[CHECK: …]</code> is a note to yourself, and <code>## Heading</code> starts a section. Agents read it to
            build the cut. A script is optional: you can edit without one.
          </p>
          <div className="row">
            <button className="primary" onClick={newScript}>New script</button>
            <button onClick={importScript}>Import Markdown…</button>
            {onEdit && (
              <button className="ghost" onClick={onEdit}>
                Edit without a script
              </button>
            )}
            {popOut}
          </div>
        </div>
      </div>
    );
  }

  const hasFootage = Object.values(project?.media ?? {}).some((m) => m.hasAudio);
  /// A link to where the cue is on the timeline, once the cut has it.
  const jump = (cue: Cue, made?: Clip) => {
    // The words too: cues are renumbered as the script changes.
    const marker = markersOf(cue.number).find((m) => m.label === cue.text);
    const at = made?.start ?? (marker && project ? markerTimes(project, marker)[0] : undefined);
    if (at === undefined) return null;
    return (
      <button
        className="cue-jump mono"
        title={made ? `Show its ${made.scene ? "scene" : "card"} on the timeline` : "Show on the timeline"}
        onClick={(e) => {
          e.stopPropagation();
          onJump(secs(at));
        }}
      >
        {clock(secs(at))}
      </button>
    );
  };

  const words = parsed?.words.length ?? 0;
  const total = (words / wpm) * 60;
  return (
    <div className="script-page">
      <aside className="script-side">
        <div className="head" data-tauri-drag-region={drag}>
          <h2 data-tauri-drag-region={drag}>Scripts</h2>
          <span className="spacer" />
          <button className="ghost icon" onClick={newScript} aria-label="New script" title="New script">
            <Icon name="plus" />
          </button>
          <button className="ghost icon" onClick={importScript} aria-label="Import Markdown" title="Import a Markdown file as a new script">
            <Icon name="import" />
          </button>
        </div>
        <div className="script-list">
          {scripts.map((doc) =>
            renaming === doc.id ? (
              <input
                key={doc.id}
                className="rename"
                type="text"
                autoFocus
                defaultValue={doc.name}
                aria-label="Script name"
                onFocus={(e) => e.currentTarget.select()}
                onBlur={(e) => rename(doc, e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") rename(doc, e.currentTarget.value);
                  else if (e.key === "Escape") setRenaming(null);
                }}
              />
            ) : (
              <button
                key={doc.id}
                className="list-row"
                aria-current={doc.id === script.id}
                onClick={() => setCurrent(doc.id)}
                onDoubleClick={() => setRenaming(doc.id)}
                title="Double-click to rename"
              >
                <span className="name">{doc.name}</span>
                {doc.id === script.id && (
                  <span
                    className="row-action"
                    role="button"
                    tabIndex={0}
                    aria-label={`Delete ${doc.name}`}
                    title="Delete script"
                    onClick={(e) => {
                      e.stopPropagation();
                      removeScript(doc);
                    }}
                  >
                    <Icon name="close" />
                  </span>
                )}
              </button>
            ),
          )}
        </div>
        <div className="outline">
          <h3>Outline</h3>
          {outline.map((s, i) => (
            <button key={i} className="outline-item" onClick={() => show(s.span.from, s.span.from)}>
              <span className="name">{s.name}</span>
              <span className="mono faint">{clock(s.seconds)}</span>
              <span className="cov" aria-hidden>
                <i style={{ width: `${total > 0 ? Math.max(2, (s.seconds / total) * 100) : 0}%` }} />
              </span>
              <span className="faint small">
                {count(s.words, "word")}
                {s.cues ? ` · ${count(s.cues, "cue")}` : ""}
              </span>
            </button>
          ))}
          {parsed && !outline.length && <p className="faint hint">Start a section with <code>## Heading</code>.</p>}
        </div>
        <div className="script-foot">
          <span title="How long the script takes to say">
            <b className="mono">{clock(total)}</b>
            <span className="said"> · {count(words, "word")}</span>
          </span>
          <span className="spacer" />
          {measured !== null && pace ? (
            <span title={`Your pace in this script's takes: ${pace.words} words over ${pace.sentences} lines. Settings › Script editor turns this off.`}>
              {measured} wpm, yours
            </span>
          ) : (
            <>
              <WpmInput wpm={wpm} onChange={setWpm} /> wpm
            </>
          )}
        </div>
      </aside>
      <Splitter name="scripts" side="before" label="Resize the outline" now={layout.scripts} onResize={onResize} />

      <section className="script-main">
        <div className="modebar" data-tauri-drag-region={drag}>
          <div className="seg" role="tablist" aria-label="View">
            {(["read", "markdown"] as const).map((v) => (
              <button
                key={v}
                role="tab"
                aria-selected={view === v}
                onClick={() => setView(v)}
                title={v === "read" ? "The script as it reads; click a cue to edit it" : "The Markdown as written"}
              >
                {v === "read" ? "Read" : "Markdown"}
              </button>
            ))}
          </div>
          <span className="doc-name">{script.name}</span>
          <span className="spacer" />
          <button
            className="ghost vim-toggle"
            hidden={view === "read"}
            aria-pressed={vimMode}
            onClick={() => setVimMode(!vimMode)}
            title="Vim motions: normal, insert and visual modes, operators, text objects, registers, macros and :w to save"
          >
            Vim
          </button>
          <button className="ghost" onClick={exportScript} title="Save a copy as a Markdown file">
            Export…
          </button>
          <button
            className="primary"
            disabled={!hasFootage || !parsed?.words.length}
            onClick={() => onFirstCut(script)}
            title={hasFootage ? "The agent picks the best take of each line and proposes a cut" : "Import your takes first"}
          >
            Build first cut
          </button>
          {popOut}
        </div>
        {view === "read" && (
          <div className="scroll read-scroll" ref={readRef}>
            {parsed ? <ScriptRead source={script.source} parsed={parsed} onPick={edit} /> : null}
          </div>
        )}
        {/* Kept while reading, so its place, undo history and vim state carry on. */}
        <div className="editor-slot" hidden={view === "read"}>
          <ScriptEditor
            key={`${session}-${script.id}`}
            scriptId={script.id}
            source={script.source}
            vimMode={vimMode}
            onParsed={setParsed}
            onSave={onSave}
            onError={onError}
          />
        </div>
      </section>

      <Splitter name="cues" side="after" label="Resize the cues" now={layout.cues} onResize={onResize} />
      <aside className="cue-sheet">
        <div className="head" data-tauri-drag-region={drag}>
          <div className="side-tabs" role="tablist" aria-label="Cues">
            {(["cues", "shots"] as const).map((t) => (
              <button key={t} role="tab" aria-selected={tab === t} onClick={() => setTab(t)}>
                {t === "cues" ? "Cues" : "Shots"}
              </button>
            ))}
          </div>
        </div>
        <div className="scroll">
          {tab === "cues" &&
            parsed?.warnings.map((w, i) => (
              <button key={i} className="warning-row" onClick={() => show(w.span.from, w.span.to)}>
                {w.message}
              </button>
            ))}
          <ol className="cue-list">
            {tab === "shots"
              ? shots.map(({ cue, entry, pending }) => (
                  <CueRow key={cue.number} tag={cue.number} text={cue.text} plan={entry!.plan} where={sectionName(cue.section)} onShow={() => show(cue.span.from, cue.span.to)} jump={jump(cue)}>
                    <Status of={SHOT[shotOf(cue.number) ?? "none"]} pending={pending} />
                    {entry!.length ? ` · ${entry!.length} s` : ""}
                  </CueRow>
                ))
              : parsed?.cues.map((c, i) => {
                  const { entry, pending } = classOf(i);
                  const made = madeFor(i);
                  const anywhere = made ?? (project && timelines(project).some((t) => madeFor(i, t.tracks)));
                  const status = anywhere ? MADE : shotOf(c.number) === "placed" ? SHOT.placed : entry ? STATUS[entry.kind] : UNKNOWN;
                  return (
                    <CueRow
                      key={c.number}
                      tag={c.number}
                      text={c.text}
                      plan={entry?.plan}
                      where={`${sectionName(c.section)}${c.afterWord !== null ? ` · ${leadIn(c.afterWord)}` : ""}`}
                      onShow={() => show(c.span.from, c.span.to)}
                      jump={jump(c, made)}
                    >
                      {entry && `${KIND_NAMES[entry.kind]} · `}
                      <Status of={status} pending={pending} />
                    </CueRow>
                  );
                })}
            {tab === "cues" &&
              parsed?.notes.map((n, i) => (
                <CueRow key={`n${i}`} note text={n.text} where={sectionName(n.section)} onShow={() => show(n.span.from, n.span.to)}>
                  Note to yourself
                </CueRow>
              ))}
          </ol>
          {tab === "shots" && !shots.length && (
            <p className="faint hint">
              Screen recordings, screenshots and photos you need to supply show up here once the agent has said what each
              cue is. The first cut leaves a place on the timeline for each.
            </p>
          )}
          {tab === "cues" && parsed && !parsed.cues.length && !parsed.notes.length && (
            <p className="faint hint">
              Cues you write as <code>_{"{…}"}_</code> show up here in order, with where they fall. Notes in{" "}
              <code>[CHECK: …]</code> show up too.
            </p>
          )}
        </div>
        <div className="script-foot">
          {tab === "shots" ? (
            <>
              <span>
                {shots.filter(({ cue }) => shotOf(cue.number) === "placed").length} of {shots.length} placed
              </span>
              <span className="spacer" />
              <button className="ghost" onClick={copyShots} disabled={!shots.length} title="Copy the shot list as a Markdown checklist">
                Copy list
              </button>
            </>
          ) : (
            <span>
              {count(parsed?.cues.length ?? 0, "cue")} · {count(parsed?.notes.length ?? 0, "note")}
              {!!parsed?.warnings.length && <span className="st-need"> · {parsed.warnings.length} to fix</span>}
            </span>
          )}
        </div>
      </aside>
    </div>
  );
}

/// A cue or a note: what it says and where, and its place in the cut.
function CueRow({
  tag,
  note,
  text,
  plan,
  where,
  onShow,
  jump,
  children,
}: {
  tag?: number;
  note?: boolean;
  text: string;
  /// What the agent means to do for it.
  plan?: string | null;
  where: string;
  onShow: () => void;
  /// A link to its moment on the timeline.
  jump?: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className={note ? "cue-row note" : "cue-row"}>
      <button className="cue-body" onClick={onShow} title="Show it in the script">
        <span className="cue-tag">{note ? "✎" : tag}</span>
        <span className="cue-text">{text}</span>
        {plan && <span className="cue-plan">{plan}</span>}
        <small>{where}</small>
        <small>{children}</small>
      </button>
      {jump}
    </li>
  );
}

function Status({ of: [tone, name], pending }: { of: [string, string]; pending: boolean }) {
  return (
    <>
      <span className={tone}>{name}</span>
      {pending && " · proposed"}
    </>
  );
}

/// The speaking speed, typed freely and clamped to 60–300 once it's done
/// (Enter or leaving the field); Escape puts the old value back.
export function WpmInput({ wpm, onChange }: { wpm: number; onChange: (wpm: number) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = (text: string) => {
    setDraft(null);
    const n = Math.round(Number(text));
    if (text.trim() && Number.isFinite(n)) onChange(Math.min(300, Math.max(60, n)));
  };
  return (
    <input
      className="wpm"
      type="number"
      min={60}
      max={300}
      value={draft ?? wpm}
      aria-label="Speaking speed in words per minute"
      onChange={(e) => {
        const text = e.currentTarget.value;
        setDraft(text);
        // The arrows and steady typing within range apply at once.
        const n = Number(text);
        if (text.trim() && n >= 60 && n <= 300 && Number.isInteger(n)) onChange(n);
      }}
      onBlur={(e) => commit(e.currentTarget.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.blur();
        else if (e.key === "Escape") {
          setDraft(null);
          e.currentTarget.blur();
        }
      }}
    />
  );
}

const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

function nextName(scripts: ScriptDoc[]) {
  const taken = new Set(scripts.map((s) => s.name));
  if (!taken.has("Script")) return "Script";
  let n = 2;
  while (taken.has(`Script ${n}`)) n++;
  return `Script ${n}`;
}
