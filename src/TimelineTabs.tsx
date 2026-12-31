// Which timeline is open: the full video's or a short's. A tab each, with how
// long it is, and a short's can be renamed or deleted. Shorts an agent has
// proposed come after them, to look at before they are kept.

import { useEffect, useRef, useState } from "react";
import { Icon, Lozenge } from "./Icon";
import { clock, duration, timelines, type Changeset, type Project } from "./project";

/// The room the menu takes, px, to keep it inside the window.
const MENU = { width: 220, height: 66 };

export function TimelineTabs({
  project,
  solo,
  marked,
  proposed,
  shown,
  onProposed,
  onFind,
  onOpen,
  onNew,
  onThumbnail,
  onRename,
  onRemove,
}: {
  project: Project;
  /// In a window of its own, where this is its title bar.
  solo: boolean;
  /// A part of the full video is marked, and open: a new short is made of it.
  marked: boolean;
  /// Changesets that would make a short, and the one shown, by id.
  proposed: Changeset[];
  shown: number | null;
  onProposed: (changeset: number) => void;
  /// Has the agent look for shorts; absent with nothing to find any in.
  onFind?: () => void;
  /// Null is the full video's.
  onOpen: (short: number | null) => void;
  onNew: () => void;
  /// Makes a thumbnail of the frame at the playhead; absent on one.
  onThumbnail?: () => void;
  onRename: (short: number, name: string) => void;
  onRemove: (short: number) => void;
}) {
  const all = timelines(project);
  const list = useRef<HTMLDivElement>(null);
  /// The short whose name is being changed, and what has been typed.
  const [renaming, setRenaming] = useState<{ id: number; name: string } | null>(null);
  /// The change was given up with Escape.
  const gaveUp = useRef(false);
  /// The short the menu is for, and where it was asked for.
  const [menu, setMenu] = useState<{ id: number; name: string; x: number; y: number } | null>(null);
  const panel = useRef<HTMLDivElement>(null);

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [project.on, project.shorts.length, shown]);

  useEffect(() => {
    if (!menu) return;
    panel.current?.querySelector("button")?.focus();
    const away = (e: PointerEvent) => !panel.current?.contains(e.target as Node) && setMenu(null);
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setMenu(null);
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [menu]);

  const rename = (id: number, name: string) => {
    gaveUp.current = false;
    setRenaming({ id, name });
  };
  const renamed = () => {
    const name = renaming?.name.trim();
    if (renaming && name && name !== project.shorts.find((s) => s.id === renaming.id)?.name) onRename(renaming.id, name);
    setRenaming(null);
  };

  const keys = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    const tabs = [...(list.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]') ?? [])];
    const at = tabs.indexOf(e.currentTarget);
    const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (to === undefined || e.metaKey || e.ctrlKey || e.altKey) return;
    // Not the playhead's keys while on a tab.
    e.preventDefault();
    e.stopPropagation();
    const next = tabs[(to + tabs.length) % tabs.length];
    next.focus();
    next.click();
  };

  return (
    <div className="tl-tabs" data-tauri-drag-region={solo || undefined}>
      <div className="cut" role="tablist" aria-label="Timelines" ref={list}>
        {all.map(({ id, name, thumbnail, tracks, open }) =>
          id !== null && renaming?.id === id ? (
            <input
              key={id}
              type="text"
              autoFocus
              aria-label="Name"
              value={renaming.name}
              onFocus={(e) => e.currentTarget.select()}
              onChange={(e) => setRenaming({ id, name: e.currentTarget.value })}
              onBlur={() => !gaveUp.current && renamed()}
              onKeyDown={(e) => {
                // Leaving the field is what renames, so it happens once.
                if (e.key === "Enter") e.currentTarget.blur();
                else if (e.key === "Escape") {
                  e.stopPropagation();
                  gaveUp.current = true;
                  setRenaming(null);
                }
              }}
            />
          ) : (
            <button
              key={String(id)}
              role="tab"
              aria-selected={open && shown === null}
              tabIndex={open && shown === null ? 0 : -1}
              title={id === null ? name : `${name}\nDouble-click to rename`}
              onClick={() => onOpen(id)}
              onKeyDown={keys}
              onDoubleClick={() => id !== null && rename(id, name)}
              onContextMenu={(e) => {
                e.preventDefault();
                if (id === null) return;
                // From the keyboard there is no pointer to open it at.
                const box = e.currentTarget.getBoundingClientRect();
                setMenu({ id, name, x: e.clientX || box.left, y: e.clientY || box.bottom });
              }}
            >
              <Icon name={id === null ? "media" : thumbnail ? "thumb" : "short"} />
              <span>{name}</span>
              {!thumbnail && <small>{clock(duration({ tracks }))}</small>}
            </button>
          ),
        )}
        {proposed.map(({ id, makes }) => (
          <button
            key={`proposed-${id}`}
            className="proposed-short"
            role="tab"
            aria-selected={shown === id}
            tabIndex={shown === id ? 0 : -1}
            title={`${makes!.name}\nProposed by the agent, not kept yet`}
            onClick={() => onProposed(id)}
            onKeyDown={keys}
          >
            <Lozenge state="half" />
            <span>{makes!.name}</span>
            {makes!.thumbnail ? <Icon name="thumb" /> : <small>{clock(makes!.length)}</small>}
          </button>
        ))}
      </div>
      <button className="ghost" onClick={onNew} aria-label={marked ? "New short from the marked part" : "New short"} title={marked ? "New short from the marked part" : "New short (mark a part with I and O to make it from that)"}>
        <Icon name="plus" /> <span className="tool-name">New short</span>
      </button>
      {onThumbnail && (
        <button className="ghost new-thumbnail" onClick={onThumbnail} aria-label="New thumbnail" title="Make a thumbnail from the frame at the playhead">
          <Icon name="thumb" /> <span className="tool-name">New thumbnail</span>
        </button>
      )}
      {onFind && (
        <button className="ghost find-shorts" onClick={onFind} aria-label="Find shorts" title="Have the agent propose shorts from the full video, for you to keep or reject">
          <Icon name="chat" /> <span className="tool-name">Find shorts</span>
        </button>
      )}
      {menu && (
        <div
          className="menu at"
          role="menu"
          aria-label={menu.name}
          ref={panel}
          style={{ left: Math.max(0, Math.min(menu.x, window.innerWidth - MENU.width)), top: menu.y + MENU.height > window.innerHeight ? menu.y - MENU.height : menu.y }}
        >
          <button
            role="menuitem"
            onClick={() => {
              setMenu(null);
              rename(menu.id, menu.name);
            }}
          >
            Rename
          </button>
          <button
            role="menuitem"
            onClick={() => {
              setMenu(null);
              onRemove(menu.id);
            }}
          >
            Delete
          </button>
        </div>
      )}
    </div>
  );
}
