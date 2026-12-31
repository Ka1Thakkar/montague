// ⌘K: one place to find anything by typing. What to run, a clip, a file, a
// moment, a line of the script or something said; and what isn't there can
// be asked of the agent.

import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Icon, KindIcon, type IconName, type Kind } from "./Icon";
import { usePref } from "./prefs";
import { isDrawn, formatTime, secs, shownAt, sourceOut, FLICKS_PER_SECOND, type Project } from "./project";
import { parseTimecode } from "./Timecode";
import { position } from "./playback";

export type Found = {
  /// The same for the same thing each time.
  id: string;
  group: "Do" | "On the timeline" | "Files" | "Script" | "Said";
  name: string;
  icon: IconName;
  /// The kind of clip or file it is.
  kind?: Kind;
  /// Beside the name: where it is, or what it does.
  note?: string;
  /// Its shortcut.
  keys?: string;
  /// Other words it is found by.
  words?: string;
  run: () => void;
};

/// The most of each group shown while searching.
const MOST: Record<Found["group"], number> = { Do: 6, "On the timeline": 6, Files: 5, Script: 5, Said: 8 };
/// Shown before anything is typed, after what was used last.
const FIRST = ["split", "add_title", "import", "transition-dissolve", "export"];
const RECENT = 4;
const recents = (raw: string | null): string[] => (raw ? raw.split(",") : []);

/// `word` to be found as it is by a pattern.
const plain = (word: string) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/// How well `text` matches every word typed: 0 when one is missing.
function score(typed: string[], name: string, more: string): number {
  const [n, m] = [name.toLowerCase(), more.toLowerCase()];
  let total = 0;
  for (const w of typed) {
    const at = n.indexOf(w);
    // Where a word starts with it, even after another that has it inside.
    const starts = (from: number): boolean => from > 0 && (/[^\p{L}\p{N}]/u.test(n[from - 1]) || starts(n.indexOf(w, from + 1)));
    if (at === 0) total += 6;
    else if (starts(at)) total += 4;
    else if (at > 0 && w.length > 1) total += 2;
    else if (w.length > 1 && new RegExp(`(^|[^\\p{L}\\p{N}])${plain(w)}`, "u").test(m)) total += 1;
    else return 0;
  }
  // Of those as good, the shorter name is nearer to what was typed.
  return total / typed.length + 1 / (1 + n.length);
}

/// `text` with what was typed in it marked.
function Marked({ text, words }: { text: string; words: string[] }) {
  if (!words.length) return text;
  const any = new RegExp(`(${words.map(plain).join("|")})`, "giu");
  // Every other part is a match.
  return text.split(any).map((part, i) => (i % 2 ? <mark key={i}>{part}</mark> : part));
}

type Said = { media: string; start: number; text: string; context: string };

export function Palette({
  found,
  project,
  fps,
  onGo,
  onFile,
  onAsk,
  onClose,
}: {
  /// Everything there is to find, but for what depends on what's typed.
  found: Found[];
  project: Project | null;
  fps: number;
  /// Shows a moment, seconds.
  onGo: (time: number) => void;
  /// Shows a file in the media list.
  onFile: (media: number) => void;
  onAsk: (prompt: string) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  /// Where `phrase` was said.
  const [said, setSaid] = useState<{ phrase: string; places: Said[] }>({ phrase: "", places: [] });
  const [recent, setRecent] = usePref("montague.palette.recent", recents, String);
  const list = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const typed = query.trim();

  // Words said are looked up in the backend, once typing pauses.
  const files = useMemo(() => Object.values(project?.media ?? {}).filter((m) => m.hasAudio), [project]);
  useEffect(() => {
    if (typed.length < 3 || !files.length) return setSaid({ phrase: typed, places: [] });
    let current = true;
    const done = (places: Said[]) => current && setSaid({ phrase: typed, places });
    const clips = (project?.tracks ?? []).flatMap((t) => t.clips).filter((c) => c.sound && !isDrawn(c));
    const media = files.map((m) => ({ path: m.path, used: clips.filter((c) => c.media === m.id).map((c) => [secs(c.sourceIn), secs(sourceOut(c))]) }));
    const timer = setTimeout(() => {
      invoke<Said[]>("transcript_search", { phrase: typed, media, limit: 40 })
        .then((s) => done(s ?? []))
        .catch(() => done([]));
    }, 90);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [typed, files, project]);

  const ask: Found | null = typed
    ? { id: "ask", group: "Do", name: `Ask the agent: “${typed}”`, icon: "chat", keys: "⌘↵", run: () => onAsk(typed) }
    : null;

  const shown = useMemo(() => {
    if (!typed) {
      const pick = (ids: string[]) => ids.flatMap((id) => found.find((f) => f.id === id) ?? []);
      const last = pick(recent);
      return [
        { name: "Recent", items: last },
        { name: "Suggested", items: pick(FIRST.filter((id) => !recent.includes(id))) },
      ];
    }
    const words = typed.toLowerCase().split(/\s+/);
    const groups = new Map<string, { best: number; items: { f: Found; s: number }[] }>();
    const add = (f: Found, s: number) => {
      const g = groups.get(f.group) ?? { best: 0, items: [] };
      g.items.push({ f, s });
      g.best = Math.max(g.best, s);
      groups.set(f.group, g);
    };
    for (const f of found) {
      const s = score(words, f.name, `${f.words ?? ""} ${f.note ?? ""}`);
      if (s) add(f, s);
    }
    const time = parseTimecode(typed, fps, position().time);
    if (time !== null && time >= 0) add({ id: "time", group: "On the timeline", name: `Go to ${formatTime(time, fps)}`, icon: "forward", run: () => onGo(time) }, 9);
    const clips = (project?.tracks ?? []).flatMap((t) => t.clips);
    // Until what is typed now has been looked up, those that still hold.
    const places = said.phrase === typed ? said.places : said.places.filter((s) => s.context.toLowerCase().includes(typed.toLowerCase()));
    const heard = places.flatMap((s, i): Found[] => {
      const file = files.find((m) => m.path === s.media);
      if (!file) return [];
      const m = s.start * FLICKS_PER_SECOND;
      const times = clips.filter((c) => c.media === file.id && c.sound && m >= c.sourceIn && m < sourceOut(c)).map((c) => secs(shownAt(c, m)));
      const what = { group: "Said" as const, name: s.context, icon: "subtitles" as const, kind: "caption" as const };
      return times.length
        ? times.map((t, j) => ({ ...what, id: `said-${i}-${j}`, note: formatTime(t, fps), run: () => onGo(t) }))
        : [{ ...what, id: `said-${i}`, note: "Not on the timeline", run: () => onFile(file.id) }];
    });
    // What is in the cut comes before what isn't.
    for (const f of heard) add(f, f.note === "Not on the timeline" ? 0.5 : 1);
    return [...groups]
      .sort(([, a], [, b]) => b.best - a.best)
      .map(([name, { items }]) => ({ name, items: items.sort((a, b) => b.s - a.s).slice(0, MOST[name as Found["group"]]).map(({ f }) => f) }));
  }, [typed, found, recent, said, files, project, fps, onGo, onFile]);

  const all = [...shown.flatMap((g) => g.items), ...(ask ? [ask] : [])];
  const chosen = Math.min(at, all.length - 1);
  const run = (f: Found | undefined) => {
    if (!f) return;
    // Only what is there the next time too.
    if (f.group === "Do" && f.id !== "ask") setRecent([f.id, ...recent.filter((id) => id !== f.id)].slice(0, RECENT));
    onClose();
    f.run();
  };
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [chosen, shown]);
  // Back to where the keys went before, once it closes.
  useEffect(() => {
    const before = document.activeElement;
    field.current?.focus();
    return () => {
      if (before instanceof HTMLElement && before.isConnected && (!document.activeElement || document.activeElement === document.body)) before.focus();
    };
  }, []);

  const words = typed.split(/\s+/).filter(Boolean);
  let n = 0;
  const row = (f: Found) => {
    const i = n++;
    return (
      <div key={f.id} id={`found-${i}`} role="option" aria-selected={i === chosen} className="found" onPointerMove={() => i !== chosen && setAt(i)} onClick={() => run(f)}>
        {f.kind ? <KindIcon kind={f.kind} icon={f.icon} /> : <Icon name={f.icon} />}
        <span>{f.id === "ask" ? f.name : <Marked text={f.name} words={words} />}</span>
        {f.note && <small>{f.note}</small>}
        {f.keys && <kbd>{f.keys}</kbd>}
      </div>
    );
  };
  return (
    <div className="scrim clear" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="Ask or find">
        <label className="palette-field">
          <Icon name="search" />
          <input
            ref={field}
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls="found"
            aria-activedescendant={all.length ? `found-${chosen}` : undefined}
            aria-label="Ask or find"
            placeholder="Find a command, clip, time or words said, or ask the agent"
            spellCheck={false}
            value={query}
            onChange={(e) => {
              setQuery(e.currentTarget.value);
              setAt(0);
            }}
            onBlur={(e) => e.currentTarget.focus()}
            onKeyDown={(e) => {
              // Choosing a word in an input method is not choosing here.
              // (WebKit says so of the key that ends it only by this code.)
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
              if (by && all.length) setAt((chosen + by + all.length) % all.length);
              else if (e.key === "Enter") run((e.metaKey || e.ctrlKey) && ask ? ask : all[chosen]);
              else if (e.key === "Escape") onClose();
              else return;
              e.preventDefault();
              e.stopPropagation();
            }}
          />
        </label>
        <div className="palette-list" id="found" role="listbox" aria-label="Found" ref={list} onPointerDown={(e) => e.preventDefault()}>
          {shown.map(
            (g) =>
              g.items.length > 0 && (
                <div key={g.name} role="group" aria-label={g.name}>
                  <h3>{g.name}</h3>
                  {g.items.map(row)}
                </div>
              ),
          )}
          {ask && <div className="palette-ask">{row(ask)}</div>}
        </div>
      </div>
    </div>
  );
}
