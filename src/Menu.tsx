import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";

/// Closes what is `open` in `root` on a press elsewhere, or Escape.
/// `also` is a part of it that is elsewhere in the page.
export function useDismiss(root: RefObject<HTMLElement | null>, open: boolean, close: () => void, also?: RefObject<HTMLElement | null>) {
  const latest = useRef(close);
  latest.current = close;
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => ![root, also].some((r) => r?.current?.contains(e.target as Node)) && latest.current();
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      latest.current();
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [root, also, open]);
}

/// A button with a small panel above it, or below, closed by a press elsewhere or
/// Escape.
export function Menu({
  label,
  title,
  on = false,
  disabled = false,
  align = "right",
  role = "menu",
  children,
}: {
  label: ReactNode;
  title: string;
  /// Lights the button: something in the menu is on.
  on?: boolean;
  disabled?: boolean;
  align?: "left" | "right";
  role?: "menu" | "dialog";
  /// What's in the panel; `close` closes it.
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const close = () => setOpen(false);
  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);
  useDismiss(root, open, close);
  // Under its button when there isn't room above.
  const panel = useRef<HTMLDivElement>(null);
  const [below, setBelow] = useState(false);
  useLayoutEffect(() => {
    if (open) setBelow(root.current!.getBoundingClientRect().top < panel.current!.offsetHeight + 8);
  }, [open]);
  return (
    <div className="menu-anchor" ref={root}>
      <button className="ghost" onClick={() => setOpen((o) => !o)} disabled={disabled} aria-haspopup={role} aria-expanded={open} aria-pressed={on} title={title}>
        {label}
      </button>
      {open && (
        <div className={`menu ${align}${below ? " below" : ""}`} role={role} ref={panel}>
          {children(close)}
        </div>
      )}
    </div>
  );
}
