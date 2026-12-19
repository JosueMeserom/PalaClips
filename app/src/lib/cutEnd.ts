export const CUT_ENDS = ["continue", "loop", "stop"] as const;
export type CutEnd = (typeof CUT_ENDS)[number];

interface Cut {
  start: number;
  end: number;
}

const AT_END_FRAMES = 2;

export function resumeAt(mode: CutEnd, now: number, cut: Cut, frame: number): number {
  const atEnd = Math.abs(now - cut.end) <= AT_END_FRAMES * frame;
  return mode !== "continue" && atEnd ? cut.start : now;
}

/** Tells when playback crosses the end of the cut. Playing from after the end never triggers it. */
export class CutWatch {
  private inside = false;

  /** The playhead was put somewhere else: going past the end this way is not reaching it. */
  moved(now: number, cut: Cut) {
    this.inside = now < cut.end;
  }

  reached(mode: CutEnd, now: number, cut: Cut): boolean {
    const crossed = this.inside && now >= cut.end;
    this.inside = now < cut.end;
    return crossed && mode !== "continue";
  }
}
