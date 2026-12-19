import { type KeyboardEvent, type PointerEvent, type ReactNode, useRef, useState } from "react";
import { useT } from "../../lib/i18n.ts";
import { saveVideoShare, savedVideoShare, videoHeight } from "../../lib/playerView.ts";

const KEY_STEP_PX = 24;

interface Drag {
  y: number;
  height: number;
  room: number;
  total: number;
}

/** Holds the video; its bottom edge is dragged to trade height with the tracks below. */
export function VideoPane({ children }: { children: ReactNode }) {
  const t = useT();
  const pane = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const [share, setShare] = useState(savedVideoShare);

  const measure = (y: number): Drag | null => {
    const player = pane.current?.parentElement;
    if (!pane.current || !player) return null;
    const height = pane.current.clientHeight;
    const tracks = player.querySelector("[data-tracks]")?.clientHeight ?? 0;
    return { y, height, room: height + tracks, total: player.clientHeight };
  };
  const resize = (from: Drag, height: number) => {
    const next = videoHeight(height, from.room) / Math.max(1, from.total);
    setShare(next);
    return next;
  };
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = measure(event.clientY);
  };
  const move = (event: PointerEvent<HTMLDivElement>) => {
    const from = drag.current;
    if (from && event.clientY !== from.y) resize(from, from.height + event.clientY - from.y);
  };
  const up = () => {
    if (drag.current) saveVideoShare(share);
    drag.current = null;
  };
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const from = step ? measure(0) : null;
    if (!from) return;
    event.preventDefault();
    event.stopPropagation();
    saveVideoShare(resize(from, from.height + step * KEY_STEP_PX));
  };
  const reset = () => {
    setShare(null);
    saveVideoShare(null);
  };

  return (
    <>
      <div
        ref={pane}
        className={`flex min-h-28 justify-center bg-meter-ground ${
          share === null ? "aspect-video max-h-[min(40vh,calc(100vh-380px))] w-full" : ""
        }`}
        style={share === null ? undefined : { height: `${share * 100}%` }}
      >
        {children}
      </div>
      <div
        role="separator"
        tabIndex={0}
        aria-orientation="horizontal"
        aria-label={t("player.videoHeight")}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={share === null ? undefined : Math.round(share * 100)}
        title={t("player.videoHeightHelp")}
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={up}
        onDoubleClick={reset}
        onKeyDown={keys}
        className="group flex h-2.5 shrink-0 cursor-ns-resize touch-none items-center justify-center bg-surface hover:bg-surface-hover"
      >
        <span aria-hidden className="h-[3px] w-12 rounded-full bg-line-strong group-hover:bg-ink-2" />
      </div>
    </>
  );
}
