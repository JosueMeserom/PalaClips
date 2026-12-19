use std::time::Duration;

use palaclips_engine::events::{EngineState, Localized, Severity};
use serde::Serialize;
use url::Url;

use crate::AppCore;
use crate::status::alert;

pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const ENDPOINT_ENV: &str = "PALACLIPS_UPDATE_URL";
const UPDATE_ALERT: &str = "update_available";

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub available: Option<AvailableUpdate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AvailableUpdate {
    pub version: String,
    pub notes: Option<String>,
}

impl AvailableUpdate {
    pub fn new(version: &str, notes: Option<&str>) -> Self {
        Self {
            version: version.to_owned(),
            notes: notes
                .filter(|notes| !notes.trim().is_empty())
                .map(str::to_owned),
        }
    }
}

pub fn update_failed(error: impl std::fmt::Display) -> Localized {
    Localized::new("update_failed").with("detail", error.to_string())
}

pub fn should_announce(found: Option<&str>, known: Option<&str>) -> bool {
    found.is_some() && found != known
}

fn local_endpoint(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    (url.scheme() == "http" && loopback).then_some(url)
}

pub fn endpoint_override() -> Option<Url> {
    let raw = std::env::var(ENDPOINT_ENV)
        .ok()
        .filter(|raw| !raw.is_empty())?;
    let url = local_endpoint(&raw);
    if url.is_none() {
        tracing::warn!(url = %raw, "adresse de mise à jour ignorée : seul 127.0.0.1 est accepté");
    }
    url
}

impl AppCore {
    pub fn announce_update(&self, version: &str) {
        self.publish(alert(
            Severity::Info,
            Localized::new(UPDATE_ALERT).with("version", version),
        ));
    }

    pub fn allow_update(&self) -> Result<(), Localized> {
        if self.state() == EngineState::Recording {
            return Err(Localized::new("update_while_recording"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use palaclips_engine::events::EngineEvent;

    use super::*;
    use crate::testing::TestApp;

    #[test]
    fn an_update_waits_for_the_end_of_a_recording() {
        let app = TestApp::new("update-recording");
        assert!(app.core.allow_update().is_ok());
        app.core.publish(EngineEvent::StateChanged {
            state: EngineState::Recording,
        });
        let refused = app.core.allow_update().expect_err("recording");
        assert_eq!(refused.code, "update_while_recording");
    }

    #[test]
    fn only_a_loopback_http_feed_can_replace_github() {
        assert!(local_endpoint("http://127.0.0.1:8765/latest.json").is_some());
        assert!(local_endpoint("http://localhost:8765/latest.json").is_some());
        assert!(local_endpoint("https://example.com/latest.json").is_none());
        assert!(local_endpoint("http://192.168.1.10/latest.json").is_none());
        assert!(local_endpoint("http://127.0.0.1.example.com/latest.json").is_none());
        assert!(local_endpoint("file:///C:/latest.json").is_none());
    }

    #[test]
    fn an_update_is_announced_once_per_version() {
        assert!(should_announce(Some("2.1.0"), None));
        assert!(should_announce(Some("2.1.1"), Some("2.1.0")));
        assert!(!should_announce(Some("2.1.0"), Some("2.1.0")));
        assert!(!should_announce(None, Some("2.1.0")));
        assert!(!should_announce(None, None));
    }

    #[test]
    fn blank_release_notes_are_left_out() {
        assert_eq!(AvailableUpdate::new("2.1.0", Some(" \n")).notes, None);
        assert_eq!(
            AvailableUpdate::new("2.1.0", Some("- Fix"))
                .notes
                .as_deref(),
            Some("- Fix")
        );
    }
}
