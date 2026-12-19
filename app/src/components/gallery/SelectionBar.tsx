import { CheckCheck, Combine, Shrink, Trash2, X } from "lucide-react";
import type { ReactNode } from "react";
import { bytes, clock } from "../../lib/format.ts";
import { number, useT } from "../../lib/i18n.ts";
import type { Clip } from "../../lib/ipc.ts";
import type { JoinJob } from "../../lib/useJoin.ts";

const BUTTON =
  "pressable inline-flex h-9 items-center gap-2 rounded-md border border-line-strong px-3 text-[14px] font-medium text-ink hover:bg-surface-hover disabled:cursor-not-allowed disabled:border-line disabled:text-ink-3 disabled:hover:bg-transparent";

function Action({
  label,
  help,
  disabled,
  onClick,
  children,
}: {
  label: string;
  help?: string;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button type="button" disabled={disabled} title={help} onClick={onClick} className={BUTTON}>
      {children}
      {label}
    </button>
  );
}

export function SelectionBar({
  clips,
  total,
  job,
  onAll,
  onJoin,
  onCancelJoin,
  onCompress,
  onTrash,
  onClose,
}: {
  clips: Clip[];
  total: number;
  job: JoinJob | null;
  onAll: () => void;
  onJoin: () => void;
  onCancelJoin: () => void;
  onCompress: () => void;
  onTrash: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const none = clips.length === 0;
  const size = clips.reduce((sum, clip) => sum + clip.size_bytes, 0);
  const duration = clips.reduce((sum, clip) => sum + clip.duration_secs, 0);
  return (
    <div
      role="toolbar"
      aria-label={t("gallery.selection")}
      className="flex flex-wrap items-center gap-2 border-b border-line bg-surface-2 px-5 py-2"
    >
      <p role="status" className="mr-auto flex items-baseline gap-2 text-[14px] font-semibold">
        {t("gallery.selected", { count: clips.length })}
        {!none && <span className="score text-[14px] font-medium text-ink-2">{`${clock(duration)} · ${bytes(size)}`}</span>}
      </p>
      {job ? (
        <>
          <span className="score text-[15px] text-ink-2">
            {t("gallery.joining", { percent: t("units.percent", { value: number(job.progress * 100) }) })}
          </span>
          <Action label={t("settings.cancel")} onClick={onCancelJoin}>
            <X size={16} aria-hidden />
          </Action>
        </>
      ) : (
        <>
          <Action label={t("gallery.selectAll")} disabled={clips.length === total} onClick={onAll}>
            <CheckCheck size={16} aria-hidden />
          </Action>
          <Action label={t("gallery.join")} help={t("gallery.joinHelp")} disabled={clips.length < 2} onClick={onJoin}>
            <Combine size={16} aria-hidden />
          </Action>
          <Action label={t("gallery.compress")} disabled={none} onClick={onCompress}>
            <Shrink size={16} aria-hidden />
          </Action>
          <Action label={t("gallery.trash")} disabled={none} onClick={onTrash}>
            <Trash2 size={16} aria-hidden />
          </Action>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("gallery.selectEnd")}
            title={t("shortcuts.withKey", { label: t("gallery.selectEnd"), key: t("keys.escape") })}
            className="pressable flex size-9 items-center justify-center rounded-md text-ink-3 hover:bg-surface-hover hover:text-ink"
          >
            <X size={18} aria-hidden />
          </button>
        </>
      )}
    </div>
  );
}
