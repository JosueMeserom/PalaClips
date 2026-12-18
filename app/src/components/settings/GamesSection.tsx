import { FolderOpen, Search, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { type GameRole, type KnownApp, knownApps, roleOf, withRole } from "../../lib/games.ts";
import { errorText, localeCompare, useT } from "../../lib/i18n.ts";
import { type AppSession, type TargetInfo, listAppSessions, listCaptureTargets, pickAppExe } from "../../lib/ipc.ts";
import { AppGlyph } from "./AppGlyph.tsx";
import { Segmented } from "./controls.tsx";
import { ConfigFooter, LoadError, useConfigDraft } from "./configDraft.tsx";

const BUTTON = "pressable h-9 rounded-md border border-line-strong px-3 font-medium text-ink hover:bg-surface-hover";
const ROW = "grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 border-b border-line px-5 py-2";

function AppName({ app }: { app: KnownApp }) {
  return (
    <span className="flex min-w-0 items-center gap-2.5">
      <AppGlyph exe={app.exe} processId={app.processId} kind="application" color="var(--ink-2)" />
      <span className="min-w-0">
        <span className="block truncate font-semibold" title={app.name}>
          {app.name}
        </span>
        <span className="block truncate text-[12px] text-ink-3" title={app.exe}>
          {app.exe}
        </span>
      </span>
    </span>
  );
}

export function GamesSection() {
  const t = useT();
  const { config, loadError } = useConfigDraft("settings.sections.games");
  const [sessions, setSessions] = useState<AppSession[]>([]);
  const [targets, setTargets] = useState<TargetInfo[]>([]);
  const [listError, setListError] = useState<string | null>(null);
  const [pickError, setPickError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [query, setQuery] = useState("");
  const pageRef = useRef<HTMLDivElement>(null);
  const moved = useRef<string | null>(null);

  useEffect(() => {
    if (moved.current === null) return;
    const row = pageRef.current?.querySelector(`[data-exe="${CSS.escape(moved.current)}"]`);
    moved.current = null;
    const target = row?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]') ?? row?.querySelector("button");
    (target ?? pageRef.current)?.focus();
  });

  useEffect(() => {
    let current = true;
    const refresh = () =>
      Promise.allSettled([listAppSessions(), listCaptureTargets()]).then(([nextSessions, nextTargets]) => {
        if (!current) return;
        if (nextSessions.status === "fulfilled") setSessions(nextSessions.value);
        if (nextTargets.status === "fulfilled") setTargets(nextTargets.value);
        const failed = [nextSessions, nextTargets].find((result) => result.status === "rejected");
        setListError(failed ? errorText(failed.reason) : null);
        setLoaded(true);
      });
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      current = false;
      window.removeEventListener("focus", refresh);
    };
  }, []);

  if (!config) return <LoadError message={loadError} />;
  const { draft } = config;
  const { games } = draft;
  const apps = [
    ...knownApps(draft.storage.game_names, sessions, targets, [...games.always, ...games.ignored]).values(),
  ].sort((a, b) => localeCompare(a.name, b.name));
  const sorted = apps.filter((app) => roleOf(games, app.exe));
  const needle = query.trim().toLowerCase();
  const available = apps
    .filter((app) => !roleOf(games, app.exe))
    .filter((app) => !needle || app.name.toLowerCase().includes(needle) || app.exe.toLowerCase().includes(needle));

  const setRole = (exe: string, role: GameRole | null) => {
    setPickError(null);
    config.change({ ...draft, games: withRole(games, exe, role) });
  };
  const moveTo = (exe: string, role: GameRole | null) => {
    moved.current = exe.toLowerCase();
    setRole(exe, role);
  };

  const browse = () => {
    setPickError(null);
    pickAppExe().then(
      (picked) => {
        if (!picked) return;
        const known = sorted.find((app) => app.exe.toLowerCase() === picked.exe_name.toLowerCase());
        if (known) setPickError(t("settings.games.alreadyListed", { name: known.name }));
        else moveTo(picked.exe_name, "always");
      },
      (failure) => setPickError(errorText(failure)),
    );
  };

  return (
    <div ref={pageRef} tabIndex={-1} className="outline-none">
      <div className="border-b border-line px-5 py-3">
        <p className="max-w-[72ch] text-[13px] text-ink-2">
          {t(draft.capture.kind === "window" ? "settings.games.windowCapture" : "settings.games.help")}
        </p>
      </div>
      {sorted.length === 0 ? (
        <p className="border-b border-line px-5 py-3 text-[13px] text-ink-2">{t("settings.games.empty")}</p>
      ) : (
        <ul aria-label={t("settings.games.listed")}>
          {sorted.map((app) => (
            <li key={app.exe.toLowerCase()} data-exe={app.exe.toLowerCase()} className={ROW}>
              <AppName app={app} />
              <span className="flex items-center gap-3">
                <Segmented
                  value={roleOf(games, app.exe) ?? "always"}
                  label={t("settings.games.roleOf", { name: app.name })}
                  options={[
                    { value: "always", label: t("settings.games.always") },
                    { value: "ignored", label: t("settings.games.ignored") },
                  ]}
                  onChange={(role) => setRole(app.exe, role)}
                />
                <button
                  type="button"
                  aria-label={t("settings.games.remove", { name: app.name })}
                  onClick={() => moveTo(app.exe, null)}
                  className="pressable flex size-9 items-center justify-center rounded-md text-ink-2 hover:bg-surface-hover hover:text-ink"
                >
                  <X size={18} aria-hidden />
                </button>
              </span>
            </li>
          ))}
        </ul>
      )}

      <section aria-labelledby="add-game-title" className="pb-5">
        <div className="flex flex-wrap items-center gap-3 px-5 pt-5 pb-3">
          <h3 id="add-game-title" className="mr-auto text-[15px] font-semibold">
            {t("settings.audio.addApp")}
          </h3>
          <label className="relative flex items-center">
            <Search size={16} aria-hidden className="pointer-events-none absolute left-2.5 text-ink-3" />
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={t("settings.audio.search")}
              aria-label={t("settings.audio.searchLabel")}
              className="h-9 w-52 rounded-md border border-ink-3 bg-surface pr-2.5 pl-8 text-[14px] text-ink placeholder:text-ink-3 hover:border-ink-2"
            />
          </label>
          <button type="button" onClick={browse} className={`${BUTTON} flex items-center gap-2`}>
            <FolderOpen size={16} aria-hidden />
            {t("settings.audio.browse")}
          </button>
        </div>
        {(pickError ?? listError) && (
          <p role="alert" className="border-t border-line px-5 py-3 text-[13px] text-warn">
            {pickError ?? listError}
          </p>
        )}
        {available.length > 0 && (
          <ul className="border-t border-line">
            {available.map((app) => (
              <li key={app.exe.toLowerCase()} data-exe={app.exe.toLowerCase()} className={ROW}>
                <AppName app={app} />
                <span className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => moveTo(app.exe, "always")}
                    aria-label={t("settings.games.markGameNamed", { name: app.name })}
                    className={BUTTON}
                  >
                    {t("settings.games.markGame")}
                  </button>
                  <button
                    type="button"
                    onClick={() => moveTo(app.exe, "ignored")}
                    aria-label={t("settings.games.ignoreNamed", { name: app.name })}
                    className={BUTTON}
                  >
                    {t("settings.games.ignore")}
                  </button>
                </span>
              </li>
            ))}
          </ul>
        )}
        {loaded && !listError && available.length === 0 && (
          <p className="border-t border-line px-5 py-3 text-[13px] text-ink-2">
            {needle ? t("settings.audio.noMatch") : t("settings.audio.noOther")}
          </p>
        )}
      </section>
      <ConfigFooter config={config} focusAfter={pageRef} />
    </div>
  );
}
