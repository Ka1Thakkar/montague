import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AgentPanel } from "./AgentPanel";
import type { Snapshot } from "./project";

/// The agent panel in a window of its own, for another screen. It follows
/// the project as the main window does; closing it puts the panel back.
export function AgentWindow() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fail = useCallback((e: unknown) => setError(String(e)), []);
  const apply = useCallback((next: Snapshot) => setSnapshot((current) => (current && next.seq < current.seq ? current : next)), []);

  useEffect(() => {
    const changes = listen<Snapshot>("project://changed", (e) => apply(e.payload));
    changes
      .then(() => invoke<Snapshot>("project_snapshot"))
      .then(apply)
      .catch(fail);
    return () => {
      changes.then((f) => f());
    };
  }, [apply, fail]);

  return (
    <div className="agent-window">
      {error && (
        <div className="error" onClick={() => setError(null)}>
          {error}
        </div>
      )}
      <AgentPanel project={snapshot?.project ?? null} changesets={snapshot?.changesets ?? []} session={snapshot?.session ?? null} shown onError={fail} />
    </div>
  );
}
