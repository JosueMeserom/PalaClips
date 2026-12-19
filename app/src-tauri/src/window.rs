use std::sync::Arc;

use palaclips_app_core::AppCore;
use palaclips_engine::engine::LevelRate;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub const MAIN_WINDOW: &str = "main";
const TEST_WINDOW_ENV: &str = "PALACLIPS_TEST_WINDOW";

fn show_without_focus(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

    let handle = HWND(window.hwnd()?.0);
    // SAFETY: `handle` is the live top-level window Tauri just created on this thread.
    unsafe { ShowWindow(handle, SW_SHOWNOACTIVATE) }.ok().ok();
    Ok(())
}

fn test_window_position() -> Option<(i32, i32)> {
    let value = std::env::var(TEST_WINDOW_ENV).ok()?;
    let (x, y) = value.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

pub fn open_main_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }
    let placed = test_window_position();
    let mut builder =
        WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
            .title("PalaClips")
            .inner_size(1180.0, 760.0)
            .min_inner_size(900.0, 600.0)
            .visible(placed.is_none())
            .focused(placed.is_none());
    if let Some(dir) = palaclips_engine::paths::isolated_webview_dir() {
        builder = builder.data_directory(dir);
    }
    let window = builder.build()?;
    if let Some((x, y)) = placed {
        window.set_position(tauri::PhysicalPosition::new(x, y))?;
        show_without_focus(&window)?;
    }
    if let Some(core) = app.try_state::<Arc<AppCore>>() {
        core.set_level_rate(LevelRate::Focused);
    }
    let watched = window.clone();
    window.on_window_event(move |event| {
        let Some(core) = watched.app_handle().try_state::<Arc<AppCore>>() else {
            return;
        };
        if matches!(event, WindowEvent::Destroyed) {
            core.window_closed();
        }
        let rate = match event {
            WindowEvent::Focused(true) => LevelRate::Focused,
            WindowEvent::Focused(false) => LevelRate::Background,
            WindowEvent::Resized(_) if watched.is_minimized().unwrap_or(false) => LevelRate::Off,
            WindowEvent::Destroyed => LevelRate::Off,
            _ => return,
        };
        core.set_level_rate(rate);
        core.apply_performance(rate != LevelRate::Off);
    });
    Ok(())
}
