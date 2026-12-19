use palaclips_engine::EngineConfig;
use palaclips_engine::calibrate::Calibration;
use palaclips_engine::capture::{PreviewCapture, TargetInfo, list_targets};
use palaclips_engine::config::CaptureTarget;
use palaclips_engine::encode::{EncoderInfo, video_encoders};
use palaclips_engine::engine::ReplayEstimate;
use palaclips_engine::events::Localized;
use palaclips_engine::library::{Clip, ClipSummary, disk_space, recent_clips};
use palaclips_engine::sources::{AppSession, AudioDevice, app_sessions, audio_devices};
use serde::Serialize;
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody, Response};
use tauri_plugin_autostart::ManagerExt;

use crate::clips::ClipMix;
use crate::hotkeys::{HotkeyAction, Hotkeys};
use crate::i18n::{self, Language, LanguageSetting};
use crate::settings::{Feedback, Player, Theme};
use crate::{AppStatus, EngineSlot, internal_error};

#[tauri::command]
pub fn get_state(slot: State<'_, EngineSlot>) -> Result<AppStatus, Localized> {
    slot.status
        .lock()
        .map(|status| status.clone())
        .map_err(|_| internal_error())
}

#[tauri::command]
pub fn get_config(slot: State<'_, EngineSlot>) -> EngineConfig {
    slot.config()
}

#[derive(Debug, Serialize)]
pub struct HotkeysView {
    hotkeys: Hotkeys,
    unavailable: Vec<HotkeyAction>,
}

#[tauri::command]
pub fn get_hotkeys(slot: State<'_, EngineSlot>) -> HotkeysView {
    HotkeysView {
        hotkeys: slot.hotkeys(),
        unavailable: slot
            .unavailable
            .lock()
            .map(|unavailable| unavailable.clone())
            .unwrap_or_default(),
    }
}

#[tauri::command]
pub fn suspend_hotkeys(app: tauri::AppHandle, slot: State<'_, EngineSlot>) {
    slot.unregister_hotkeys(&app);
}

#[tauri::command]
pub fn resume_hotkeys(app: tauri::AppHandle, slot: State<'_, EngineSlot>) {
    slot.resume_hotkeys(&app);
}

#[tauri::command]
pub fn set_hotkeys(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    hotkeys: Hotkeys,
) -> Result<(), Localized> {
    slot.set_hotkeys(&app, hotkeys)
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
pub fn get_feedback(slot: State<'_, EngineSlot>) -> Feedback {
    slot.feedback()
}

#[tauri::command]
pub fn set_feedback(slot: State<'_, EngineSlot>, feedback: Feedback) -> Result<(), Localized> {
    slot.update(|settings| settings.feedback = feedback)
}

#[tauri::command]
pub fn get_player(slot: State<'_, EngineSlot>) -> Player {
    slot.player()
}

#[tauri::command]
pub fn set_player(slot: State<'_, EngineSlot>, player: Player) -> Result<(), Localized> {
    slot.update(|settings| settings.player = player)
}

#[tauri::command]
pub async fn set_config(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    patch: serde_json::Value,
) -> Result<EngineConfig, Localized> {
    let current = slot.config();
    let config = crate::settings::patched(&current, patch)
        .map_err(|error| palaclips_engine::EngineError::InvalidConfig(error.to_string()))?;
    if current.video != config.video || current.capture != config.capture {
        let encoders = cached_encoders(&slot)?;
        palaclips_engine::engine::try_video_output(&config, &encoders)?;
    }
    if config.records_separately() && current.record_video() != config.record_video() {
        let encoders = cached_encoders(&slot)?;
        let recording = EngineConfig {
            video: config.record_video(),
            ..config.clone()
        };
        palaclips_engine::engine::try_video_output(&recording, &encoders)?;
    }
    slot.apply(&app, config)?;
    Ok(slot.config())
}

#[tauri::command]
pub fn reset_settings(app: tauri::AppHandle, slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    slot.reset(&app)
}

#[tauri::command]
pub fn get_theme(slot: State<'_, EngineSlot>) -> Theme {
    slot.theme()
}

#[tauri::command]
pub fn set_theme(slot: State<'_, EngineSlot>, theme: Theme) -> Result<(), Localized> {
    slot.update(|settings| settings.theme = theme)
}

#[derive(Debug, Serialize)]
pub struct LanguageView {
    setting: LanguageSetting,
    resolved: Language,
}

#[tauri::command]
pub fn get_language(slot: State<'_, EngineSlot>) -> LanguageView {
    let setting = slot
        .settings
        .lock()
        .map(|settings| settings.language)
        .unwrap_or_default();
    LanguageView {
        setting,
        resolved: setting.resolve(),
    }
}

#[tauri::command]
pub fn set_language(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    language: LanguageSetting,
) -> Result<Language, Localized> {
    slot.set_language(&app, language)
}

#[tauri::command]
pub fn replay_arm(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.arm()?)
}

#[tauri::command]
pub fn replay_disarm(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.disarm()?)
}

#[tauri::command]
pub fn replay_save(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.save_replay()?)
}

#[tauri::command]
pub fn replay_finish_clip(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.finish_clip()?)
}

#[tauri::command]
pub async fn compress_probe(path: String) -> Result<crate::compress::ProbeView, Localized> {
    crate::compress::probe(&path)
}

#[tauri::command]
pub async fn compress_pick_files(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
) -> Result<Vec<String>, Localized> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;

    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(slot.language(), "dialog.compressFiles"))
        .add_filter(
            i18n::text(slot.language(), "dialog.videos"),
            crate::compress::VIDEO_EXTENSIONS,
        );
    if let Ok(root) = slot.clips_root() {
        dialog = dialog.set_directory(root);
    }
    if let Some(window) = app.get_webview_window("main") {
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
    input: crate::compress::PlanInput,
) -> Result<crate::compress::PlanView, Localized> {
    crate::compress::plan(&input)
}

#[tauri::command]
pub fn compress_preview(
    plan: palaclips_engine::library::CompressPlan,
    codec: palaclips_engine::library::CompressCodec,
    duration_secs: f64,
) -> crate::compress::PlanView {
    crate::compress::preview(plan, codec, duration_secs)
}

#[tauri::command]
pub fn compress_add(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    inputs: Vec<crate::compress::CompressInput>,
) -> Result<Vec<crate::compress::CompressJob>, Localized> {
    slot.compress_add(&app, inputs)
}

#[tauri::command]
pub fn compress_jobs(slot: State<'_, EngineSlot>) -> Vec<crate::compress::CompressJob> {
    slot.compress_jobs()
}

#[tauri::command]
pub fn compress_cancel(app: tauri::AppHandle, slot: State<'_, EngineSlot>, id: u32) {
    slot.compress_cancel(&app, id);
}

#[tauri::command]
pub fn compress_clear(slot: State<'_, EngineSlot>) {
    slot.compress_clear();
}

#[tauri::command]
pub fn compress_remove(slot: State<'_, EngineSlot>, id: u32) {
    slot.compress_remove(id);
}

#[tauri::command]
pub fn compress_retry(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    id: u32,
) -> Result<(), Localized> {
    slot.compress_retry(&app, id)
}

#[tauri::command]
pub fn compress_copy(slot: State<'_, EngineSlot>, id: u32) -> Result<(), Localized> {
    slot.compress_copy(id)
}

#[tauri::command]
pub fn compress_reveal(slot: State<'_, EngineSlot>, id: u32) -> Result<(), Localized> {
    slot.compress_reveal(id)
}

#[tauri::command]
pub fn record_start(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.start_recording()?)
}

#[tauri::command]
pub fn record_stop(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    Ok(slot.handle.stop_recording()?)
}

#[tauri::command]
pub async fn list_clips(
    slot: State<'_, EngineSlot>,
    query: palaclips_engine::library::ClipQuery,
) -> Result<Vec<palaclips_engine::library::Clip>, Localized> {
    slot.list_clips(&query)
}

#[tauri::command]
pub async fn clip_games(slot: State<'_, EngineSlot>) -> Result<Vec<String>, Localized> {
    slot.clip_games()
}

#[tauri::command]
pub async fn get_clip(slot: State<'_, EngineSlot>, path: String) -> Result<Clip, Localized> {
    slot.get_clip(&path)
}

#[tauri::command]
pub async fn clip_mix(
    slot: State<'_, EngineSlot>,
    path: String,
) -> Result<Option<ClipMix>, Localized> {
    slot.clip_mix(&path)
}

#[tauri::command]
pub async fn set_clip_mix(
    slot: State<'_, EngineSlot>,
    path: String,
    mix: ClipMix,
) -> Result<(), Localized> {
    slot.set_clip_mix(&path, mix)
}

#[tauri::command]
pub async fn set_clip_favorite(
    slot: State<'_, EngineSlot>,
    path: String,
    favorite: bool,
) -> Result<(), Localized> {
    slot.set_clip_favorite(&path, favorite)
}

#[tauri::command]
pub async fn rename_clip(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    path: String,
    name: String,
) -> Result<String, Localized> {
    slot.rename_clip(&app, &path, &name)
}

#[tauri::command]
pub async fn trash_clip(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    path: String,
) -> Result<(), Localized> {
    slot.trash_clip(&app, &path)
}

#[tauri::command]
pub fn reveal_clip(slot: State<'_, EngineSlot>, path: String) -> Result<(), Localized> {
    slot.reveal_clip(&path)
}

#[tauri::command]
pub async fn quota_preview(
    slot: State<'_, EngineSlot>,
    quota_gb: u32,
) -> Result<crate::clips::QuotaPreview, Localized> {
    slot.quota_preview(quota_gb)
}

#[tauri::command]
pub async fn prepare_player(
    slot: State<'_, EngineSlot>,
    path: String,
) -> Result<Vec<palaclips_engine::library::TrackFile>, Localized> {
    slot.prepare_player(&path)
}

#[tauri::command]
pub async fn track_peaks(slot: State<'_, EngineSlot>, path: String) -> Result<Response, Localized> {
    slot.track_peaks(&path).map(Response::new)
}

#[tauri::command]
pub fn copy_clip(slot: State<'_, EngineSlot>, path: String) -> Result<(), Localized> {
    slot.copy_clip(&path)
}

#[tauri::command]
pub fn start_export(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    export: crate::clips::ExportInput,
) -> Result<u32, Localized> {
    slot.start_export(&app, export)
}

#[tauri::command]
pub async fn join_clips(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    paths: Vec<String>,
    name: String,
) -> Result<u32, Localized> {
    slot.join_clips(&app, &paths, &name)
}

#[tauri::command]
pub fn cancel_export(slot: State<'_, EngineSlot>, id: u32) {
    slot.cancel_export(id);
}

#[tauri::command]
pub async fn list_recent_clips(
    slot: State<'_, EngineSlot>,
    limit: usize,
) -> Result<Vec<ClipSummary>, Localized> {
    let root = slot.clips_root()?;
    Ok(recent_clips(&root, limit))
}

#[derive(Debug, Serialize)]
pub struct StorageStatus {
    clips_dir: String,
    free_bytes: u64,
    total_bytes: u64,
}

#[tauri::command]
pub async fn storage_status(slot: State<'_, EngineSlot>) -> Result<StorageStatus, Localized> {
    let root = slot.clips_root()?;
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
    slot: State<'_, EngineSlot>,
) -> Result<Option<String>, Localized> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;

    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(slot.language(), "dialog.clipsDir"))
        .set_can_create_directories(true);
    if let Ok(root) = slot.clips_root() {
        dialog = dialog.set_directory(root);
    }
    if let Some(window) = app.get_webview_window("main") {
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
pub fn get_update(app: tauri::AppHandle) -> Result<crate::updates::UpdateInfo, Localized> {
    crate::updates::cached(&app)
}

#[tauri::command]
pub async fn check_update(app: tauri::AppHandle) -> Result<crate::updates::UpdateInfo, Localized> {
    crate::updates::check(&app).await
}

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle) -> Result<(), Localized> {
    crate::updates::install(&app).await
}

#[tauri::command]
pub fn onboarding_needed(slot: State<'_, EngineSlot>) -> bool {
    slot.settings
        .lock()
        .map(|settings| !settings.onboarded)
        .unwrap_or(false)
}

#[derive(Debug, Serialize)]
pub struct OnboardingChecks {
    windows_build: Option<u32>,
    windows_supported: bool,
    webview: Option<String>,
    clips_dir_writable: bool,
}

#[tauri::command]
pub async fn onboarding_checks(slot: State<'_, EngineSlot>) -> Result<OnboardingChecks, Localized> {
    let root = slot.clips_root()?;
    let probe = root.join(".palaclips-write-test");
    let clips_dir_writable = std::fs::create_dir_all(&root)
        .and_then(|()| std::fs::write(&probe, b""))
        .and_then(|()| std::fs::remove_file(&probe))
        .is_ok();
    let windows_build = palaclips_engine::diagnostic::windows_build();
    Ok(OnboardingChecks {
        windows_build,
        windows_supported: windows_build
            .is_some_and(|build| build >= palaclips_engine::diagnostic::MIN_WINDOWS_BUILD),
        webview: tauri::webview_version().ok(),
        clips_dir_writable,
    })
}

#[tauri::command]
pub fn finish_onboarding(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    slot.update(|settings| settings.onboarded = true)
}

#[derive(Debug, Default)]
pub struct LastDiagnostic(std::sync::Mutex<Option<std::path::PathBuf>>);

#[tauri::command]
pub async fn export_diagnostic(
    app: tauri::AppHandle,
    slot: State<'_, EngineSlot>,
    last: State<'_, LastDiagnostic>,
) -> Result<Option<String>, Localized> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;

    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(slot.language(), "dialog.diagnostic"))
        .set_file_name(format!(
            "PalaClips-diagnostic-{}.zip",
            palaclips_engine::paths::local_timestamp()
        ))
        .add_filter("Zip", &["zip"]);
    if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    let Some(picked) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let failed = |detail: String| Localized::new("diagnostic_failed").with("detail", detail);
    let path = picked
        .into_path()
        .map_err(|error| failed(error.to_string()))?;
    let webview = tauri::webview_version().unwrap_or_else(|error| error.to_string());
    let archive = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let entries = palaclips_engine::diagnostic::entries(&[("WebView2", webview)])?;
        palaclips_engine::diagnostic::write_archive(&archive, &entries)
    })
    .await
    .map_err(|_| internal_error())?
    .map_err(|error| failed(error.to_string()))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    *last.0.lock().map_err(|_| internal_error())? = Some(path);
    Ok(name)
}

#[tauri::command]
pub fn open_diagnostic(last: State<'_, LastDiagnostic>) -> Result<(), Localized> {
    let path = last
        .0
        .lock()
        .map_err(|_| internal_error())?
        .clone()
        .ok_or_else(internal_error)?;
    std::process::Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| Localized::new("explorer_failed").with("detail", error.to_string()))
}

#[tauri::command]
pub fn open_clips_dir(slot: State<'_, EngineSlot>) -> Result<(), Localized> {
    let root = slot.clips_root()?;
    std::fs::create_dir_all(&root).map_err(|error| {
        Localized::new("clips_dir_not_created").with("detail", error.to_string())
    })?;
    std::process::Command::new("explorer")
        .arg(&root)
        .spawn()
        .map(|_| ())
        .map_err(|error| Localized::new("explorer_failed").with("detail", error.to_string()))
}

#[tauri::command]
pub async fn calibrate_audio(slot: State<'_, EngineSlot>) -> Result<Calibration, Localized> {
    let handle = slot.handle.clone();
    tauri::async_runtime::spawn_blocking(move || handle.calibrate())
        .await
        .map_err(|_| internal_error())?
        .map_err(|error| Localized::new("calibration_failed").with("reason", error.localized()))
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
    slot: State<'_, EngineSlot>,
) -> Result<Option<PickedApp>, Localized> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;

    let language = slot.language();
    let mut dialog = app
        .dialog()
        .file()
        .set_title(i18n::text(language, "dialog.pickApp"))
        .add_filter(i18n::text(language, "dialog.applications"), &["exe"]);
    if let Some(window) = app.get_webview_window("main") {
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
    slot: State<'_, EngineSlot>,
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
    slot.add_preview(preview)
}

#[tauri::command]
pub fn stop_preview(slot: State<'_, EngineSlot>, id: u32) {
    slot.stop_preview(id);
}

#[tauri::command]
pub fn stop_previews(slot: State<'_, EngineSlot>) {
    slot.stop_previews();
}

#[tauri::command]
pub fn set_performance_panel(slot: State<'_, EngineSlot>, open: bool) {
    slot.set_performance_panel(open);
}

#[tauri::command]
pub async fn list_encoders(slot: State<'_, EngineSlot>) -> Result<Vec<EncoderInfo>, Localized> {
    cached_encoders(&slot)
}

pub(crate) fn cached_encoders(slot: &EngineSlot) -> Result<Vec<EncoderInfo>, Localized> {
    if let Some(encoders) = slot.encoders.lock().ok().and_then(|cache| cache.clone()) {
        return Ok(encoders);
    }
    let encoders = video_encoders()?;
    if let Ok(mut cache) = slot.encoders.lock() {
        *cache = Some(encoders.clone());
    }
    Ok(encoders)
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
