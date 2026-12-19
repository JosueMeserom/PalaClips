use std::sync::Arc;

use palaclips_app_core::checks::{diagnostic_failed, diagnostic_file_name};
use palaclips_app_core::clips::{ClipMix, QuotaPreview};
use palaclips_app_core::export::ExportInput;
use palaclips_app_core::hotkeys::{HotkeyAction, Hotkeys};
use palaclips_app_core::i18n::{self, Language, LanguageSetting};
use palaclips_app_core::settings::{Feedback, Player, Theme};
use palaclips_app_core::status::AppStatus;
use palaclips_app_core::updates::UpdateInfo;
use palaclips_app_core::{AppCore, compress, internal_error};
use palaclips_engine::EngineConfig;
use palaclips_engine::calibrate::Calibration;
use palaclips_engine::capture::{PreviewCapture, TargetInfo, list_targets};
use palaclips_engine::config::CaptureTarget;
use palaclips_engine::encode::EncoderInfo;
use palaclips_engine::engine::ReplayEstimate;
use palaclips_engine::events::Localized;
use palaclips_engine::library::{Clip, ClipSummary, disk_space, recent_clips};
use palaclips_engine::sources::{AppSession, AudioDevice, app_sessions, audio_devices};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody, Response};
use tauri::{Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

use crate::window::MAIN_WINDOW;

type Core<'a> = State<'a, Arc<AppCore>>;

#[tauri::command]
pub fn get_state(core: Core<'_>) -> Result<AppStatus, Localized> {
    core.status()
}

#[tauri::command]
pub fn get_config(core: Core<'_>) -> EngineConfig {
    core.config()
}

#[derive(Debug, Serialize)]
pub struct HotkeysView {
    hotkeys: Hotkeys,
    unavailable: Vec<HotkeyAction>,
}

#[tauri::command]
pub fn get_hotkeys(core: Core<'_>) -> HotkeysView {
    HotkeysView {
        hotkeys: core.hotkeys(),
        unavailable: core.unavailable_hotkeys(),
    }
}

#[tauri::command]
pub fn suspend_hotkeys(core: Core<'_>) {
    core.suspend_hotkeys();
}

#[tauri::command]
pub fn resume_hotkeys(core: Core<'_>) {
    core.resume_hotkeys();
}

#[tauri::command]
pub fn set_hotkeys(core: Core<'_>, hotkeys: Hotkeys) -> Result<(), Localized> {
    core.set_hotkeys(&hotkeys)
}

#[tauri::command]
pub fn get_autostart(app: tauri::AppHandle) -> Result<bool, Localized> {
    if palaclips_engine::paths::isolated_dir().is_some() {
        return Ok(false);
    }
    app.autolaunch()
        .is_enabled()
        .map_err(|error| Localized::new("autostart_unreadable").with("detail", error.to_string()))
}

#[tauri::command]
pub fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), Localized> {
    if palaclips_engine::paths::isolated_dir().is_some() {
        return Ok(());
    }
    let autolaunch = app.autolaunch();
    if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    }
    .map_err(|error| Localized::new("autostart_not_changed").with("detail", error.to_string()))
}

#[tauri::command]
pub fn get_feedback(core: Core<'_>) -> Feedback {
    core.feedback()
}

#[tauri::command]
pub fn set_feedback(core: Core<'_>, feedback: Feedback) -> Result<(), Localized> {
    core.update(|settings| settings.feedback = feedback)
}

#[tauri::command]
pub fn get_player(core: Core<'_>) -> Player {
    core.player()
}

#[tauri::command]
pub fn set_player(core: Core<'_>, player: Player) -> Result<(), Localized> {
    core.update(|settings| settings.player = player)
}

#[tauri::command]
pub async fn set_config(
    core: Core<'_>,
    patch: serde_json::Value,
) -> Result<EngineConfig, Localized> {
    core.set_config(patch)
}

#[tauri::command]
pub fn reset_settings(core: Core<'_>) -> Result<(), Localized> {
    core.reset()
}

#[tauri::command]
pub fn get_theme(core: Core<'_>) -> Theme {
    core.theme()
}

#[tauri::command]
pub fn set_theme(core: Core<'_>, theme: Theme) -> Result<(), Localized> {
    core.update(|settings| settings.theme = theme)
}

#[derive(Debug, Serialize)]
pub struct LanguageView {
    setting: LanguageSetting,
    resolved: Language,
}

#[tauri::command]
pub fn get_language(core: Core<'_>) -> LanguageView {
    let setting = core.language_setting();
    LanguageView {
        setting,
        resolved: setting.resolve(),
    }
}

#[tauri::command]
pub fn set_language(core: Core<'_>, language: LanguageSetting) -> Result<Language, Localized> {
    core.set_language(language)
}

#[tauri::command]
pub fn replay_arm(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.arm()?)
}

#[tauri::command]
pub fn replay_disarm(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.disarm()?)
}

#[tauri::command]
pub fn replay_save(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.save_replay()?)
}

#[tauri::command]
pub fn replay_finish_clip(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.finish_clip()?)
}

#[tauri::command]
pub async fn compress_probe(
    core: Core<'_>,
    path: String,
) -> Result<compress::ProbeView, Localized> {
    core.compress_probe(&path)
}

#[tauri::command]
pub async fn compress_pick_files(
    app: tauri::AppHandle,
    core: Core<'_>,
) -> Result<Vec<String>, Localized> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(core.language(), "dialog.compressFiles"))
        .add_filter(
            i18n::text(core.language(), "dialog.videos"),
            compress::VIDEO_EXTENSIONS,
        );
    if let Ok(root) = core.clips_root() {
        dialog = dialog.set_directory(root);
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    Ok(dialog
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|picked| picked.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

#[tauri::command]
pub async fn compress_plan(
    core: Core<'_>,
    input: compress::PlanInput,
) -> Result<compress::PlanView, Localized> {
    core.compress_plan(&input)
}

#[tauri::command]
pub fn compress_preview(
    plan: palaclips_engine::library::CompressPlan,
    codec: palaclips_engine::library::CompressCodec,
    duration_secs: f64,
) -> compress::PlanView {
    compress::preview(plan, codec, duration_secs)
}

#[tauri::command]
pub fn compress_add(
    core: Core<'_>,
    inputs: Vec<compress::CompressInput>,
) -> Result<Vec<compress::CompressJob>, Localized> {
    core.compress_add(inputs)
}

#[tauri::command]
pub fn compress_jobs(core: Core<'_>) -> Vec<compress::CompressJob> {
    core.compress_jobs()
}

#[tauri::command]
pub fn compress_cancel(core: Core<'_>, id: u32) {
    core.compress_cancel(id);
}

#[tauri::command]
pub fn compress_clear(core: Core<'_>) {
    core.compress_clear();
}

#[tauri::command]
pub fn compress_remove(core: Core<'_>, id: u32) {
    core.compress_remove(id);
}

#[tauri::command]
pub fn compress_retry(core: Core<'_>, id: u32) -> Result<(), Localized> {
    core.compress_retry(id)
}

#[tauri::command]
pub fn compress_copy(core: Core<'_>, id: u32) -> Result<(), Localized> {
    core.compress_copy(id)
}

#[tauri::command]
pub fn compress_reveal(core: Core<'_>, id: u32) -> Result<(), Localized> {
    core.compress_reveal(id)
}

#[tauri::command]
pub fn record_start(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.start_recording()?)
}

#[tauri::command]
pub fn record_stop(core: Core<'_>) -> Result<(), Localized> {
    Ok(core.engine()?.stop_recording()?)
}

#[tauri::command]
pub async fn list_clips(
    core: Core<'_>,
    query: palaclips_engine::library::ClipQuery,
) -> Result<Vec<palaclips_engine::library::Clip>, Localized> {
    core.list_clips(&query)
}

#[tauri::command]
pub async fn clip_games(core: Core<'_>) -> Result<Vec<String>, Localized> {
    core.clip_games()
}

#[tauri::command]
pub async fn get_clip(core: Core<'_>, path: String) -> Result<Clip, Localized> {
    core.get_clip(&path)
}

#[tauri::command]
pub async fn clip_mix(core: Core<'_>, path: String) -> Result<Option<ClipMix>, Localized> {
    core.clip_mix(&path)
}

#[tauri::command]
pub async fn set_clip_mix(core: Core<'_>, path: String, mix: ClipMix) -> Result<(), Localized> {
    core.set_clip_mix(&path, mix)
}

#[tauri::command]
pub async fn set_clip_favorite(
    core: Core<'_>,
    path: String,
    favorite: bool,
) -> Result<(), Localized> {
    core.set_clip_favorite(&path, favorite)
}

#[tauri::command]
pub async fn rename_clip(core: Core<'_>, path: String, name: String) -> Result<String, Localized> {
    core.rename_clip(&path, &name)
}

#[tauri::command]
pub async fn trash_clip(core: Core<'_>, path: String) -> Result<(), Localized> {
    core.trash_clip(&path)
}

#[tauri::command]
pub fn reveal_clip(core: Core<'_>, path: String) -> Result<(), Localized> {
    core.reveal_clip(&path)
}

#[tauri::command]
pub async fn quota_preview(core: Core<'_>, quota_gb: u32) -> Result<QuotaPreview, Localized> {
    core.quota_preview(quota_gb)
}

#[tauri::command]
pub async fn prepare_player(
    core: Core<'_>,
    path: String,
) -> Result<Vec<palaclips_engine::library::TrackFile>, Localized> {
    core.prepare_player(&path)
}

#[tauri::command]
pub async fn track_peaks(core: Core<'_>, path: String) -> Result<Response, Localized> {
    core.track_peaks(&path).map(Response::new)
}

#[tauri::command]
pub fn copy_clip(core: Core<'_>, path: String) -> Result<(), Localized> {
    core.copy_clip(&path)
}

#[tauri::command]
pub fn start_export(core: Core<'_>, export: ExportInput) -> Result<u32, Localized> {
    core.start_export(export)
}

#[tauri::command]
pub fn cancel_export(core: Core<'_>, id: u32) {
    core.cancel_export(id);
}

#[tauri::command]
pub async fn list_recent_clips(
    core: Core<'_>,
    limit: usize,
) -> Result<Vec<ClipSummary>, Localized> {
    let root = core.clips_root()?;
    Ok(recent_clips(&root, limit))
}

#[derive(Debug, Serialize)]
pub struct StorageStatus {
    clips_dir: String,
    free_bytes: u64,
    total_bytes: u64,
}

#[tauri::command]
pub async fn storage_status(core: Core<'_>) -> Result<StorageStatus, Localized> {
    let root = core.clips_root()?;
    let space = disk_space(&root)?;
    Ok(StorageStatus {
        clips_dir: root.to_string_lossy().into_owned(),
        free_bytes: space.free_bytes,
        total_bytes: space.total_bytes,
    })
}

#[tauri::command]
pub async fn pick_clips_dir(
    app: tauri::AppHandle,
    core: Core<'_>,
) -> Result<Option<String>, Localized> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(core.language(), "dialog.clipsDir"))
        .set_can_create_directories(true);
    if let Ok(root) = core.clips_root() {
        dialog = dialog.set_directory(root);
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    dialog
        .blocking_pick_folder()
        .map(|picked| {
            picked
                .into_path()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|error| {
                    Localized::new("folder_unreadable").with("detail", error.to_string())
                })
        })
        .transpose()
}

#[tauri::command]
pub fn get_update(app: tauri::AppHandle) -> Result<UpdateInfo, Localized> {
    crate::updates::cached(&app)
}

#[tauri::command]
pub async fn check_update(app: tauri::AppHandle) -> Result<UpdateInfo, Localized> {
    crate::updates::check(&app).await
}

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle) -> Result<(), Localized> {
    crate::updates::install(&app).await
}

#[tauri::command]
pub fn onboarding_needed(core: Core<'_>) -> bool {
    core.onboarding_needed()
}

#[derive(Debug, Serialize)]
pub struct OnboardingChecks {
    windows_build: Option<u32>,
    windows_supported: bool,
    webview: Option<String>,
    clips_dir_writable: bool,
}

#[tauri::command]
pub async fn onboarding_checks(core: Core<'_>) -> Result<OnboardingChecks, Localized> {
    let checks = core.first_launch_checks()?;
    Ok(OnboardingChecks {
        windows_build: checks.windows_build,
        windows_supported: checks.windows_supported,
        webview: tauri::webview_version().ok(),
        clips_dir_writable: checks.clips_dir_writable,
    })
}

#[tauri::command]
pub fn finish_onboarding(core: Core<'_>) -> Result<(), Localized> {
    core.finish_onboarding()
}

#[tauri::command]
pub async fn export_diagnostic(
    app: tauri::AppHandle,
    core: Core<'_>,
) -> Result<Option<String>, Localized> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(core.language(), "dialog.diagnostic"))
        .set_file_name(diagnostic_file_name())
        .add_filter("Zip", &["zip"]);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    let Some(picked) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(diagnostic_failed)?;
    let webview = tauri::webview_version().unwrap_or_else(|error| error.to_string());
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.export_diagnostic(path, &[("WebView2", webview)])
    })
    .await
    .map_err(|_| internal_error())?
}

#[tauri::command]
pub fn open_diagnostic(core: Core<'_>) -> Result<(), Localized> {
    core.open_diagnostic()
}

#[tauri::command]
pub fn open_clips_dir(core: Core<'_>) -> Result<(), Localized> {
    core.open_clips_dir()
}

#[tauri::command]
pub async fn calibrate_audio(core: Core<'_>) -> Result<Calibration, Localized> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.calibrate())
        .await
        .map_err(|_| internal_error())?
}

#[tauri::command]
pub async fn list_audio_devices(input: bool) -> Result<Vec<AudioDevice>, Localized> {
    Ok(audio_devices(input)?)
}

#[tauri::command]
pub async fn list_app_sessions() -> Result<Vec<AppSession>, Localized> {
    Ok(app_sessions()?)
}

#[derive(Debug, Serialize)]
pub struct PickedApp {
    exe_name: String,
    app_name: String,
}

#[tauri::command]
pub async fn pick_app_exe(
    app: tauri::AppHandle,
    core: Core<'_>,
) -> Result<Option<PickedApp>, Localized> {
    let language = core.language();
    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(language, "dialog.pickApp"))
        .add_filter(i18n::text(language, "dialog.applications"), &["exe"]);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    let Some(picked) = dialog.blocking_pick_file() else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|error| Localized::new("file_unreadable").with("detail", error.to_string()))?;
    let exe_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| Localized::new("not_an_application"))?;
    Ok(Some(PickedApp {
        app_name: palaclips_engine::games::app_name(&path, &exe_name),
        exe_name,
    }))
}

#[tauri::command]
pub async fn list_capture_targets() -> Result<Vec<TargetInfo>, Localized> {
    Ok(list_targets()?)
}

#[tauri::command]
pub async fn app_icon(process_id: u32) -> Result<Response, Localized> {
    palaclips_engine::capture::app_icon(process_id)
        .map(Response::new)
        .ok_or_else(|| Localized::new("icon_missing"))
}

#[tauri::command]
pub async fn start_preview(
    core: Core<'_>,
    target: CaptureTarget,
    channel: Channel<InvokeResponseBody>,
) -> Result<u32, Localized> {
    let preview = PreviewCapture::start(
        &target,
        Box::new(move |jpeg| {
            if let Err(error) = channel.send(InvokeResponseBody::Raw(jpeg)) {
                tracing::debug!(%error, "aperçu non transmis");
            }
        }),
    )?;
    core.add_preview(preview)
}

#[tauri::command]
pub fn stop_preview(core: Core<'_>, id: u32) {
    core.stop_preview(id);
}

#[tauri::command]
pub fn stop_previews(core: Core<'_>) {
    core.stop_previews();
}

#[tauri::command]
pub fn set_performance_panel(core: Core<'_>, open: bool) {
    core.set_performance_panel(open);
}

#[tauri::command]
pub async fn list_encoders(core: Core<'_>) -> Result<Vec<EncoderInfo>, Localized> {
    core.encoders()
}

#[derive(Debug, Serialize)]
pub struct MemoryStatus {
    total_bytes: u64,
    available_bytes: u64,
}

#[tauri::command]
pub fn memory_status() -> Result<MemoryStatus, Localized> {
    let (total_bytes, available_bytes) = palaclips_engine::paths::physical_memory()
        .ok_or_else(|| Localized::new("memory_unreadable"))?;
    Ok(MemoryStatus {
        total_bytes,
        available_bytes,
    })
}

#[tauri::command]
pub async fn estimate_replay(config: EngineConfig) -> Result<ReplayEstimate, Localized> {
    Ok(palaclips_engine::engine::estimate_replay(&config)?)
}
