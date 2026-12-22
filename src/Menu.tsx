import { useEffect, useRef, useState, type ReactNode } from "react";

/// A button with a small panel above it, closed by a press elsewhere or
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
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setOpen(false);
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [open]);
  return (
    <div className="menu-anchor" ref={root}>
      <button className="ghost" onClick={() => setOpen((o) => !o)} disabled={disabled} aria-haspopup={role} aria-expanded={open} aria-pressed={on} title={title}>
        {label}
      </button>
      {open && (
        <div className={`menu ${align}`} role={role}>
          {children(close)}
        </div>
      )}
    </div>
  );
}
