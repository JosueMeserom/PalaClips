import { useEffect, useId, useState } from "react";
import { bytes } from "../../lib/format.ts";
import { errorText, localeCompare, useT } from "../../lib/i18n.ts";
import {
  type QuotaPreview,
  type StorageStatus,
  openClipsDir,
  pickClipsDir,
  quotaPreview,
  storageStatus,
} from "../../lib/ipc.ts";
import { configReady, saveConfig, useLiveConfig } from "../../lib/useConfig.ts";
import { NumberField, SettingRow, Switch } from "./controls.tsx";

const BUTTON =
  "pressable h-9 rounded-md border border-line-strong px-3.5 font-medium text-ink hover:bg-surface-hover";

function GameNameRow({
  exe,
  name,
  error,
  onCommit,
  onCancel,
}: {
  exe: string;
  name: string;
  error: string | null;
  onCommit: (name: string) => void;
  onCancel: () => void;
}) {
  const t = useT();
  const [text, setText] = useState(name);
  const errorId = useId();
  useEffect(() => setText(name), [name]);
  const commit = () => {
    const next = text.trim().replace(/\s+/g, " ");
    if (next === name) setText(name);
    else onCommit(next);
  };
  return (
    <li className="grid grid-cols-[minmax(0,16rem)_minmax(0,1fr)] items-center gap-x-6 gap-y-1 border-b border-line px-5 py-2.5">
      <input
        type="text"
        value={text}
        spellCheck={false}
        onChange={(event) => setText(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") commit();
          if (event.key === "Escape") {
            setText(name);
            onCancel();
          }
        }}
        aria-label={t("settings.storage.folderFor", { exe })}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? errorId : undefined}
        className="h-9 w-full rounded-md border border-ink-3 bg-surface px-2.5 text-[14px] text-ink hover:border-ink-2 aria-invalid:border-warn"
      />
      <span className="truncate text-[13px] text-ink-3" title={exe}>
        {exe}
      </span>
      {error && (
        <p id={errorId} role="alert" className="col-span-2 text-[13px] text-warn">
          {error}
        </p>
      )}
    </li>
  );
}

const DEFAULT_QUOTA_GB = 100;

function QuotaRow({ quota, onApply }: { quota: number | null; onApply: (quota: number | null) => Promise<void> }) {
  const t = useT();
  const [pending, setPending] = useState<{ quota: number; preview: QuotaPreview } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const apply = (next: number | null) =>
    onApply(next).then(
      () => setPending(null),
      (failure) => setError(errorText(failure)),
    );
  const request = (next: number | null) => {
    setError(null);
    setPending(null);
    if (next === null) {
      apply(null);
      return;
    }
    quotaPreview(next).then(
      (preview) => (preview.deleted.length > 0 ? setPending({ quota: next, preview }) : apply(next)),
      (failure) => setError(errorText(failure)),
    );
  };
  const freed = pending?.preview.deleted.reduce((sum, clip) => sum + clip.size_bytes, 0) ?? 0;

  return (
    <>
      <SettingRow label={t("settings.storage.quota")} help={t("settings.storage.quotaHelp")} error={error}>
        <span className="flex items-center gap-3">
          {quota !== null && (
            <NumberField
              value={quota}
              min={1}
              max={100_000}
              unit={t("units.gbUnit")}
              label={t("settings.storage.quotaLabel")}
              onCommit={request}
            />
          )}
          <Switch
            checked={quota !== null || pending !== null}
            label={t("settings.storage.quota")}
            onChange={(on) => request(on ? DEFAULT_QUOTA_GB : null)}
          />
        </span>
      </SettingRow>
      {pending && (
        <div role="alert" className="flex flex-wrap items-center gap-3 border-b border-line bg-surface-2 px-5 py-4">
          <p className="flex-1 text-[14px] text-ink">
            {t("settings.storage.quotaConfirm", { count: pending.preview.deleted.length, size: bytes(freed) })}
          </p>
          <button
            type="button"
            onClick={() => apply(pending.quota)}
            className="pressable h-9 rounded-md bg-ink px-3.5 font-semibold text-ground hover:bg-ink/90"
          >
            {t("settings.storage.quotaApply")}
          </button>
          <button type="button" onClick={() => setPending(null)} className={BUTTON}>
            {t("settings.cancel")}
          </button>
        </div>
      )}
    </>
  );
}

export function StorageSection({ folderOnly = false }: { folderOnly?: boolean }) {
  const t = useT();
  const config = useLiveConfig();
  const [status, setStatus] = useState<StorageStatus | null>(null);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [nameError, setNameError] = useState<{ exe: string; message: string } | null>(null);

  const refreshStatus = () => storageStatus().then(setStatus, () => setStatus(null));

  useEffect(() => {
    configReady().catch((failure) => setFolderError(errorText(failure)));
    refreshStatus();
  }, []);

  if (!config) {
    return folderError ? (
      <p role="alert" className="border-b border-line bg-surface-2 px-5 py-3 text-[13px] text-warn">
        {folderError}
      </p>
    ) : null;
  }


  const changeFolder = () => {
    setFolderError(null);
    pickClipsDir()
      .then((dir) => {
        if (!dir) return;
        return saveConfig({ storage: { clips_dir: dir } }).then(refreshStatus);
      })
      .catch((failure) => setFolderError(errorText(failure)));
  };

  const openFolder = () => {
    setFolderError(null);
    openClipsDir().catch((failure) => setFolderError(errorText(failure)));
  };

  const rename = (exe: string, name: string) => {
    setNameError(null);
    saveConfig({ storage: { game_names: { [exe]: name } } }).catch((failure) =>
      setNameError({ exe, message: errorText(failure) }),
    );
  };

  const games = Object.entries(config.storage.game_names).sort(([, a], [, b]) => localeCompare(a, b));

  return (
    <>
      <SettingRow
        label={t("settings.storage.folder")}
        error={folderError}
        help={
          <>
            <span className="block break-all">{status?.clips_dir ?? "—"}</span>
            {status && (
              <span className="score mt-0.5 block text-[14px]">
                {t("settings.storage.freeOf", { free: bytes(status.free_bytes), total: bytes(status.total_bytes) })}
              </span>
            )}
          </>
        }
      >
        <span className="flex gap-2">
          <button type="button" onClick={changeFolder} className={BUTTON}>
            {t("settings.storage.change")}
          </button>
          <button type="button" onClick={openFolder} className={BUTTON}>
            {t("settings.storage.open")}
          </button>
        </span>
      </SettingRow>

      {!folderOnly && (
        <>
          <QuotaRow
            quota={config.storage.quota_gb}
            onApply={(quota_gb) => saveConfig({ storage: { quota_gb } }).then(refreshStatus)}
          />

          <section aria-labelledby="game-names-title">
            <div className="border-b border-line px-5 pt-5 pb-3">
              <h3 id="game-names-title" className="text-[15px] font-semibold">
                {t("settings.storage.gameNames")}
              </h3>
              <p className="mt-0.5 text-[13px] text-ink-2">{t("settings.storage.gameNamesHelp")}</p>
            </div>
            {games.length === 0 ? (
              <p className="border-b border-line px-5 py-3 text-[13px] text-ink-2">{t("settings.storage.noGames")}</p>
            ) : (
              <ul>
                <li
                  aria-hidden="true"
                  className="grid grid-cols-[minmax(0,16rem)_minmax(0,1fr)] gap-x-6 border-b border-line px-5 py-2"
                >
                  <span className="label">{t("settings.storage.folderColumn")}</span>
                  <span className="label">{t("settings.storage.exeColumn")}</span>
                </li>
                {games.map(([exe, name]) => (
                  <GameNameRow
                    key={exe}
                    exe={exe}
                    name={name}
                    error={nameError?.exe === exe ? nameError.message : null}
                    onCommit={(next) => rename(exe, next)}
                    onCancel={() => setNameError(null)}
                  />
                ))}
              </ul>
            )}
          </section>
        </>
      )}
    </>
  );
}
