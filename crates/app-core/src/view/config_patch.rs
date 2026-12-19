use palaclips_engine::config::EngineConfig;
use serde_json::{Map, Value};

pub fn config_patch(saved: &EngineConfig, next: &EngineConfig) -> serde_json::Result<Value> {
    let (saved, next) = (serde_json::to_value(saved)?, serde_json::to_value(next)?);
    Ok(difference(&saved, &next).unwrap_or_else(|| Value::Object(Map::new())))
}

fn difference(saved: &Value, next: &Value) -> Option<Value> {
    if saved == next {
        return None;
    }
    match (saved, next) {
        (Value::Object(saved), Value::Object(next))
            if !saved.contains_key("kind") && !next.contains_key("kind") =>
        {
            let changed: Map<String, Value> = next
                .iter()
                .filter_map(|(key, value)| {
                    let before = saved.get(key).unwrap_or(&Value::Null);
                    Some((key.clone(), difference(before, value)?))
                })
                .collect();
            Some(Value::Object(changed))
        }
        _ => Some(next.clone()),
    }
}

#[cfg(test)]
mod tests {
    use palaclips_engine::config::{AppTrack, CaptureTarget, OutputResolution};
    use serde_json::json;

    use super::*;
    use crate::settings::patched;

    fn base() -> EngineConfig {
        let mut config = EngineConfig {
            capture: CaptureTarget::Window {
                exe_name: "game.exe".into(),
                title_hint: None,
            },
            ..EngineConfig::default()
        };
        config.audio.app_tracks = vec![AppTrack {
            exe_name: "discord.exe".into(),
            label: "Discord".into(),
            enabled: true,
            sync_offset_ms: 0,
        }];
        config
    }

    fn with(config: &EngineConfig, change: impl FnOnce(&mut EngineConfig)) -> EngineConfig {
        let mut config = config.clone();
        change(&mut config);
        config
    }

    #[test]
    fn patch_holds_only_the_changed_fields() {
        let next = with(&base(), |config| config.video.fps = 120);
        let patch = config_patch(&base(), &next).expect("patch");
        assert_eq!(patch, json!({ "video": { "fps": 120 } }));
    }

    #[test]
    fn tagged_values_and_lists_are_replaced_whole() {
        let next = with(&base(), |config| {
            config.capture = CaptureTarget::PrimaryMonitor;
            config.video.resolution = OutputResolution::Height { height: 1080 };
            config.audio.app_tracks.clear();
        });
        let patch = config_patch(&base(), &next).expect("patch");
        assert_eq!(
            patch,
            json!({
                "capture": { "kind": "primary_monitor" },
                "video": { "resolution": { "kind": "height", "height": 1080 } },
                "audio": { "app_tracks": [] },
            })
        );
        assert_eq!(patched(&base(), patch).expect("config"), next);
    }

    #[test]
    fn a_page_opened_before_another_change_keeps_that_change() {
        let capture_page = with(&base(), |config| config.video.fps = 120);
        let patch = config_patch(&base(), &capture_page).expect("patch");
        let changed_elsewhere = with(&base(), |config| config.replay.duration_secs = 120);
        let draft = patched(&changed_elsewhere, patch).expect("config");
        assert_eq!(draft.replay.duration_secs, 120);
        assert_eq!(draft.video.fps, 120);
    }

    #[test]
    fn no_change_gives_an_empty_patch() {
        assert_eq!(config_patch(&base(), &base()).expect("patch"), json!({}));
    }

    #[test]
    fn a_choice_taken_back_is_part_of_the_patch() {
        let named = with(&base(), |config| {
            config.audio.full_mix_label = Some("Tout".into());
        });
        let patch = config_patch(&named, &base()).expect("patch");
        assert_eq!(patch, json!({ "audio": { "full_mix_label": null } }));
        assert_eq!(patched(&named, patch).expect("config"), base());
    }
}
