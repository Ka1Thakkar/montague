// The agent CLIs signed in on this computer: each account a connection,
// with the model and effort it runs at. Kept by the backend; every window
// hears `agent://connections` when they change.

import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Cli = "claude" | "codex" | "antigravity";

export type Connection = {
  id: string;
  cli: Cli;
  label: string;
  folder: string | null;
  model: string;
  effort: string | null;
  models: [string, string][];
};

export type Listed = Connection & {
  cliName: string;
  defaultFolder: string;
  installed: boolean;
  allModels: [string, string][];
  efforts: string[];
};

export type Listing = { connections: Listed[]; selected: string | null; installed: Cli[] };

export const CLIS: { cli: Cli; name: string; program: string; folder: string }[] = [
  { cli: "claude", name: "Claude Code", program: "claude", folder: "~/.claude" },
  { cli: "codex", name: "Codex", program: "codex", folder: "~/.codex" },
  { cli: "antigravity", name: "Antigravity", program: "agy", folder: "~/.gemini" },
];

export const DEFAULT_MODEL = "default";

/** How a connection reads in a list: its name, and its CLI when the name doesn't already say it. */
export function connectionName(c: Pick<Listed, "label" | "cliName">): string {
  return c.label === c.cliName ? c.cliName : `${c.label} · ${c.cliName}`;
}

/** A model's name, from the connection's catalog, or its id. */
export function modelName(c: Pick<Listed, "allModels">, model: string): string {
  return c.allModels.find(([id]) => id === model)?.[1] ?? model;
}

export function effortName(effort: string): string {
  return effort.charAt(0).toUpperCase() + effort.slice(1);
}

export function useAgentConnections(onError?: (e: string) => void): [Listing | null, () => void] {
  const [listing, setListing] = useState<Listing | null>(null);
  const load = () => {
    invoke<Listing>("agent_connections")
      .then(setListing)
      .catch((e) => onError?.(String(e)));
  };
  useEffect(() => {
    load();
    const off = listen("agent://connections", load);
    return () => {
      off.then((f) => f());
    };
    // Loads once and on changes; the error callback may change identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return [listing, load];
}
