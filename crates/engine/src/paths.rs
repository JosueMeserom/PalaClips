use std::path::{Path, PathBuf};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, FOLDERID_Videos, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows::core::GUID;

use crate::error::{EngineError, Result};
use crate::games::{DESKTOP_GAME, exe_stem, sanitize};
use crate::migrate::DataDirs;

const APP_DIR: &str = "PalaClips";
pub const APP_ID: &str = "com.palawi.palaclips";

pub fn default_clips_dir() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Videos)?.join(APP_DIR))
}

pub const CONFIG_DIR_ENV: &str = "PALACLIPS_CONFIG_DIR";

pub fn isolated_dir() -> Option<PathBuf> {
    std::env::var_os(CONFIG_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

fn roaming_dir() -> Result<PathBuf> {
    match isolated_dir() {
        Some(dir) => Ok(dir),
        None => Ok(known_folder(&FOLDERID_RoamingAppData)?.join(APP_ID)),
    }
}

pub fn settings_path() -> Result<PathBuf> {
    Ok(roaming_dir()?.join("settings.json"))
}

fn local_dir() -> Result<PathBuf> {
    match isolated_dir() {
        Some(dir) => Ok(dir.join("local")),
        None => Ok(known_folder(&FOLDERID_LocalAppData)?.join(APP_ID)),
    }
}

pub fn data_dirs_to_migrate() -> Result<Option<(DataDirs, DataDirs)>> {
    Ok(migration_plan(
        isolated_dir().as_deref(),
        &known_folder(&FOLDERID_RoamingAppData)?,
        &known_folder(&FOLDERID_LocalAppData)?,
    ))
}

fn migration_plan(
    isolated: Option<&Path>,
    roaming: &Path,
    local: &Path,
) -> Option<(DataDirs, DataDirs)> {
    if isolated.is_some() {
        return None;
    }
    Some((
        DataDirs {
            roaming: roaming.join(APP_DIR),
            local: local.join(APP_DIR),
        },
        DataDirs {
            roaming: roaming.join(APP_ID),
            local: local.join(APP_ID),
        },
    ))
}

pub fn library_db() -> Result<PathBuf> {
    Ok(settings_path()?.with_file_name("library.db"))
}

pub fn recordings_journal() -> Result<PathBuf> {
    Ok(settings_path()?.with_file_name("recordings.txt"))
}

pub fn isolated_webview_dir() -> Option<PathBuf> {
    isolated_dir().map(|dir| dir.join("webview"))
}

pub fn log_dir() -> Result<PathBuf> {
    Ok(local_dir()?.join("logs"))
}

pub fn replay_spool_dir() -> Result<PathBuf> {
    Ok(local_dir()?.join("replay"))
}

pub fn calibration_clip_path() -> Result<PathBuf> {
    Ok(local_dir()?.join("cache").join("calibration.mp4"))
}

pub fn track_cache_dir() -> Result<PathBuf> {
    Ok(local_dir()?.join("cache").join("tracks"))
}

pub fn thumbnail_dir() -> Result<PathBuf> {
    Ok(local_dir()?.join("cache").join("thumbnails"))
}

pub fn thumbnail_path(clip: &Path) -> Result<PathBuf> {
    Ok(thumbnail_in(&thumbnail_dir()?, clip))
}

pub fn thumbnail_in(dir: &Path, clip: &Path) -> PathBuf {
    let name = clip.file_stem().unwrap_or_default();
    dir.join(name).with_extension("jpg")
}

pub fn game_label(exe_name: &str) -> String {
    let label = sanitize(exe_stem(exe_name));
    if label.is_empty() {
        DESKTOP_GAME.to_owned()
    } else {
        label
    }
}

pub fn replay_clip_path(root: &Path, game: &str, stamp: &str) -> PathBuf {
    let dir = root.join(game);
    let mut path = dir.join(format!("{game}_{stamp}_replay.mp4"));
    let mut index = 2;
    while path.exists() {
        path = dir.join(format!("{game}_{stamp}_replay_{index}.mp4"));
        index += 1;
    }
    path
}

pub fn recording_path(root: &Path, game: &str, stamp: &str) -> PathBuf {
    let dir = root.join(game);
    let mut path = dir.join(format!("{game}_{stamp}.mp4"));
    let mut index = 2;
    while path.exists() {
        path = dir.join(format!("{game}_{stamp}_{index}.mp4"));
        index += 1;
    }
    path
}

pub fn local_timestamp() -> String {
    // SAFETY: GetLocalTime only returns the current local time.
    let now = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
}

pub fn physical_memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is sized by `dwLength` as the call requires.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some((status.ullTotalPhys, status.ullAvailPhys))
}

pub fn private_working_set() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo-handle of the current process is always valid and `counters` is sized by `cb`.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
            counters.cb,
        )
    }
    .ok()?;
    Some(counters.PrivateWorkingSetSize as u64)
}

pub fn private_bytes() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo-handle of the current process is always valid and `counters` is sized by `cb`.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            counters.cb,
        )
    }
    .ok()?;
    Some(counters.PrivateUsage as u64)
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: the returned string is owned by us and freed with CoTaskMemFree right after copying.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
            .map_err(|error| EngineError::Io(std::io::Error::other(error.message())))?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        path.map(PathBuf::from)
            .map_err(|error| EngineError::Io(std::io::Error::other(error.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_label_strips_the_extension_and_forbidden_characters() {
        assert_eq!(
            game_label("FortniteClient-Win64-Shipping.exe"),
            "FortniteClient-Win64-Shipping"
        );
        assert_eq!(game_label("cs2.EXE"), "cs2");
        assert_eq!(game_label("a:b?.exe"), "ab");
        assert_eq!(game_label("...exe"), "Bureau");
    }

    #[test]
    fn replay_clips_land_in_the_game_folder() {
        let path = replay_clip_path(Path::new("C:/clips"), "cs2", "2026-10-16_15-30-00");
        assert_eq!(
            path,
            Path::new("C:/clips/cs2/cs2_2026-10-16_15-30-00_replay.mp4")
        );
    }

    #[test]
    fn a_second_save_in_the_same_second_gets_a_new_name() {
        let root = std::env::temp_dir().join(format!("palaclips-names-{}", std::process::id()));
        let first = replay_clip_path(&root, "cs2", "2026-10-16_15-30-00");
        std::fs::create_dir_all(first.parent().expect("dir")).expect("dir");
        std::fs::write(&first, b"").expect("write");
        let second = replay_clip_path(&root, "cs2", "2026-10-16_15-30-00");
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("cs2_2026-10-16_15-30-00_replay_2.mp4")
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn an_isolated_app_never_migrates_the_real_data_folders() {
        let roaming = Path::new("C:/Users/x/AppData/Roaming");
        let local = Path::new("C:/Users/x/AppData/Local");
        assert_eq!(
            migration_plan(
                Some(Path::new("C:/repo/target/test-config")),
                roaming,
                local
            ),
            None
        );
        let (old, new) = migration_plan(None, roaming, local).expect("plan");
        assert_eq!(old.roaming, roaming.join("PalaClips"));
        assert_eq!(new.local, local.join("com.palawi.palaclips"));
    }

    #[test]
    fn known_folders_resolve() {
        assert!(default_clips_dir().expect("videos").ends_with("PalaClips"));
        assert!(
            replay_spool_dir()
                .expect("local app data")
                .ends_with("replay")
        );
    }
}
