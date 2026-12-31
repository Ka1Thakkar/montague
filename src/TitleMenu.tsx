import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { WORDS, type WordsKind } from "./Library";

/// Adds titles and cards at the playhead.
export function TitleMenu({ disabled, onAdd }: { disabled: boolean; onAdd: (style: WordsKind) => void }) {
  return (
    <Menu
      label={
        <>
          <Icon name="text" /> <span className="tool-name">Text</span>
        </>
      }
      title="Add a title or a card at the playhead"
      disabled={disabled}
      align="left"
    >
      {(close) =>
        WORDS.map(([style, name, what]) => (
          <button
            key={style}
            role="menuitem"
            onClick={() => {
              onAdd(style);
              close();
            }}
          >
            {name} <small>{what}</small>
          </button>
        ))
      }
    </Menu>
  );
}
