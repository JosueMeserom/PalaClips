export type Selection = ReadonlySet<string>;

export function toggled(selection: Selection, path: string): Selection {
  const next = new Set(selection);
  if (!next.delete(path)) next.add(path);
  return next;
}

/** Adds every clip from `anchor` to `path`, in the order they are shown. */
export function extended(paths: string[], selection: Selection, anchor: string | null, path: string): Selection {
  const to = paths.indexOf(path);
  const from = anchor === null ? to : paths.indexOf(anchor);
  if (to < 0 || from < 0) return new Set(selection).add(path);
  return new Set([...selection, ...paths.slice(Math.min(from, to), Math.max(from, to) + 1)]);
}

export function stillShown(paths: string[], selection: Selection): Selection {
  return new Set(paths.filter((path) => selection.has(path)));
}

export function oldestFirst<T extends { modified_ms: number }>(clips: T[]): T[] {
  return [...clips].sort((a, b) => a.modified_ms - b.modified_ms);
}
