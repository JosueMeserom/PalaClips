use std::path::{Path, PathBuf};

use palaclips_engine::diagnostic::{self, MIN_WINDOWS_BUILD};
use palaclips_engine::events::Localized;
use palaclips_engine::paths;

use crate::{AppCore, explorer, internal_error};

const WRITE_PROBE: &str = ".palaclips-write-test";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstLaunchChecks {
    pub windows_build: Option<u32>,
    pub windows_supported: bool,
    pub clips_dir_writable: bool,
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(WRITE_PROBE);
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&probe, b""))
        .and_then(|()| std::fs::remove_file(&probe))
        .is_ok()
}

pub fn diagnostic_file_name() -> String {
    format!("PalaClips-diagnostic-{}.zip", paths::local_timestamp())
}

pub fn diagnostic_failed(detail: impl std::fmt::Display) -> Localized {
    Localized::new("diagnostic_failed").with("detail", detail.to_string())
}

impl AppCore {
    pub fn first_launch_checks(&self) -> Result<FirstLaunchChecks, Localized> {
        let root = self.clips_root()?;
        let windows_build = diagnostic::windows_build();
        Ok(FirstLaunchChecks {
            windows_build,
            windows_supported: windows_build.is_some_and(|build| build >= MIN_WINDOWS_BUILD),
            clips_dir_writable: is_writable(&root),
        })
    }

    pub fn finish_onboarding(&self) -> Result<(), Localized> {
        self.update(|settings| settings.onboarded = true)
    }

    pub fn export_diagnostic(
        &self,
        path: PathBuf,
        extra: &[(&str, String)],
    ) -> Result<Option<String>, Localized> {
        diagnostic::entries(extra)
            .and_then(|entries| diagnostic::write_archive(&path, &entries))
            .map_err(diagnostic_failed)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        *self.last_diagnostic.lock().map_err(|_| internal_error())? = Some(path);
        Ok(name)
    }

    pub fn open_diagnostic(&self) -> Result<(), Localized> {
        let path = self
            .last_diagnostic
            .lock()
            .map_err(|_| internal_error())?
            .clone()
            .ok_or_else(internal_error)?;
        explorer::open(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn a_clips_folder_is_created_and_left_empty_by_the_write_check() {
        let scratch = Scratch::new("write-check");
        let dir = scratch.join("new").join("clips");
        assert!(is_writable(&dir));
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 0);
    }

    #[test]
    fn a_file_in_place_of_the_clips_folder_is_not_writable() {
        let scratch = Scratch::new("write-check-file");
        let file = scratch.join("clips");
        std::fs::write(&file, b"").expect("write");
        assert!(!is_writable(&file));
    }
}
