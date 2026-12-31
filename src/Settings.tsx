// Settings: how Montague looks, how the script editor and the preview
// behave, speech models, and connecting agents from other apps. Opened
// from the header or with ⌘, (Ctrl+, elsewhere).

import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { accentNow, ACCENTS, THEMES, loadAccent, loadTheme, saveAccent, saveTheme, type Mode, type Theme } from "./theme";
import { useDials, useToolNames, usePaceFromTakes, useProxiesPref, useScriptView, useVim, useWpm } from "./prefs";
import { SpeechSettings, type Speech } from "./Speech";
import { WpmInput } from "./ScriptPage";
import { CliMark } from "./CliMark";
import { CLIS, DEFAULT_MODEL, connectionName, useAgentConnections, type Cli, type Connection as Account } from "./agentConnections";

export const SECTIONS = ["Appearance", "Script editor", "Playback", "Speech", "Agents"] as const;
export type Section = (typeof SECTIONS)[number];

export function Settings({
  section,
  onSection,
  onClose,
  speech,
  proxyFailures,
}: {
  section: Section;
  onSection: (s: Section) => void;
  onClose: () => void;
  speech: Speech;
  proxyFailures: string[];
}) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Take focus from the page, so its keys don't fire underneath.
    box.current?.focus();
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
    // Focus only on opening; Escape always closes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className="scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Settings" ref={box} tabIndex={-1}>
        <nav aria-label="Settings sections">
          {SECTIONS.map((s) => (
            <button key={s} aria-current={s === section} onClick={() => onSection(s)}>
              {s}
            </button>
          ))}
        </nav>
        <section key={section}>
          {section === "Appearance" && <Appearance />}
          {section === "Script editor" && <ScriptEditorSettings />}
          {section === "Playback" && <Playback failures={proxyFailures} />}
          {section === "Speech" && <SpeechSettings speech={speech} />}
          {section === "Agents" && <Agents />}
        </section>
      </div>
    </div>
  );
}

const prefersLight = () => matchMedia("(prefers-color-scheme: light)").matches;

function Appearance() {
  const [{ id, mode }, setChoice] = useState(loadTheme);
  const [accent, setAccent] = useState(loadAccent);
  const choose = (next: { id: string; mode: Mode }) => {
    setChoice(next);
    saveTheme(next.id, next.mode);
  };
  const pickAccent = (next: string | null) => {
    setAccent(next);
    saveAccent(next);
  };
  const [dials, setDials] = useDials();
  const [names, setNames] = useToolNames();
  const light = mode === "light" || (mode === "system" && prefersLight());
  return (
    <>
      <h2>Appearance</h2>
      <p className="dim">Themes change the app around the picture. The picture and the viewer's surround stay neutral in every theme.</p>
      <h3>Mode</h3>
      <div className="seg cut" role="radiogroup" aria-label="Mode">
        {(["dark", "light", "system"] as const).map((m) => (
          <button key={m} role="radio" aria-checked={mode === m} onClick={() => choose({ id, mode: m })}>
            {m === "dark" ? "Dark" : m === "light" ? "Light" : "System"}
          </button>
        ))}
      </div>
      <p className="help">Dark is the default: you judge the picture better with a dim interface around it.</p>
      <h3>Theme</h3>
      <div className="themes" role="radiogroup" aria-label="Themes">
        {THEMES.map((t) => (
          <ThemeCard key={t.id} theme={t} light={light} chosen={t.id === id} onPick={() => choose({ id: t.id, mode })} />
        ))}
      </div>
      <h3>Accent</h3>
      <div className="accents" role="radiogroup" aria-label="Accent colour">
        <button className="accent-pick theme" role="radio" aria-checked={accent === null} onClick={() => pickAccent(null)}>
          Theme's own
        </button>
        {ACCENTS.map((a) => (
          <button
            key={a.color}
            className="accent-pick"
            role="radio"
            aria-checked={accent === a.color}
            aria-label={a.name}
            title={a.name}
            style={{ background: accentNow(a.color) }}
            onClick={() => pickAccent(a.color)}
          />
        ))}
        <label className={`accent-pick custom${accent && !ACCENTS.some((a) => a.color === accent) ? " chosen" : ""}`} title="Any colour">
          <input type="color" value={accent ?? "#e8a33d"} onChange={(e) => pickAccent(e.currentTarget.value.toLowerCase())} />
          Any colour
        </label>
      </div>
      <p className="help">Where a colour would be hard to read on a theme, it's made a little lighter or darker there.</p>
      <h3>Controls</h3>
      <div className="setrow">
        <span>
          Colour and background with
          <div className="help">Dials take less room. Sliders are easier to compare at a glance.</div>
        </span>
        <div className="seg cut" role="radiogroup" aria-label="Colour and background with">
          {([true, false] as const).map((d) => (
            <button key={String(d)} role="radio" aria-checked={dials === d} onClick={() => setDials(d)}>
              {d ? "Dials" : "Sliders"}
            </button>
          ))}
        </div>
      </div>
      <div className="setrow">
        <span>
          Names beside the tools
          <div className="help">Over the timeline. Without them, a name shows when you point at a tool.</div>
        </span>
        <Switch on={names} onChange={setNames} label="Names beside the tools" />
      </div>
    </>
  );
}

/// A small picture of the app in a theme's colours.
function ThemeCard({ theme, light, chosen, onPick }: { theme: Theme; light: boolean; chosen: boolean; onPick: () => void }) {
  const v = light ? theme.light : theme.dark;
  return (
    <button className="tcard" role="radio" aria-checked={chosen} onClick={onPick}>
      <div className="tprev" style={{ background: v.panel }}>
        <div className="l" style={{ borderColor: v.line }} />
        <div className="r">
          <div className="v" style={{ background: v.surround }}>
            <i />
          </div>
          <div className="t" style={{ background: v.sunken }}>
            <b style={{ background: v.video, width: "70%" }} />
            <b style={{ background: v.audio, width: "55%" }} />
            <span className="ph" style={{ background: v.playhead }} />
          </div>
        </div>
      </div>
      <div className="tname" style={{ background: v.panel, color: v.text }}>
        {theme.name}
        <span className="sw">
          {[v.accent, v.add, v.remove, v.cue].map((c, i) => (
            <i key={i} style={{ background: c }} />
          ))}
        </span>
      </div>
    </button>
  );
}

function Switch({ on, onChange, label }: { on: boolean; onChange: (on: boolean) => void; label: string }) {
  return <button className="switch" role="switch" aria-checked={on} aria-label={label} onClick={() => onChange(!on)} />;
}

function ScriptEditorSettings() {
  const [vim, setVim] = useVim();
  const [wpm, setWpm] = useWpm();
  const [view, setView] = useScriptView();
  const [fromTakes, setFromTakes] = usePaceFromTakes();
  return (
    <>
      <h2>Script editor</h2>
      <div className="setrow">
        <span>
          Vim motions
          <div className="help">Normal, insert and visual modes, operators, counts, registers and :w to save.</div>
        </span>
        <Switch on={vim} onChange={setVim} label="Vim motions" />
      </div>
      <div className="setrow">
        <span>
          Use my pace from takes
          <div className="help">
            Once enough of a script is recorded and transcribed, its outline lengths use how fast you speak in its takes.
          </div>
        </span>
        <Switch on={fromTakes} onChange={setFromTakes} label="Use my pace from takes" />
      </div>
      <div className="setrow">
        <span>
          Speaking speed
          <div className="help">Words a minute, for outline lengths before a script is recorded.</div>
        </span>
        <span className="wpm">
          <WpmInput wpm={wpm} onChange={setWpm} /> <span className="faint">wpm</span>
        </span>
      </div>
      <div className="setrow">
        <span>Open scripts in</span>
        <div className="seg cut" role="radiogroup" aria-label="Open scripts in">
          {(["read", "markdown"] as const).map((v) => (
            <button key={v} role="radio" aria-checked={view === v} onClick={() => setView(v)}>
              {v === "read" ? "Read" : "Markdown"}
            </button>
          ))}
        </div>
      </div>
    </>
  );
}

function Playback({ failures }: { failures: string[] }) {
  const [proxies, setProxies] = useProxiesPref();
  return (
    <>
      <h2>Playback</h2>
      <div className="setrow">
        <span>
          Preview from proxies
          <div className="help">
            Small copies of the footage, made in the background, so the preview plays smoothly. Export always uses the
            originals.
          </div>
        </span>
        <Switch on={proxies} onChange={setProxies} label="Preview from proxies" />
      </div>
      {failures.length > 0 && (
        <div className="warnbox">
          <b>Some proxies couldn't be made.</b> These play from the originals:
          <ul>
            {failures.map((f) => (
              <li key={f}>{f}</li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}

type Connection = { url: string | null; token: string };

function Agents() {
  const [connection, setConnection] = useState<Connection | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    invoke<Connection>("agent_connection")
      .then(setConnection)
      .catch((e) => setFailed(String(e)));
  }, []);
  const url = connection?.url ?? "(the server hasn't started)";
  const claude = connection && `claude mcp add --transport http montague ${url} --header "Authorization: Bearer ${connection.token}"`;
  const json =
    connection &&
    JSON.stringify(
      { mcpServers: { montague: { type: "http", url, headers: { Authorization: `Bearer ${connection.token}` } } } },
      null,
      2,
    );
  return (
    <>
      <h2>Agents</h2>
      <p className="dim">
        The agent panel runs the agent apps already installed and signed in on this computer. Montague has no AI of its own.
      </p>
      <Accounts />
      <h3>Connect another app</h3>
      <p className="dim">
        Agent apps that speak MCP can edit in Montague while it's open. Their changes arrive as proposals in the agent panel,
        like the built-in agent's. Montague can't turn off their own shell and file tools.
      </p>
      {failed && <div className="warnbox">Couldn't read the connection: {failed}</div>}
      {claude && json && (
        <>
          <Copyable label="Claude Code" text={claude} />
          <Copyable label="Other apps (MCP config)" text={json} />
          <p className="help">Keep the token private: anything with it can propose edits.</p>
        </>
      )}
    </>
  );
}

/// The accounts the agent panel can answer with: one for each installed CLI,
/// and more for other subscriptions, each signed in under its own folder.
function Accounts() {
  const [failed, setFailed] = useState<string | null>(null);
  const [listing] = useAgentConnections(setFailed);
  const [adding, setAdding] = useState<Cli | null>(null);
  const [label, setLabel] = useState("");
  const [folder, setFolder] = useState("");
  const save = (c: Omit<Account, "models">) =>
    invoke("agent_connection_save", { connection: { ...c, models: [] } }).catch((e) => setFailed(String(e)));
  const remove = (id: string) => invoke("agent_connection_remove", { id }).catch((e) => setFailed(String(e)));
  const cli = CLIS.find((c) => c.cli === adding);
  return (
    <>
      <h3>Accounts</h3>
      {failed && <div className="warnbox">{failed}</div>}
      <ul className="accounts">
        {listing?.connections.map((c) => (
          <li key={c.id}>
            <CliMark cli={c.cli} />
            <span className="account-name">
              <input
                type="text"
                aria-label={`Name of ${connectionName(c)}`}
                defaultValue={c.label}
                onBlur={(e) => e.currentTarget.value.trim() !== c.label && save({ ...c, label: e.currentTarget.value })}
                onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
              />
              <span className="meta mono">{c.folder ?? c.defaultFolder}</span>
            </span>
            {listing.selected === c.id && <span className="tag">Answering</span>}
            {!c.installed && (
              <span className="tag warn" title={`Install ${c.cliName} to use this account`}>
                Not installed
              </span>
            )}
            <button className="ghost" onClick={() => remove(c.id)} aria-label={`Remove ${connectionName(c)}`}>
              Remove
            </button>
          </li>
        ))}
        {listing && listing.connections.length === 0 && (
          <li className="meta">None of Claude Code, Codex or Antigravity is installed.</li>
        )}
      </ul>
      {adding && cli ? (
        <form
          className="account-add"
          onSubmit={(e) => {
            e.preventDefault();
            save({ id: "", cli: cli.cli, label: label || cli.name, folder: folder.trim() || null, model: DEFAULT_MODEL, effort: null }).then(() => {
              setAdding(null);
              setLabel("");
              setFolder("");
            });
          }}
        >
          <label>
            Name
            <input type="text" autoFocus value={label} placeholder={`Work, Personal…`} onChange={(e) => setLabel(e.currentTarget.value)} />
          </label>
          <label>
            Account folder
            <input type="text" className="mono" value={folder} placeholder={cli.folder} onChange={(e) => setFolder(e.currentTarget.value)} />
          </label>
          <p className="help">
            Where {cli.name} keeps this account. Sign in there first: {signIn(cli.cli)}
          </p>
          <div className="account-add-actions">
            <button type="button" onClick={() => setAdding(null)}>
              Cancel
            </button>
            <button className="primary" type="submit">
              Add {cli.name} account
            </button>
          </div>
        </form>
      ) : (
        <div className="account-new">
          {CLIS.map((c) => (
            <button key={c.cli} onClick={() => setAdding(c.cli)}>
              <CliMark cli={c.cli} /> Add {c.name}
            </button>
          ))}
        </div>
      )}
      <p className="help">The model and effort are chosen beside the agent panel's Send button.</p>
    </>
  );
}

function signIn(cli: Cli) {
  const command = {
    claude: "CLAUDE_CONFIG_DIR=<folder> claude",
    codex: "CODEX_HOME=<folder> codex login",
    antigravity: "agy --gemini-dir <folder>",
  }[cli];
  return <code className="mono">{command}</code>;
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
