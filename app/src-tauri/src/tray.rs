use std::sync::Arc;

use palaclips_app_core::hotkeys::HotkeyAction;
use palaclips_app_core::i18n::{self, Language};
use palaclips_app_core::{AppCore, TrayState};
use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::window::open_main_window;

const TRAY: &str = "main";
const TRAY_ITEMS: [&str; 7] = ["open", "save", "finish", "record", "arm", "disarm", "quit"];

const RECORDING_DOT: [u8; 4] = [0xe5, 0x2b, 0x2b, 0xff];

fn menu(
    app: &tauri::AppHandle,
    language: Language,
    state: TrayState,
) -> tauri::Result<Menu<tauri::Wry>> {
    let items = TRAY_ITEMS
        .iter()
        .filter(|id| **id != "finish" || state.clip_in_progress)
        .map(|id| {
            let key = match *id {
                "record" if state.recording => "tray.recordStop".to_owned(),
                "record" => "tray.recordStart".to_owned(),
                id => format!("tray.{id}"),
            };
            MenuItem::with_id(app, *id, i18n::text(language, &key), true, None::<&str>)
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = items
        .iter()
        .map(|item| item as &dyn tauri::menu::IsMenuItem<tauri::Wry>)
        .collect();
    Menu::with_items(app, &items)
}

pub fn refresh_menu(app: &tauri::AppHandle, language: Language, state: TrayState) {
    let Some(tray) = app.tray_by_id(TRAY) else {
        return;
    };
    if let Err(error) = menu(app, language, state).and_then(|menu| tray.set_menu(Some(menu))) {
        tracing::warn!(%error, "menu de la zone de notification non traduit");
    }
}

pub fn refresh_icon(app: &tauri::AppHandle, recording: bool) {
    let (Some(tray), Some(icon)) = (app.tray_by_id(TRAY), app.default_window_icon()) else {
        return;
    };
    let icon = if recording {
        recording_icon(icon)
    } else {
        icon.clone()
    };
    if let Err(error) = tray.set_icon(Some(icon)) {
        tracing::warn!(%error, "icône de la zone de notification non changée");
    }
}

fn recording_icon(base: &tauri::image::Image<'_>) -> tauri::image::Image<'static> {
    let (width, height) = (base.width(), base.height());
    let mut rgba = base.rgba().to_vec();
    let radius = width.min(height) as f32 * 0.24;
    let center = (width as f32 - radius - 1.0, height as f32 - radius - 1.0);
    for y in 0..height {
        for x in 0..width {
            let distance =
                ((x as f32 + 0.5 - center.0).powi(2) + (y as f32 + 0.5 - center.1).powi(2)).sqrt();
            if distance <= radius {
                let offset = ((y * width + x) * 4) as usize;
                rgba[offset..offset + 4].copy_from_slice(&RECORDING_DOT);
            }
        }
    }
    tauri::image::Image::new_owned(rgba, width, height)
}

fn show_window(app: &tauri::AppHandle) {
    if let Err(error) = open_main_window(app) {
        tracing::warn!(%error, "ouverture de la fenêtre impossible");
    }
}

pub fn build(app: &tauri::AppHandle, language: Language) -> tauri::Result<()> {
    let menu = menu(app, language, TrayState::default())?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("PalaClips")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => {
                show_window(app);
            }
            "save" | "finish" | "record" | "arm" | "disarm" => {
                if let Some(core) = app.try_state::<Arc<AppCore>>()
                    && let Err(error) = run_action(&core, event.id().as_ref())
                {
                    tracing::warn!(%error, "action du menu impossible");
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn run_action(core: &AppCore, action: &str) -> palaclips_engine::Result<()> {
    match action {
        "save" => core.engine()?.save_replay(),
        "finish" => core.engine()?.finish_clip(),
        "record" => core.run(HotkeyAction::ToggleRecording),
        "arm" => core.engine()?.arm(),
        _ => core.engine()?.disarm(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_icon_keeps_the_size_and_adds_a_red_dot() {
        let base = tauri::image::Image::new_owned(vec![0; 32 * 32 * 4], 32, 32);
        let icon = recording_icon(&base);
        assert_eq!((icon.width(), icon.height()), (32, 32));
        let corner = ((26 * 32 + 26) * 4) as usize;
        assert_eq!(&icon.rgba()[corner..corner + 4], &RECORDING_DOT);
        assert_eq!(&icon.rgba()[..4], &[0, 0, 0, 0]);
    }
}
