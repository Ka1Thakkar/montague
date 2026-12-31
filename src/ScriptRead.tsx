// The script as it reads: its Markdown rendered, cues as chips and
// notes set apart. Rendered from the same parse as the editor (lezer's
// Markdown with GitHub's additions) and the cues and notes the Rust parser
// found, so all three agree on what the script says.

import type { ReactNode } from "react";
import { GFM, parser as baseParser } from "@lezer/markdown";
import { Icon, KindIcon, type IconName, type Kind } from "./Icon";
import type { Parsed } from "./project";

const parser = baseParser.configure(GFM);
type SyntaxNode = ReturnType<typeof parser.parse>["topNode"];

/// Cues and notes are swapped out before parsing, so Markdown can't read
/// `_{…}_` as emphasis or `[CHECK: …]` as a link. Each becomes one marker
/// character from the private-use area followed by fillers, keeping every
/// offset where it was in the source.
const CUE = 0xe000;
const NOTE = 0xe800;
const FILL = "";
const MARKER = /[-]/;

/// Hidden marks that make the syntax rather than say anything.
const MARKS = new Set([
  "HeaderMark",
  "EmphasisMark",
  "CodeMark",
  "LinkMark",
  "QuoteMark",
  "ListMark",
  "StrikethroughMark",
  "URL",
  "LinkTitle",
  "LinkLabel",
  "CodeInfo",
]);

type Props = {
  source: string;
  parsed: Parsed;
  /// When each section starts, as it's said.
  starts: string[];
  /// What each cue asks for.
  kinds: [Kind, IconName][];
  onPick: (from: number, to: number) => void;
};

export function ScriptRead({ source, parsed, starts, kinds, onPick }: Props) {
  const chars = [...source.split("")];
  const swap = (from: number, to: number, code: number) => {
    if (from >= to || to > chars.length) return;
    chars[from] = String.fromCharCode(code);
    for (let i = from + 1; i < to; i++) chars[i] = chars[i] === "\n" ? "\n" : FILL;
  };
  parsed.cues.forEach((c, i) => swap(c.span.from, c.span.to, CUE + i));
  parsed.notes.forEach((n, i) => swap(n.span.from, n.span.to, NOTE + i));
  const text = chars.join("");
  const tree = parser.parse(text);

  /// Text between the marks, with markers turned into chips.
  const plain = (from: number, to: number): ReactNode[] => {
    const out: ReactNode[] = [];
    let run = "";
    for (let i = from; i < to; i++) {
      const ch = text[i];
      if (ch === FILL) continue;
      if (MARKER.test(ch)) {
        if (run) out.push(run.replace(/\n/g, " "));
        run = "";
        const code = ch.charCodeAt(0);
        if (code >= NOTE) {
          const note = parsed.notes[code - NOTE];
          if (note) {
            out.push(
              <span key={`n${i}`} className="read-note" data-from={note.span.from} onClick={() => onPick(note.span.from, note.span.to)}>
                <Icon name="pencil" />
                {note.text}
              </span>,
            );
          }
        } else {
          const cue = parsed.cues[code - CUE];
          if (cue) {
            out.push(
              <button key={`c${i}`} className="read-cue" data-from={cue.span.from} onClick={() => onPick(cue.span.from, cue.span.to)} title={`Cue ${cue.number}: show it in the Markdown`}>
                <KindIcon kind={kinds[code - CUE][0]} icon={kinds[code - CUE][1]} />
                {cue.text}
              </button>,
            );
          }
        }
        continue;
      }
      run += ch;
    }
    if (run) out.push(run.replace(/\n/g, " "));
    return out;
  };

  /// A node's content: its children rendered, the gaps between them as text.
  const inline = (node: SyntaxNode): ReactNode[] => {
    const out: ReactNode[] = [];
    let at = node.from;
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.from > at) out.push(...plain(at, child.from));
      out.push(...render(child));
      at = child.to;
    }
    if (node.to > at) out.push(...plain(at, node.to));
    return out;
  };

  const render = (node: SyntaxNode): ReactNode[] => {
    const name = node.name;
    const key = `${name}-${node.from}`;
    if (MARKS.has(name)) return [];
    switch (name) {
      case "Emphasis":
        return [<em key={key}>{inline(node)}</em>];
      case "StrongEmphasis":
        return [<strong key={key}>{inline(node)}</strong>];
      case "Strikethrough":
        return [<s key={key}>{inline(node)}</s>];
      case "InlineCode":
        return [<code key={key}>{inline(node)}</code>];
      case "Link": {
        const url = node.getChild("URL");
        return [
          <span key={key} className="read-link" title={url ? text.slice(url.from, url.to) : undefined}>
            {inline(node)}
          </span>,
        ];
      }
      case "HardBreak":
        return [<br key={key} />];
      case "Escape":
        return [text.slice(node.from + 1, node.to)];
      default:
        return inline(node);
    }
  };

  const blocks = (parent: SyntaxNode): ReactNode[] => {
    const out: ReactNode[] = [];
    for (let node = parent.firstChild; node; node = node.nextSibling) {
      const key = `${node.name}-${node.from}`;
      const at = { "data-from": node.from };
      const heading = /^(?:ATX|Setext)Heading(\d)$/.exec(node.name);
      if (heading) {
        const level = Number(heading[1]);
        const { from, to } = node;
        const section = parsed.sections.findIndex(({ heading }) => heading && heading.span.from >= from && heading.span.from <= to);
        const content = (
          <>
            {inline(node)}
            {section >= 0 && <small>{starts[section]}</small>}
          </>
        );
        out.push(level === 1 ? <h1 key={key} {...at}>{content}</h1> : level === 2 ? <h2 key={key} {...at}>{content}</h2> : <h3 key={key} {...at}>{content}</h3>);
        continue;
      }
      switch (node.name) {
        case "Paragraph":
          out.push(<p key={key} {...at}>{inline(node)}</p>);
          break;
        case "Blockquote":
          out.push(<blockquote key={key} {...at}>{blocks(node)}</blockquote>);
          break;
        case "BulletList":
          out.push(<ul key={key} {...at}>{blocks(node)}</ul>);
          break;
        case "OrderedList":
          out.push(<ol key={key} {...at}>{blocks(node)}</ol>);
          break;
        case "ListItem":
          out.push(<li key={key} {...at}>{blocks(node)}</li>);
          break;
        case "Task": {
          const marker = node.getChild("TaskMarker");
          const done = marker ? /x/i.test(text.slice(marker.from, marker.to)) : false;
          out.push(
            <p key={key} {...at} className="read-task">
              <input type="checkbox" checked={done} readOnly tabIndex={-1} /> {marker ? plain(marker.to, node.to) : inline(node)}
            </p>,
          );
          break;
        }
        case "HorizontalRule":
          out.push(<hr key={key} {...at} />);
          break;
        case "FencedCode":
        case "CodeBlock": {
          const code = node.getChildren("CodeText").map((c) => text.slice(c.from, c.to)).join("\n");
          out.push(<pre key={key} {...at}>{code || text.slice(node.from, node.to)}</pre>);
          break;
        }
        case "Table":
          out.push(<pre key={key} {...at}>{text.slice(node.from, node.to).replace(new RegExp(FILL, "g"), "")}</pre>);
          break;
        default:
          if (node.firstChild) out.push(...blocks(node));
      }
    }
    return out;
  };

  return <article className="read">{blocks(tree.topNode)}</article>;
}

/// Scrolls a Read view to the block that holds `from`, and marks it a moment.
export function revealInRead(container: HTMLElement | null, from: number) {
  if (!container) return;
  let best: HTMLElement | null = null;
  for (const el of container.querySelectorAll<HTMLElement>("[data-from]")) {
    if (Number(el.dataset.from) <= from) best = el;
    else break;
  }
  if (!best) return;
  best.scrollIntoView({ block: "center", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  best.classList.remove("flash");
  void best.offsetWidth;
  best.classList.add("flash");
}
