import type { ClipMix, CompressAudio, PlayerSettings, TrackKind } from "./ipc.ts";
import type { TrackMix } from "./playerAudio.ts";

export const FULL_MIX: TrackMix = { volume: 1, mute: false, solo: false };

export function openingMix(count: number, stored: ClipMix | null): ClipMix {
  return stored && stored.tracks.length === count
    ? stored
    : { tracks: Array.from({ length: count }, () => FULL_MIX), full_mix_chosen: false };
}

export type FullMixStart = "muted" | "solo" | "together";

export function fullMixStart(player: PlayerSettings): FullMixStart {
  if (player.solo_full_mix) return "solo";
  return player.mute_full_mix ? "muted" : "together";
}

function appliedStart(kinds: TrackKind[], state: ClipMix, start: FullMixStart): FullMixStart {
  const fullMix = state.tracks[kinds.indexOf("mix")];
  if (!fullMix || state.full_mix_chosen) return "together";
  if (start === "solo") return kinds.length > 1 && !state.tracks.some((track) => track.solo) ? "solo" : "together";
  const separate = kinds.some((kind) => kind === "application" || kind === "game");
  return start === "muted" && separate && !fullMix.solo ? "muted" : "together";
}

export function heardMix(kinds: TrackKind[], state: ClipMix, start: FullMixStart): TrackMix[] {
  const applied = appliedStart(kinds, state, start);
  if (applied === "together") return state.tracks;
  const forced = applied === "muted" ? { mute: true } : { solo: true };
  return state.tracks.map((track, index) => (kinds[index] === "mix" ? { ...track, ...forced } : track));
}

function changeFullMix(current: TrackMix, heard: TrackMix, next: TrackMix): { kept: TrackMix; chosen: boolean } {
  const muteChanged = next.mute !== heard.mute;
  const soloChanged = next.solo !== heard.solo;
  return {
    kept: { ...next, mute: muteChanged ? next.mute : current.mute, solo: soloChanged ? next.solo : current.solo },
    chosen: muteChanged || (soloChanged && !next.solo && !current.solo),
  };
}

export function changeTrack(kinds: TrackKind[], state: ClipMix, start: FullMixStart, index: number, next: TrackMix): ClipMix {
  const heard = heardMix(kinds, state, start)[index];
  const current = state.tracks[index];
  if (!heard || !current) return state;
  const { kept, chosen } = kinds[index] === "mix" ? changeFullMix(current, heard, next) : { kept: next, chosen: false };
  return {
    tracks: state.tracks.map((track, place) => (place === index ? kept : track)),
    full_mix_chosen: state.full_mix_chosen || chosen,
  };
}

export function audibleTracks(mix: TrackMix[]): boolean[] {
  const solo = mix.some((track) => track.solo);
  return mix.map((track) => !track.mute && track.volume > 0 && (!solo || track.solo));
}

export interface CompressMix {
  single: CompressAudio;
  all: CompressAudio;
}

function kept(mix: TrackMix[]): CompressAudio {
  const audible = audibleTracks(mix);
  const tracks = mix.flatMap((_, index) => (audible[index] ? [index] : []));
  return { tracks, gains: tracks.map((index) => mix[index]?.volume ?? 1) };
}

export function compressMix(kinds: TrackKind[], state: ClipMix, start: FullMixStart): CompressMix | null {
  const untouched = state.tracks.every((track) => !track.mute && !track.solo && track.volume === 1);
  if (untouched) return null;
  return { single: kept(heardMix(kinds, state, start)), all: kept(state.tracks) };
}
