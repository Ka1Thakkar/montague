/// Broadcast safe-area guides over the picture: action safe (93% of the
/// frame) and title safe (90%), with a centre mark. Drawn in the webview
/// over the picture, which the renderer letterboxes to the timeline's shape,
/// so the guides fit that shape inside the hole too.
export function SafeAreas({ width, height }: { width: number; height: number }) {
  if (!(width > 0 && height > 0)) return null;
  return (
    <div className="safe-areas" aria-hidden style={{ ["--ratio" as string]: width / height }}>
      <div className="safe-frame">
        <div className="safe action" />
        <div className="safe title" />
        <div className="safe-centre" />
      </div>
    </div>
  );
}
