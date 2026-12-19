import { CUT_ENDS, type CutEnd } from "./cutEnd.ts";

const SHARE_KEY = "palaclips.player.video";
const CUT_END_KEY = "palaclips.player.cutEnd";
const MIN_VIDEO_PX = 112;
const MIN_TRACKS_PX = 56;

function read(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function save(key: string, value: string | null) {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {}
}

/** The part of the player's height given to the video, or null for the default size. */
export function savedVideoShare(): number | null {
  const share = Number(read(SHARE_KEY) ?? Number.NaN);
  return share > 0 && share < 1 ? share : null;
}

export function saveVideoShare(share: number | null) {
  save(SHARE_KEY, share === null ? null : share.toFixed(4));
}

/** `room` is what the video and the tracks share. */
export function videoHeight(wanted: number, room: number): number {
  return Math.max(MIN_VIDEO_PX, Math.min(wanted, room - MIN_TRACKS_PX));
}

export function savedCutEnd(): CutEnd {
  const saved = read(CUT_END_KEY);
  return CUT_ENDS.find((mode) => mode === saved) ?? "continue";
}

export function saveCutEnd(mode: CutEnd) {
  save(CUT_END_KEY, mode);
}
