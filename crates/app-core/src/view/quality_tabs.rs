use std::sync::{Mutex, PoisonError};

use palaclips_engine::config::EngineConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityTab {
    Replay,
    Recording,
    Common,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKey {
    Left,
    Right,
    Home,
    End,
}

impl QualityTab {
    pub const ALL: [Self; 3] = [Self::Replay, Self::Recording, Self::Common];

    pub fn after(self, key: TabKey) -> Self {
        let last = Self::ALL.len() - 1;
        let index = self as usize;
        Self::ALL[match key {
            TabKey::Left => index.checked_sub(1).unwrap_or(last),
            TabKey::Right => (index + 1) % Self::ALL.len(),
            TabKey::Home => 0,
            TabKey::End => last,
        }]
    }

    fn changed(self, saved: &EngineConfig, draft: &EngineConfig) -> bool {
        let (video, next) = (&saved.video, &draft.video);
        match self {
            Self::Replay => {
                saved.replay.duration_secs != draft.replay.duration_secs
                    || saved.replay.after_secs != draft.replay.after_secs
                    || saved.replay.storage != draft.replay.storage
                    || video.codec != next.codec
                    || video.quality != next.quality
                    || video.bitrate_kbps != next.bitrate_kbps
                    || video.fps != next.fps
                    || video.resolution != next.resolution
            }
            Self::Recording => saved.record.video != draft.record.video,
            Self::Common => {
                video.encoder != next.encoder
                    || video.keyframe_interval_secs != next.keyframe_interval_secs
                    || video.gpu_priority != next.gpu_priority
            }
        }
    }
}

pub fn changed_tabs(saved: &EngineConfig, draft: &EngineConfig) -> Vec<QualityTab> {
    QualityTab::ALL
        .into_iter()
        .filter(|tab| tab.changed(saved, draft))
        .collect()
}

static SESSION_TAB: Mutex<QualityTab> = Mutex::new(QualityTab::Replay);

pub fn remembered_tab() -> QualityTab {
    *SESSION_TAB.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn remember_tab(tab: QualityTab) {
    *SESSION_TAB.lock().unwrap_or_else(PoisonError::into_inner) = tab;
}

#[cfg(test)]
mod tests {
    use palaclips_engine::config::{GpuPriority, RecordVideo};

    use super::*;

    fn changed(change: impl Fn(&mut EngineConfig)) -> Vec<QualityTab> {
        let saved = EngineConfig::default();
        let mut draft = saved.clone();
        change(&mut draft);
        changed_tabs(&saved, &draft)
    }

    #[test]
    fn only_the_tab_holding_a_change_is_marked() {
        assert!(changed(|_| {}).is_empty());
        assert_eq!(
            changed(|config| config.replay.after_secs += 10),
            [QualityTab::Replay]
        );
        assert_eq!(
            changed(|config| {
                config.record.video = Some(RecordVideo::from_video(&config.video));
            }),
            [QualityTab::Recording]
        );
        assert_eq!(
            changed(|config| config.video.gpu_priority = GpuPriority::Capture),
            [QualityTab::Common]
        );
    }

    #[test]
    fn settings_outside_the_page_mark_no_tab() {
        assert!(changed(|config| config.replay.arm_on_startup ^= true).is_empty());
    }

    #[test]
    fn arrows_wrap_and_home_end_jump() {
        use QualityTab::{Common, Recording, Replay};
        for (tab, key, next) in [
            (Replay, TabKey::Right, Recording),
            (Common, TabKey::Right, Replay),
            (Replay, TabKey::Left, Common),
            (Common, TabKey::Left, Recording),
            (Recording, TabKey::Home, Replay),
            (Recording, TabKey::End, Common),
        ] {
            assert_eq!(tab.after(key), next, "{tab:?} {key:?}");
        }
    }

    #[test]
    fn the_chosen_tab_is_kept_for_the_session() {
        assert_eq!(remembered_tab(), QualityTab::Replay);
        remember_tab(QualityTab::Recording);
        assert_eq!(remembered_tab(), QualityTab::Recording);
    }
}
