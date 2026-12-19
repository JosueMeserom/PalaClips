import { describe, expect, test } from "vitest";
import { extended, oldestFirst, stillShown, toggled } from "./selection.ts";

const paths = ["a", "b", "c", "d", "e"];

describe("selection", () => {
  test("a_click_adds_then_removes_a_clip", () => {
    const one = toggled(new Set(), "b");
    expect([...one]).toEqual(["b"]);
    expect([...toggled(one, "b")]).toEqual([]);
  });

  test("a_range_works_both_ways_and_keeps_what_was_selected", () => {
    expect([...extended(paths, new Set(["e"]), "b", "d")].sort()).toEqual(["b", "c", "d", "e"]);
    expect([...extended(paths, new Set(), "d", "b")].sort()).toEqual(["b", "c", "d"]);
  });

  test("a_range_without_a_usable_anchor_takes_the_clicked_clip", () => {
    expect([...extended(paths, new Set(), null, "c")]).toEqual(["c"]);
    expect([...extended(paths, new Set(["a"]), "gone", "c")]).toEqual(["a", "c"]);
  });

  test("clips_that_left_the_list_leave_the_selection", () => {
    expect([...stillShown(["a", "c"], new Set(["a", "b"]))]).toEqual(["a"]);
  });

  test("clips_are_joined_from_the_oldest", () => {
    const clips = [{ modified_ms: 3 }, { modified_ms: 1 }, { modified_ms: 2 }];
    expect(oldestFirst(clips).map((clip) => clip.modified_ms)).toEqual([1, 2, 3]);
  });
});
