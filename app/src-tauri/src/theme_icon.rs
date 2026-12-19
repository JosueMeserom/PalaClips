use tauri::image::Image;
use tauri::include_image;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_DWORD, RegCloseKey,
    RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
use windows::core::{PCWSTR, w};

const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

struct Drawn {
    small: Image<'static>,
    medium: Image<'static>,
    large: Image<'static>,
    window: Image<'static>,
}

const DARK: Drawn = Drawn {
    small: include_image!("icons/theme/dark-16.png"),
    medium: include_image!("icons/theme/dark-24.png"),
    large: include_image!("icons/theme/dark-32.png"),
    window: include_image!("icons/theme/dark-48.png"),
};
const LIGHT: Drawn = Drawn {
    small: include_image!("icons/theme/light-16.png"),
    medium: include_image!("icons/theme/light-24.png"),
    large: include_image!("icons/theme/light-32.png"),
    window: include_image!("icons/theme/light-48.png"),
};

/// Whether the taskbar is light. Windows versions without the setting have a dark one.
fn light_taskbar() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` holds the four bytes announced in `size`, and only a DWORD is accepted.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PERSONALIZE,
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && value == 1
}

fn drawn() -> Drawn {
    if light_taskbar() { LIGHT } else { DARK }
}

pub fn tray() -> Image<'static> {
    let drawn = drawn();
    // SAFETY: reads a system metric, without any pointer.
    match unsafe { GetSystemMetrics(SM_CXSMICON) } {
        ..=16 => drawn.small,
        17..=24 => drawn.medium,
        _ => drawn.large,
    }
}

pub fn window() -> Image<'static> {
    drawn().window
}

/// Calls `changed` each time the taskbar goes from light to dark or back.
pub fn watch(changed: impl Fn() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("palaclips-theme".into())
        .spawn(move || {
            if let Err(error) = follow(&changed) {
                tracing::warn!(%error, "thème de Windows non suivi");
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "thème de Windows non suivi");
    }
}

struct Watched {
    key: HKEY,
    event: HANDLE,
}

impl Drop for Watched {
    fn drop(&mut self) {
        // SAFETY: both handles were opened by `follow` and are closed once.
        unsafe {
            RegCloseKey(self.key).ok().ok();
            CloseHandle(self.event).ok();
        }
    }
}

fn follow(changed: &impl Fn()) -> windows::core::Result<()> {
    let mut key = HKEY::default();
    // SAFETY: `key` receives the opened key, closed by `Watched`.
    let watched = unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, PERSONALIZE, None, KEY_NOTIFY, &mut key).ok()?;
        Watched {
            key,
            event: CreateEventW(None, false, false, None)?,
        }
    };
    let mut shown = light_taskbar();
    loop {
        // The notification is asked for before reading, so a change in between is not missed.
        // SAFETY: the key and the event stay open until this thread leaves the loop.
        unsafe {
            RegNotifyChangeKeyValue(
                watched.key,
                false,
                REG_NOTIFY_CHANGE_LAST_SET,
                Some(watched.event),
                true,
            )
            .ok()?;
        }
        let light = light_taskbar();
        if light != shown {
            shown = light;
            changed();
        }
        // SAFETY: the event is open.
        unsafe { WaitForSingleObject(watched.event, INFINITE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_icon_has_its_size() {
        for drawn in [DARK, LIGHT] {
            let sizes = [drawn.small, drawn.medium, drawn.large, drawn.window]
                .map(|image| (image.width(), image.height()));
            assert_eq!(sizes, [(16, 16), (24, 24), (32, 32), (48, 48)]);
        }
    }
}
