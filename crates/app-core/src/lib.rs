mod app;
pub mod checks;
pub mod clips;
pub mod compress;
mod explorer;
pub mod export;
pub mod hotkeys;
pub mod i18n;
pub mod media;
mod react;
pub mod settings;
mod shell;
pub mod status;
#[cfg(test)]
mod testing;
pub mod updates;
pub mod view;

pub use app::AppCore;
pub use shell::{AppEvent, Shell, TrayState};

use palaclips_engine::events::Localized;

pub fn internal_error() -> Localized {
    Localized::new("internal_error")
}
