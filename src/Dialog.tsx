import { useEffect, useRef, type ReactNode } from "react";

/// A small dialog over the page, closed by Escape or a press outside it.
export function Dialog({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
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
      <form className="dialog" role="dialog" aria-modal="true" aria-label={title} ref={box} tabIndex={-1} noValidate onSubmit={(e) => e.preventDefault()}>
        <h2>{title}</h2>
        {children}
      </form>
    </div>
  );
}
