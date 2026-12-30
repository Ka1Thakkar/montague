// The menu that arranges the panels: a picture of each layout, and of each
// place one panel could go.

import { useRef, type ReactNode } from "react";
import { Icon, type IconName } from "./Icon";
import { useDismiss } from "./Menu";
import { alike, arranged, canHide, LAYOUTS, leaves, PANEL_NAMES, places, showing, useSavedLayouts, without, type Arrangement, type PanelId } from "./layouts";

export const PANEL_ICONS: Record<PanelId, IconName> = { media: "bin", viewer: "play", inspector: "inspect", agent: "chat", timeline: "tracks" };
/// The page the pictures are of, and how much smaller they are.
const PAGE = { width: 1440, height: 860 };
const SCALE = 112 / PAGE.width;

function Picture({ of: { tree, hidden }, lit = [] }: { of: Arrangement; lit?: PanelId[] }) {
  const { panes } = arranged(tree, hidden, { x: 0, y: 0, ...PAGE });
  return (
    <span className="lay-picture" style={{ width: PAGE.width * SCALE, height: PAGE.height * SCALE }} aria-hidden>
      {panes.map(({ tabs, box }) => (
        <i key={tabs.join()} className={tabs.some((id) => (lit as string[]).includes(id)) ? "lit" : undefined} style={{ left: box.x * SCALE + 1, top: box.y * SCALE + 1, width: box.width * SCALE - 2, height: box.height * SCALE - 2 }}>
          {tabs.map((id) => (
            <Icon key={id} name={PANEL_ICONS[id as PanelId]} />
          ))}
        </i>
      ))}
    </span>
  );
}

const Choice = ({ name, on, onClick, children }: { name: string; on: boolean; onClick: () => void; children: ReactNode }) => (
  <button className="lay" aria-pressed={on} onClick={onClick}>
    {children}
    <span>{name}</span>
  </button>
);

export function LayoutMenu({
  now,
  picked,
  onPick,
  onArrange,
}: {
  now: Arrangement;
  /// The panels to move, and null while the menu is closed.
  picked: PanelId[] | null;
  onPick: (ids: PanelId[] | null) => void;
  onArrange: (to: Arrangement) => void;
}) {
  const root = useRef<HTMLDivElement>(null);
  const { saved, add, remove } = useSavedLayouts();
  useDismiss(root, picked !== null, () => onPick(null));
  // Those that share a place can be moved as one.
  const groups = leaves(now.tree).map((l) => showing(l, now.hidden).tabs as PanelId[]).filter((tabs) => tabs.length > 1);
  const same = (a: PanelId[], b: PanelId[]) => [...a].sort().join() === [...b].sort().join();
  const ids = picked && (picked.length === 1 || groups.some((g) => same(g, picked)) ? picked : picked.slice(0, 1));
  const known = [...LAYOUTS, ...saved].some((l) => alike(l, now));
  const singles: PanelId[][] = [["media"], ["viewer"], ["inspector"], ["agent"], ["timeline"]];
  return (
    <div className="menu-anchor" ref={root}>
      <button className="ghost icon" onClick={() => onPick(picked ? null : ["inspector"])} aria-haspopup="dialog" aria-expanded={picked !== null} aria-label="Layout" title="Switch the layout, or move a panel">
        <Icon name="layout" />
      </button>
      {ids && (
        <div className="menu right below lay-menu" role="dialog" aria-label="Layout">
          <h4>Switch layout</h4>
          <div className="lays">
            {LAYOUTS.map((l) => (
              <Choice key={l.id} name={l.name} on={alike(l, now)} onClick={() => onArrange({ tree: l.tree, hidden: l.hidden })}>
                <Picture of={l} />
              </Choice>
            ))}
            {saved.map((l) => (
              <div key={l.name} className="lay-own">
                <Choice name={l.name} on={alike(l, now)} onClick={() => onArrange({ tree: l.tree, hidden: l.hidden })}>
                  <Picture of={l} />
                </Choice>
                <button className="ghost icon" onClick={() => remove(l.name)} aria-label={`Delete the layout ${l.name}`} title="Delete this layout">
                  <Icon name="close" />
                </button>
              </div>
            ))}
            {!known && (
              <Choice name="Save this one" on={false} onClick={() => add(now)}>
                <span className="lay-picture none">
                  <Icon name="plus" />
                </span>
              </Choice>
            )}
          </div>
          <h4>Move a panel</h4>
          <div className="lay-panels">
            {[...singles, ...groups].map((g) => (
              <button key={g.join()} aria-pressed={same(g, ids)} onClick={() => onPick(g)}>
                {g.map((id) => (
                  <Icon key={id} name={PANEL_ICONS[id]} />
                ))}
                {g.length === 1 ? PANEL_NAMES[g[0]] : g.length === 2 ? "Both" : "All three"}
              </button>
            ))}
          </div>
          <div className="lays">
            {places(now, ids).map((p) => (
              <Choice key={p.name} name={p.name} on={p.now} onClick={() => !p.now && onArrange(p.to)}>
                <Picture of={p.to} lit={ids} />
              </Choice>
            ))}
            {canHide(ids) && (
              <Choice name="Hidden" on={ids.every((id) => now.hidden.includes(id))} onClick={() => onArrange(without(now, ids))}>
                <span className="lay-picture none">
                  <Icon name="close" />
                </span>
              </Choice>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
