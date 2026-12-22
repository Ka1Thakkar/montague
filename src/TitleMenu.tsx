import { Icon } from "./Icon";
import { Menu } from "./Menu";
import type { TitleStyle } from "./project";

const STYLES: [TitleStyle, string, string][] = [
  ["title", "Title", "Large words over the picture"],
  ["card", "Card", "Words on a plain background that covers the picture"],
  ["lowerThird", "Lower third", "A name and what they do, low on the left"],
  ["caption", "Caption", "A line of text along the bottom"],
];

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
        STYLES.map(([style, name, what]) => (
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
