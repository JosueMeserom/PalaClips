import { useEffect, useState } from "react";
import { iconUrl } from "../../lib/appIcons.ts";
import type { TrackKind } from "../../lib/ipc.ts";
import { trackIcon } from "../../lib/tracks.ts";

export function AppGlyph({ exe, processId, kind, color }: { exe: string | null; processId: number | null; kind: TrackKind; color: string }) {
  const [icon, setIcon] = useState<string | null>(null);
  useEffect(() => {
    if (!exe || processId === null) return;
    let current = true;
    iconUrl(exe, processId).then((url) => current && setIcon(url));
    return () => {
      current = false;
    };
  }, [exe, processId]);
  if (icon) return <img src={icon} alt="" className="size-5 shrink-0" />;
  const Icon = trackIcon(kind);
  return <Icon size={18} aria-hidden className="shrink-0" style={{ color }} />;
}
