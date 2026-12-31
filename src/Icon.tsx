// Line icons, drawn on a 16-point grid in the text colour.

const PATHS = {
  play: <path d="M5 3.5v9l7-4.5z" fill="currentColor" stroke="none" />,
  pause: (
    <>
      <path d="M5.5 3.5v9M10.5 3.5v9" strokeWidth={2.2} />
    </>
  ),
  first: <path d="M12 4 8 8l4 4M4.5 4v8" />,
  last: <path d="M4 4l4 4-4 4M11.5 4v8" />,
  back: <path d="M10 4 6 8l4 4" />,
  forward: <path d="M6 4l4 4-4 4" />,
  person: (
    <>
      <circle cx="8" cy="5.5" r="2.75" />
      <path d="M2.75 13.5c.4-3 2.5-4.25 5.25-4.25s4.85 1.25 5.25 4.25" />
    </>
  ),
  up: <path d="M4 10l4-4 4 4" />,
  down: <path d="M4 6l4 4 4-4" />,
  chat: <path d="M2.5 3.5h11v7h-6l-3 2.5v-2.5h-2z" />,
  fold: <path d="M6 4l4 4-4 4" />,
  pop: <path d="M9 2.5h4.5V7M13.5 2.5 8 8M7 3.5H3.5v9h9V9" />,
  dock: (
    <>
      <rect x="2" y="3" width="12" height="10" rx="1.5" />
      <path d="M10 3v10" />
    </>
  ),
  layout: (
    <>
      <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5" />
      <path d="M6 3v10M6 9h8" />
    </>
  ),
  grip: <path d="M6 4h.01M10 4h.01M6 8h.01M10 8h.01M6 12h.01M10 12h.01" strokeWidth={2} strokeLinecap="round" />,
  bin: <path d="M2 12.5v-9h4l1.5 1.5H14v7.5zM2 7h12" />,
  trash: <path d="M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5l.5 9h6l.5-9M7 7v4M9 7v4" />,
  import: <path d="M8 2.5v8M4.5 7 8 10.5 11.5 7M2.5 13.5h11" />,
  split: <path d="M8 2v12M4.5 5.5 2 8l2.5 2.5M11.5 5.5 14 8l-2.5 2.5" />,
  ripple: <path d="M2 3v10M14 3v10M4 8h2.7M12 8H9.3M5.2 6.2 7 8 5.2 9.8M10.8 6.2 9 8l1.8 1.8" />,
  detach: (
    <>
      <rect x="2.5" y="2.5" width="11" height="5" rx="1" />
      <path d="M4 11.2v1.6M6.7 10v4M9.3 10.5v3M12 11.2v1.6" />
    </>
  ),
  undo: <path d="M5.5 4 2.5 7l3 3M3 7h6.5a3.5 3.5 0 0 1 0 7H8" />,
  redo: <path d="M10.5 4l3 3-3 3M13 7H6.5a3.5 3.5 0 0 0 0 7H8" />,
  loop: <path d="M3 7V6a2 2 0 0 1 2-2h7l-2-2M13 9v1a2 2 0 0 1-2 2H4l2 2" />,
  safe: (
    <>
      <rect x="2" y="3.5" width="12" height="9" rx="1" />
      <rect x="4.5" y="5.5" width="7" height="5" rx=".5" strokeDasharray="1.5 1.5" />
    </>
  ),
  inspect: (
    <>
      <path d="M2 4.5h7M12.5 4.5H14M2 11.5h1.5M7 11.5h7" />
      <circle cx="10.7" cy="4.5" r="1.7" />
      <circle cx="5.2" cy="11.5" r="1.7" />
    </>
  ),
  freeze: (
    <>
      <rect x="2" y="3" width="12" height="10" rx="1.5" />
      <path d="M6.5 6v4M9.5 6v4" />
    </>
  ),
  screen: (
    <>
      <rect x="1.75" y="2.75" width="12.5" height="8.5" rx="1" />
      <path d="M5.5 13.500h5" />
      <circle cx="8" cy="7" r="1.750" fill="currentColor" stroke="none" />
    </>
  ),
  keyframe: <path d="M8 2.5 13.5 8 8 13.5 2.5 8z" />,
  picture: (
    <>
      <path d="M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3" />
      <rect x="5.5" y="5.5" width="5" height="5" rx=".8" fill="currentColor" stroke="none" />
    </>
  ),
  thumb: (
    <>
      <rect x="2" y="3" width="12" height="10" rx="1.5" />
      <path d="M2.5 11 6 7.5l2.5 2.5 2-2 3 3" />
    </>
  ),
  short: (
    <>
      <rect x="4.5" y="1.75" width="7" height="12.5" rx="1.6" />
      <path d="M7.2 12h1.6" />
    </>
  ),
  // The kinds of clip, the same everywhere.
  media: (
    <>
      <rect x="2" y="3" width="12" height="10" rx="1.5" />
      <path d="M5 3v10M11 3v10M2 8h3M11 8h3" />
    </>
  ),
  graphics: (
    <>
      <rect x="2.5" y="2.5" width="7" height="7" rx="1" />
      <circle cx="10.3" cy="10.3" r="3.2" fill="currentColor" stroke="none" />
    </>
  ),
  subtitles: (
    <>
      <rect x="1.75" y="3" width="12.5" height="10" rx="1.5" />
      <path d="M4.5 10h3.2M10 10h1.5" />
    </>
  ),
  music: (
    <>
      <path d="M6 12V3.6l7-1.3v8.2" />
      <circle cx="4.3" cy="12" r="1.7" />
      <circle cx="11.3" cy="10.5" r="1.7" />
    </>
  ),
  script: <path d="M3 4h10M3 8h10M3 12h6" />,
  edit: <path d="M2 4.5h6.5M5 8h9M2 11.5h4M9 11.5h4" />,
  zoom: (
    <>
      <circle cx="6.8" cy="6.8" r="4.3" />
      <path d="M10 10l3.8 3.8M6.8 5v3.6M5 6.8h3.6" />
    </>
  ),
  ground: (
    <>
      <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
      <rect x="4.8" y="5.3" width="6.4" height="5.4" rx=".8" fill="currentColor" stroke="none" />
    </>
  ),
  colour: (
    <>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 2.5a5.5 5.5 0 0 1 0 11z" fill="currentColor" stroke="none" />
    </>
  ),
  pointer: <path d="M4 2.5l8.5 5.2-3.9 1-1.8 3.8z" />,
  place: (
    <>
      <circle cx="8" cy="8" r="3.5" />
      <path d="M8 1.75v2.7M8 11.55v2.7M1.75 8h2.7M11.55 8h2.7" />
    </>
  ),
  export: <path d="M8 10V2.5M5 5.5l3-3 3 3M3 9.5v4h10v-4" />,
  speed: <path d="M2.8 12a6 6 0 1 1 10.4 0M8 9.5l3-3.5" />,
  transition: <path d="M2.5 3.5v9l11-9v9z" />,
  text: <path d="M3 5V3h10v2M8 3v10M6 13h4" />,
  sound: <path d="M2.5 6h2.5l3.5-3v10L5 10H2.5zM11 5.5a3.5 3.5 0 0 1 0 5" />,
  muted: <path d="M2.5 6h2.5l3.5-3v10L5 10H2.5zM11 6l3 4M14 6l-3 4" />,
  duck: <path d="M2 4h3l2.2 7h2.6L12 4h2" />,
  eye: (
    <>
      <path d="M1.5 8S4 3.8 8 3.8 14.5 8 14.5 8 12 12.2 8 12.2 1.5 8 1.5 8z" />
      <circle cx="8" cy="8" r="1.8" />
    </>
  ),
  hidden: <path d="M2 2.5l12 11M4 5.4C2.4 6.5 1.5 8 1.5 8S4 12.2 8 12.2c1 0 1.9-.2 2.7-.6M6.6 4C7 3.9 7.5 3.8 8 3.8c4 0 6.5 4.2 6.5 4.2s-.6 1-1.7 2" />,
  lock: <path d="M4 7.5h8v6H4zM5.5 7.5V5.2a2.5 2.5 0 0 1 5 0v2.3" />,
  unlock: <path d="M4 7.5h8v6H4zM5.5 7.5V5.2a2.5 2.5 0 0 1 4.8-1" />,
  tracks: <path d="M2.5 4h11M2.5 8h11M2.5 12h6M11 12h4M13 10v4" />,
  search: <path d="M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM10.3 10.3 14 14" />,
  plus: <path d="M8 3v10M3 8h10" />,
  close: <path d="M4 4l8 8M12 4l-8 8" />,
  speech: <path d="M8 2.5a2 2 0 0 1 2 2V8a2 2 0 0 1-4 0V4.5a2 2 0 0 1 2-2zM4 7.5a4 4 0 0 0 8 0M8 11.5v2" />,
  settings: (
    <>
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4" />
    </>
  ),
  pencil: <path d="M3 13l.8-3.2 7.4-7.3 2.3 2.3-7.3 7.4zM9.7 4l2.3 2.3" />,
  link: <path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2A2.5 2.5 0 0 0 9 3.5l-.5.5M9 7a2.5 2.5 0 0 0-3.5 0l-2 2A2.5 2.5 0 0 0 7 12.5l.5-.5" />,
} as const;

export type IconName = keyof typeof PATHS;

/// A moment, and where it stands: hollow for nothing there, half for waiting
/// on you, full for done. `need` is nothing there yet, and only you can say or
/// supply it.
export type Standing = "hollow" | "half" | "full" | "need";

export function Lozenge({ state }: { state: Standing }) {
  return (
    <svg className={`lz ${state}`} viewBox="0 0 10 16" aria-hidden>
      <path d="M5 1 9 8 5 15 1 8z" />
      {(state === "half" || state === "full") && <path className="in" d={state === "half" ? "M5 1v14L1 8z" : "M5 1 9 8 5 15 1 8z"} />}
    </svg>
  );
}

/// Where a video will be: the mark, not yet filled in.
export function Vacant() {
  return (
    <svg className="vacant" viewBox="0 0 220 180" aria-hidden>
      <path d="M42 5 73 90 42 175 11 90zM178 5l31 85-31 85-31-85z" />
      <path className="in" d="M110 5l31 85-31 85-31-85zM110 74v32M94 90h32" />
    </svg>
  );
}

/// Montague's own mark, in the theme's colours.
export function Mark() {
  return (
    <svg className="mark" viewBox="0 0 22 18" aria-hidden>
      <path d="M4.2.5 7.3 9 4.2 17.5 1.1 9zM17.8.5 20.9 9l-3.1 8.5L14.7 9z" />
      <path className="in" d="M11 .5 14.1 9 11 17.5 7.9 9z" />
    </svg>
  );
}

export function Icon({ name }: { name: IconName }) {
  return (
    <svg className="i" viewBox="0 0 16 16" aria-hidden>
      {PATHS[name]}
    </svg>
  );
}

/// What kind of clip something is, in that kind's colour.
export type Kind = "video" | "audio" | "graphics" | "caption" | "music" | "plain";

export function KindIcon({ kind, icon }: { kind: Kind; icon: IconName }) {
  return (
    <span className={`kind ${kind}`} aria-hidden>
      <Icon name={icon} />
    </span>
  );
}
