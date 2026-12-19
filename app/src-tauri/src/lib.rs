mod commands;
mod media;
mod shell;
mod shortcuts;
mod tray;
mod updates;
mod window;

use std::sync::Arc;

use palaclips_app_core::AppCore;
use tauri::{Manager, RunEvent};
use tauri_plugin_global_shortcut::ShortcutState;

use crate::shell::TauriShell;
use crate::window::open_main_window;

pub const AUTOSTART_ARG: &str = "--autostart";
const LOG_FILES: usize = 7;
const LOG_FILTER: &str =
    "warn,palaclips_engine=info,palaclips_app_core=info,palaclips_app_lib=info";

fn init_logging() {
    let Ok(dir) = palaclips_engine::paths::log_dir() else {
        return;
    };
    let Ok(appender) = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("palaclips")
        .filename_suffix("log")
        .max_log_files(LOG_FILES)
        .build(dir)
    else {
        return;
    };
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| LOG_FILTER.into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(appender)
        .try_init();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "panique");
        default_hook(info);
    }));
}

#[expect(clippy::too_many_lines)]
pub fn run() {
    init_logging();
    tracing::info!(
        version = palaclips_engine::VERSION,
        "démarrage de PalaClips"
    );
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol(
            media::MEDIA_SCHEME,
            |context, request, responder| {
                media::serve_media(context.app_handle(), request, responder);
            },
        )
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .args([AUTOSTART_ARG])
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Err(error) = open_main_window(app) {
                tracing::warn!(%error, "ouverture de la fenêtre impossible");
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed
                        && let Some(core) = app.try_state::<Arc<AppCore>>()
                        && let Some(shortcut) = shortcuts::from_plugin(shortcut)
                    {
                        core.run_hotkey(&shortcut);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::get_config,
            commands::set_config,
            commands::reset_settings,
            commands::get_theme,
            commands::set_theme,
            commands::get_language,
            commands::set_language,
            commands::get_hotkeys,
            commands::suspend_hotkeys,
            commands::resume_hotkeys,
            commands::set_hotkeys,
            commands::get_autostart,
            commands::set_autostart,
            commands::get_feedback,
            commands::set_feedback,
            commands::get_player,
            commands::set_player,
            commands::replay_arm,
            commands::replay_disarm,
            commands::replay_save,
            commands::replay_finish_clip,
            commands::compress_probe,
            commands::compress_pick_files,
            commands::compress_plan,
            commands::compress_preview,
            commands::compress_add,
            commands::compress_jobs,
            commands::compress_cancel,
            commands::compress_clear,
            commands::compress_remove,
            commands::compress_retry,
            commands::compress_copy,
            commands::compress_reveal,
            commands::record_start,
            commands::record_stop,
            commands::list_clips,
            commands::clip_games,
            commands::get_clip,
            commands::clip_mix,
            commands::set_clip_mix,
            commands::set_clip_favorite,
            commands::rename_clip,
            commands::trash_clip,
            commands::reveal_clip,
            commands::quota_preview,
            commands::prepare_player,
            commands::copy_clip,
            commands::track_peaks,
            commands::start_export,
            commands::cancel_export,
            commands::list_recent_clips,
            commands::list_encoders,
            commands::memory_status,
            commands::estimate_replay,
            commands::storage_status,
            commands::pick_clips_dir,
            commands::open_clips_dir,
            commands::list_capture_targets,
            commands::list_audio_devices,
            commands::calibrate_audio,
            commands::list_app_sessions,
            commands::pick_app_exe,
            commands::app_icon,
            commands::start_preview,
            commands::stop_preview,
            commands::stop_previews,
            commands::set_performance_panel,
            commands::export_diagnostic,
            commands::open_diagnostic,
            commands::onboarding_needed,
            commands::onboarding_checks,
            commands::finish_onboarding,
            commands::get_update,
            commands::check_update,
            commands::install_update,
        ])
        .setup(|app| {
            let core = AppCore::start(Box::new(TauriShell(app.handle().clone())))?;
            let language = core.language();
            app.manage(core.clone());
            app.manage(updates::Updates::default());
            updates::start_checks(app.handle());
            if let Ok(thumbnails) = palaclips_engine::paths::thumbnail_dir() {
                app.asset_protocol_scope()
                    .allow_directory(thumbnails, true)?;
            }
            core.start_library();
            tray::build(app.handle(), language)?;
            if !std::env::args().any(|arg| arg == AUTOSTART_ARG) {
                open_main_window(app.handle())?;
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|err| {
            eprintln!("PalaClips n'a pas pu démarrer : {err}");
            std::process::exit(1);
        });
    app.run(|app, event| match event {
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::Exit => {
            if let Some(core) = app.try_state::<Arc<AppCore>>() {
                core.shutdown();
            }
        }
        _ => {}
    });
}
