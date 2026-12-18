import { GamesSection } from "./GamesSection.tsx";
import { GeneralSection } from "./GeneralSection.tsx";
import { useT } from "../../lib/i18n.ts";
import { HotkeysSection } from "./HotkeysSection.tsx";
import { RecordingSection } from "./RecordingSection.tsx";
import { ReplaySection } from "./ReplaySection.tsx";
import { StorageSection } from "./StorageSection.tsx";

export type SectionId = "replay" | "recording" | "games" | "hotkeys" | "storage" | "general";

const SECTIONS: SectionId[] = ["replay", "recording", "games", "hotkeys", "storage", "general"];

export function Settings({
  section,
  focusKey,
  onSection,
}: {
  section: SectionId;
  focusKey: number;
  onSection: (section: SectionId) => void;
}) {
  const t = useT();

  return (
    <div className="grid min-h-full grid-cols-[200px_minmax(0,1fr)]">
      <nav aria-label={t("settings.nav")} className="border-r border-line bg-surface">
        <div className="sticky top-0 py-4">
        <h1 className="px-5 pb-3 text-[17px] font-semibold">{t("settings.title")}</h1>
        <ul className="flex flex-col gap-0.5 px-2">
          {SECTIONS.map((id) => {
            const active = id === section;
            return (
              <li key={id}>
                <button
                  type="button"
                  onClick={() => onSection(id)}
                  aria-current={active ? "page" : undefined}
                  className={`pressable w-full rounded-md px-3 py-2 text-left text-[14px] ${
                    active ? "bg-surface-2 font-semibold text-ink" : "text-ink-2 hover:bg-surface-hover hover:text-ink"
                  }`}
                >
                  {t(`settings.sections.${id}`)}
                </button>
              </li>
            );
          })}
        </ul>
        </div>
      </nav>
      <section aria-labelledby="settings-section-title" className="min-w-0">
        <h2 id="settings-section-title" className="border-b border-line px-5 pt-6 pb-4 text-[22px] font-semibold">
          {t(`settings.sections.${section}`)}
        </h2>
        {section === "hotkeys" && <HotkeysSection />}
        {section === "general" && <GeneralSection />}
        {section === "replay" && <ReplaySection focusKey={focusKey} />}
        {section === "recording" && <RecordingSection />}
        {section === "games" && <GamesSection />}
        {section === "storage" && <StorageSection />}
      </section>
    </div>
  );
}
