use std::sync::{Arc, Mutex};

use palaclips_app_core::updates::{
    AvailableUpdate, CHECK_EVERY, UpdateInfo, endpoint_override, should_announce, update_failed,
};
use palaclips_app_core::{AppCore, internal_error};
use palaclips_engine::events::Localized;
use tauri::Manager;
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct Updates(Mutex<Option<Update>>);

impl std::fmt::Debug for Updates {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Updates").finish_non_exhaustive()
    }
}

async fn find(app: &tauri::AppHandle) -> Result<Option<Update>, Localized> {
    let mut builder = app
        .updater_builder()
        .restart_after_install(palaclips_engine::paths::isolated_dir().is_none());
    if let Some(url) = endpoint_override() {
        builder = builder.endpoints(vec![url]).map_err(update_failed)?;
    }
    builder
        .build()
        .map_err(update_failed)?
        .check()
        .await
        .map_err(update_failed)
}

fn info(app: &tauri::AppHandle, update: Option<&Update>) -> UpdateInfo {
    UpdateInfo {
        current: app.package_info().version.to_string(),
        available: update
            .map(|update| AvailableUpdate::new(&update.version, update.body.as_deref())),
    }
}

pub async fn check(app: &tauri::AppHandle) -> Result<UpdateInfo, Localized> {
    let found = find(app).await?;
    let state = app.state::<Updates>();
    let mut current = state.0.lock().map_err(|_| internal_error())?;
    let announce = should_announce(
        found.as_ref().map(|update| update.version.as_str()),
        current.as_ref().map(|update| update.version.as_str()),
    );
    *current = found;
    let view = info(app, current.as_ref());
    drop(current);
    if let (true, Some(available)) = (announce, &view.available)
        && let Some(core) = app.try_state::<Arc<AppCore>>()
    {
        core.announce_update(&available.version);
    }
    Ok(view)
}

pub fn cached(app: &tauri::AppHandle) -> Result<UpdateInfo, Localized> {
    let state = app.state::<Updates>();
    let current = state.0.lock().map_err(|_| internal_error())?;
    Ok(info(app, current.as_ref()))
}

pub async fn install(app: &tauri::AppHandle) -> Result<(), Localized> {
    if let Some(core) = app.try_state::<Arc<AppCore>>() {
        core.allow_update()?;
    }
    let update = app
        .state::<Updates>()
        .0
        .lock()
        .map_err(|_| internal_error())?
        .clone()
        .ok_or_else(|| Localized::new("update_none"))?;
    tracing::info!(version = %update.version, "téléchargement de la mise à jour");
    let package = update
        .download(|_, _| {}, || {})
        .await
        .map_err(update_failed)?;
    if let Some(core) = app.try_state::<Arc<AppCore>>() {
        core.shutdown();
    }
    tracing::info!(version = %update.version, "installation de la mise à jour");
    update.install(package).map_err(update_failed)?;
    app.restart();
}

pub fn start_checks(app: &tauri::AppHandle) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("palaclips-updates".into())
        .spawn(move || {
            loop {
                if let Err(error) = tauri::async_runtime::block_on(check(&app)) {
                    tracing::warn!(error = %error.code, "recherche de mise à jour impossible");
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "recherche de mise à jour non démarrée");
    }
}
