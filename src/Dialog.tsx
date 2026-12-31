import { useEffect, useRef, type ReactNode } from "react";

/// A small dialog over the page, closed by Escape or a press outside it.
/// `beside` is what it is about, in a column of its own.
export function Dialog({ title, onClose, beside, children }: { title: string; onClose: () => void; beside?: ReactNode; children: ReactNode }) {
  const box = useRef<HTMLFormElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    // Take focus from the page, so its keys don't fire underneath.
    box.current?.focus();
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      close.current();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return (
    <div className="scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className={beside ? "dialog wide" : "dialog"} role="dialog" aria-modal="true" aria-label={title} ref={box} tabIndex={-1} noValidate onSubmit={(e) => e.preventDefault()}>
        {beside && <aside>{beside}</aside>}
        <div>
          <h2>{title}</h2>
          {children}
        </div>
      </form>
    </div>
  );
}
