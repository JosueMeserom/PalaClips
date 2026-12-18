import { describe, expect, test } from "vitest";
import { knownApps, roleOf, withRole } from "./games.ts";
import type { AppSession, TargetInfo } from "./ipc.ts";

const games = { always: ["DeltaForceClient-Win64-Shipping.exe"], ignored: ["Tools3000.exe"] };

describe("game lists", () => {
  test("an_app_changes_list_whatever_its_case", () => {
    const next = withRole(games, "tools3000.exe", "always");
    expect(next).toEqual({ always: ["DeltaForceClient-Win64-Shipping.exe", "tools3000.exe"], ignored: [] });
    expect(roleOf(next, "TOOLS3000.EXE")).toBe("always");
  });

  test("a_choice_made_again_or_undone_changes_nothing", () => {
    const two = { always: ["a.exe", "B.exe"], ignored: [] };
    expect(withRole(two, "a.exe", "always")).toEqual(two);
    expect(withRole(withRole(two, "a.exe", "ignored"), "a.exe", "always")).toEqual(two);
    expect(withRole(withRole(two, "a.exe", null), "a.exe", "always")).toEqual(two);
  });

  test("a_removed_app_is_in_no_list", () => {
    const next = withRole(games, "TOOLS3000.exe", null);
    expect(next.ignored).toEqual([]);
    expect(roleOf(next, "Tools3000.exe")).toBeNull();
  });
});

describe("known apps", () => {
  const session = { exe_name: "Discord.exe", app_name: "Discord", process_id: 7, peak: 0 } as AppSession;
  const target = { kind: "window", exe_name: "discord.exe", app_name: "Discord", process_id: 8 } as TargetInfo;

  test("an_app_is_known_once", () => {
    const apps = knownApps({}, [session], [target], ["DISCORD.EXE"]);
    expect([...apps.values()]).toEqual([{ exe: "Discord.exe", name: "Discord", processId: 7 }]);
  });

  test("an_app_is_known_by_its_window_but_not_by_a_screen", () => {
    const screen: TargetInfo = {
      kind: "monitor",
      device_name: "\\\\.\\DISPLAY1",
      monitor_path: null,
      name: "Screen",
      width: 2560,
      height: 1440,
      refresh_rate: 240,
      primary: true,
    };
    const apps = knownApps({}, [], [target, screen], []);
    expect([...apps.values()]).toEqual([{ exe: "discord.exe", name: "Discord", processId: 8 }]);
  });

  test("a_closed_app_taken_for_a_game_is_still_known", () => {
    const apps = knownApps({ "tools3000.exe": "Tools" }, [], [], ["cs2.exe"]);
    expect(apps.get("tools3000.exe")).toEqual({ exe: "tools3000.exe", name: "Tools", processId: null });
    expect(apps.get("cs2.exe")).toEqual({ exe: "cs2.exe", name: "cs2", processId: null });
  });
});
