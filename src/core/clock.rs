//! Milliseconds on a monotonic clock, like `nowMs()` in OVC. All core times use this clock.

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static START: OnceLock<Instant> = OnceLock::new();

pub fn now_ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// The wall-clock time (ms since 1970) that corresponds to a point on the monotonic clock.
pub fn wall_ms(at: f64) -> f64 {
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0;
    wall - (now_ms() - at)
}

pub fn sleep_ms(ms: f64) {
    if ms > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(ms / 1000.0));
    }
}

/// The date and the time where the user is, as somebody would say them.
pub fn local_time() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: both only write in the variables of this function, which are theirs while they run.
        let now = unsafe {
            let (mut now, mut seconds) = (std::mem::zeroed::<libc::tm>(), 0);
            libc::time(&mut seconds);
            // A laptop that travels: without this, the time zone is the one there was when the app started.
            libc::tzset();
            (!libc::localtime_r(&seconds, &mut now).is_null()).then_some(now)
        }?;
        in_words(now.tm_year + 1900, now.tm_mon + 1, now.tm_mday, now.tm_wday, now.tm_hour, now.tm_min)
    }
    #[cfg(windows)]
    {
        // SAFETY: it takes nothing and returns a copy.
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let [year, month, day, weekday, hour, minute] =
            [now.wYear, now.wMonth, now.wDay, now.wDayOfWeek, now.wHour, now.wMinute].map(i32::from);
        in_words(year, month, day, weekday, hour, minute)
    }
}

/// The months count from 1, and the days of the week from 0, which is Sunday.
fn in_words(year: i32, month: i32, day: i32, weekday: i32, hour: i32, minute: i32) -> Option<String> {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
    ];
    let name = |names: &[&'static str], n: i32| names.get(usize::try_from(n).ok()?).copied();
    Some(format!("{} {day} {} {year}, {hour:02}:{minute:02}", name(&DAYS, weekday)?, name(&MONTHS, month - 1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_is_said_in_words() {
        assert_eq!(in_words(2026, 12, 24, 4, 3, 5).as_deref(), Some("Thursday 24 December 2026, 03:05"));
        assert_eq!(in_words(2027, 1, 3, 0, 23, 59).as_deref(), Some("Sunday 3 January 2027, 23:59"));
        assert_eq!((in_words(2027, 13, 3, 0, 23, 59), in_words(2027, 0, 3, 0, 23, 59)), (None, None));
    }

    /// The one of the computer, and not that of Greenwich.
    #[cfg(unix)]
    #[test]
    fn it_is_the_time_where_the_user_is() {
        let of_the_system = || {
            let said = std::process::Command::new("date").arg("+%A %-d %B %Y, %H:%M").env("LC_ALL", "C").output().unwrap();
            String::from_utf8(said.stdout).unwrap().trim().to_string()
        };
        // The minute can change between one and the other.
        let is_the_same = || local_time() == Some(of_the_system());
        assert!(is_the_same() || is_the_same(), "{:?} and {}", local_time(), of_the_system());
    }
}
