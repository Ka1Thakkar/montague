import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, emitTo, listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow, Window } from "@tauri-apps/api/window";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { duration as projectDuration, formatTime, isDrawn, FLICKS_PER_SECOND, fps as rateFps, baseName, projectName, secs, speedOf, Snapshot, type Copied, type Edit, type Media, type Project, type ScriptDoc, type Transition, markerTimes, clipName, timelines, canMake, keepShort, type TitleStyle } from "./project";
import { Timeline, type Drop } from "./Timeline";
import { TimelineTabs } from "./TimelineTabs";
import { ThumbnailBoard } from "./ThumbnailBoard";
import { BIG, MOMENT, onThumbnail, videoLength } from "./thumbnails";
import { NewShortBar, ReviewBar } from "./ReviewBar";
import { CARRIES, useAway, useCarryIn, type Carry, type Panel } from "./panels";
import { SHOW_PROPOSAL, sameMoment, useNewSession, useReview, type Focus } from "./review";
import { followShared, useShared } from "./shared";
import { carriedName, type Carried } from "./carry";
import { COMMANDS } from "./commands";
import { templateOf, TRANSITIONS, WORDS, type WordsKind } from "./Library";
import { Palette, type Found } from "./Palette";
import { joined, nearestJoin, suits, type Join } from "./transitions";
import { AgentPanel } from "./AgentPanel";
import { SpeechStatus, useSpeech } from "./Speech";
import { SECTIONS, Settings, type Section } from "./Settings";
import { loadTheme, saveTheme, THEMES } from "./theme";
import { SPEEDS, useBinTab, useProxiesPref, useSafeAreas, useSpeed, useWholePicture, useToolNames, useKeepFonts } from "./prefs";
import { FONT_FILE, fontsIn, FontsInUse } from "./fonts";
import { nextShuttleRate } from "./shuttle";
import { Guides, GuidesMenu } from "./Guides";
import { useView } from "./view";
import { moveTo, position, setEnd, setPosition, usePlayback, type Position } from "./playback";
import { PANELS, useLayout } from "./Splitter";
import { Stage } from "./Stage";
import { LayoutMenu, PANEL_ICONS } from "./LayoutMenu";
import { BIG_TIMELINE, LAYOUTS, leaves, PANEL_NAMES, revealed, scriptTree, showing, together, useArrangement, without, type Arrangement, type PanelId } from "./layouts";
import { Timecode } from "./Timecode";
import { Meters } from "./Meters";
import { Menu } from "./Menu";
import { keyTimes, posed, type Prop } from "./keys";
import { Placer } from "./Placer";
import { isOwn } from "./Markers";
import { useVoicing, VOICE, VoiceBar } from "./VoiceBar";
import { WholePicture } from "./WholePicture";
import { TitleMenu } from "./TitleMenu";
import { refreshPictures, retryMedia } from "./clipMedia";
import { ExportDialog } from "./ExportDialog";
import { EXPORT_FORMATS, type ExportOptions } from "./exports";
import { ProjectSettings } from "./ProjectSettings";
import { RecordScreen } from "./RecordScreen";
import { MediaBin } from "./MediaBin";
import { Subtitles } from "./Subtitles";
import { Inspector, type ClipEdge } from "./Inspector";
import { shapeOf, sizeIn, useOwnBox, usePlacing } from "./placement";
import { pickedZoom, setZooms, spaced, useRecordings, withNew, zoomable, zoomedAt, zoomsOf, type PickedZoom } from "./zooms";
import { ScriptPage, type ScriptPlace } from "./ScriptPage";
import { editorUndo, flushScript } from "./ScriptEditor";
import { Icon, Mark, Vacant } from "./Icon";
import { kindIcon, kindOf, mediaKind, role } from "./kinds";
import "./App.css";

type Exported = { path: string; frames: number; width: number; height: number; encoder: string; subtitles: string | null; count: number };
/// What `short_make` made: how long it is, seconds, and the scenes left out.
type Made = { length: number; scenes: string[] };
const subtitled = (t: Pick<Project, "tracks">) => t.tracks.some((t) => t.subtitles && t.clips.length > 0);
/// The longest YouTube takes as a short, seconds.
const LONGEST_SHORT = 180;
const MEDIA_EXTENSIONS = [
  "mp4", "mov", "m4v", "mkv", "webm", "avi", "mxf",
  "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff",
  "png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff",
];

/// A media file's proxy, as `proxy://status` reports it.
type ProxyStatus =
  | { state: "queued" }
  | { state: "building"; fraction: number }
  | { state: "ready" }
  | { state: "notNeeded" }
  | { state: "failed"; error: string };
type ProxyEvent = ProxyStatus & { original: string };
type Marks = { in: number | null; out: number | null };
const NO_MARKS: Marks = { in: null, out: null };
/// Where a timeline was left: the playhead, seconds, and its range and loop.
type Left = { at?: number; marks?: Marks; looping?: boolean };
const leftKey = (session: number | null, on: number | null) => `${session}-${on}`;
const PAGE_KEY = "montague.page";
type Page = "script" | "edit";
/// Menu actions that act on the timeline; on the Script page they'd change
/// something out of sight, so they wait for the Edit page.
const TIMELINE_ACTIONS = new Set(["import_on_top", "add_zoom", "zoom_on_clicks", "add_title", "voice_over", "make_subtitles", "split", "delete", "ripple_delete", "detach_sound", "freeze", "keyframe", "next_keyframe", "previous_keyframe", "nudge_left", "nudge_right", "slip_left", "slip_right", "add_marker", "next_marker", "previous_marker", "paste_insert", "duplicate", "mark_in", "mark_out", "clear_marks", "go_in", "go_out", "toggle_loop", "toggle_safe_areas", "new_short", "make_short", "delete_short", "new_thumbnail"]);

/// Those about time or sound, which a thumbnail has none of, or its size,
/// which is always the same.
const NOT_ON_THUMBNAILS = ["voice_over", "add_zoom", "zoom_on_clicks", "make_subtitles", "split", "detach_sound", "freeze", "keyframe", "next_keyframe", "previous_keyframe", "nudge_left", "nudge_right", "slip_left", "slip_right", "add_marker", "next_marker", "previous_marker", "mark_in", "mark_out", "clear_marks", "go_in", "go_out", "toggle_loop", "add_video_track", "add_audio_track", "play", "project_settings"];

/// Menu actions that open something over the main window's page.
const DIALOG_ACTIONS = new Set(["export", "project_settings", "settings", "record_screen"]);

const DOCKS_KEY = "montague.docks";
/// Whether the agent is open beside the script. On the Edit page that is up
/// to the arrangement (see layouts.ts).
type Docks = { script: boolean };

function loadDocks(): Docks {
  try {
    const d = JSON.parse(localStorage.getItem(DOCKS_KEY) ?? "{}");
    return { script: d.script === true };
  } catch {
    return { script: false };
  }
}

type AudioPrefs = { volume: number; muted: boolean };
const AUDIO_PREFS_KEY = "montague.audio";

function loadAudioPrefs(): AudioPrefs {
  try {
    const saved = JSON.parse(localStorage.getItem(AUDIO_PREFS_KEY) ?? "null");
    if (saved && typeof saved.volume === "number" && typeof saved.muted === "boolean") {
      return { volume: Math.min(1, Math.max(0, saved.volume)), muted: saved.muted };
    }
  } catch {
    // Storage unavailable or corrupt: fall back to defaults.
  }
  return { volume: 1, muted: false };
}

type RecoverySlot = { id: string; origin: string | null; written: number };

/// Where keys and the clipboard are for text rather than the timeline.
const TEXT = 'input[type="text"], input[type="number"], textarea, [contenteditable="true"], .cm-editor';

/// Asked once per launch (StrictMode runs effects twice in development).
let recoveryOffered = false;

/// Offers the copies of unsaved work that earlier runs left behind, newest
/// first, until one is restored. Declined copies are thrown away.
async function offerRecovery() {
  if (recoveryOffered) return;
  recoveryOffered = true;
  const slots = await invoke<RecoverySlot[]>("recovery_list");
  for (const slot of slots) {
    const name = slot.origin ? (slot.origin.split("/").pop() ?? slot.origin).replace(/\.montague\/?$/, "") : "an unsaved project";
    const when = new Date(slot.written).toLocaleString();
    const restore = await ask(
      `Montague closed unexpectedly with unsaved changes to ${slot.origin ? `“${name}”` : name} (copied ${when}). Restore them?`,
      { title: "Restore unsaved changes", kind: "warning", okLabel: "Restore", cancelLabel: "Discard" },
    );
    if (restore) {
      await invoke("recovery_restore", { id: slot.id });
      return;
    }
    await invoke("recovery_discard", { id: slot.id });
  }
}

const firstCutPrompt = (script: ScriptDoc) =>
  `Build a first cut from the script “${script.name}” (id ${script.id}).

Read it and say what each cue is. Line it up with the takes, choose the best take of every line, and assemble them in script order. Make a card for each text and card cue, and draw a scene for each illustration cue that text and shapes can show. Then tell me which lines have no good take, which shots I still need to supply, and anything else you weren't sure about.`;

const FIND_SHORTS = `Find the best shorts in this video.

Read everything that is said in the full video and propose three, or fewer if there aren't three good ones. A good short makes sense to someone who hasn't seen the video, catches them with its first line, makes one point, and ends when it is made. Keep each under a minute, starting and ending on whole sentences. It can join parts from different places, and a strong line from later can open it.

Make each with make_short and check what is said in it. Then look at a frame from every shot in it, and frame it so that what matters is in the picture. Finish by telling me in a line or two why you picked each.`;

const SUGGEST_THUMBNAILS = `Suggest thumbnails for this video.

Read what is said in the full video and look at frames from all through it. Propose three that are different ideas, not three versions of one. A good thumbnail is clear at the size of a phone's feed: one subject, a face or a thing, large and sharp, with three or four words at most that add to the title rather than repeat it, and nothing in the bottom right corner, where the video's length goes.

Make each with make_thumbnail, put its words on it, and look at it before you go on. Finish by telling me in a line why each would get someone to click.`;

/// The main window, or with `panel` just that panel, in a window of its own.
/// What the user is doing is shared between them (see shared.ts); what comes
/// of it, such as telling the player where to loop, the main one sees to.
function App({ panel }: { panel?: Panel }) {
  const main = panel === undefined;
  const holeRef = useRef<HTMLDivElement>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [selection, setSelection] = useShared<Set<number>>("selection", () => new Set());
  const playing = usePlayback((p) => p.playing);
  const rate = usePlayback((p) => p.rate);
  const [error, setError] = useState<string | null>(null);
  /// Fraction done of the export running in the background, if any.
  const [exporting, setExporting] = useState<number | null>(null);
  /// Something to know that isn't wrong.
  const [notice, setNotice] = useState<string | null>(null);
  /// How far looking for faces has got, from 0 to 1, while it goes on.
  const [following, setFollowing] = useState<number | null>(null);
  /// The subject of a picture is being looked for.
  const [finding, setFinding] = useState(false);
  /// The marker whose name is being typed.
  const [naming, setNaming] = useState<number | null>(null);
  /// The markers there were when one was asked for, to name the new one.
  const unnamed = useRef<Set<number> | null>(null);
  const [exported, setExported] = useState<Exported | null>(null);
  /// Range marks (timeline seconds) and whether playback loops over them.
  const [marks, setMarks] = useShared<Marks>("marks", () => NO_MARKS);
  const [looping, setLooping] = useShared("looping", false);
  const [safeAreas, setSafeAreas] = useSafeAreas();
  const [audio, setAudio] = useShared<AudioPrefs>("audio", loadAudioPrefs);
  /// Proxy status by media file path, and whether the preview uses them.
  const [proxies, setProxies] = useState<Record<string, ProxyStatus>>({});
  const [useProxies, setUseProxies] = useProxiesPref();
  const [speed, setSpeed] = useSpeed();
  /// The open Settings section, or null when Settings is closed.
  const [settings, setSettings] = useState<Section | null>(null);
  /// A dialog over the page.
  const [dialog, setDialog] = useState<"export" | "project" | "palette" | "record" | null>(null);
  /// Whether the screen can be recorded here, and is being.
  const [recordable, setRecordable] = useState(false);
  const screening = useRef(false);
  useEffect(() => void invoke<boolean>("screen_recordable").then(setRecordable, () => {}), []);
  /// The voice-over bar is open, and what is being recorded.
  const [voiceShown, setVoiceShown] = useShared("voice.shown", false);
  /// The zoom picked on the timeline; only while its clip alone is selected.
  const [zoomed, setZoomed] = useShared<PickedZoom | null>("zoom", null);
  const zoom = zoomed && selection.size === 1 && selection.has(zoomed.clip) ? zoomed : null;
  const [voicing, setVoicing] = useVoicing();
  /// Something is over the main window's page: edits wait until it's closed.
  const [covered, setCovered] = useShared("covered", false);
  useEffect(() => {
    if (main) setCovered(settings !== null || dialog !== null || voicing !== null);
  }, [main, settings, dialog, voicing, setCovered]);
  const [docks, setDocks] = useShared<Docks>("docks", loadDocks);
  /// The window the preview picture is in.
  const [previewHost, setPreviewHost] = useState("main");
  const root = useRef<HTMLDivElement>(null);
  const { layout, resize } = useLayout(root);
  const [arrangement, setArrangement] = useArrangement();
  /// What is picked in the menu that moves panels, while it is open.
  const [moving, setMoving] = useState<PanelId[] | null>(null);
  const [, setBinTab] = useBinTab();
  const [binPicked, setBinPicked] = useShared<number | null>("bin.picked", null);
  /// A line of a script to show, wherever the Script page is.
  const [scriptPlace, setScriptPlace] = useShared<ScriptPlace | null>("script.place", null);
  const went = useCallback(() => setScriptPlace(null), [setScriptPlace]);
  const [page, setPage] = useState<Page>(() => (main && localStorage.getItem(PAGE_KEY) === "script" ? "script" : "edit"));
  useEffect(() => {
    if (main) localStorage.setItem(PAGE_KEY, page);
  }, [main, page]);
  useEffect(followShared, []);
  const fail = useCallback((e: unknown) => setError(String(e)), []);
  const away = useAway(fail);
  const agentDetached = away.includes("agent");
  // With the script in a window of its own, the main one is for the edit.
  const scriptAway = away.includes("script");
  // A window closed while recording in it has kept what there was.
  useEffect(() => {
    if (main && voicing && voicing.window !== "main" && !away.some((w) => w === voicing.window)) setVoicing(null);
  }, [main, voicing, away, setVoicing]);
  useEffect(() => {
    if (scriptAway) setPage("edit");
    else if (main && scriptPlace) setPage("script");
  }, [main, scriptAway, scriptPlace]);
  /// Whether keys here are for writing, and the timeline is out of sight.
  const writing = page === "script" || panel === "script";
  const openPanel = useCallback((panel: Panel | "agent") => void invoke("panel_open", { panel }).catch(fail), [fail]);
  const setAgentByScript = useCallback((shown: boolean) => setDocks({ script: shown }), [setDocks]);
  /// The panels that aren't on the Edit page.
  const gone = useMemo(() => [...arrangement.hidden, ...away.filter((id) => id !== "script")] as PanelId[], [arrangement, away]);
  /// Whether a panel is on the Edit page, in front of what it shares its
  /// place with.
  const inFront = (id: PanelId) => leaves(arrangement.tree).some((l) => showing(l, gone).front === id);
  const reveal = useCallback((id: PanelId) => setArrangement(revealed(arrangement, id)), [arrangement, setArrangement]);
  /// Hides a panel, with those it shares its place with.
  const hide = (id: PanelId) => setArrangement(without(arrangement, together(arrangement, id)));
  const arrange = (to: Arrangement) => {
    setArrangement(to);
    setPage("edit");
  };
  /// Shows the inspector or the agent beside the page.
  const openSide = useCallback(
    (tab: "inspector" | "agent") => {
      // It is open already, and coming to the front would take the keys.
      if (away.includes(tab)) return;
      if (page === "edit") reveal(tab);
      else if (tab === "agent") setAgentByScript(true);
    },
    [away, page, reveal, setAgentByScript],
  );
  const changesets = snapshot?.changesets ?? [];
  /// By session and timeline, and the one being opened from here, until it is,
  /// with where the player opens it when it was told.
  const [left, setLeft] = useShared<Record<string, Left>>("timeline.left", () => ({}));
  const [opening, setOpening] = useShared<{ to: number | null | "new"; at?: number } | null>("timeline.opening", null);

  useEffect(() => {
    if (!main) return;
    try {
      localStorage.setItem(DOCKS_KEY, JSON.stringify(docks));
    } catch {
      // Not remembered across launches; the docks still fold.
    }
  }, [main, docks]);

  const project = snapshot?.project;
  /// The open short, null for the full video.
  const on = project?.on ?? null;
  const fps = project ? rateFps(project.settings.rate) : 30;
  const duration = project ? projectDuration(project) : 0;
  const hasClips = duration > 0;
  /// A part of the full video is marked, to make a short from.
  const marked = on === null && (marks.in !== null || marks.out !== null) && Math.min(marks.out ?? duration, duration) > (marks.in ?? 0);
  /// The full video has something in it to find shorts in.
  const sayable = project !== undefined && timelines(project)[0].tracks.some((t) => t.clips.length > 0);
  const name = projectName(snapshot?.path ?? null);

  // Changeset ids are only unique within a session.
  const session = snapshot?.session ?? null;
  /// What agents propose, shown on the timeline.
  const { review, show: showReview, hide: hideReview } = useReview(session, project, changesets);
  /// Which side the user picked, for the proposals it was picked for, and
  /// the moment to be at there if not the same one.
  const [picked, setPicked] = useShared<{ key: string; proposed: boolean; at?: number } | null>("review.side", null);
  const reviewKey = review ? `${session}-${review.focus.changeset}-${review.focus.proposal}` : "";
  // Things removed show on the timeline as it is; things only added or
  // adjusted, on
  // the timeline as it would be. That one also plays, so it only comes up
  // unasked when there's nothing to interrupt.
  const onlyAdds = review !== null && !review.removed.length && (review.added.length > 0 || review.rearranged || review.adjusted > 0);
  const proposedShown = review !== null && (review.makes || (picked?.key === reviewKey ? picked.proposed : onlyAdds && (review.asked || !hasClips)));
  const changes = useMemo(
    () => review && (proposedShown ? { kind: "added" as const, spans: review.added } : { kind: "removed" as const, spans: review.removed }),
    [review, proposedShown],
  );
  /// The project on the timeline and in the preview: as it is, or as the
  /// shown proposals would leave it.
  const shown = proposedShown && review ? review.after : project;
  const making = review?.makes ? review.changeset : null;
  /// Where the playhead was when a proposed short took the timeline's place.
  const [cameFrom, setCameFrom] = useShared<number | null>("review.from", null);
  const { view, toggle: toggleZoom } = useView(holeRef, shown?.settings ?? null, main && previewHost === "main" && page === "edit");
  const shownDuration = shown ? projectDuration(shown) : 0;
  const playable = shownDuration > 0;
  /// A thumbnail is open, or shown as proposed: a picture, with no playing.
  const still = onThumbnail(shown);
  useEffect(() => setEnd(shownDuration), [shownDuration]);
  /// Edits are to the timeline as it is, so they bring it back rather than
  /// act on it out of sight, at the same moment or at `at`. Says whether it
  /// was away.
  const showCurrent = useCallback((at?: number) => {
    const { proposedShown, reviewKey, making } = latest.current;
    if (making) hideReview(making.id);
    // With a new short put away, nothing is under review.
    if (proposedShown) setPicked({ key: making ? "" : reviewKey, proposed: false, at });
    return proposedShown;
  }, [setPicked, hideReview]);
  /// The pick whose moment has been gone to: it is only for that once.
  const wentTo = useRef(picked);
  /// What the preview was last told to play.
  const played = useRef<{ session: number | null; on: number | null; key: string | null; project: Project } | null>(null);
  /// Where the playhead is on the timeline that was just opened.
  const arrived = useRef(0);
  useEffect(() => {
    if (!main || !shown) return;
    const key = proposedShown ? reviewKey : null;
    const last = played.current;
    played.current = { session, on, key, project: shown };
    // Changes to either side reach the player from the backend.
    if ((last?.key ?? null) === key) return;
    // Another timeline has its own playhead, and proposals of the last one
    // stop playing.
    if (last?.session === session && last.on !== on) {
      wentTo.current = picked;
      setCameFrom(null);
      moveTo(arrived.current);
      invoke("project_play", { changeset: null, proposal: null, at: arrived.current }).catch((e) => setError(String(e)));
      return;
    }
    // Another project has no moments in common with the last one.
    const from = last?.session === session ? last.project : shown;
    const to = picked !== wentTo.current && picked?.key === reviewKey ? picked.at : undefined;
    wentTo.current = picked;
    // A new short plays from its start, and leaves the playhead where it was.
    const { cameFrom } = latest.current;
    const back = making ? (making.makes!.thumbnail ? MOMENT : 0) : last?.session === session ? cameFrom : null;
    if (making) setCameFrom(cameFrom ?? position().time);
    else if (cameFrom !== null) setCameFrom(null);
    const at = to ?? back ?? sameMoment(from, shown, position().time);
    moveTo(at);
    const focus = proposedShown ? review!.focus : { changeset: null, proposal: null };
    invoke("project_play", { ...focus, at }).catch((e) => setError(String(e)));
  }, [main, session, on, shown, proposedShown, reviewKey, review, making, picked, setCameFrom]);
  // A thumbnail is the picture at one moment, however it came to be shown.
  useEffect(() => {
    if (!main || !still || !playable || Math.abs(position().time - MOMENT) < 1e-3) return;
    moveTo(MOMENT);
    invoke("preview_seek", { time: MOMENT }).catch(fail);
  }, [main, still, playable, shown, fail]);
  useEffect(() => {
    if (!main) return;
    const asked = listen<Focus>(SHOW_PROPOSAL, (e) => {
      setPage("edit");
      // Its own timeline first, if there still is one.
      const { snapshot, openTimeline } = latest.current;
      const changeset = snapshot?.changesets.find((c) => c.id === e.payload.changeset);
      if (changeset && !changeset.makes && (changeset.on === null || snapshot!.project.shorts.some((s) => s.id === changeset.on))) openTimeline(changeset.on);
      showReview(e.payload);
    });
    return () => {
      asked.then((f) => f());
    };
  }, [main, showReview]);

  useEffect(() => {
    if (!error) return;
    const timer = setTimeout(() => setError(null), 6000);
    return () => clearTimeout(timer);
  }, [error]);

  // Snapshots can arrive out of order (the first fetch races the change
  // events): keep only the newest.
  const applySnapshot = useCallback((next: Snapshot) => setSnapshot((current) => (current && next.seq < current.seq ? current : next)), []);
  // A different project starts with nothing selected, even if its clip ids
  // happen to match the old one's.
  useNewSession(session, () => {
    setSelection(new Set());
    setBinPicked(null);
    setMarks(NO_MARKS);
    setOpening(null);
  });

  // Drop selected clips that an edit (or undo) removed.
  useEffect(() => {
    if (!main || !project) return;
    const ids = new Set(project.tracks.flatMap((t) => t.clips.map((c) => c.id)));
    setSelection((s) => {
      const kept = new Set([...s].filter((id) => ids.has(id)));
      return kept.size === s.size ? s : kept;
    });
  }, [main, project, setSelection]);

  // What was typed just before the window closes is kept.
  useEffect(() => {
    if (panel !== "script") return;
    const closing = getCurrentWindow().onCloseRequested(flushScript);
    return () => {
      closing.then((f) => f());
    };
  }, [panel]);

  useEffect(() => {
    if (!main) return;
    getCurrentWindow()
      .setTitle(`${name}${snapshot?.dirty ? " (edited)" : ""} — Montague`)
      .catch(() => {});
  }, [main, name, snapshot?.dirty]);

  // Loop over the marked range, or the whole timeline when unmarked.
  useEffect(() => {
    if (!main) return;
    // The marks are on the timeline as it is.
    const start = proposedShown ? 0 : (marks.in ?? 0);
    const end = proposedShown ? shownDuration : Math.min(marks.out ?? shownDuration, shownDuration);
    const range = looping && !voicing && end > start ? [start, end] : null;
    invoke("preview_set_loop", { range }).catch(fail);
  }, [main, looping, voicing === null, marks, shownDuration, proposedShown, fail]);

  useEffect(() => {
    if (main) invoke("proxy_set_enabled", { enabled: useProxies }).catch(fail);
  }, [main, useProxies, fail]);
  const [keepFonts] = useKeepFonts();
  useEffect(() => {
    if (main) invoke("fonts_keep", { on: keepFonts }).catch(fail);
  }, [main, keepFonts, fail]);
  const fontsInUse = useMemo(() => fontsIn(project), [project]);

  useEffect(() => {
    if (main) invoke("preview_set_speed", { speed: voicing ? 1 : speed }).catch(fail);
  }, [main, speed, voicing === null, fail]);

  // The backend only knows one number: mute is volume 0.
  const silenced = voicing?.mute ?? false;
  useEffect(() => {
    if (!main) return;
    invoke("preview_set_volume", { volume: audio.muted || silenced ? 0 : audio.volume }).catch(fail);
    try {
      localStorage.setItem(AUDIO_PREFS_KEY, JSON.stringify(audio));
    } catch {
      // Not remembered across launches; still applied.
    }
  }, [main, audio, silenced, fail]);

  // Unmuting from a volume of 0 would stay silent, so restore full volume.
  const toggleMute = useCallback(
    () => setAudio((a) => (a.volume === 0 ? { volume: 1, muted: false } : { ...a, muted: !a.muted })),
    [setAudio],
  );

  useEffect(() => {
    const host = listen<string>("preview://host", (e) => setPreviewHost(e.payload));
    host
      .then(() => invoke<string>("preview_host"))
      .then(setPreviewHost)
      .catch(fail);
    return () => {
      host.then((f) => f());
    };
  }, [fail]);

  // The Script page covers the picture.
  useEffect(() => {
    if (page === "script" && previewHost === "main" && position().playing) invoke("preview_pause").catch(fail);
  }, [page, previewHost, fail]);

  // Keep the native preview view glued to the transparent hole in the page,
  // while the picture is in this window.
  useLayoutEffect(() => {
    if (!main || previewHost !== "main") return;
    if (page === "script") {
      // The Script page is opaque and covers the picture, so it stays where
      // it is: coming back then shows it in place at once, where moving it
      // back would leave a frame of see-through window first.
      return;
    }
    const hole = holeRef.current;
    if (!hole) return;
    const send = () => {
      const r = hole.getBoundingClientRect();
      // Not placed yet.
      if (!r.width || !r.height) return;
      invoke("preview_set_rect", {
        x: r.left,
        y: r.top,
        width: r.width,
        height: r.height,
        scale: window.devicePixelRatio,
        pageHeight: window.innerHeight,
      }).catch(fail);
    };
    const observer = new ResizeObserver(send);
    observer.observe(hole);
    window.addEventListener("resize", send);
    // Panels can move it without changing its size.
    window.addEventListener(PANELS, send);
    send();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", send);
      window.removeEventListener(PANELS, send);
    };
  }, [main, fail, previewHost, page, away]);

  /// Asks before throwing away unsaved changes.
  const confirmDiscard = useCallback(async () => {
    if (!latest.current.snapshot?.dirty) return true;
    return ask("Your changes to this project haven't been saved. Discard them?", {
      title: "Unsaved changes",
      kind: "warning",
      okLabel: "Discard",
      cancelLabel: "Cancel",
    });
  }, []);

  const newProject = useCallback(async () => {
    if (await confirmDiscard()) await invoke("project_new").catch(fail);
  }, [confirmDiscard, fail]);

  const openProjectAt = useCallback(
    async (path: string) => {
      if (await confirmDiscard()) await invoke("project_open", { path }).catch(fail);
    },
    [confirmDiscard, fail],
  );

  const openProject = useCallback(async () => {
    const path = await open({ directory: true, title: "Open a .montague project folder" });
    if (typeof path === "string") await openProjectAt(path);
  }, [openProjectAt]);

  const saveAs = useCallback(async () => {
    const path = await save({ title: "Save Project", defaultPath: `${latest.current.name}.montague` });
    if (path) await invoke("project_save", { path }).catch(fail);
  }, [fail]);

  const saveProject = useCallback(async () => {
    if (latest.current.snapshot?.path) await invoke("project_save", { path: null }).catch(fail);
    else await saveAs();
  }, [saveAs, fail]);

  const importPaths = useCallback(
    (paths: string[], over?: number, unplaced = false) => invoke("project_import", { paths, over: over ?? null, unplaced }).catch(fail),
    [fail],
  );

  /// Adds files to the project without putting them on the timeline.
  const importUnplaced = async () => {
    const paths = await pickMedia("Add to the Project");
    if (paths && paths.length) await importPaths(paths, undefined, true);
  };

  const pickMedia = (title: string) =>
    open({ multiple: true, title, filters: [{ name: "Video, audio and images", extensions: MEDIA_EXTENSIONS }] });

  const importMedia = useCallback(async () => {
    const paths = await pickMedia("Import Media");
    if (paths && paths.length) await importPaths(paths);
  }, [importPaths]);

  /// Imports over what is on the timeline at the playhead, moving nothing.
  const importOnTop = async () => {
    // The playhead may be on the timeline as proposed.
    if (showCurrent()) return;
    const at = position().time;
    const paths = await pickMedia("Add on Top");
    if (paths && paths.length) await importPaths(paths, at);
  };

  /// Changes the project's settings, bringing back the timeline as it is if
  /// a proposed one is shown.
  const setFormat = (change: Edit) => {
    showCurrent();
    invoke("project_edit", { edit: change }).catch(fail);
  };

  /// Notes where the playhead is before another timeline takes this one's
  /// place, stops playing it, and says which is coming.
  const leave = (to: number | null | "new") => {
    const { opening, snapshot } = latest.current;
    const key = leftKey(snapshot?.session ?? null, snapshot?.project.on ?? null);
    // With one still on its way, this one's has been noted.
    if (!opening) setLeft((l) => ({ ...l, [key]: { ...l[key], at: latest.current.cameFrom ?? position().time } }));
    setOpening({ to });
    if (position().playing) invoke("preview_pause").catch(fail);
  };
  const notLeft = (e: unknown) => {
    setOpening(null);
    fail(e);
  };
  /// Opens a timeline where it was left.
  const openTimeline = (to: number | null) => {
    const { opening, snapshot, left, making } = latest.current;
    if (making) showCurrent();
    if (to === (opening ? opening.to : (snapshot?.project.on ?? null))) return;
    const thumbnail = snapshot?.project.shorts.some((s) => s.id === to && s.thumbnail);
    const at = thumbnail ? MOMENT : (left[leftKey(snapshot?.session ?? null, to)]?.at ?? 0);
    leave(to);
    setOpening({ to, at });
    invoke("timeline_open", { short: to, at }).then(() => moveTo(at), notLeft);
  };
  const newShort = () => {
    showCurrent();
    leave("new");
    invoke("project_edit", { edit: { kind: "addShort", name: null } }).catch(notLeft);
  };
  /// Makes a thumbnail of the frame at the playhead, or on one, a copy.
  const newThumbnail = () => {
    // The playhead may be on the timeline as proposed.
    if (showCurrent()) return;
    const { project } = latest.current.snapshot ?? {};
    const from = onThumbnail(project) ? { like: project!.on } : { at: position().time };
    leave("new");
    invoke("project_edit", { edit: { kind: "makeThumbnail", name: null, ...from } satisfies Edit }).catch(notLeft);
  };
  /// Has the framing of these clips go with the face, or stops looking.
  const follow = (clips: number[] | null) => {
    if (!clips) return void invoke("framing_follow_stop").catch(fail);
    if (following !== null) return;
    setNotice(null);
    setFollowing(0);
    invoke<number>("framing_follow", { clips })
      .then((without) => without > 0 && setNotice(`${without === 1 ? "One clip has" : `${without} clips have`} no face to follow, and stayed as ${without === 1 ? "it was" : "they were"}.`), fail)
      .finally(() => setFollowing(null));
  };
  /// Makes an edit that cuts out what `clip`'s picture is of, once that is
  /// found. The first look since the app started takes a few seconds.
  const cutOut = (clip: number, then: Edit) => {
    if (finding) return;
    setNotice(null);
    setFinding(true);
    invoke<boolean>("cut_out_finds", { clip })
      .then((found) => (found ? edit(then) : setNotice("Nothing in that picture stands out enough to cut out. Try another frame.")), fail)
      .finally(() => setFinding(false));
  };
  /// Makes a short from the marked part of the full video.
  const makeShort = () => {
    if (!latest.current.marked) return;
    const { marks, snapshot } = latest.current;
    const whole = projectDuration(snapshot!.project);
    const range = [marks.in ?? 0, Math.min(marks.out ?? whole, whole)];
    showCurrent();
    setNotice(null);
    leave("new");
    invoke<Made>("short_make", { ranges: [range] }).then(({ length, scenes }) => {
      const about = [
        scenes.length > 0 && `Left out ${scenes.length > 1 ? "the scenes" : "the scene"} ${scenes.map((s) => `“${s}”`).join(", ")}, drawn for the full video's shape.`,
        length > LONGEST_SHORT && "It is over 3 minutes, which is too long for a YouTube short.",
      ].filter(Boolean);
      if (about.length) setNotice(about.join(" "));
    }, notLeft);
  };
  const renameShort = (short: number, name: string) => invoke("project_edit", { edit: { kind: "renameShort", short, name } }).catch(fail);
  const removeShort = (short: number) => {
    // The open one gives way to the full video.
    const open = short === latest.current.snapshot?.project.on;
    if (open) {
      showCurrent();
      leave(null);
    }
    invoke("project_edit", { edit: { kind: "removeShort", short } }).catch(open ? notLeft : fail);
  };

  /// Puts one of the project's files on the timeline.
  const placeMedia = (media: number, how: "end" | "insert" | "over") => {
    // The playhead may be on the timeline as proposed.
    if (showCurrent()) return;
    edit({ kind: "placeMedia", media, at: how === "end" ? undefined : position().time, insert: how === "insert" });
  };

  /// Something held over the timeline from the media panel, until it's let
  /// go.
  const [carried, setCarried] = useState<{ item: Carried; x: number; y: number; drop: Drop | null } | null>(null);
  const dropping = useMemo(() => (carried?.drop ? { ...carried.drop, item: carried.item } : null), [carried]);
  const dropAt = useRef<((x: number, y: number, item: Carried) => Drop | null) | null>(null);
  /// The same, dragged between windows.
  const [crossing, setCrossing] = useShared<Carry | null>("carry", null);
  const hasTimeline = panel === "timeline" || (main && page === "edit" && !away.includes("timeline"));
  const land = (item: Carried, to: Drop) => {
    if (item.kind === "media") edit({ kind: "placeMedia", media: item.media.id, at: to.at, track: to.track ?? undefined });
    else if (item.kind === "title") addTitle(item.style, to.at);
    else if (to.join) addTransition(item.transition, to.join);
  };
  useCarryIn(crossing, hasTimeline, (at) => {
    const drop = at ? (dropAt.current?.(at.x, at.y, at.item) ?? null) : null;
    setCarried(at && drop && !at.done ? { item: at.item, x: at.x, y: at.y, drop } : null);
    if (!at?.done) return;
    setCrossing(null);
    if (drop) land(at.item, drop);
  });
  const carry = (e: React.PointerEvent, item: Carried) => {
    if (e.button !== 0) return;
    const [x0, y0, pointer] = [e.clientX, e.clientY, e.pointerId];
    let drop: Drop | null | undefined;
    let outside: Carry | null = null;
    const move = (m: PointerEvent) => {
      if (m.pointerId !== pointer) return;
      // Let go of where the page couldn't see it.
      if (!(m.buttons & 1)) return finish(null);
      if (drop === undefined && Math.hypot(m.clientX - x0, m.clientY - y0) < 4) return;
      drop = dropAt.current?.(m.clientX, m.clientY, item) ?? null;
      setCarried({ item, x: m.clientX, y: m.clientY, drop });
      // Past this window's edge, one with the timeline may be under it.
      const inside = m.clientX >= 0 && m.clientY >= 0 && m.clientX < window.innerWidth && m.clientY < window.innerHeight;
      outside = CARRIES && !hasTimeline && !inside ? { item, x: m.screenX, y: m.screenY, done: false } : null;
      setCrossing(outside);
    };
    const finish = (to: Drop | null | undefined) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      setCarried(null);
      setCrossing(null);
      if (to) land(item, to);
    };
    const up = (u: PointerEvent) => {
      if (u.pointerId !== pointer) return;
      const over = outside;
      finish(drop);
      if (over) setCrossing({ ...over, done: true });
    };
    const cancel = (c: PointerEvent) => c.pointerId === pointer && finish(null);
    const key = (k: KeyboardEvent) => {
      if (k.key !== "Escape" || drop === undefined) return;
      k.preventDefault();
      k.stopPropagation();
      finish(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };

  /// The project's files that aren't where they were. Looked for again when
  /// the files change, and when the window comes back to the front.
  const [missing, setMissing] = useState<Set<number>>(new Set());
  const files = useMemo(
    () => Object.values(snapshot?.project.media ?? {}).map((m) => `${m.id} ${m.path}`).sort().join("\n"),
    [snapshot?.project.media],
  );
  const missingBefore = useRef(missing);
  useEffect(() => {
    let current = true;
    const look = () =>
      invoke<number[]>("media_missing")
        .then((ids) => {
          if (!current) return;
          const now = new Set(ids);
          const media = latest.current.snapshot?.project.media ?? {};
          const back = [...missingBefore.current].filter((id) => !now.has(id) && media[String(id)]);
          for (const id of back) retryMedia(media[String(id)].path);
          if (main && back.length) invoke("media_found").catch(() => {});
          missingBefore.current = now;
          setMissing(now);
        })
        .catch(() => {});
    look();
    window.addEventListener("focus", look);
    return () => {
      current = false;
      window.removeEventListener("focus", look);
    };
  }, [files, snapshot?.session]);

  const relink = async (media: Media) => {
    const path = await open({ title: `Find ${baseName(media.path)}`, filters: [{ name: "Video, audio and images", extensions: MEDIA_EXTENSIONS }] });
    if (typeof path === "string") await invoke("media_relink", { media: media.id, path }).catch(fail);
  };

  /// Exports every short into a folder.
  const exportShorts = async (options: ExportOptions) => {
    const dir = await open({ title: "Export All Shorts To", directory: true });
    if (typeof dir !== "string") return;
    const start = async (replace: boolean) => {
      setExported(null);
      setExporting(0);
      const there = await invoke<string[]>("shorts_export", { dir, options, replace }).catch((e) => {
        setExporting(null);
        throw e;
      });
      // It asks before it starts.
      if (there.length) setExporting(null);
      return there;
    };
    try {
      const there = await start(false);
      if (there.length) {
        const names = there.length > 5 ? [...there.slice(0, 5), `and ${there.length - 5} more`] : there;
        const replace = await ask(`That folder already has:\n${names.join("\n")}\n\nReplace ${there.length > 1 ? "them" : "it"}?`, { title: "Replace files", kind: "warning", okLabel: "Replace" });
        if (!replace) return;
        await start(true);
      }
      setDialog(null);
    } catch (e) {
      fail(e);
    }
  };

  /// Saves the open thumbnail as a picture.
  const exportThumbnail = async () => {
    if (showCurrent() || !latest.current.hasClips) return;
    const { project } = latest.current.snapshot!;
    const path = await save({
      title: "Export Thumbnail",
      defaultPath: `${project.shorts.find((s) => s.id === project.on)!.name.replace(/[\\/:]/g, "-")}.jpg`,
      filters: [
        { name: "JPEG", extensions: ["jpg", "jpeg"] },
        { name: "PNG", extensions: ["png"] },
      ],
    });
    if (!path) return;
    // The dialog asked about replacing the name it gave, not another.
    if (!/\.(jpe?g|png)$/i.test(path)) return setError("End the file's name in .jpg or .png.");
    setExported(null);
    setNotice(null);
    try {
      const { path: at, large } = await invoke<{ path: string; bytes: number; large: boolean }>("thumbnail_export", { path });
      setExported({ path: at, frames: 1, width: project.settings.width, height: project.settings.height, encoder: "", subtitles: null, count: 1 });
      if (large) setNotice("It is over 2 MB, which YouTube may turn down. A JPEG is smaller.");
    } catch (e) {
      fail(e);
    }
  };

  const exportVideo = useCallback(async (options: ExportOptions, all: boolean) => {
    if (!latest.current.hasClips || latest.current.exporting !== null) return;
    if (all) return exportShorts(options);
    const { name, extension } = EXPORT_FORMATS[options.format];
    const short = latest.current.snapshot?.project.shorts.find((s) => s.id === latest.current.snapshot?.project.on);
    const path = await save({
      title: "Export",
      // A short goes by its own name, without what a file's can't have.
      defaultPath: `${short?.name.replace(/[\\/:]/g, "-") ?? latest.current.name}.${extension}`,
      filters: [{ name, extensions: [extension] }],
    });
    if (!path) return;
    setDialog(null);
    setExported(null);
    setExporting(0);
    // The save dialog asked about replacing the name it gave, not another.
    const named = path.toLowerCase().endsWith(`.${extension}`);
    await invoke("project_export", { path: named ? path : `${path}.${extension}`, options, replace: named }).catch((e) => {
      setExporting(null);
      fail(e);
    });
  }, [fail]);

  // Marks snap to the frame on screen. A start after the end (or the
  // reverse) clears the other mark, as in other editors.
  const frameTime = () => Math.round(position().time * latest.current.fps) / latest.current.fps;
  // The marks are on the timeline as it is, so they bring it back too.
  const markIn = () => {
    if (showCurrent()) return;
    const t = frameTime();
    setMarks((m) => ({ in: t, out: m.out !== null && m.out > t ? m.out : null }));
  };
  const markOut = () => {
    if (showCurrent()) return;
    const t = frameTime();
    setMarks((m) => ({ out: t, in: m.in !== null && m.in < t ? m.in : null }));
  };
  const clearMarks = () => setMarks(NO_MARKS);
  const goToMark = (which: "in" | "out") => {
    const t = latest.current.marks[which];
    if (t !== null && !showCurrent(t)) latest.current.seekTo(t);
  };

  const edit = useCallback(
    (edit: Edit) => {
      // The clips to edit aren't on screen yet: a second press does it.
      if (showCurrent()) return;
      invoke("project_edit", { edit }).catch(fail);
    },
    [fail, showCurrent],
  );
  const selected = () => [...latest.current.selection];
  const split = () => edit({ kind: "split", at: position().time, clips: selected() });
  const removeZoom = () => {
    const { zoom, snapshot, proposedShown } = latest.current;
    const on = proposedShown ? null : pickedZoom(snapshot?.project, zoom);
    if (!on) return false;
    edit(setZooms(snapshot!.project, on.clip, zoomsOf(on.clip).filter((_, i) => i !== on.index)));
    setZoomed(null);
    return true;
  };
  const remove = (ripple: boolean) => {
    if (latest.current.selection.size) edit({ kind: "delete", clips: selected(), ripple });
  };
  /// The selected clips as copied, or null when nothing is selected.
  const copied = (): Copied[] | null => {
    const { selection, snapshot } = latest.current;
    const clips = (snapshot?.project.tracks ?? []).flatMap((t) =>
      t.clips.filter((c) => selection.has(c.id)).map((clip) => ({ track: t.id, kind: t.kind, clip })),
    );
    return clips.length ? clips : null;
  };
  /// Copied clips, and the session their media belongs to.
  const [clipboard, setClipboard] = useShared<{ session: number; clips: Copied[] } | null>("clipboard", null);
  const copy = () => {
    const clips = copied();
    if (clips) setClipboard({ session: latest.current.snapshot!.session, clips });
    return clips !== null;
  };
  const cut = () => copy() && remove(false);
  const paste = (insert: boolean) => {
    const held = clipboard;
    if (held && held.session === latest.current.snapshot?.session)
      edit({ kind: "paste", clips: held.clips, at: position().time, insert });
  };
  /// A copy straight after the selection, moving what follows along.
  const duplicate = () => {
    const clips = copied();
    if (clips) edit({ kind: "paste", clips, at: Math.max(...clips.map(({ clip }) => secs(clip.start + clip.duration))), insert: true });
  };
  const selectAll = () => {
    const tracks = latest.current.snapshot?.project.tracks ?? [];
    setSelection(new Set(tracks.filter((t) => !t.locked).flatMap((t) => t.clips.map((c) => c.id))));
  };
  /// The titles and cards there were when one was added, to select the new
  /// one.
  const adding = useRef<Set<number> | null>(null);
  const titleIds = (p: Project | undefined) => (p?.tracks ?? []).flatMap((t) => t.clips.filter(isDrawn).map((c) => c.id));

  // Another timeline has its own range and loop, and none of this one's
  // clips. It may have been opened from here, or by Undo and Redo.
  const openOne = useRef<{ session: number | null; on: number | null } | null>(null);
  useLayoutEffect(() => {
    if (!main || !project) return;
    const before = openOne.current;
    openOne.current = { session, on };
    if (before?.session !== session || before.on === on) return;
    const [from, to] = [leftKey(session, before.on), leftKey(session, on)];
    const there = left[to];
    const at = opening ? left[from]?.at : (cameFrom ?? position().time);
    arrived.current = onThumbnail(project) ? MOMENT : (there?.at ?? 0);
    // An edit or Undo opened it, with the playhead where this one's was.
    if (opening?.at === undefined) {
      moveTo(arrived.current);
      invoke("preview_seek", { time: arrived.current }).catch(fail);
    }
    setLeft((l) => ({ ...l, [from]: { at, marks, looping } }));
    setMarks(there?.marks ?? NO_MARKS);
    setLooping(there?.looping ?? false);
    setSelection(new Set());
    adding.current = null;
    if (opening && (opening.to === on || opening.to === "new")) setOpening(null);
    // The rest are read as they are when the timeline changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [main, project, session, on]);
  const addTitle = (style: WordsKind = "title", at = position().time) => {
    if (!latest.current.proposedShown) adding.current = new Set(titleIds(latest.current.snapshot?.project));
    const template = templateOf(style);
    // The photo picked in the media, if one is.
    const photo = template === "photo" && binPicked !== null && latest.current.snapshot?.project.media[String(binPicked)]?.still ? binPicked : null;
    edit(template ? { kind: "addCard", at, template, ...(photo !== null && { card: { picture: photo } }) } : { kind: "addTitle", at, style: style as TitleStyle, ...(style === "title" && onThumbnail(latest.current.snapshot?.project) && { title: BIG }) });
  };
  const addTransition = (kind: Transition["kind"], { clip, edge }: Pick<Join, "clip" | "edge">) => {
    if (proposedShown) return void showCurrent();
    edit({ kind: "setTransition", clips: [clip], edge, transition: { kind } });
    showTransition(clip, edge);
  };
  /// At the cut nearest the playhead, of the selected clips if there are any.
  const transitionAtPlayhead = (kind: Transition["kind"]) => {
    const { snapshot, selection } = latest.current;
    const join = nearestJoin((snapshot?.project.tracks ?? []).filter((t) => suits(kind, t)), position().time * FLICKS_PER_SECOND, selection);
    if (join) addTransition(kind, join);
    else setError("There is no clip to add a transition to.");
  };
  const transitionEverywhere = (kind: Transition["kind"]) => {
    const { snapshot, selection } = latest.current;
    const clips = joined((snapshot?.project.tracks ?? []).filter((t) => suits(kind, t)), selection);
    if (clips.length) edit({ kind: "setTransition", clips, edge: "start", transition: { kind } });
    else setError(selection.size ? "None of the selected clips follows right on from another." : "No clip follows right on from another.");
  };
  useEffect(() => {
    const added = adding.current && titleIds(project).filter((id) => !adding.current!.has(id));
    if (!added?.length) return;
    adding.current = null;
    setSelection(new Set(added));
    // A card is still coming on where it starts, with little to see.
    const card = project!.tracks.flatMap((t) => t.clips).find((c) => c.card && added.includes(c.id));
    if (card && !position().playing) latest.current.seekTo(secs(card.start + card.duration / 2));
    // To write in it.
    openSide("inspector");
  }, [project, openSide]);
  /// Makes the subtitles, or brings them up to date with the cut.
  const updateSubtitles = async () => {
    if (showCurrent()) return;
    const track = latest.current.snapshot?.project.tracks.find((t) => t.subtitles);
    // Asked for once every line has been deleted, they are all wanted back.
    await invoke("subtitles_update", { fresh: track !== undefined && !track.clips.length }).catch(fail);
  };
  /// Holds the frame at the playhead: the selected clip's when it is there.
  const freeze = () => {
    const { snapshot: s, selection: ids } = latest.current;
    const p = position();
    const at = Math.round(p.time * FLICKS_PER_SECOND);
    const clip = s?.project.tracks.filter((t) => t.kind === "video").flatMap((t) => t.clips).find((c) => ids.has(c.id) && c.start <= at && at < c.start + c.duration);
    const moves = clip && !isDrawn(clip) && clip.speed !== 0 && !s!.project.media[String(clip.media)]?.still;
    edit({ kind: "freeze", at: p.time, clip: moves ? clip.id : null });
  };
  const selectedClips = () => (latest.current.snapshot?.project.tracks ?? []).flatMap((t) => t.clips.filter((c) => latest.current.selection.has(c.id)).map((clip) => ({ clip, kind: t.kind })));
  /// Adds a keyframe at the playhead for what already changes, or else for
  /// where the picture is and how big, or how loud the sound; or takes the
  /// one there away.
  const keyframe = () => {
    const on = selectedClips().filter(({ clip: c }) => c.start <= position().time * FLICKS_PER_SECOND + 1 && position().time * FLICKS_PER_SECOND < c.start + c.duration - 1);
    if (!on.length) return setError("Select a clip under the playhead to add a keyframe to it.");
    const has = [...new Set(on.flatMap(({ clip }) => Object.keys(clip.keys ?? {}) as Prop[]))];
    const props: Prop[] = has.length ? has : on.some(({ kind }) => kind === "video") ? ["x", "y", "scale"] : ["gain"];
    edit({ kind: "key", clips: on.map(({ clip }) => clip.id), props, at: position().time });
  };
  /// To the next keyframe of the selected clips, or of any with none selected.
  const toKeyframe = (step: 1 | -1) => {
    const { snapshot, selection, fps } = latest.current;
    const clips = selection.size ? selectedClips().map(({ clip }) => clip) : (snapshot?.project.tracks ?? []).flatMap((t) => t.clips);
    const now = position().time;
    const times = clips.flatMap((c) => keyTimes(c).map((at) => secs(c.start + at))).filter((t) => (t - now) * step > 0.51 / fps);
    if (times.length) latest.current.seekTo(step > 0 ? Math.min(...times) : Math.max(...times));
  };
  /// Moves the selected clips by frames, or what they show.
  const nudge = (frames: number, slip: boolean) => {
    if (latest.current.selection.size && !latest.current.still) edit({ kind: "nudge", clips: selected(), frames, slip });
  };
  /// Marks the moment at the playhead. While it's paused its name can be
  /// typed at once, and with a marker there already, that one's.
  const addMarker = () => {
    if (showCurrent()) return;
    const { snapshot, fps } = latest.current;
    if (!snapshot) return;
    const at = frameTime();
    const { project } = snapshot;
    const here = project.markers.find((m) => isOwn(m) && markerTimes(project, m).some((t) => Math.abs(secs(t) - at) < 0.5 / fps));
    if (here) return setNaming(here.id);
    unnamed.current = position().playing ? null : new Set(project.markers.map((m) => m.id));
    invoke("project_edit", { edit: { kind: "addMarker", at } satisfies Edit }).catch((e) => {
      unnamed.current = null;
      fail(e);
    });
  };
  /// Opens the voice-over bar, or with it open, records or stops.
  const voiceOver = () => {
    if (!main && panel !== "timeline") return inMain("voice_over");
    if (main && away.includes("timeline")) openPanel("timeline");
    if (voiceShown) return void emit(VOICE).catch(fail);
    showCurrent();
    setVoiceShown(true);
  };
  const toMarker = (step: 1 | -1) => {
    const { shown, fps } = latest.current;
    if (!shown) return;
    const now = position().time;
    const times = shown.markers.flatMap((m) => markerTimes(shown, m).map(secs)).filter((t) => (t - now) * step > 0.51 / fps);
    if (times.length) latest.current.seekTo(step > 0 ? Math.min(...times) : Math.max(...times));
  };
  const onTake = useCallback((clip: number) => setSelection(new Set([clip])), [setSelection]);
  const detachSound = () => edit({ kind: "detachSound", clips: selected() });
  // While the script editor has focus, Undo and Redo are its own: finer
  // steps than the project's, and they never touch the timeline.
  const history = (step: "undo" | "redo") => {
    if (editorUndo(step)) return;
    showCurrent();
    invoke(`project_${step}`).catch(fail);
  };
  const undo = () => history("undo");
  const redo = () => history("redo");

  const togglePlay = useCallback(() => {
    if (!latest.current.playable || latest.current.still) return;
    invoke(position().playing ? "preview_pause" : "preview_play").catch(fail);
  }, [fail]);

  // J and L play backwards and forwards, faster on each press; K stops.
  const shuttle = useCallback(
    (direction: 1 | -1) => {
      if (!latest.current.playable || latest.current.still) return;
      const { playing, rate } = position();
      invoke("preview_shuttle", { rate: nextShuttleRate(playing, rate, direction) }).catch(fail);
    },
    [fail],
  );

  const seekTo = useCallback(
    (time: number) => {
      if (latest.current.still) return;
      const t = Math.min(Math.max(0, time), latest.current.shownDuration);
      moveTo(t);
      invoke("preview_seek", { time: t }).catch(fail);
    },
    [fail],
  );

  const agentShown = !agentDetached && (page === "edit" ? inFront("agent") : docks.script);
  /// Shows or hides a panel; one in a window of its own comes forward.
  const toggle = (id: "media" | "inspector" | "agent") => {
    if (away.includes(id)) openPanel(id);
    else if (page === "script" && id === "agent") setAgentByScript(!docks.script);
    else if (page === "script" || !inFront(id)) {
      reveal(id);
      setPage("edit");
    } else hide(id);
  };
  const showScript = () => (scriptAway ? openPanel("script") : main ? setPage("script") : inMain("page_script"));
  /// Puts a panel in a window of its own, or back.
  const pop = (t: Panel | "agent") => (away.includes(t) ? void invoke("panel_close", { panel: t }).catch(fail) : openPanel(t));

  // The marker asked for is there: its name can be typed.
  useEffect(() => {
    const added = unnamed.current && snapshot?.project.markers.find((m) => isOwn(m) && !unnamed.current!.has(m.id));
    if (!added) return;
    unnamed.current = null;
    setNaming(added.id);
  }, [snapshot]);

  /// Where the recordings on the timeline are clicked, and those the pointer
  /// is drawn over.
  const { clicks, pointed } = useRecordings(project);
  const recordScreen = () => {
    if (!recordable) return;
    // One microphone at a time.
    setVoiceShown(false);
    setDialog("record");
  };
  const pickZoom = useCallback((zoom: PickedZoom | null) => {
    setZoomed(zoom);
    if (!zoom) return;
    setSelection(new Set([zoom.clip]));
    openSide("inspector");
  }, [openSide, setZoomed, setSelection]);
  /// Zooms in at the playhead: on the selected clip there, or the top one.
  const addZoom = () => {
    if (!project) return;
    const now = position().time;
    const here = zoomable(project).filter(({ clip, track }) => !track.locked && speedOf(clip) !== 0 && now >= secs(clip.start) - 1e-3 && now < secs(clip.start + clip.duration) - 1e-3);
    const clip = (here.find(({ clip }) => selection.has(clip.id)) ?? here[0])?.clip;
    if (!clip) return setError("Put the playhead over a video clip to zoom in on it.");
    const made = withNew(project, clip, now, fps, clicks.get(clip.media));
    if (!made) return setError("It is zoomed in on here already, or there is no room between two zooms.");
    edit(setZooms(project, clip, made.zooms));
    pickZoom({ clip: clip.id, index: made.index });
  };
  const zoomClicks = (clips: number[]) => {
    if (showCurrent()) return;
    setZoomed(null);
    invoke("zoom_on_clicks", { clips }).catch(fail);
  };
  /// The recordings that are selected, or all of them.
  const zoomOnClicks = () => {
    if (!project) return;
    const all = zoomable(project).filter(({ clip, track }) => !track.locked && clicks.has(clip.media)).map(({ clip }) => clip.id);
    const some = all.filter((id) => selection.has(id));
    if (all.length) zoomClicks(some.length ? some : all);
  };
  // Handlers read the latest state through a ref, so listeners are attached
  // once instead of on every position update.
  const actions: Record<string, () => unknown> = {
    new: newProject,
    open: openProject,
    save: saveProject,
    save_as: saveAs,
    import: importMedia,
    import_on_top: importOnTop,
    add_title: () => addTitle(),
    make_subtitles: () => {
      setBinTab("subtitles");
      if (main && away.includes("media")) openPanel("media");
      else if (main) reveal("media");
      updateSubtitles();
    },
    // These show over the main window's page.
    export: () => onThumbnail(latest.current.snapshot?.project) ? exportThumbnail() : latest.current.hasClips && latest.current.exporting === null && setDialog("export"),
    project_settings: () => setDialog("project"),
    record_screen: recordScreen,
    undo,
    redo,
    split,
    add_zoom: addZoom,
    zoom_on_clicks: zoomOnClicks,
    // The zoom that is picked, before the clip it is on.
    delete: () => removeZoom() || remove(false),
    ripple_delete: () => remove(true),
    detach_sound: detachSound,
    freeze,
    keyframe,
    next_keyframe: () => toKeyframe(1),
    previous_keyframe: () => toKeyframe(-1),
    nudge_left: () => nudge(-1, false),
    nudge_right: () => nudge(1, false),
    slip_left: () => nudge(-1, true),
    slip_right: () => nudge(1, true),
    add_marker: addMarker,
    voice_over: voiceOver,
    next_marker: () => toMarker(1),
    previous_marker: () => toMarker(-1),
    copy,
    cut,
    paste: () => paste(false),
    paste_insert: () => paste(true),
    duplicate,
    select_all: selectAll,
    mark_in: markIn,
    mark_out: markOut,
    clear_marks: clearMarks,
    go_in: () => goToMark("in"),
    go_out: () => goToMark("out"),
    toggle_loop: () => setLooping((l) => !l),
    toggle_proxies: () => setUseProxies(!latest.current.useProxies),
    settings: () => setSettings((s) => s ?? "Appearance"),
    settings_speech: () => setSettings("Speech"),
    toggle_safe_areas: () => setSafeAreas(!latest.current.safeAreas),
    palette: () => {
      // Asked for from a window without one of its own.
      if (!document.hasFocus()) getCurrentWindow().setFocus().catch(() => {});
      setDialog((d) => (d === "palette" ? null : (d ?? "palette")));
    },
    play: togglePlay,
    mute: toggleMute,
    add_video_track: () => edit({ kind: "addTrack", track: "video" }),
    add_audio_track: () => edit({ kind: "addTrack", track: "audio" }),
    new_short: newShort,
    make_short: makeShort,
    new_thumbnail: newThumbnail,
    suggest_thumbnails: () => suggestThumbnails(),
    find_shorts: () => findShorts(),
    delete_short: () => {
      const short = latest.current.snapshot?.project.on;
      if (short !== undefined) removeShort(short);
    },
    page_script: showScript,
    page_edit: () => (main ? setPage("edit") : inMain("page_edit")),
    layout_edit: () => arrange(LAYOUTS[0]),
    layout_left: () => arrange(LAYOUTS[1]),
    layout_both: () => arrange(LAYOUTS[2]),
    layout_colour: () => arrange(LAYOUTS[3]),
    layout_preview: () => arrange(LAYOUTS[4]),
    layout_timeline: () => arrange(BIG_TIMELINE),
    layouts: () => {
      setPage("edit");
      setMoving((m) => m ?? ["inspector"]);
    },
    show_media: () => toggle("media"),
    show_inspector: () => toggle("inspector"),
    show_agent: () => toggle("agent"),
    pop_media: () => pop("media"),
    pop_inspector: () => pop("inspector"),
    pop_agent: () => pop("agent"),
    pop_timeline: () => pop("timeline"),
    pop_script: () => pop("script"),
    pop_preview: () => invoke(previewHost === "main" ? "preview_detach" : "preview_attach").catch(fail),
  };
  if (still) for (const id of NOT_ON_THUMBNAILS) actions[id] = () => {};
  /// Runs an action in the main window, in front.
  const inMain = (action: string) => {
    emitTo("main", "menu", action)
      .then(() => Window.getByLabel("main"))
      .then((w) => w?.setFocus())
      .catch(fail);
  };
  const latest = useRef({ zoom, voicing, shown, nudge, snapshot, selection, hasClips, fps, name, actions, togglePlay, shuttle, seekTo, toggleMute, openProjectAt, importPaths, exporting, marks, writing, useProxies, safeAreas, settings, dialog, covered, proposedShown, reviewKey, playable, shownDuration, left, opening, openTimeline, marked, making, cameFrom, still });
  latest.current = { zoom, voicing, shown, nudge, snapshot, selection, hasClips, fps, name, actions, togglePlay, shuttle, seekTo, toggleMute, openProjectAt, importPaths, exporting, marks, writing, useProxies, safeAreas, settings, dialog, covered, proposedShown, reviewKey, playable, shownDuration, left, opening, openTimeline, marked, making, cameFrom, still };

  useEffect(() => {
    const changes = listen<Snapshot>("project://changed", (e) => applySnapshot(e.payload));
    // Fetch once listening, so no change falls between the two.
    changes
      .then(() => invoke<Snapshot>("project_snapshot"))
      .then(applySnapshot)
      .then(() => (main ? offerRecovery() : undefined))
      .catch(fail);
    const proxyEvents = listen<ProxyEvent>("proxy://status", (e) => {
      const { original, ...status } = e.payload;
      setProxies((p) => ({ ...p, [original]: status }));
      // Quicker to read, and exact.
      if (status.state === "ready") refreshPictures(original);
    });
    proxyEvents
      .then(() => invoke<ProxyEvent[]>("proxy_statuses"))
      .then((all) => {
        const fetched = Object.fromEntries(all.map(({ original, ...status }) => [original, status as ProxyStatus]));
        // Events that came in meanwhile are at least as new.
        setProxies((p) => ({ ...fetched, ...p }));
      })
      .catch(fail);
    const unlisten = [
      changes,
      listen<Position>("preview://position", (e) => setPosition(e.payload)),
      // Those the backend sends this window, not the ones for another.
      getCurrentWindow().listen<string>("menu", (e) => {
        if (!main && DIALOG_ACTIONS.has(e.payload)) return inMain(e.payload);
        // Only its own command stops it.
        if (latest.current.voicing && e.payload !== "voice_over") return;
        if (!main && latest.current.covered && !latest.current.voicing) return;
        if (latest.current.writing && TIMELINE_ACTIONS.has(e.payload)) return;
        // Settings sits over the page; edits wait until it's closed.
        if (latest.current.dialog && e.payload !== "palette") return;
        if (latest.current.settings && e.payload !== "settings" && e.payload !== "toggle_proxies") return;
        latest.current.actions[e.payload]?.();
      }),
      proxyEvents,
      getCurrentWebview().onDragDropEvent((e) => {
        if (e.payload.type !== "drop") return;
        const paths = e.payload.paths;
        const project = paths.find((p) => /\.montague\/?$/.test(p));
        if (project) latest.current.openProjectAt(project);
        else if (paths.length && paths.every((p) => FONT_FILE.test(p))) {
          invoke<string[]>("fonts_add", { paths }).then((names) => setNotice(`Added ${names.join(", ")}`), fail);
        } else if (paths.length) {
          // Onto the project's files, they only join those.
          const at = e.payload.position.toLogical(window.devicePixelRatio);
          const unplaced = document.elementFromPoint(at.x, at.y)?.closest(".bin") != null;
          latest.current.importPaths(paths, undefined, unplaced);
        }
      }),
    ];
    unlisten.push(listen<number>("follow://progress", (e) => setFollowing((was) => (was === null ? null : e.payload))));
    // What is about all of Montague shows in the main window.
    if (main) unlisten.push(
      listen<string>("preview://error", (e) => setError(e.payload)),
      listen<{ fraction: number }>("export://progress", (e) => setExporting(e.payload.fraction)),
      listen<Exported>("export://done", (e) => {
        setExporting(null);
        setExported(e.payload);
      }),
      listen("export://cancelled", () => setExporting(null)),
      listen<string>("export://failed", (e) => {
        setExporting(null);
        setError(e.payload);
      }),
      getCurrentWindow().onCloseRequested(async (e) => {
        if (latest.current.voicing || screening.current) {
          e.preventDefault();
          setError("Stop recording before closing Montague.");
          return;
        }
        if (latest.current.exporting !== null) {
          const stop = await ask("An export is still running. Quitting stops it and leaves no file. Quit anyway?", {
            title: "Export running",
            kind: "warning",
            okLabel: "Quit",
            cancelLabel: "Cancel",
          });
          if (!stop) {
            e.preventDefault();
            return;
          }
        }
        if (latest.current.snapshot?.dirty) {
          const discard = await ask("Your changes to this project haven't been saved. Quit anyway?", {
            title: "Unsaved changes",
            kind: "warning",
            okLabel: "Quit",
            cancelLabel: "Cancel",
          });
          if (!discard) e.preventDefault();
        }
      }),
    );
    return () => unlisten.forEach((p) => p.then((f) => f()));
  }, [main, fail, applySnapshot]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { togglePlay, shuttle, seekTo, toggleMute, actions, fps, shownDuration } = latest.current;
      // Keys typed into the script, a field or anything editable are text.
      if (latest.current.writing || latest.current.covered || latest.current.dialog) return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest(TEXT)) return;
      // So has a control reached in the inspector; Escape leaves it.
      if (target?.closest(".insp-body") && !e.metaKey && !e.ctrlKey) {
        if (e.code === "Escape") target.blur();
        return;
      }
      // An open panel has its own keys, and a slider the ones that move it.
      const slides = /^(Arrow|Home|End|Page)/.test(e.code) && target?.closest('input[type="range"]');
      if ((slides || target?.closest(".menu")) && !e.metaKey && !e.ctrlKey) return;
      // The menu's Copy, Paste and Select All are for text, which these
      // aren't, unless some is selected.
      const clip = { KeyC: "copy", KeyX: "cut", KeyV: "paste", KeyA: "select_all" }[e.code];
      if (clip && (e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
        if (clip !== "copy" || window.getSelection()?.isCollapsed !== false) {
          e.preventDefault();
          if (!e.repeat) actions[clip]();
        }
        return;
      }
      const keyframes = { KeyK: "keyframe", ArrowRight: "next_keyframe", ArrowLeft: "previous_keyframe" }[e.code];
      if (keyframes && e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey) {
        e.preventDefault();
        if (keyframes !== "keyframe" || !e.repeat) actions[keyframes]();
        return;
      }
      // A frame at a time, or ten with Shift; with Alt, what they show.
      const by = { Comma: -1, Period: 1 }[e.code];
      if (by && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        latest.current.nudge(by * (e.shiftKey ? 10 : 1), e.altKey);
        return;
      }
      // Modified keys belong to the menu.
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.code === "KeyM") {
        // Holding M would otherwise flip mute on every key repeat.
        if (!e.repeat) (e.shiftKey ? actions.add_marker : toggleMute)();
        // Not the first letter of the marker's name.
        e.preventDefault();
        return;
      }
      // Step from the exact frame start so repeated presses never skip.
      const frame = 1 / fps;
      const current = Math.round(position().time * fps) / fps;
      switch (e.code) {
        case "Space":
          e.preventDefault();
          togglePlay();
          break;
        case "ArrowLeft":
          e.preventDefault();
          seekTo(current - (e.shiftKey ? 1 : frame));
          break;
        case "ArrowRight":
          e.preventDefault();
          seekTo(current + (e.shiftKey ? 1 : frame));
          break;
        case "ArrowDown":
        case "ArrowUp":
          if (!e.shiftKey) break;
          e.preventDefault();
          (e.code === "ArrowDown" ? actions.next_marker : actions.previous_marker)();
          break;
        case "KeyJ":
          if (!e.repeat) shuttle(-1);
          break;
        case "KeyK":
          if (!e.repeat && position().playing) invoke("preview_pause").catch(() => {});
          break;
        case "KeyL":
          if (!e.repeat) shuttle(1);
          break;
        case "Home":
          seekTo(0);
          break;
        case "End":
          seekTo(shownDuration);
          break;
        case "KeyS":
          if (!e.repeat && !e.shiftKey) actions.split();
          break;
        case "KeyI":
          if (!e.repeat) (e.shiftKey ? actions.go_in : actions.mark_in)();
          break;
        case "KeyO":
          if (!e.repeat) (e.shiftKey ? actions.go_out : actions.mark_out)();
          break;
        case "Backspace":
        case "Delete":
          e.preventDefault();
          if (!e.repeat) (e.shiftKey ? actions.ripple_delete : actions.delete)();
          break;
        case "Escape":
          setSelection(new Set());
          break;
      }
    };
    window.addEventListener("keydown", onKey);
    // Picked from the Edit menu, they come as these instead.
    const onClipboard = (e: ClipboardEvent) => {
      const { writing, covered, actions } = latest.current;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (writing || covered || target?.closest(TEXT)) return;
      if (e.type === "copy" && window.getSelection()?.isCollapsed === false) return;
      e.preventDefault();
      actions[e.type]();
    };
    const kinds = ["copy", "cut", "paste"] as const;
    for (const kind of kinds) document.addEventListener(kind, onClipboard);
    return () => {
      window.removeEventListener("keydown", onKey);
      for (const kind of kinds) document.removeEventListener(kind, onClipboard);
    };
  }, []);

  // Proxies still to make for this project's media, and how far along.
  const proxyWork = useMemo(() => {
    const pending = Object.values(project?.media ?? {})
      .map((m) => proxies[m.path])
      .filter((s) => s?.state === "queued" || s?.state === "building");
    if (!pending.length) return null;
    const building = pending.find((s) => s.state === "building");
    return { count: pending.length, fraction: building?.state === "building" ? building.fraction : 0 };
  }, [project, proxies]);
  const proxyFailures = useMemo(
    () =>
      Object.values(project?.media ?? {}).flatMap((m) => {
        const s = proxies[m.path];
        return s?.state === "failed" ? [`${m.path.split(/[\\/]/).pop()}: ${s.error}`] : [];
      }),
    [project, proxies],
  );

  const speechMedia = useMemo(() => Object.values(project?.media ?? {}), [project]);
  const speech = useSpeech(speechMedia, fail);
  /// Cue classifications agents propose, latest last.
  const proposedCues = useMemo(
    () =>
      changesets.flatMap((c) =>
        c.proposals.flatMap((p) => (p.intent.kind === "setCues" && !p.conflict ? p.intent.cues : [])),
      ).reverse(),
    [changesets],
  );

  const selectionMoves = project?.tracks.some((t) => t.clips.some((c) => selection.has(c.id) && !isDrawn(c) && speedOf(c) !== 0 && !project.media[String(c.media)]?.still));
  const selectedVideoWithSound = useMemo(() => {
    if (!project) return false;
    return project.tracks.some(
      (t) =>
        t.kind === "video" &&
        t.clips.some((c) => selection.has(c.id) && c.sound && project.media[String(c.media)]?.hasAudio),
    );
  }, [project, selection]);

  /// The selected clips whose picture can be placed.
  const withPicture = useMemo(
    () =>
      (project?.tracks ?? []).flatMap((t) => (t.kind !== "video" || t.locked ? [] : t.clips.filter((c) => selection.has(c.id)))),
    [project, selection],
  );
  const { tried, attempt, place, attemptGrade, grade, attemptZooms, attemptMount, attemptCursor, finish } = usePlacing(project, fail);
  /// The transition last pressed, for the inspector to bring into view.
  const [asked, setAsked] = useShared<{ clip: number; edge: ClipEdge } | null>("transition", null);
  const showTransition = useCallback((clip: number, at: ClipEdge) => {
    setSelection(new Set([clip]));
    setAsked({ clip, edge: at });
    openSide("inspector");
  }, [openSide, setAsked, setSelection]);
  /// Opens a part of the inspector.
  const [wanted, setWanted] = useShared<{ section: string; at: number } | null>("section", null);
  const showSection = (section: string) => {
    openSide("inspector");
    setWanted({ section, at: Date.now() });
  };
  /// The clip with handles on the picture: the only one selected, when it
  /// is on screen.
  const only = useMemo(() => {
    if (withPicture.length !== 1 || proposedShown) return null;
    const [clip] = withPicture;
    return project!.tracks.some((t) => t.hidden && t.clips.includes(clip)) ? null : clip;
  }, [withPicture, proposedShown, project]);
  const onScreen = usePlayback(
    (p) => only !== null && !p.playing && p.time >= secs(only.start) - 1e-3 && p.time < secs(only.start + only.duration) - 1e-3,
  );
  const placedAt = usePlayback((p) => (onScreen && only?.keys ? p.time : 0));
  const placing = onScreen && only ? posed(only, placedAt, fps) : null;

  // Zoomed in on, what shows isn't where it is placed.
  const closeUp = usePlayback((p) => !!placing && zoomedAt(placing, p.time, fps));
  const room = placing ? spaced((tried?.clip === placing.id && tried.mount) || placing.mount) : 1;
  const [wholePicture] = useWholePicture();
  const ownBox = useOwnBox(placing, project?.settings, project?.look);

  /// Opens the agent panel, wherever it is.
  const openAgent = () => (agentDetached ? openPanel("agent") : openSide("agent"));

  /// Has the agent build a first cut from a script, in a conversation of
  /// its own, with the panel open on it.
  const buildFirstCut = (script: ScriptDoc) => askAgent(firstCutPrompt(script));
  /// Has it propose shorts, each to keep or turn down.
  const findShorts = () => askAgent(FIND_SHORTS);
  /// Has it propose thumbnails.
  const suggestThumbnails = () => askAgent(SUGGEST_THUMBNAILS);
  const askAgent = async (prompt: string) => {
    try {
      const conversation = await invoke<number>("agent_new_conversation");
      await emit("agent://show", conversation);
      openAgent();
      await invoke("agent_start", { conversation, prompt });
    } catch (e) {
      fail(e);
    }
  };

  /// Shows a moment on the timeline, seconds.
  const goTo = (time: number) => {
    setPage("edit");
    if (!showCurrent(time)) seekTo(time);
  };
  const goToFile = (media: number) => {
    setBinTab("media");
    setBinPicked(media);
    setPage("edit");
    if (away.includes("media")) openPanel("media");
    else reveal("media");
  };
  /// Everything ⌘K finds, but for what depends on what's typed.
  const findable = (): Found[] => {
    if (!project) return [];
    const theme = loadTheme();
    const timeline = !writing;
    const usable: Record<string, boolean> = { select_all: timeline, undo: !!snapshot?.undo, redo: !!snapshot?.redo, export: hasClips && exporting === null, play: playable, record_screen: recordable, add_zoom: hasClips, zoom_on_clicks: clicks.size > 0, split: hasClips, freeze: hasClips, make_subtitles: hasClips, delete: selection.size > 0, ripple_delete: selection.size > 0, nudge_left: selection.size > 0, nudge_right: selection.size > 0, slip_left: selection.size > 0, slip_right: selection.size > 0, add_marker: hasClips, next_marker: !!project.markers.length, previous_marker: !!project.markers.length, copy: timeline && selection.size > 0, cut: timeline && selection.size > 0, duplicate: selection.size > 0, paste: timeline && clipboard !== null, paste_insert: clipboard !== null, detach_sound: selectedVideoWithSound, delete_short: on !== null, make_short: marked, find_shorts: sayable, suggest_thumbnails: sayable, new_thumbnail: !proposedShown, ...(still && Object.fromEntries([...NOT_ON_THUMBNAILS, "ripple_delete", "paste_insert"].map((id) => [id, false]))) };
    const act = (id: string) => () => {
      if (!main && DIALOG_ACTIONS.has(id)) return inMain(id);
      if (page === "script" && TIMELINE_ACTIONS.has(id)) setPage("edit");
      latest.current.actions[id]?.();
    };
    const does = (id: string, name: string, icon: Found["icon"], run: () => void, more: Partial<Found> = {}): Found => ({ id, group: "Do", name, icon, run, ...more });
    const onEdit = (run: () => void) => () => {
      setPage("edit");
      run();
    };
    return [
      ...COMMANDS.filter(([id]) => usable[id] !== false).map(([id, name, icon, keys, words]) => does(id, name, icon, act(id), { keys, words })),
      ...timelines(project).filter((t) => !t.open).map((t) => does(`timeline-${t.id}`, `Open ${t.name}`, "tracks", onEdit(() => openTimeline(t.id)), { words: "timeline short switch" })),
      ...WORDS.filter(([style]) => style !== "title").map(([style, name, what]) => does(`title-${style}`, `Add a ${name.toLowerCase()}`, "text", onEdit(() => addTitle(style)), { words: `title text ${what}` })),
      ...(hasClips && !still ? TRANSITIONS : []).flatMap(([kind, name]) => [
        does(`transition-${kind}`, `${name} at the nearest cut`, "transition", onEdit(() => transitionAtPlayhead(kind)), { words: "add transition fade" }),
        does(`transitions-${kind}`, `${name} at ${selection.size ? "the selected clips' cuts" : "every cut"}`, "transition", onEdit(() => transitionEverywhere(kind)), { words: "add transitions all fade" }),
      ]),
      ...SPEEDS.map((s) => does(`speed-${s}`, `Play at ${s}×`, "speed", () => setSpeed(s), { words: "playback speed preview" })),
      ...(main ? SECTIONS.map((s) => does(`settings-${s}`, `Settings: ${s}`, "settings", () => setSettings(s), { words: "preferences options" })) : [does("settings", "Settings", "settings", act("settings"), { words: "preferences options" })]),
      ...(["dark", "light", "system"] as const).filter((m) => m !== theme.mode).map((m) => does(`mode-${m}`, m === "system" ? "Appearance: as the system" : `Appearance: ${m}`, "settings", () => saveTheme(theme.id, m), { words: "theme mode" })),
      ...THEMES.filter((t) => t.id !== theme.id).map((t) => does(`theme-${t.id}`, `Theme: ${t.name}`, "settings", () => saveTheme(t.id, theme.mode), { words: "colours colors appearance" })),
      ...project.tracks.flatMap((t) =>
        t.clips.map(
          (c): Found => ({
            id: `clip-${c.id}`,
            group: "On the timeline",
            name: clipName(project, c),
            note: `${t.name}, ${formatTime(secs(c.start), fps)}`,
            ...kindIcon(kindOf(c, role(t, project.tracks))),
            run: () => {
              // What shows the clip, unless it's there already.
              const now = position().time * FLICKS_PER_SECOND;
              if (now < c.start || now >= c.start + c.duration) goTo(secs(c.start));
              else goTo(position().time);
              setSelection(new Set([c.id]));
            },
          }),
        ),
      ),
      ...project.markers.flatMap((m) =>
        markerTimes(project, m).map((t, i): Found => ({ id: `marker-${m.id}-${i}`, group: "On the timeline", name: m.label, note: `Marker, ${formatTime(secs(t), fps)}`, icon: "keyframe", run: () => goTo(secs(t)) })),
      ),
      ...Object.values(project.media).map((m): Found => ({ id: `file-${m.id}`, group: "Files", name: baseName(m.path), note: missing.has(m.id) ? "Missing" : undefined, ...kindIcon(mediaKind(m)), run: () => goToFile(m.id) })),
      ...project.scripts.flatMap((s) => {
        let from = 0;
        // Line ends count one, as in the editor.
        return s.source.split(/\r\n?|\n/).flatMap((line): Found[] => {
          const start = from;
          from += line.length + 1;
          // As it's spoken; its cues are found by too.
          const plain = line.replace(/^[#>\-\s]+/, "").replace(/[*`~]+/g, "").trim();
          const name = plain.replace(/_\{[^}]*\}_|\[[^\]]*\](\([^)]*\))?/g, " ").replace(/\s+/g, " ").trim() || plain.replace(/[_{}]/g, "");
          if (!name) return [];
          const place = { id: s.id, from: start, to: start + line.length };
          return [{ id: `line-${s.id}-${start}`, group: "Script", name, note: s.name, words: plain, icon: "script", run: () => {
            setScriptPlace(place);
            showScript();
          } }];
        });
      }),
    ];
  };

  const tabStrip = snapshot && (
    <TimelineTabs key={session} project={snapshot.project} solo={!main} marked={marked} proposed={changesets.filter(canMake)} shown={making?.id ?? null} onProposed={(id) => showReview({ changeset: id, proposal: null })} onFind={sayable ? findShorts : undefined} onOpen={openTimeline} onNew={marked ? makeShort : newShort} onThumbnail={still ? undefined : newThumbnail} onRename={renameShort} onRemove={removeShort} />
  );

  /// Steps from the exact frame start, as the arrow keys do.
  const step = (frames: number) => seekTo(Math.round(position().time * fps) / fps + frames / fps);
  const resolution = project && (hasClips || on !== null) ? `${project.settings.width}×${project.settings.height}, ${Number(fps.toFixed(3))} fps` : null;
  const finder = navigator.userAgent.includes("Mac") ? "Show in Finder" : "Show in Folder";

  const [names] = useToolNames();
  const muted = audio.muted || audio.volume === 0;
  /// The tabs of the place `id` is in; none for one with a place of its own.
  const tabsOf = (id: PanelId) => {
    const leaf = page === "edit" && leaves(arrangement.tree).find((l) => l.tabs.includes(id));
    const { tabs, front } = leaf ? showing(leaf, gone) : { tabs: [id], front: id };
    if (tabs.length < 2) return undefined;
    return (
      <div className="cut" role="tablist" aria-label="Panels here">
        {(tabs as PanelId[]).map((t) => (
          <button key={t} role="tab" aria-selected={t === front} onClick={() => reveal(t)}>
            <Icon name={PANEL_ICONS[t]} />
            <span>{PANEL_NAMES[t]}</span>
            {t === "agent" && changesets.length > 0 && <b>{changesets.length}</b>}
          </button>
        ))}
      </div>
    );
  };
  const headOf = (id: PanelId) => tabsOf(id) ?? (
      <span className="agent-title">
        <Icon name={PANEL_ICONS[id]} /> {PANEL_NAMES[id]}
      </span>
    );
  const gripOf = (id: PanelId) =>
    main && page === "edit" ? (
      <button
        className="ghost icon grip"
        onClick={() => {
          const leaf = leaves(arrangement.tree).find((l) => l.tabs.includes(id));
          setMoving(leaf ? (showing(leaf, gone).tabs as PanelId[]) : [id]);
        }}
        aria-label={`Move the ${PANEL_NAMES[id].toLowerCase()}`}
        title="Move this panel"
      >
        <Icon name="grip" />
      </button>
    ) : undefined;

  const mediaPanel = project && (
<MediaBin
                key={session}
                project={project}
                missing={missing}
                onTitle={(style) => addTitle(style)}
                onTransition={(kind, where) => (where === "every" ? transitionEverywhere(kind) : transitionAtPlayhead(kind))}
                everyCut={selection.size ? "Add it wherever a selected clip follows right on from another" : "Add it wherever a clip on the main track follows right on from another"}
                onImport={importUnplaced}
                onRecord={recordable ? recordScreen : undefined}
                onEdit={edit}
                onPlace={placeMedia}
                onRelink={relink}
                onCarry={carry}
                subtitles={
                  <Subtitles
                    project={project}
                    selection={selection}
                    speech={speech}
                    onSelect={setSelection}
                    onSeek={seekTo}
                    onEdit={edit}
                    onUpdate={updateSubtitles}
                    onSpeech={() => (main ? setSettings("Speech") : inMain("settings_speech"))}
                    onError={fail}
                  />
                }
                onDetach={main ? () => openPanel("media") : undefined}
                onClose={main ? () => hide("media") : undefined}
                head={main ? tabsOf("media") : undefined}
                grip={gripOf("media")}
              />
  );
  const inspectorPanel = (
<Inspector
              head={
                <div className="agent-head" data-tauri-drag-region={main ? undefined : true}>
                  {main ? headOf("inspector") : <span className="agent-title">Inspector</span>}
                  <span className="spacer" />
                  {main && (
                    <>
                      <button className="ghost icon" onClick={() => openPanel("inspector")} aria-label="Pop out" title="Open the inspector in a window of its own, for another screen (⇧⌥⌘2). Closing it puts it back.">
                        <Icon name="pop" />
                      </button>
                      <button className="ghost icon" onClick={() => hide("inspector")} aria-label="Hide" title="Hide this panel">
                        <Icon name="close" />
                      </button>
                      {gripOf("inspector")}
                    </>
                  )}
                </div>
              }
              project={project}
              selection={selection}
              away={proposedShown}
              making={making !== null}
              tried={tried}
              onTry={attempt}
              onPlace={place}
              onTryGrade={attemptGrade}
              onGrade={grade}
              onTryZooms={attemptZooms}
              onTryMount={attemptMount}
              onTryCursor={attemptCursor}
              onTried={(edit) => void (showCurrent() || finish(edit))}
              clicks={clicks}
              pointed={pointed}
              zoom={zoom}
              onZoom={pickZoom}
              onClicks={zoomClicks}
              onEdit={edit}
              onSeek={seekTo}
              onTime={(clip) => invoke("card_time", { clip }).catch(fail)}
              onColourWords={(on) => invoke("subtitles_colour_words", { on }).catch(fail)}
              following={following}
              onFollow={follow}
              finding={finding}
              onCutOut={cutOut}
              asked={asked}
              wanted={wanted}
              onProject={() => (main ? setDialog("project") : inMain("project_settings"))}
            />
  );
  const hasClip = (id: number) => !!project?.tracks.some((t) => t.clips.some((c) => c.id === id));
  const reviewBar = making ? (
    <NewShortBar changeset={making} onKeep={() => keepShort(making).catch(fail)} onReject={() => invoke("changeset_reject", { id: making.id }).catch(fail)} onHide={() => showCurrent()} />
  ) : review && (
    <ReviewBar
      review={review}
      proposed={proposedShown}
      onProposed={(proposed) => setPicked({ key: reviewKey, proposed })}
      onShow={showReview}
      onHide={() => hideReview(review.changeset.id)}
    />
  );
  const timelinePanel = (
<section className="timeline-pane" aria-label={still ? "Thumbnail" : "Timeline"}>
            {snapshot && shown && still && (
              <ThumbnailBoard
                project={shown}
                fps={fps}
                changeset={proposedShown ? review!.focus.changeset : null}
                length={videoLength(shown)}
                selection={selection}
                onSelect={setSelection}
                onEdit={edit}
                onText={addTitle}
                onImport={importOnTop}
                onVariant={newThumbnail}
                onFront={(clip) => cutOut(clip, { kind: "inFront", clip })}
                finding={finding}
                onAsk={sayable ? suggestThumbnails : undefined}
                onOpen={openTimeline}
                onExport={exportThumbnail}
                dropAt={dropAt}
                dropping={dropping !== null}
                tabs={tabStrip}
                notice={reviewBar}
                solo={!main}
                onDetach={main ? () => openPanel("timeline") : undefined}
                grip={gripOf("timeline")}
              />
            )}
            {snapshot && shown && !still && (
              <Timeline
                tabs={tabStrip}
                project={shown}
                naming={naming}
                onNaming={setNaming}
                duration={shownDuration}
                fps={fps}
                selection={selection}
                onSelect={setSelection}
                onSeek={seekTo}
                onEdit={edit}
                onTransition={showTransition}
                clicks={clicks}
                zoom={zoom}
                onZoom={pickZoom}
                marks={marks}
                fitKey={`${snapshot.path ?? ""} ${shown.on ?? null}`}
                cuts={snapshot.cuts}
                changes={changes}
                picture={proposedShown}
                dropAt={dropAt}
                dropping={dropping}
                solo={!main}
                onDetach={main ? () => openPanel("timeline") : undefined}
                grip={gripOf("timeline")}
                clipTools={
                  <>
                    <button className="ghost" onClick={split} disabled={!hasClips || proposedShown} aria-label="Split" title="Split at the playhead (S)">
                      <Icon name="split" /> <span className="tool-name">Split</span>
                    </button>
                    {selectionMoves && (
                      <button className="ghost" onClick={() => showSection("Speed")} disabled={proposedShown} aria-label="Speed" title="Change how fast it plays">
                        <Icon name="speed" /> <span className="tool-name">Speed</span>
                      </button>
                    )}
                    <button className="ghost" onClick={freeze} disabled={!hasClips || proposedShown} aria-label="Freeze frame" title="Hold the frame at the playhead for 2 seconds, then play on">
                      <Icon name="freeze" /> <span className="tool-name">Freeze</span>
                    </button>
                    {selectedVideoWithSound && (
                      <button className="ghost" onClick={detachSound} disabled={proposedShown} aria-label="Detach sound" title="Move the clip's sound to an audio track">
                        <Icon name="detach" /> <span className="tool-name">Detach sound</span>
                      </button>
                    )}
                    {selection.size > 0 && (
                      <>
                        <button className="ghost" onClick={() => removeZoom() || remove(false)} disabled={proposedShown} aria-label="Delete" title="Delete, leaving a gap (⌫)">
                          <Icon name="trash" /> <span className="tool-name">Delete</span>
                        </button>
                        <button className="ghost icon" onClick={() => remove(true)} disabled={proposedShown} aria-label="Ripple delete" title="Delete and close the gap on every track (Shift+⌫)">
                          <Icon name="ripple" />
                        </button>
                      </>
                    )}
                  </>
                }
                tools={
                  <>
                    {!main && (
                      <>
                        <Timecode fps={fps} disabled={!playable} onSeek={seekTo} onError={setError} />
                        <button className="ghost icon" onClick={togglePlay} disabled={!playable} aria-label={playing ? "Pause" : "Play"} title="Play or pause (Space); J, K and L shuttle">
                          <Icon name={playing ? "pause" : "play"} />
                        </button>
                        <span className="divider" />
                      </>
                    )}
                    <TitleMenu disabled={!project || proposedShown} onAdd={addTitle} />
                    <button className="ghost" onClick={() => (voiceShown ? setVoiceShown(false) : voiceOver())} aria-pressed={voiceShown} aria-label="Voice-over" title="Record a voice-over while the timeline plays (⇧⌘R)">
                      <Icon name="speech" /> <span className="tool-name">Voice-over</span>
                    </button>
                    <Menu
                      label={
                        <>
                          <Icon name="tracks" /> <span className="tool-name">Tracks</span>
                        </>
                      }
                      title="Add or delete tracks"
                      align="left"
                      disabled={!project || proposedShown}
                    >
                      {(close) => {
                        const run = (e: Edit) => {
                          edit(e);
                          close();
                        };
                        return (
                          <>
                            <button role="menuitem" onClick={() => run({ kind: "addTrack", track: "video" })}>
                              Add video track <small>On top</small>
                            </button>
                            <button role="menuitem" onClick={() => run({ kind: "addTrack", track: "audio" })}>
                              Add audio track <small>At the bottom</small>
                            </button>
                            <button
                              role="menuitem"
                              onClick={() => {
                                close();
                                importOnTop();
                              }}
                            >
                              Add files on top… <small>At the playhead</small>
                            </button>
                            <hr />
                            {project!.tracks.map((t) => (
                              <button
                                key={t.id}
                                role="menuitem"
                                disabled={t.locked || project!.tracks.filter((o) => o.kind === t.kind).length < 2}
                                onClick={() => run({ kind: "removeTrack", track: t.id })}
                              >
                                Delete {t.name} <small>{t.clips.length ? `${t.clips.length} clip${t.clips.length > 1 ? "s" : ""}` : "Empty"}</small>
                              </button>
                            ))}
                          </>
                        );
                      }}
                    </Menu>
                  </>
                }
                recording={voicing?.count === 0 ? voicing.from : undefined}
                notice={<>
                  {voiceShown && (
                    <VoiceBar key={`${session}`} fps={fps} end={duration} has={hasClip} onReady={() => !showCurrent()} onSeek={seekTo} onTake={onTake} onClose={() => setVoiceShown(false)} onError={fail} />
                  )}
                  {reviewBar}
                </>}
              />
            )}
            {!still && <Meters />}
          </section>
  );
  const scriptPage = (
    <ScriptPage
      scripts={project?.scripts ?? []}
      project={project ?? null}
      cues={project?.cues ?? []}
      proposed={proposedCues}
      session={session}
      onSave={saveProject}
      onError={fail}
      onFirstCut={buildFirstCut}
      goTo={scriptPlace}
      onWent={went}
      onJump={goTo}
      solo={!main}
      onDetach={main ? () => openPanel("script") : undefined}
      onEdit={main ? () => setPage("edit") : undefined}
      layout={layout}
      onResize={resize}
    />
  );
  const agentPanel = (
    <AgentPanel
      project={project ?? null}
      changesets={changesets}
      session={session}
      shown={agentShown}
      head={headOf("agent")}
      grip={gripOf("agent")}
      onError={fail}
      onDetach={() => openPanel("agent")}
      onFold={() => (page === "edit" ? hide("agent") : setAgentByScript(false))}
      onSettings={() => setSettings("Agents")}
    />
  );
  const viewer = (
          <section className="viewer" aria-label="Preview">
              {/* Transparent: the wgpu view below the webview shows through here. */}
              <div className={`preview-hole${view.zoom > 1 ? " zoomed" : ""}`} ref={holeRef}>
                {playable && previewHost === "main" && project && (
                  <Guides width={project.settings.width} height={project.settings.height} view={view} length={still ? videoLength(project) : undefined} />
                )}
                {placing && !closeUp && previewHost === "main" && project && (!isDrawn(placing) || ownBox) && (
                  <Placer
                    key={placing.id}
                    frame={project.settings}
                    home={ownBox ?? undefined}
                    size={ownBox ?? sizeIn(room, shapeOf(project, placing), project.settings.width / project.settings.height)}
                    view={view}
                    placement={(tried?.clip === placing.id && tried.placement) || placing.placement}
                    turns={!!placing.keys?.rotation}
                    onTry={(placement) => attempt(placing.id, placement)}
                    onPlace={(change) => place([placing.id], change)}
                  />
                )}
                {wholePicture && playable && !proposedShown && view.zoom === 1 && previewHost === "main" && project && (
                  <WholePicture project={project} chosen={only?.id ?? null} fps={fps} tried={tried} onTry={attempt} onPlace={(clip, change) => place([clip], change)} />
                )}
                {voicing && voicing.count > 0 && previewHost === "main" && (
                  <b className="voice-count" key={voicing.count} aria-hidden>
                    {voicing.count}
                  </b>
                )}
                {previewHost !== "main" && (
                  <div className="away">
                    <p>The preview is in its own window.</p>
                    <button onClick={() => invoke("preview_attach").catch(fail)}>Bring it back</button>
                  </div>
                )}
                {snapshot && !playable && (
                  <div className="empty">
                    <Vacant />
                    <p>{still ? "This thumbnail is empty. Add text or an image to it, or drop files here." : on === null ? "Drop video, sound or pictures here" : "This short is empty. Paste clips from the full video, or drop files here."}</p>
                    <div className="empty-ways">
                      <button className="primary" onClick={importMedia} title="Import media (⌘I)">
                        <Icon name="import" /> Import media
                      </button>
                      {recordable && !still && (
                        <button onClick={recordScreen}>
                          <Icon name="screen" /> Record the screen
                        </button>
                      )}
                    </div>
                    {!still && (
                      <p className="hint">
                        <span><kbd>Space</kbd> play</span>
                        <span><kbd>S</kbd> split</span>
                        <span><kbd>I</kbd> <kbd>O</kbd> mark</span>
                        <span><kbd>⌘K</kbd> find anything</span>
                      </p>
                    )}
                  </div>
                )}
              </div>
            <div className={`transport${still ? " still" : ""}`}>
              <div className="transport-time">
                <Timecode fps={fps} disabled={!playable} onSeek={seekTo} onError={setError} />
                <span className="faint total">{formatTime(shownDuration, fps)}</span>
                {playing && rate !== speed && (
                  <span className="speed" title="J and L change the speed; K stops">
                    {rate < 0 ? "◀" : "▶"} {Math.abs(rate)}×
                  </span>
                )}
              </div>
              <div className="transport-keys">
                <button className="ghost icon wide" onClick={() => seekTo(0)} disabled={!playable} aria-label="Go to the start" title="Go to the start (Home)">
                  <Icon name="first" />
                </button>
                <button className="ghost icon" onClick={() => step(-1)} disabled={!playable} aria-label="Back one frame" title="Back one frame (←)">
                  <Icon name="back" />
                </button>
                <button className="ghost icon play" onClick={togglePlay} disabled={!playable} aria-label={playing ? "Pause" : "Play"} title="Play or pause (Space); J, K and L shuttle">
                  <Icon name={playing ? "pause" : "play"} />
                </button>
                <button className="ghost icon" onClick={() => step(1)} disabled={!playable} aria-label="Forward one frame" title="Forward one frame (→)">
                  <Icon name="forward" />
                </button>
                <button className="ghost icon wide" onClick={() => seekTo(shownDuration)} disabled={!playable} aria-label="Go to the end" title="Go to the end (End)">
                  <Icon name="last" />
                </button>
              </div>
              <div className="transport-more">
                <button
                  className="ghost"
                  onClick={toggleZoom}
                  disabled={!playable || previewHost !== "main"}
                  aria-pressed={view.zoom > 1}
                  title="Fit the picture, or see it pixel for pixel. Pinch, or ⌘ and scroll, to zoom; drag to move around."
                >
                  {view.zoom > 1 ? `${Math.round(view.zoom * 100)}%` : "Fit"}
                </button>
                <button
                  className="ghost moving"
                  onClick={() => setSpeed(SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length])}
                  aria-pressed={speed !== 1}
                  aria-label={`Playback speed ${speed}×`}
                  title="Playback speed: 1×, 1.5× or 2×, with voices at their own pitch. It doesn't change the export."
                >
                  {speed}×
                </button>
                <button
                  className="ghost icon wide moving"
                  onClick={() => setLooping((l) => !l)}
                  disabled={!playable}
                  aria-pressed={looping}
                  aria-label="Loop"
                  title={`Loop playback over the marked range, or the whole timeline (⌘L)${
                    marks.in !== null || marks.out !== null ? "" : "; mark a range with I and O"
                  }`}
                >
                  <Icon name="loop" />
                </button>
                <GuidesMenu thumbnail={still} />
                <button className="ghost icon moving" onClick={toggleMute} aria-label={muted ? "Unmute" : "Mute"} title="Mute (M)">
                  <Icon name={muted ? "muted" : "sound"} />
                </button>
                <input
                  className="volume moving"
                  type="range"
                  min={0}
                  max={1}
                  step={0.01}
                  aria-label="Volume"
                  value={audio.muted ? 0 : audio.volume}
                  onChange={(e) => setAudio({ volume: Number(e.currentTarget.value), muted: false })}
                />
                <button
                  className="ghost icon"
                  onClick={() => actions.pop_preview()}
                  aria-pressed={previewHost !== "main"}
                  aria-label="Pop out the preview"
                  title={previewHost === "main" ? "Open the preview in a window of its own, for another screen or full screen (⇧⌥⌘5)" : "Put the preview back in this window"}
                >
                  <Icon name="pop" />
                </button>
                {gripOf("viewer")}
              </div>
            </div>
          </section>
  );
  const palette = dialog === "palette" && (
    <Palette found={findable()} project={project ?? null} fps={fps} onGo={goTo} onFile={goToFile} onAsk={askAgent} onClose={() => setDialog(null)} />
  );
  const ghost = carried && !carried.drop?.track && (
        <div className={`carried${carried.drop ? "" : " nowhere"}`} style={{ left: carried.x, top: carried.y }}>
          {carriedName(carried.item)}
        </div>
      );
  const toast = error && (
        <div className="toast error" role="alert" onClick={() => setError(null)}>
          {error}
        </div>
      ) || notice && (
        <div className="toast" role="status" onClick={() => setNotice(null)}>
          {notice}
        </div>
      );

  // Nothing but the bar can be pressed while recording.
  const cover = voicing && <div className="voice-cover" />;

  if (panel)
    return (
      <FontsInUse.Provider value={fontsInUse}>
      <div className="app solo" data-nonames={names ? undefined : ""} ref={root}>
        {panel === "timeline" ? timelinePanel : panel === "inspector" ? inspectorPanel : panel === "script" ? scriptPage : mediaPanel}
        {ghost}
        {palette}
        {cover}
        {toast}
      </div>
      </FontsInUse.Provider>
    );

  return (
    <FontsInUse.Provider value={fontsInUse}>
    <div className="app" data-nonames={names ? undefined : ""} ref={root}>
      {/* The window's title bar: drag it by its empty parts. */}
      <header className="top" data-tauri-drag-region>
        <Mark />
        <span className="proj-name" data-tauri-drag-region>
          {name}
        </span>
        {snapshot?.dirty && <i className="unsaved" role="img" aria-label="Unsaved changes" title="Unsaved changes" />}
        <button className="format" onClick={() => setDialog("project")} disabled={onThumbnail(project)} title={onThumbnail(project) ? "The size YouTube asks for" : "Project settings: size and frame rate"}>
          {onThumbnail(project) ? "1280×720, thumbnail" : (resolution ?? "No media yet")}
        </button>
        <nav className="pages cut" role="tablist" aria-label="Pages">
          {(["script", "edit"] as const).map((p) => (
            <button key={p} role="tab" aria-selected={page === p} onClick={p === "script" ? showScript : () => setPage(p)} title={p === "script" && scriptAway ? "The script is in its own window" : undefined}>
              <Icon name={p} />
              {p === "script" ? "Script" : "Edit"}
            </button>
          ))}
        </nav>
        <div className="jobs" data-tauri-drag-region>
          {useProxies && proxyWork && (
            <span className="job" title="Making small copies of the footage so the preview plays smoothly">
              Proxies: {proxyWork.count} to go
              <span className="bar">
                <i style={{ width: `${Math.floor(proxyWork.fraction * 100)}%` }} />
              </span>
            </span>
          )}
          {exporting !== null && (
            <span className="job">
              Exporting
              <span className="bar">
                <i style={{ width: `${Math.floor(exporting * 100)}%` }} />
              </span>
              {Math.floor(exporting * 100)}%<button onClick={() => invoke("export_cancel").catch(fail)}>Cancel</button>
            </span>
          )}
          {exported && (
            <span className="job">
              <span className="dot ok" /> Exported {exported.count > 1 ? `${exported.count} shorts` : <>{exported.width > 0 && `${exported.width}×${exported.height} `}to {exported.path.split(/[\\/]/).pop()}{exported.subtitles && ", with an .srt file beside it"}</>}
              <button onClick={() => revealItemInDir(exported.path).catch(fail)}>{finder}</button>
              <button className="ghost" onClick={() => setExported(null)} aria-label="Dismiss">
                ×
              </button>
            </span>
          )}
          {missing.size > 0 && (
            <button
              className="ghost warn"
              onClick={() => {
                setPage("edit");
                if (away.includes("media")) openPanel("media");
                else reveal("media");
              }}
              title="Show the project's files, to find the ones that have moved"
            >
              ⚠ {missing.size} missing file{missing.size > 1 ? "s" : ""}
            </button>
          )}
          {proxyFailures.length > 0 && (
            <button className="ghost warn" onClick={() => setSettings("Playback")} title={`Could not make proxies for ${proxyFailures.join("; ")}`}>
              ⚠ {proxyFailures.length} without proxies
            </button>
          )}
          <SpeechStatus speech={speech} onOpen={() => setSettings("Speech")} />
        </div>
        <button className="finder" onClick={() => setDialog("palette")} title="Find anything, or ask the agent (⌘K)" aria-label="Ask or find">
          <Icon name="search" />
          <span>Ask or find</span>
          <kbd>⌘K</kbd>
        </button>
        <button className="ghost icon" onClick={undo} disabled={!snapshot?.undo} aria-label="Undo" title={snapshot?.undo ? `Undo ${snapshot.undo} (⌘Z)` : "Undo (⌘Z)"}>
          <Icon name="undo" />
        </button>
        <button className="ghost icon" onClick={redo} disabled={!snapshot?.redo} aria-label="Redo" title={snapshot?.redo ? `Redo ${snapshot.redo} (⇧⌘Z)` : "Redo (⇧⌘Z)"}>
          <Icon name="redo" />
        </button>
        <span className="divider" />
        {page === "edit" && (
          <button className="ghost icon" onClick={() => toggle("media")} aria-pressed={inFront("media")} aria-label="Media" title={away.includes("media") ? "The media is in its own window" : "Show or hide the project's files (⌥⌘1)"}>
            <Icon name="bin" />
          </button>
        )}
        <button
          className="ghost icon"
          onClick={() => toggle("agent")}
          aria-pressed={agentShown}
          aria-label="Agent"
          title={agentDetached ? "The agent is in its own window" : changesets.length ? "Changes the agent proposed, waiting for you" : "Show or hide the agent (⌥⌘3)"}
        >
          <Icon name="chat" />
          {changesets.length > 0 && <b className="count">{changesets.length}</b>}
        </button>
        {page === "edit" && (
          <button className="ghost icon" onClick={() => toggle("inspector")} aria-pressed={inFront("inspector")} aria-label="Inspector" title={away.includes("inspector") ? "The inspector is in its own window" : "Show or hide the selected clips' settings (⌥⌘2)"}>
            <Icon name="inspect" />
          </button>
        )}
        {page === "edit" && <LayoutMenu now={arrangement} picked={moving} onPick={setMoving} onArrange={setArrangement} />}
        <button className="ghost icon" onClick={() => setSettings("Appearance")} title="Settings (⌘,)" aria-label="Settings">
          <Icon name="settings" />
        </button>
        <button className="primary" onClick={() => actions.export()} disabled={!hasClips || exporting !== null} title="Export (⌘E)">
          <Icon name="export" /> Export
        </button>
      </header>

      <Stage
        tree={page === "edit" ? arrangement.tree : scriptTree(layout.side)}
        gone={page === "edit" ? gone : agentShown ? [] : ["agent"]}
        panes={[
          ...(page === "script" ? [{ id: "script" as const, content: scriptPage }] : []),
          { id: "media", content: mediaPanel },
          { id: "viewer", className: "clear", content: viewer },
          { id: "inspector", className: "side", content: inspectorPanel },
          { id: "agent", className: "side", always: true, content: agentPanel },
          { id: "timeline", content: timelinePanel },
        ]}
        onTree={(tree) => (page === "edit" ? setArrangement({ ...arrangement, tree }) : "sizes" in tree && resize("side", tree.sizes[1], true))}
      />

      {page === "edit" && away.includes("timeline") && (
        <div className="timeline-away">
          The timeline is in its own window.
          <button onClick={() => pop("timeline")}>Bring it back</button>
        </div>
      )}

      {ghost}
      {palette}
      {dialog === "record" && <RecordScreen onBusy={(busy) => (screening.current = busy)} onClose={() => setDialog(null)} onError={fail} />}
      {dialog === "project" && project && <ProjectSettings project={project} onEdit={setFormat} onClose={() => setDialog(null)} />}
      {dialog === "export" && project && (
        <ExportDialog videos={timelines(project).filter((t) => !t.thumbnail && (t.open || projectDuration(t) > 0)).map((t) => ({ id: t.id, name: t.name, open: t.open, settings: t.settings, subtitles: subtitled(t), duration: projectDuration(t) }))} pictures={String(snapshot?.seq)} fps={fps} marks={marks} onExport={exportVideo} onClose={() => setDialog(null)} />
      )}
      {settings && (
        <Settings
          section={settings}
          onSection={setSettings}
          onClose={() => setSettings(null)}
          speech={speech}
          proxyFailures={proxyFailures}
        />
      )}

      {cover}
      {toast}
    </div>
    </FontsInUse.Provider>
  );
}

export default App;
