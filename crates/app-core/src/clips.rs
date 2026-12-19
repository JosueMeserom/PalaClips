use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use palaclips_engine::events::{Localized, Severity};
use palaclips_engine::library::{
    Clip, ClipQuery, Library, TrackCache, TrackFile, copy_file_to_clipboard, move_to_recycle_bin,
    track_peaks, watch,
};
use serde::{Deserialize, Serialize};

use crate::shell::AppEvent;
use crate::status::alert;
use crate::{AppCore, explorer, internal_error};

const TRACK_CACHE_BYTES: u64 = 2_000_000_000;

fn folder_unreachable(root: &Path) -> Localized {
    Localized::new("clips_folder_unreachable").with("dir", root.display().to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackMix {
    pub volume: f32,
    pub mute: bool,
    pub solo: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipMix {
    pub tracks: Vec<TrackMix>,
    pub full_mix_chosen: bool,
}

impl TrackMix {
    fn bounded(self) -> Self {
        Self {
            volume: if self.volume.is_finite() {
                self.volume.clamp(0.0, 1.0)
            } else {
                1.0
            },
            ..self
        }
    }
}

const LIBRARY_ALERTS: [&str; 2] = ["library_failed", "clips_folder_unreachable"];

#[derive(Debug, Clone, Serialize)]
pub struct LibraryChange {
    pub removed: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct QuotaPreview {
    pub total_bytes: u64,
    pub deleted: Vec<Clip>,
}

impl AppCore {
    pub fn start_library(self: &Arc<Self>) {
        let core = self.clone();
        let spawned = std::thread::Builder::new()
            .name("palaclips-library".into())
            .spawn(move || core.reload_library());
        if let Err(error) = spawned {
            tracing::warn!(%error, "bibliothèque des clips non démarrée");
        }
    }

    fn emit_library(&self, removed: &[PathBuf]) {
        let removed = removed
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        self.shell
            .emit(&AppEvent::LibraryChanged(LibraryChange { removed }));
    }

    pub(crate) fn with_library<T>(
        &self,
        action: impl FnOnce(&mut Library) -> palaclips_engine::Result<T>,
    ) -> Result<T, Localized> {
        let mut library = self.library.lock().map_err(|_| internal_error())?;
        let library = library
            .as_mut()
            .ok_or_else(|| Localized::new("library_loading"))?;
        Ok(action(library)?)
    }

    fn reload_library(self: &Arc<Self>) {
        let root = self.clips_root().ok();
        if let Err(error) = self.open_library() {
            tracing::warn!(%error, "bibliothèque des clips indisponible");
            self.library_unavailable(root.as_deref(), error);
        }
    }

    fn library_unavailable(&self, root: Option<&Path>, error: Localized) {
        if self.clips_root().ok().as_deref() == root {
            let error = if LIBRARY_ALERTS.contains(&error.code) {
                error
            } else {
                let detail = error.params.get("detail").cloned();
                Localized::new("library_failed")
                    .with("detail", detail.unwrap_or_else(|| error.code.into()))
            };
            self.publish(alert(Severity::Warning, error));
            self.emit_library(&[]);
        }
    }

    pub(crate) fn open_library(self: &Arc<Self>) -> Result<(), Localized> {
        let root = self.clips_root()?;
        {
            let mut library = self.library.lock().map_err(|_| internal_error())?;
            match library.as_mut() {
                Some(library) => library.set_root(root.clone()),
                None => {
                    *library = Some(Library::open(
                        &self.paths.library_db()?,
                        root.clone(),
                        self.paths.thumbnails()?,
                        self.paths.recordings(),
                    )?)
                }
            }
        }
        let report = self.with_library(Library::sync).map_err(|error| {
            if root.is_dir() {
                return error;
            }
            tracing::warn!(%error, "dossier des clips inaccessible");
            folder_unreachable(&root)
        })?;
        tracing::info!(?report, root = %root.display(), "bibliothèque des clips synchronisée");
        let deleted = self.enforce_quota();
        self.emit_library(&deleted);
        let watcher = Arc::downgrade(self);
        let watching = watch(&root, move |paths| {
            if let Some(core) = watcher.upgrade() {
                core.library_changed(&paths);
            }
        })?;
        if let Ok(mut current) = self.library_watch.lock() {
            *current = Some(watching);
        }
        for code in LIBRARY_ALERTS {
            self.clear_alert(code);
        }
        Ok(())
    }

    pub(crate) fn library_changed(&self, paths: &[PathBuf]) {
        let gone = self.with_library(|library| {
            library.apply_changes(paths)?;
            let mut gone = Vec::new();
            for path in paths {
                if !path.exists() && !library.contains(path)? {
                    gone.push(path.clone());
                }
            }
            Ok(gone)
        });
        match gone {
            Ok(mut removed) => {
                removed.extend(self.enforce_quota());
                self.emit_library(&removed);
            }
            Err(error) => tracing::warn!(%error, "bibliothèque des clips non mise à jour"),
        }
    }

    fn enforce_quota(&self) -> Vec<PathBuf> {
        let Some(quota) = self.config().storage.quota_bytes() else {
            return Vec::new();
        };
        let deleted = match self.with_library(|library| library.apply_quota(quota)) {
            Ok(deleted) => deleted,
            Err(error) => {
                tracing::warn!(%error, "quota non appliqué");
                return Vec::new();
            }
        };
        if deleted.is_empty() {
            return Vec::new();
        }
        let size_mb = deleted.iter().map(|clip| clip.size_bytes).sum::<u64>() / 1_000_000;
        let text = Localized::new("quota_deleted")
            .with("count", deleted.len())
            .with("size_mb", size_mb);
        self.publish(alert(Severity::Info, text));
        deleted
            .into_iter()
            .map(|clip| PathBuf::from(clip.path))
            .collect()
    }

    pub(crate) fn known_clip(&self, path: &str) -> Result<PathBuf, Localized> {
        let path = PathBuf::from(path);
        let known = self.with_library(|library| library.contains(&path))?;
        if !known {
            return Err(Localized::new("clip_unknown"));
        }
        if !path.is_file() {
            self.library_changed(std::slice::from_ref(&path));
            return Err(self.missing(&path));
        }
        Ok(path)
    }

    pub(crate) fn missing(&self, path: &Path) -> Localized {
        let kept = self.with_library(|library| library.contains(path));
        match self.clips_root() {
            Ok(root) if kept.unwrap_or(false) && !root.is_dir() => folder_unreachable(&root),
            _ => Localized::new("file_missing"),
        }
    }

    pub fn list_clips(&self, query: &ClipQuery) -> Result<Vec<Clip>, Localized> {
        self.with_library(|library| library.query(query))
    }

    pub fn clip_games(&self) -> Result<Vec<String>, Localized> {
        self.with_library(|library| library.games())
    }

    pub fn get_clip(&self, path: &str) -> Result<Clip, Localized> {
        let path = self.known_clip(path)?;
        self.with_library(|library| library.clip(&path))?
            .ok_or_else(|| Localized::new("clip_unknown"))
    }

    pub fn clip_mix(&self, path: &str) -> Result<Option<ClipMix>, Localized> {
        let path = self.known_clip(path)?;
        let stored = self.with_library(|library| library.mix(&path))?;
        Ok(stored.and_then(|json| {
            serde_json::from_str(&json)
                .inspect_err(
                    |error| tracing::warn!(%error, clip = %path.display(), "mixage enregistré illisible"),
                )
                .ok()
        }))
    }

    pub fn set_clip_mix(&self, path: &str, mix: ClipMix) -> Result<(), Localized> {
        let path = self.known_clip(path)?;
        let mix = ClipMix {
            tracks: mix.tracks.into_iter().map(TrackMix::bounded).collect(),
            ..mix
        };
        let json = serde_json::to_string(&mix).map_err(|_| internal_error())?;
        self.with_library(|library| library.set_mix(&path, &json))
    }

    pub fn set_clip_favorite(&self, path: &str, favorite: bool) -> Result<(), Localized> {
        let path = self.known_clip(path)?;
        self.with_library(|library| library.set_favorite(&path, favorite))
    }

    pub fn rename_clip(&self, path: &str, name: &str) -> Result<String, Localized> {
        let path = self.known_clip(path)?;
        let renamed = self.with_library(|library| library.rename(&path, name))?;
        self.emit_library(&[]);
        Ok(renamed.to_string_lossy().into_owned())
    }

    pub fn trash_clip(&self, path: &str) -> Result<(), Localized> {
        let path = self.known_clip(path)?;
        move_to_recycle_bin(&path)?;
        self.with_library(|library| library.forget_deleted(&path))?;
        self.emit_library(std::slice::from_ref(&path));
        Ok(())
    }

    pub fn reveal_clip(&self, path: &str) -> Result<(), Localized> {
        let path = self.known_clip(path)?;
        explorer::reveal(&path)
    }

    pub fn prepare_player(&self, path: &str) -> Result<Vec<TrackFile>, Localized> {
        let path = self.known_clip(path)?;
        let cache = self.track_cache()?;
        let _extracting = self.extracting.lock().map_err(|_| internal_error())?;
        Ok(cache.tracks(&path)?)
    }

    pub fn track_peaks(&self, path: &str) -> Result<Vec<u8>, Localized> {
        let path = PathBuf::from(path);
        if climbs(&path) || !path.starts_with(self.track_cache()?.dir()) {
            return Err(Localized::new("clip_unknown"));
        }
        Ok(track_peaks(&path)?)
    }

    pub fn copy_clip(&self, path: &str) -> Result<(), Localized> {
        let path = self.known_clip(path)?;
        Ok(copy_file_to_clipboard(&path)?)
    }

    fn track_cache(&self) -> Result<TrackCache, Localized> {
        let mut cache = self.track_cache.lock().map_err(|_| internal_error())?;
        if cache.is_none() {
            *cache = Some(TrackCache::new(
                self.paths.track_cache()?,
                TRACK_CACHE_BYTES,
            ));
        }
        cache.clone().ok_or_else(internal_error)
    }

    pub(crate) fn may_serve(&self, path: &Path) -> bool {
        if climbs(path) {
            return false;
        }
        let cached = self
            .track_cache()
            .is_ok_and(|cache| path.starts_with(cache.dir()));
        cached
            || self
                .with_library(|library| library.contains(path))
                .inspect_err(
                    |error| tracing::warn!(%error, file = %path.display(), "fichier non servi"),
                )
                .unwrap_or(false)
    }

    pub fn quota_preview(&self, quota_gb: u32) -> Result<QuotaPreview, Localized> {
        let quota = u64::from(quota_gb) * 1_000_000_000;
        self.with_library(|library| {
            Ok(QuotaPreview {
                total_bytes: library.total_bytes()?,
                deleted: library.over_quota(quota)?,
            })
        })
    }
}

fn climbs(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use palaclips_engine::events::EngineEvent;

    use super::*;
    use crate::testing::{TestApp, write_clip};

    fn code<T: std::fmt::Debug>(result: Result<T, Localized>) -> String {
        result.expect_err("refused").code.to_string()
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn only_clips_of_the_library_can_be_read_or_changed() {
        let app = TestApp::new("known-clips");
        let clip = app.clip("known");
        let stranger = app.dir.join("stranger.mp4");
        write_clip(&stranger);
        app.core.open_library().expect("library");

        assert_eq!(
            app.core.get_clip(&text(&clip)).expect("clip").path,
            text(&clip)
        );
        assert!(app.core.may_serve(&clip));
        assert!(!app.core.may_serve(&stranger));
        let outside = text(&stranger);
        assert_eq!(code(app.core.get_clip(&outside)), "clip_unknown");
        assert_eq!(code(app.core.trash_clip(&outside)), "clip_unknown");
        assert_eq!(code(app.core.rename_clip(&outside, "mine")), "clip_unknown");
        assert_eq!(code(app.core.prepare_player(&outside)), "clip_unknown");
        assert_eq!(code(app.core.copy_clip(&outside)), "clip_unknown");
        assert_eq!(code(app.core.reveal_clip(&outside)), "clip_unknown");
        assert_eq!(code(app.core.clip_mix(&outside)), "clip_unknown");
        let mix = ClipMix {
            tracks: Vec::new(),
            full_mix_chosen: false,
        };
        assert_eq!(code(app.core.set_clip_mix(&outside, mix)), "clip_unknown");
        assert_eq!(
            code(app.core.set_clip_favorite(&outside, true)),
            "clip_unknown"
        );
        assert!(stranger.exists());
    }

    #[test]
    fn a_path_that_climbs_out_of_the_clips_folder_is_refused() {
        let app = TestApp::new("climbing-path");
        let clip = app.clip("inside");
        let stranger = app.dir.join("stranger.mp4");
        write_clip(&stranger);
        app.core.open_library().expect("library");
        let climbing = app
            .clips_dir()
            .join("Jeu")
            .join("..")
            .join("..")
            .join("stranger.mp4");
        assert!(climbing.exists());
        assert!(!app.core.may_serve(&climbing));
        assert_eq!(code(app.core.get_clip(&text(&climbing))), "clip_unknown");
        let roundabout = app
            .clips_dir()
            .join("Jeu")
            .join("..")
            .join("Jeu")
            .join("app-core-inside.mp4");
        assert_eq!(roundabout.canonicalize().ok(), clip.canonicalize().ok());
        assert!(!app.core.may_serve(&roundabout));
    }

    #[test]
    fn peaks_are_only_read_from_the_track_cache() {
        let app = TestApp::new("peaks");
        let clip = app.clip("peaks");
        app.core.open_library().expect("library");
        assert_eq!(code(app.core.track_peaks(&text(&clip))), "clip_unknown");
        let cache = app.dir.join("tracks");
        let climbing = cache
            .join("..")
            .join("clips")
            .join("Jeu")
            .join("app-core-peaks.mp4");
        assert_eq!(code(app.core.track_peaks(&text(&climbing))), "clip_unknown");
        assert!(!app.core.may_serve(&climbing));
        assert!(app.core.may_serve(&cache.join("track.m4a")));
    }

    #[test]
    fn a_clips_folder_out_of_reach_is_reported_and_its_clips_are_kept() {
        let app = TestApp::new("folder-out-of-reach");
        let clip = app.clip("kept");
        app.core.open_library().expect("library");
        let root = app.core.clips_root().expect("root");
        let away = app.dir.join("away");
        *app.core.library_watch.lock().expect("watch") = None;
        std::fs::rename(&root, &away).expect("move away");
        std::fs::write(&root, b"").expect("block the folder");
        app.shell.clear();

        app.core.reload_library();

        let events = app.shell.events();
        assert!(events.iter().any(|event| matches!(
            event,
            AppEvent::Engine(EngineEvent::Alert { text, .. }) if text.code == "clips_folder_unreachable"
        )));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AppEvent::LibraryChanged(_)))
        );
        assert_eq!(
            code(app.core.get_clip(&text(&clip))),
            "clips_folder_unreachable"
        );
        assert_eq!(
            code(app.core.compress_probe(&text(&clip))),
            "clips_folder_unreachable"
        );
        assert!(app.shell.removed_clips().is_empty());

        std::fs::remove_file(&root).expect("unblock");
        std::fs::rename(&away, &root).expect("move back");
        app.core.reload_library();
        assert!(app.core.status().expect("status").alerts.is_empty());
        app.core.get_clip(&text(&clip)).expect("clip");
    }

    #[test]
    fn a_folder_left_for_another_one_raises_no_alert() {
        let app = TestApp::new("folder-left");
        let error = || folder_unreachable(Path::new("old"));
        app.core
            .library_unavailable(Some(Path::new("old")), error());
        assert!(app.shell.events().is_empty());
        app.core
            .library_unavailable(Some(&app.clips_dir()), error());
        assert_eq!(app.core.status().expect("status").alerts.len(), 1);
    }

    #[test]
    fn a_library_that_does_not_load_is_reported_until_it_does() {
        let app = TestApp::new("library-failed");
        let alerts = || -> Vec<&str> {
            let status = app.core.status().expect("status");
            status.alerts.iter().map(|alert| alert.text.code).collect()
        };
        let db = app.dir.join("library.db");
        std::fs::write(&db, "not a database, only some text".repeat(100)).expect("write");
        app.core.reload_library();
        assert_eq!(alerts(), ["library_failed"]);
        assert!(
            app.shell
                .events()
                .iter()
                .any(|event| matches!(event, AppEvent::LibraryChanged(_)))
        );

        std::fs::remove_file(&db).expect("remove");
        app.core.reload_library();
        assert!(alerts().is_empty());

        let refused = palaclips_engine::EngineError::Io(std::io::Error::other("refused"));
        app.core
            .library_unavailable(Some(&app.clips_dir()), refused.localized());
        assert_eq!(alerts(), ["library_failed"]);
        app.core.reload_library();
        assert!(alerts().is_empty());
    }

    #[test]
    fn a_clip_copied_into_the_folder_shows_up_by_itself() {
        let app = TestApp::new("watched");
        app.core.open_library().expect("library");
        app.shell.clear();
        let clip = text(&app.video_clip("copied"));
        app.shell.wait_for(|event| {
            matches!(event, AppEvent::LibraryChanged(_))
                && app
                    .core
                    .list_clips(&ClipQuery::default())
                    .is_ok_and(|clips| clips.iter().any(|known| known.path == clip))
        });
    }

    #[test]
    fn a_clip_deleted_outside_the_app_leaves_the_library() {
        let app = TestApp::new("vanished");
        let clip = app.clip("vanished");
        app.core.open_library().expect("library");
        *app.core.library_watch.lock().expect("watch") = None;
        std::fs::remove_file(&clip).expect("remove");
        app.shell.clear();
        assert_eq!(code(app.core.get_clip(&text(&clip))), "file_missing");
        assert_eq!(app.shell.removed_clips(), [text(&clip)]);
        assert_eq!(code(app.core.get_clip(&text(&clip))), "clip_unknown");
    }

    #[test]
    fn a_recording_in_progress_is_not_listed() {
        let app = TestApp::new("recording-in-progress");
        let clip = app.clip("in-progress");
        let journal = app.core.paths.recordings().expect("journal");
        journal.add(&clip).expect("add");
        app.core.open_library().expect("library");
        let listed = app.core.list_clips(&ClipQuery::default());
        assert!(listed.expect("clips").is_empty());
    }

    #[test]
    fn a_renamed_clip_keeps_its_favorite_and_its_mix() {
        let app = TestApp::new("renamed");
        let clip = app.clip("before");
        app.core.open_library().expect("library");
        let mix = ClipMix {
            tracks: vec![TrackMix {
                volume: 4.0,
                mute: true,
                solo: false,
            }],
            full_mix_chosen: true,
        };
        app.core
            .set_clip_mix(&text(&clip), mix.clone())
            .expect("mix");
        app.core
            .set_clip_favorite(&text(&clip), true)
            .expect("favorite");
        let renamed = app
            .core
            .rename_clip(&text(&clip), "app-core-after")
            .expect("rename");
        assert!(app.core.get_clip(&renamed).expect("clip").favorite);
        let stored = app.core.clip_mix(&renamed).expect("read").expect("mix");
        assert!((stored.tracks[0].volume - 1.0).abs() < f32::EPSILON);
        assert!(stored.tracks[0].mute && stored.full_mix_chosen);
    }

    #[test]
    fn going_over_the_quota_deletes_clips_and_says_so() {
        let app = TestApp::new("quota");
        let favorite = app.clip("favorite");
        let old = app.clip("old");
        app.core.open_library().expect("library");
        *app.core.library_watch.lock().expect("watch") = None;
        app.core
            .set_clip_favorite(&text(&favorite), true)
            .expect("favorite");
        let preview = app.core.quota_preview(0).expect("preview");
        assert_eq!(preview.deleted.len(), 1);
        assert!(old.exists());
        app.shell.clear();
        app.core
            .update(|settings| settings.engine.storage.quota_gb = Some(0))
            .expect("settings");
        app.core.library_changed(&[]);
        assert!(favorite.exists() && !old.exists());
        assert_eq!(app.shell.removed_clips(), [text(&old)]);
        let alerts = app.core.status().expect("status").alerts;
        assert_eq!(alerts[0].text.code, "quota_deleted");
        assert_eq!(alerts[0].text.params["count"], 1);
    }

    #[test]
    fn a_stored_track_volume_stays_between_silence_and_full() {
        let mix = |volume| TrackMix {
            volume,
            mute: false,
            solo: true,
        };
        assert_eq!(mix(3.0).bounded().volume, 1.0);
        assert_eq!(mix(-1.0).bounded().volume, 0.0);
        assert_eq!(mix(f32::NAN).bounded().volume, 1.0);
        assert!(mix(0.4).bounded().solo);
    }
}
