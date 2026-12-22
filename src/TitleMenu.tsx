import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { TITLES } from "./Library";
import type { TitleStyle } from "./project";

/// Adds titles at the playhead.
export function TitleMenu({ disabled, onAdd }: { disabled: boolean; onAdd: (style: TitleStyle) => void }) {
  return (
    <Menu
      label={
        <>
          <Icon name="text" /> Text
        </>
      }
      title="Add a title at the playhead"
      disabled={disabled}
      align="left"
    >
      {(close) =>
        TITLES.map(([style, name, what]) => (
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
