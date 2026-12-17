import type { AppSession, EngineConfig, TargetInfo } from "./ipc.ts";

export type GameLists = EngineConfig["games"];
export type GameRole = keyof GameLists;

export interface KnownApp {
  exe: string;
  name: string;
  processId: number | null;
}

const sameExe = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const byExe = (a: string, b: string) => (a.toLowerCase() < b.toLowerCase() ? -1 : 1);

export function withRole(games: GameLists, exe: string, role: GameRole | null): GameLists {
  if (role && roleOf(games, exe) === role) return games;
  const without = (list: string[]) => list.filter((listed) => !sameExe(listed, exe));
  const next = { always: without(games.always), ignored: without(games.ignored) };
  return role ? { ...next, [role]: [...next[role], exe].sort(byExe) } : next;
}

export function roleOf(games: GameLists, exe: string): GameRole | null {
  if (games.always.some((listed) => sameExe(listed, exe))) return "always";
  return games.ignored.some((listed) => sameExe(listed, exe)) ? "ignored" : null;
}

export function exeStem(exe: string): string {
  return exe.replace(/\.exe$/i, "");
}

export function knownApps(
  gameNames: Record<string, string>,
  sessions: AppSession[],
  targets: TargetInfo[],
  listed: string[],
): Map<string, KnownApp> {
  const apps = new Map<string, KnownApp>();
  const add = (exe: string, name: string, processId: number | null) => {
    const key = exe.toLowerCase();
    if (apps.has(key)) return;
    apps.set(key, { exe, name: gameNames[key] ?? name, processId });
  };
  for (const session of sessions) add(session.exe_name, session.app_name, session.process_id);
  for (const target of targets) if (target.kind === "window") add(target.exe_name, target.app_name, target.process_id);
  for (const exe of [...Object.keys(gameNames), ...listed]) add(exe, exeStem(exe), null);
  return apps;
}
