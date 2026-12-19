import { describe, expect, test } from "vitest";
import { CutWatch, resumeAt } from "./cutEnd.ts";

const cut = { start: 2, end: 5 };
const frame = 1 / 60;

describe("cut end", () => {
  test("crossing_the_end_is_told_once_when_looping_or_stopping", () => {
    for (const mode of ["loop", "stop"] as const) {
      const watch = new CutWatch();
      expect([4.9, 4.99, 5.01, 5.03].map((now) => watch.reached(mode, now, cut))).toEqual([false, false, true, false]);
    }
  });

  test("playing_on_never_tells", () => {
    const watch = new CutWatch();
    expect([4.9, 5.1].map((now) => watch.reached("continue", now, cut))).toEqual([false, false]);
  });

  test("starting_after_the_cut_plays_to_the_end_of_the_clip", () => {
    const watch = new CutWatch();
    expect([6, 6.1, 7].map((now) => watch.reached("loop", now, cut))).toEqual([false, false, false]);
  });

  test("jumping_past_the_end_does_not_count_as_reaching_it", () => {
    const watch = new CutWatch();
    watch.reached("loop", 4, cut);
    watch.moved(6, cut);
    expect(watch.reached("loop", 6.1, cut)).toBe(false);
    watch.moved(4, cut);
    expect(watch.reached("loop", 5.01, cut)).toBe(true);
  });

  test("pulling_the_end_before_the_playhead_counts_as_crossing_it", () => {
    const watch = new CutWatch();
    expect(watch.reached("loop", 4, cut)).toBe(false);
    expect(watch.reached("loop", 4.02, { start: 2, end: 3 })).toBe(true);
  });

  test("play_at_the_end_goes_back_to_the_start_of_the_cut", () => {
    expect(resumeAt("loop", 5, cut, frame)).toBe(2);
    expect(resumeAt("stop", 5 - frame, cut, frame)).toBe(2);
    expect(resumeAt("stop", 4, cut, frame)).toBe(4);
    expect(resumeAt("stop", 6, cut, frame)).toBe(6);
    expect(resumeAt("continue", 5, cut, frame)).toBe(5);
  });
});
