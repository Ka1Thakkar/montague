// The Script page: the project's scripts, the one being written, its outline
// with spoken lengths, and its cue sheet. Scripts live in the project, so
// they're saved, undone and read by agents with everything else.

import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { ScriptEditor, revealInScript } from "./ScriptEditor";
import type { Parsed, ScriptDoc } from "./project";

const WPM_KEY = "montague.script.wpm";
const VIM_KEY = "montague.script.vim";
const SCRIPT_KEY = "montague.script.current";

function loadNumber(key: string, fallback: number) {
  const n = Number(localStorage.getItem(key));
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

/// "1:05" for 65 seconds.
const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(Math.round(seconds % 60)).padStart(2, "0")}`;

export function ScriptPage({
  scripts,
  session,
  onSave,
  onError,
}: {
  scripts: ScriptDoc[];
  /// Changes when another project is opened, which picks its first script.
  session: number | null;
  onSave: () => void;
  onError: (e: unknown) => void;
}) {
  const [current, setCurrent] = useState<number | null>(() => {
    const saved = Number(localStorage.getItem(SCRIPT_KEY));
    return Number.isFinite(saved) && saved > 0 ? saved : null;
  });
  const [parsed, setParsed] = useState<Parsed | null>(null);
  const [vimMode, setVimMode] = useState(() => localStorage.getItem(VIM_KEY) === "1");
  const [wpm, setWpm] = useState(() => loadNumber(WPM_KEY, 150));
  const [renaming, setRenaming] = useState<number | null>(null);

  useEffect(() => localStorage.setItem(VIM_KEY, vimMode ? "1" : "0"), [vimMode]);
  useEffect(() => localStorage.setItem(WPM_KEY, String(wpm)), [wpm]);

  // The script shown: the one picked, or the first if that one is gone.
  const script = scripts.find((s) => s.id === current) ?? scripts[0] ?? null;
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

  const sectionName = (i: number) => outline[i]?.name ?? "";
  /// The few spoken words before a word index, to say where a cue sits.
  const leadIn = (after: number | null) => {
    if (!parsed || after === null) return "at the start";
    const words = parsed.words.slice(Math.max(0, after - 3), after + 1).map((w) => w.text);
    return `after “${words.join(" ")}”`;
  };

  if (!script) {
    return (
      <div className="script-page empty-scripts">
        <div className="empty-card">
          <h2>Start from a script</h2>
          <p>
            Write what you'll say. Paragraphs are spoken lines, <code>_{"{like this}"}_</code> is a cue for the edit,{" "}
            <code>[CHECK: …]</code> is a note to yourself, and <code>## Heading</code> starts a section. Agents read it to
            build the cut.
          </p>
          <div className="row">
            <button className="primary" onClick={newScript}>New script</button>
            <button onClick={importScript}>Import Markdown…</button>
          </div>
        </div>
      </div>
    );
  }

  const words = parsed?.words.length ?? 0;
  return (
    <div className="script-page">
      <aside className="script-side">
        <div className="side-head">
          Scripts
          <span className="spacer" />
          <button className="ghost small" onClick={newScript} title="New script">New</button>
          <button className="ghost small" onClick={importScript} title="Import a Markdown file as a new script">Import…</button>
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
                className={`list-row${doc.id === script.id ? " current" : ""}`}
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
                    ×
                  </span>
                )}
              </button>
            ),
          )}
        </div>
        <div className="side-head">Outline</div>
        <div className="outline">
          {outline.map((s, i) => (
            <button key={i} className="outline-row" onClick={() => revealInScript(s.span.from, s.span.from)}>
              <span className="name">{s.name}</span>
              <span className="mono meta">{clock(s.seconds)}</span>
              <span className="meta small">
                {s.words} words{s.cues ? ` · ${s.cues} cue${s.cues === 1 ? "" : "s"}` : ""}
              </span>
            </button>
          ))}
        </div>
        <div className="side-foot">
          <span>
            <b className="mono">{clock((words / wpm) * 60)}</b> spoken at{" "}
            <input
              className="wpm"
              type="number"
              min={60}
              max={300}
              value={wpm}
              aria-label="Speaking speed in words per minute"
              onChange={(e) => setWpm(Math.min(300, Math.max(60, Number(e.currentTarget.value) || 150)))}
            />{" "}
            wpm
          </span>
          <span className="meta">
            {words} words · {parsed?.cues.length ?? 0} cues · {parsed?.notes.length ?? 0} notes
          </span>
        </div>
      </aside>

      <section className="script-main">
        <div className="script-tools">
          <span className="title">{script.name}</span>
          <span className="spacer" />
          <button
            className={vimMode ? "on" : undefined}
            aria-pressed={vimMode}
            onClick={() => setVimMode((v) => !v)}
            title="Vim motions: normal, insert and visual modes, operators, text objects, registers, macros and :w to save"
          >
            Vim
          </button>
          <button onClick={exportScript} title="Save a copy as a Markdown file">Export…</button>
        </div>
        <ScriptEditor
          key={`${session}-${script.id}`}
          scriptId={script.id}
          source={script.source}
          vimMode={vimMode}
          onParsed={setParsed}
          onSave={onSave}
          onError={onError}
        />
      </section>

      <aside className="cue-sheet">
        <div className="side-head">Cue sheet</div>
        {!!parsed?.warnings.length && (
          <div className="warnings">
            {parsed.warnings.map((w, i) => (
              <button key={i} className="warning-row" onClick={() => revealInScript(w.span.from, w.span.to)}>
                {w.message}
              </button>
            ))}
          </div>
        )}
        <div className="cues">
          {parsed?.cues.map((c) => (
            <button key={c.number} className="cue-row" onClick={() => revealInScript(c.span.from, c.span.to)}>
              <span className="mono num">{c.number}</span>
              <span>
                {c.text}
                <span className="meta small">
                  {sectionName(c.section)} · {leadIn(c.afterWord)}
                </span>
              </span>
            </button>
          ))}
          {parsed?.notes.map((n, i) => (
            <button key={`n${i}`} className="cue-row note" onClick={() => revealInScript(n.span.from, n.span.to)}>
              <span className="mono num">✎</span>
              <span>
                {n.text}
                <span className="meta small">Note for you · {sectionName(n.section)}</span>
              </span>
            </button>
          ))}
          {parsed && !parsed.cues.length && !parsed.notes.length && (
            <p className="meta hint">Cues you write as <code>_{"{…}"}_</code> show up here, in order, with where they fall.</p>
          )}
        </div>
      </aside>
    </div>
  );
}

function nextName(scripts: ScriptDoc[]) {
  const taken = new Set(scripts.map((s) => s.name));
  if (!taken.has("Script")) return "Script";
  let n = 2;
  while (taken.has(`Script ${n}`)) n++;
  return `Script ${n}`;
}
