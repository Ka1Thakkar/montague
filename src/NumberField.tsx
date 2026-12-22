import { useEffect, useState } from "react";

/// A number to type, sent on Enter or on leaving the field. What isn't a
/// number in range goes back to what it was.
export function NumberField({
  label,
  unit,
  value,
  digits = 0,
  step = 1,
  min = -Infinity,
  max = Infinity,
  onSet,
}: {
  label: string;
  unit: string;
  value: number;
  /// Decimal places shown.
  digits?: number;
  step?: number;
  min?: number;
  max?: number;
  onSet: (value: number) => void;
}) {
  const text = String(Number(value.toFixed(digits)));
  const [draft, setDraft] = useState(text);
  useEffect(() => setDraft(text), [text]);
  const send = () => {
    const typed = Number(draft);
    if (draft.trim() === "" || !Number.isFinite(typed) || typed < min || typed > max) setDraft(text);
    else if (typed !== Number(text)) onSet(typed);
  };
  return (
    <label>
      <span>{label}</span>
      <input
        type="number"
        min={Number.isFinite(min) ? min : undefined}
        max={Number.isFinite(max) ? max : undefined}
        step={step}
        value={draft}
        onChange={(e) => setDraft(e.currentTarget.value)}
        onBlur={send}
        onKeyDown={(e) => e.key === "Enter" && send()}
      />
      <output className="faint">{unit}</output>
    </label>
  );
}
