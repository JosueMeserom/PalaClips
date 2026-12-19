import { describe, expect, test } from "vitest";
import { type ClipMix, DEFAULT_PLAYER, type TrackKind } from "./ipc.ts";
import { FULL_MIX, type FullMixStart, audibleTracks, changeTrack, compressMix, fullMixStart, heardMix, openingMix } from "./playerMix.ts";

const separate: TrackKind[] = ["mix", "microphone", "game", "application"];
const mutes = (kinds: TrackKind[], start: FullMixStart = "muted") => heardMix(kinds, openingMix(kinds.length, null), start).map((track) => track.mute);

describe("player mix", () => {
  test("the_full_mix_starts_muted_when_the_clip_has_separate_tracks", () => {
    expect(mutes(separate)).toEqual([true, false, false, false]);
  });

  test("a_clip_with_only_the_mix_or_the_mix_and_mic_is_not_muted", () => {
    expect(mutes(["mix"])).toEqual([false]);
    expect(mutes(["mix", "microphone"])).toEqual([false, false]);
  });

  test("one_separate_app_or_game_is_enough_to_mute_the_full_mix", () => {
    expect(mutes(["mix", "application"])).toEqual([true, false]);
    expect(mutes(["mix", "game"])).toEqual([true, false]);
  });

  test("the_setting_off_plays_every_track", () => {
    expect(mutes(separate, "together")).toEqual([false, false, false, false]);
  });

  test("turning_the_full_mix_back_on_sticks_for_the_clip", () => {
    const opened = openingMix(separate.length, null);
    const heard = heardMix(separate, opened, "muted")[0] ?? FULL_MIX;
    const chosen = changeTrack(separate, opened, "muted", 0, { ...heard, mute: false });
    expect(chosen.full_mix_chosen).toBe(true);
    expect(heardMix(separate, openingMix(separate.length, chosen), "muted")[0]?.mute).toBe(false);
  });

  test("other_changes_keep_the_full_mix_muted_by_the_setting_only", () => {
    const opened = openingMix(separate.length, null);
    const louder = changeTrack(separate, opened, "muted", 0, { volume: 0.5, mute: true, solo: false });
    expect(louder.full_mix_chosen).toBe(false);
    expect(louder.tracks[0]).toEqual({ volume: 0.5, mute: false, solo: false });
    const soloed = changeTrack(separate, louder, "muted", 2, { ...FULL_MIX, solo: true });
    expect(heardMix(separate, soloed, "muted").map((track) => track.mute)).toEqual([true, false, false, false]);
  });

  test("a_clip_reopens_with_its_saved_state_unless_its_tracks_changed", () => {
    const stored = { tracks: [FULL_MIX, { ...FULL_MIX, volume: 0.3 }, FULL_MIX, FULL_MIX], full_mix_chosen: true };
    expect(openingMix(separate.length, stored)).toBe(stored);
    expect(openingMix(separate.length, { ...stored, tracks: stored.tracks.slice(1) }).full_mix_chosen).toBe(false);
  });

  test("the_export_keeps_track_one_when_only_the_setting_muted_it", () => {
    const opened = openingMix(separate.length, null);
    expect(audibleTracks(opened.tracks)).toEqual([true, true, true, true]);
    const muted = changeTrack(separate, { ...opened, full_mix_chosen: false }, "together", 0, { ...FULL_MIX, mute: true });
    expect(audibleTracks(muted.tracks)).toEqual([false, true, true, true]);
  });

  test("an_untouched_clip_is_compressed_with_track_one_alone", () => {
    expect(compressMix(separate, openingMix(separate.length, null), "muted")).toBeNull();
  });

  test("a_muted_app_stays_out_of_the_compressed_clip", () => {
    const opened = openingMix(separate.length, null);
    const muted = changeTrack(separate, opened, "muted", 3, { ...FULL_MIX, mute: true });
    expect(compressMix(separate, muted, "muted")).toEqual({
      single: { tracks: [1, 2], gains: [1, 1] },
      all: { tracks: [0, 1, 2], gains: [1, 1, 1] },
    });
  });

  test("a_soloed_track_is_compressed_alone_at_its_volume", () => {
    const opened = openingMix(separate.length, null);
    const soloed = changeTrack(separate, opened, "muted", 2, { volume: 0.5, mute: false, solo: true });
    expect(compressMix(separate, soloed, "muted")).toEqual({
      single: { tracks: [2], gains: [0.5] },
      all: { tracks: [2], gains: [0.5] },
    });
  });

  test("the_setting_picks_one_of_three_starts", () => {
    expect(fullMixStart(DEFAULT_PLAYER)).toBe("muted");
    expect(fullMixStart({ ...DEFAULT_PLAYER, mute_full_mix: false })).toBe("together");
    expect(fullMixStart({ ...DEFAULT_PLAYER, solo_full_mix: true })).toBe("solo");
  });

  const heard = (state: ClipMix, start: FullMixStart, kinds = separate) => audibleTracks(heardMix(kinds, state, start));

  test("the_full_mix_starts_alone_next_to_any_other_track", () => {
    expect(heard(openingMix(4, null), "solo")).toEqual([true, false, false, false]);
    expect(heard(openingMix(2, null), "solo", ["mix", "microphone"])).toEqual([true, false]);
    expect(heard(openingMix(1, null), "solo", ["mix"])).toEqual([true]);
    expect(heard(openingMix(2, null), "solo", ["microphone", "game"])).toEqual([true, true]);
  });

  test("soloing_another_track_replaces_the_full_mix_then_gives_it_back", () => {
    const opened = openingMix(separate.length, null);
    const soloed = changeTrack(separate, opened, "solo", 2, { ...FULL_MIX, solo: true });
    expect(heard(soloed, "solo")).toEqual([false, false, true, false]);
    expect(heard(changeTrack(separate, soloed, "solo", 2, FULL_MIX), "solo")).toEqual([true, false, false, false]);
  });

  test("the_full_mix_started_alone_leaves_the_others_when_muted_and_joins_them_when_unsoloed", () => {
    const opened = openingMix(separate.length, null);
    const alone = heardMix(separate, opened, "solo")[0] ?? FULL_MIX;
    expect(heard(changeTrack(separate, opened, "solo", 0, { ...alone, mute: true }), "solo")).toEqual([false, true, true, true]);
    expect(heard(changeTrack(separate, opened, "solo", 0, { ...alone, solo: false }), "solo")).toEqual([true, true, true, true]);
  });

  test("the_volume_of_a_full_mix_started_alone_keeps_it_alone", () => {
    const opened = openingMix(separate.length, null);
    const alone = heardMix(separate, opened, "solo")[0] ?? FULL_MIX;
    const quieter = changeTrack(separate, opened, "solo", 0, { ...alone, volume: 0.5 });
    expect(quieter).toEqual({ tracks: [{ ...FULL_MIX, volume: 0.5 }, FULL_MIX, FULL_MIX, FULL_MIX], full_mix_chosen: false });
    expect(heard(quieter, "solo")).toEqual([true, false, false, false]);
    expect(compressMix(separate, quieter, "solo")?.single).toEqual({ tracks: [0], gains: [0.5] });
  });

  test("soloing_the_full_mix_muted_by_the_setting_lets_it_be_heard", () => {
    const opened = openingMix(separate.length, null);
    const muted = heardMix(separate, opened, "muted")[0] ?? FULL_MIX;
    const soloed = changeTrack(separate, opened, "muted", 0, { ...muted, solo: true });
    expect(heard(soloed, "muted")).toEqual([true, false, false, false]);
    const back = heardMix(separate, soloed, "muted")[0] ?? FULL_MIX;
    expect(heard(changeTrack(separate, soloed, "muted", 0, { ...back, solo: false }), "muted")).toEqual([false, true, true, true]);
  });
});
