use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use palaclips_engine::config::check_file_name;
use palaclips_engine::events::Localized;
use palaclips_engine::library::{ExportRequest, export_clip};
use serde::{Deserialize, Serialize};

use crate::shell::AppEvent;
use crate::{AppCore, internal_error};

const PROGRESS_STEP: f64 = 0.01;

#[derive(Debug, Clone, Deserialize)]
pub struct ExportInput {
    pub path: String,
    pub name: String,
    pub start_secs: f64,
    pub end_secs: f64,
    pub precise: bool,
    pub tracks: Vec<usize>,
    #[serde(default)]
    pub gains: Vec<f32>,
    pub mix: bool,
    pub mix_title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportProgress {
    pub id: u32,
    pub progress: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportFinished {
    pub id: u32,
    pub path: Option<String>,
    pub error: Option<Localized>,
}

impl AppCore {
    pub fn start_export(self: &Arc<Self>, input: ExportInput) -> Result<u32, Localized> {
        let source = self.known_clip(&input.path)?;
        let name = input.name.trim();
        check_file_name(name)?;
        let output = unique_path(&source.with_file_name(format!("{name}.mp4")));
        let encoders = if input.precise {
            self.encoders()?
        } else {
            Vec::new()
        };
        let request = ExportRequest {
            source,
            output,
            start_secs: input.start_secs,
            end_secs: input.end_secs,
            precise: input.precise,
            tracks: input.tracks,
            gains: input.gains,
            mix: input.mix,
            mix_title: input.mix_title,
        };
        let id = self.next_export.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.exports
            .lock()
            .map_err(|_| internal_error())?
            .insert(id, cancel.clone());
        let core = self.clone();
        std::thread::Builder::new()
            .name("palaclips-export".into())
            .spawn(move || {
                let mut reported = -1.0;
                let mut report = |progress: f64| {
                    if progress - reported >= PROGRESS_STEP || progress >= 1.0 {
                        reported = progress;
                        core.shell
                            .emit(&AppEvent::ExportProgress(ExportProgress { id, progress }));
                    }
                };
                let result = export_clip(&request, &encoders, &mut report, &cancel);
                if let Err(error) = &result {
                    tracing::warn!(%error, source = %request.source.display(), "export impossible");
                }
                core.forget_export(id);
                if result.is_ok() {
                    core.library_changed(std::slice::from_ref(&request.output));
                }
                core.shell.emit(&AppEvent::ExportFinished(ExportFinished {
                    id,
                    path: result
                        .as_ref()
                        .ok()
                        .map(|()| request.output.to_string_lossy().into_owned()),
                    error: result.err().map(|error| error.localized()),
                }));
            })
            .map_err(|error| {
                tracing::warn!(%error, "export non démarré");
                self.forget_export(id);
                internal_error()
            })?;
        Ok(id)
    }

    fn forget_export(&self, id: u32) {
        if let Ok(mut exports) = self.exports.lock() {
            exports.remove(&id);
        }
    }

    pub fn cancel_export(&self, id: u32) {
        if let Ok(exports) = self.exports.lock()
            && let Some(cancel) = exports.get(&id)
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn unique_path(wanted: &Path) -> PathBuf {
    let stem = wanted
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut path = wanted.to_path_buf();
    let mut index = 2;
    while path.exists() {
        path = wanted.with_file_name(format!("{stem}_{index}.mp4"));
        index += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Scratch, TestApp, write_clip};

    fn input(path: &Path, name: &str) -> ExportInput {
        ExportInput {
            path: path.to_string_lossy().into_owned(),
            name: name.to_owned(),
            start_secs: 0.0,
            end_secs: 0.5,
            precise: false,
            tracks: vec![0],
            gains: Vec::new(),
            mix: false,
            mix_title: String::new(),
        }
    }

    #[test]
    fn an_export_only_reads_a_clip_of_the_library_and_stays_in_its_folder() {
        let app = TestApp::new("export-refused");
        let clip = app.clip("export");
        let stranger = app.dir.join("stranger.mp4");
        write_clip(&stranger);
        app.core.open_library().expect("library");
        app.shell.clear();

        let refused = app.core.start_export(input(&stranger, "copy"));
        assert_eq!(refused.expect_err("stranger").code, "clip_unknown");
        for name in ["", "CON", r"..\..\evil", "../evil", r"C:\evil"] {
            assert!(
                app.core.start_export(input(&clip, name)).is_err(),
                "{name:?}"
            );
        }
        assert!(app.shell.events().is_empty());
        assert!(app.core.exports.lock().expect("exports").is_empty());
    }

    fn finished(app: &TestApp) -> ExportFinished {
        app.shell
            .wait_for(|event| matches!(event, AppEvent::ExportFinished(_)));
        let events = app.shell.events();
        let finished = events.into_iter().find_map(|event| match event {
            AppEvent::ExportFinished(finished) => Some(finished),
            _ => None,
        });
        finished.expect("finished")
    }

    #[test]
    fn an_exported_clip_is_announced_and_joins_the_library() {
        let app = TestApp::new("export-done");
        let clip = app.video_clip("source");
        app.core.open_library().expect("library");
        let input = ExportInput {
            tracks: Vec::new(),
            ..input(&clip, "copy")
        };
        let id = app.core.start_export(input).expect("started");
        let finished = finished(&app);
        assert_eq!((finished.id, finished.error.is_none()), (id, true));
        let copy = clip.with_file_name("copy.mp4");
        assert_eq!(finished.path.as_deref(), copy.to_str());
        assert!(copy.is_file());
        assert!(app.core.get_clip(&copy.to_string_lossy()).is_ok());
        assert!(app.core.exports.lock().expect("exports").is_empty());
    }

    #[test]
    fn a_failed_export_says_why_and_is_forgotten() {
        let app = TestApp::new("export-failed");
        let clip = app.video_clip("source");
        app.core.open_library().expect("library");
        let input = ExportInput {
            start_secs: 50.0,
            end_secs: 40.0,
            ..input(&clip, "copy")
        };
        app.core.start_export(input).expect("started");
        let finished = finished(&app);
        assert!(finished.path.is_none() && finished.error.is_some());
        assert!(app.core.exports.lock().expect("exports").is_empty());
    }

    #[test]
    fn cancelling_an_export_leaves_the_others_running() {
        let app = TestApp::new("export-cancel");
        let flags = [1, 2].map(|id| {
            let flag = Arc::new(AtomicBool::new(false));
            app.core
                .exports
                .lock()
                .expect("exports")
                .insert(id, flag.clone());
            flag
        });
        app.core.cancel_export(2);
        assert_eq!(
            flags.map(|flag| flag.load(Ordering::Relaxed)),
            [false, true]
        );
    }

    #[test]
    fn an_export_never_takes_the_name_of_an_existing_file() {
        let dir = Scratch::new("export-name");
        let wanted = dir.join("a.mp4");
        assert_eq!(unique_path(&wanted), wanted);
        std::fs::write(&wanted, b"").expect("first");
        std::fs::write(dir.join("a_2.mp4"), b"").expect("second");
        assert_eq!(unique_path(&wanted), dir.join("a_3.mp4"));
    }
}
