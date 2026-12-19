use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, SystemTimeToFileTime,
    SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx,
};

const DAY_MS: u64 = 86_400_000;
const UNIX_EPOCH_IN_FILETIME_MS: u64 = 11_644_473_600_000;
const FILETIME_PER_MS: u64 = 10_000;
const YEAR_9999_MS: u64 = 253_402_300_799_999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

#[derive(Debug, Clone, Default)]
pub struct Zone(Option<DYNAMIC_TIME_ZONE_INFORMATION>);

impl Zone {
    pub fn system() -> Self {
        Self(None)
    }

    pub fn local(&self, ms: u64) -> LocalTime {
        let local = self.to_local(utc(ms));
        LocalTime {
            year: local.wYear,
            month: local.wMonth,
            day: local.wDay,
            hour: local.wHour,
            minute: local.wMinute,
        }
    }

    pub fn start_of_day(&self, ms: u64) -> u64 {
        let midnight = SYSTEMTIME {
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
            ..self.to_local(utc(ms))
        };
        unix_ms(self.to_utc(midnight))
    }

    pub fn start_of_day_before(&self, ms: u64, days: u64) -> u64 {
        let noon = self.start_of_day(ms) + DAY_MS / 2;
        self.start_of_day(noon.saturating_sub(days * DAY_MS))
    }

    fn pointer(&self) -> Option<*const DYNAMIC_TIME_ZONE_INFORMATION> {
        self.0.as_ref().map(std::ptr::from_ref)
    }

    fn to_local(&self, utc: SYSTEMTIME) -> SYSTEMTIME {
        let mut local = SYSTEMTIME::default();
        // SAFETY: every pointer refers to a value that outlives the call.
        let converted = unsafe {
            SystemTimeToTzSpecificLocalTimeEx(self.pointer(), &raw const utc, &raw mut local)
        };
        match converted {
            Ok(()) => local,
            Err(error) => {
                tracing::warn!(%error, "heure locale indisponible, heure UTC affichée");
                utc
            }
        }
    }

    fn to_utc(&self, local: SYSTEMTIME) -> SYSTEMTIME {
        let mut utc = SYSTEMTIME::default();
        // SAFETY: every pointer refers to a value that outlives the call.
        let converted = unsafe {
            TzSpecificLocalTimeToSystemTimeEx(self.pointer(), &raw const local, &raw mut utc)
        };
        match converted {
            Ok(()) => utc,
            Err(error) => {
                tracing::warn!(%error, "heure UTC indisponible, heure locale gardée");
                local
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn named(name: &str) -> Self {
        use windows::Win32::System::Time::EnumDynamicTimeZoneInformation;
        let mut index = 0;
        loop {
            let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
            // SAFETY: the pointer refers to a value that outlives the call.
            let status = unsafe { EnumDynamicTimeZoneInformation(index, &raw mut zone) };
            assert_eq!(status, 0, "time zone {name} not found");
            let key = String::from_utf16_lossy(&zone.TimeZoneKeyName);
            if key.split('\0').next() == Some(name) {
                return Self(Some(zone));
            }
            index += 1;
        }
    }
}

fn utc(ms: u64) -> SYSTEMTIME {
    let ticks = (ms.min(YEAR_9999_MS) + UNIX_EPOCH_IN_FILETIME_MS) * FILETIME_PER_MS;
    let file_time = FILETIME {
        dwLowDateTime: (ticks & 0xffff_ffff) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    // SAFETY: both pointers refer to values that outlive the call.
    let converted = unsafe { FileTimeToSystemTime(&raw const file_time, &raw mut time) };
    debug_assert!(converted.is_ok(), "a date up to year 9999 always converts");
    time
}

fn unix_ms(utc: SYSTEMTIME) -> u64 {
    let mut file_time = FILETIME::default();
    // SAFETY: both pointers refer to values that outlive the call.
    let converted = unsafe { SystemTimeToFileTime(&raw const utc, &raw mut file_time) };
    debug_assert!(
        converted.is_ok(),
        "a date read from a clock always converts"
    );
    let ticks = u64::from(file_time.dwHighDateTime) << 32 | u64::from(file_time.dwLowDateTime);
    (ticks / FILETIME_PER_MS).saturating_sub(UNIX_EPOCH_IN_FILETIME_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: u64 = 3_600_000;
    const NOON_AFTER_SPRING_CHANGE: u64 = 1_774_778_400_000;
    const NOON_AFTER_AUTUMN_CHANGE: u64 = 1_792_926_000_000;

    #[test]
    fn a_day_starts_at_local_midnight_whatever_the_clock_change() {
        let paris = Zone::named("Romance Standard Time");
        for (noon, since_midnight) in [
            (NOON_AFTER_SPRING_CHANGE, 11 * HOUR_MS),
            (NOON_AFTER_AUTUMN_CHANGE, 13 * HOUR_MS),
        ] {
            let local = paris.local(noon);
            assert_eq!((local.hour, local.minute), (12, 0));
            assert_eq!(paris.start_of_day(noon), noon - since_midnight);
            assert_eq!(
                paris.start_of_day_before(noon, 1),
                noon - since_midnight - 24 * HOUR_MS
            );
            let next = paris.start_of_day(noon + 24 * HOUR_MS);
            assert_eq!(
                paris.start_of_day_before(noon + 24 * HOUR_MS, 1),
                noon - since_midnight
            );
            assert_eq!(next, noon + 12 * HOUR_MS);
        }
    }

    #[test]
    fn the_zone_of_the_computer_gives_a_day_that_holds_the_given_time() {
        let zone = Zone::system();
        let midnight = zone.start_of_day(NOON_AFTER_AUTUMN_CHANGE);
        assert!(midnight <= NOON_AFTER_AUTUMN_CHANGE);
        assert!(NOON_AFTER_AUTUMN_CHANGE - midnight <= 25 * HOUR_MS);
        assert_eq!(
            zone.local(midnight).day,
            zone.local(NOON_AFTER_AUTUMN_CHANGE).day
        );
    }

    #[test]
    fn a_date_out_of_range_stays_readable() {
        let zone = Zone::named("UTC");
        assert_eq!(zone.local(u64::MAX).year, 9999);
        assert_eq!(zone.local(0).year, 1970);
        assert_eq!(zone.start_of_day_before(0, 29), 0);
    }
}
