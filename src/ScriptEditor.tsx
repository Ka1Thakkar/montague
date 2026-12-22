// The script editor: CodeMirror over the script's Markdown, highlighted from
// the Rust parser (so the editor and the agents always agree on what is a cue
// or a note), with vim motions as a setting.
//
// The editor owns its text while you type. It sends the text to the project
// shortly after each change (the project joins quick typing into one undo
// step) and takes the project's text only when it changed elsewhere: an
// undo from the menu, another window, or opening a project.

import { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Annotation, Compartment, EditorState, RangeSetBuilder, StateEffect, StateField } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, keymap, placeholder } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab, redo, undo } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { tags } from "@lezer/highlight";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Vim, getCM, vim } from "@replit/codemirror-vim";
import type { Parsed } from "./project";

/// Markdown's own styling, as classes the theme colours (App.css). The marks
/// that make the syntax (##, **, >, list bullets) fade back so the words lead.
const markdownStyle = HighlightStyle.define([
  { tag: tags.heading, class: "md-heading" },
  { tag: tags.emphasis, class: "md-em" },
  { tag: tags.strong, class: "md-strong" },
  { tag: tags.strikethrough, class: "md-strike" },
  { tag: [tags.link, tags.url], class: "md-link" },
  { tag: tags.monospace, class: "md-code" },
  { tag: tags.quote, class: "md-quote" },
  { tag: tags.processingInstruction, class: "md-mark" },
  { tag: tags.contentSeparator, class: "md-mark" },
  { tag: [tags.labelName, tags.meta], class: "md-meta" },
]);

/// Marks a change that came from the project, so it isn't sent back.
const fromProject = Annotation.define<boolean>();
const setParsed = StateEffect.define<{ parsed: Parsed; doc: string }>();

const cueMark = Decoration.mark({ class: "sc-cue" });
const noteMark = Decoration.mark({ class: "sc-note" });
const headingMark = Decoration.mark({ class: "sc-heading" });
const titleMark = Decoration.mark({ class: "sc-title" });
const preambleMark = Decoration.mark({ class: "sc-preamble" });
const emphasisMark = Decoration.mark({ class: "sc-emphasis" });
const warningMark = Decoration.mark({ class: "sc-warning" });

/// Decorations from the last parse. A parse of older text is ignored; the
/// decorations already shown move with the edits until a fresh one arrives.
const parsedField = StateField.define<{ parsed: Parsed | null; marks: DecorationSet }>({
  create: () => ({ parsed: null, marks: Decoration.none }),
  update(value, tr) {
    for (const e of tr.effects) {
      if (e.is(setParsed) && e.value.doc === tr.state.doc.toString()) {
        return { parsed: e.value.parsed, marks: decorate(e.value.parsed, tr.state.doc.length) };
      }
    }
    return tr.docChanged ? { parsed: value.parsed, marks: value.marks.map(tr.changes) } : value;
  },
  provide: (f) => EditorView.decorations.from(f, (v) => v.marks),
});

function decorate(p: Parsed, length: number): DecorationSet {
  const ranges: { from: number; to: number; mark: Decoration }[] = [];
  const add = (span: { from: number; to: number }, mark: Decoration) => {
    if (span.to > span.from && span.to <= length) ranges.push({ from: span.from, to: span.to, mark });
  };
  if (p.title) add(p.title.span, titleMark);
  if (p.preamble) add(p.preamble.span, preambleMark);
  for (const s of p.sections) if (s.heading) add(s.heading.span, headingMark);
  for (const c of p.cues) add(c.span, cueMark);
  for (const n of p.notes) add(n.span, noteMark);
  // Runs of emphasised words, one mark per word.
  for (const w of p.words) if (w.emphasis) add(w.span, emphasisMark);
  for (const w of p.warnings) add(w.span, warningMark);
  ranges.sort((a, b) => a.from - b.from || a.to - b.to);
  const builder = new RangeSetBuilder<Decoration>();
  for (const r of ranges) builder.add(r.from, r.to, r.mark);
  return builder.finish();
}

/// The editor that last had focus, for the menu's Undo and Redo, which
/// otherwise go to the project.
let focused: EditorView | null = null;
export function editorUndo(which: "undo" | "redo"): boolean {
  if (!focused || !focused.hasFocus) return false;
  if (getCM(focused)?.state.vim) {
    // Vim keeps its own idea of the cursor; go through it so both agree.
    Vim.handleKey(getCM(focused)!, which === "undo" ? "u" : "<C-r>", "user");
    return true;
  }
  (which === "undo" ? undo : redo)(focused);
  return true;
}

/// Scrolls the editor to a place in the source and puts the cursor there.
let reveal: ((from: number, to: number) => void) | null = null;
export function revealInScript(from: number, to: number) {
  reveal?.(from, to);
}

/// Sends what was typed in the last moment to the project, before the
/// window closes.
let flush: (() => Promise<unknown>) | null = null;
export const flushScript = async () => void (await flush?.());

let saveHook: () => void = () => {};
Vim.defineEx("write", "w", () => saveHook());

const TYPING_DELAY = 250;
const PARSE_DELAY = 120;

export function ScriptEditor({
  scriptId,
  source,
  vimMode,
  onParsed,
  onSave,
  onError,
}: {
  scriptId: number;
  source: string;
  vimMode: boolean;
  onParsed: (parsed: Parsed) => void;
  onSave: () => void;
  onError: (e: unknown) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const vimSlot = useRef(new Compartment());
  // The text last sent to the project or taken from it: a snapshot carrying
  // it is our own echo.
  const known = useRef(source);
  const callbacks = useRef({ onParsed, onSave, onError });
  callbacks.current = { onParsed, onSave, onError };
  saveHook = () => callbacks.current.onSave();

  // One editor per script: switching scripts starts afresh, with its own
  // undo history.
  useEffect(() => {
    let sendTimer = 0;
    let parseTimer = 0;
    let parseSeq = 0;
    const parse = (v: EditorView) => {
      clearTimeout(parseTimer);
      parseTimer = window.setTimeout(() => {
        const doc = v.state.doc.toString();
        const seq = ++parseSeq;
        invoke<Parsed>("script_parse", { source: doc })
          .then((parsed) => {
            if (seq !== parseSeq || view.current !== v) return;
            v.dispatch({ effects: setParsed.of({ parsed, doc }) });
            callbacks.current.onParsed(parsed);
          })
          .catch(callbacks.current.onError);
      }, PARSE_DELAY);
    };
    const sendNow = async (v: EditorView) => {
      clearTimeout(sendTimer);
      const doc = v.state.doc.toString();
      if (doc === known.current) return;
      known.current = doc;
      await invoke("script_type", { id: scriptId, source: doc }).catch(callbacks.current.onError);
    };
    const send = (v: EditorView) => {
      clearTimeout(sendTimer);
      sendTimer = window.setTimeout(() => sendNow(v), TYPING_DELAY);
    };
    known.current = source;
    const v = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: source,
        extensions: [
          // Vim's keys must come before the others to win.
          vimSlot.current.of(vimMode ? vim({ status: true }) : []),
          history(),
          search({ top: true }),
          highlightSelectionMatches(),
          keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
          // GitHub's dialect: strikethrough, tables and task lists too.
          markdown({ base: markdownLanguage }),
          syntaxHighlighting(markdownStyle),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ spellcheck: "true", "aria-label": "Script" }),
          placeholder("Write the script. Paragraphs are spoken; _{like this}_ is a cue for the edit; [CHECK: …] is a note to yourself; ## starts a section."),
          parsedField,
          EditorView.updateListener.of((u) => {
            if (u.focusChanged && u.view.hasFocus) focused = u.view;
            if (!u.docChanged) return;
            parse(u.view);
            if (!u.transactions.some((t) => t.annotation(fromProject))) send(u.view);
          }),
        ],
      }),
    });
    view.current = v;
    reveal = (from, to) => {
      const end = Math.min(to, v.state.doc.length);
      v.dispatch({ selection: { anchor: Math.min(from, end), head: end }, effects: EditorView.scrollIntoView(from, { y: "center" }) });
      v.focus();
    };
    const flushThis = () => sendNow(v);
    flush = flushThis;
    parse(v);
    return () => {
      // Whatever was typed in the last moment still goes to the project.
      clearTimeout(parseTimer);
      if (sendTimer) sendNow(v);
      if (flush === flushThis) flush = null;
      if (focused === v) focused = null;
      if (view.current === v) view.current = null;
      reveal = null;
      v.destroy();
    };
    // The source is read once here; later changes arrive below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scriptId]);

  // The project's text changed somewhere else: show it.
  useEffect(() => {
    const v = view.current;
    if (!v || source === known.current) return;
    known.current = source;
    if (source === v.state.doc.toString()) return;
    v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: source }, annotations: fromProject.of(true) });
  }, [source]);

  useEffect(() => {
    view.current?.dispatch({ effects: vimSlot.current.reconfigure(vimMode ? vim({ status: true }) : []) });
  }, [vimMode]);

  return <div className={`script-editor${vimMode ? " vim" : ""}`} ref={host} />;
}
