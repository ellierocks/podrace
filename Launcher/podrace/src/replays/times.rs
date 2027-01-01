// SPDX-License-Identifier: GPL-2.0-or-later
//! Dates, lengths and sizes for people.

use super::FPS;

/// How long frames take, in milliseconds. The GameCube shows 59.94 a second and the PC game 60.
pub fn frames_ms(frames: u32, gc: bool) -> u32 {
    (u64::from(frames) * if gc { 1001 } else { 1000 } / 60) as u32
}

/// Frames of the GameCube or PC game as `format_ms` writes them.
pub fn format_split_time(frames: u32, gc: bool) -> String {
    format_ms(frames_ms(frames, gc))
}

/// Milliseconds as "1:02:03.45" or "2:03.45".
pub fn format_ms(ms: u32) -> String {
    let cs = ms % 1000 / 10;
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{cs:02}")
    } else {
        format!("{m}:{s:02}.{cs:02}")
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Seconds since 1970 as a UTC date and time (Howard Hinnant's civil_from_days).
pub fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem / 60 % 60) as u32,
        (rem % 60) as u32,
    )
}

/// "2026-12-29T10:04:14Z" as seconds since 1970, the other way round (his days_from_civil).
pub fn from_iso(iso: &str) -> Option<u64> {
    let (day, time) = iso.strip_suffix('Z')?.split_once('T')?;
    let three = |text: &str, mark: char| -> Option<[i64; 3]> {
        let parts: Result<Vec<i64>, _> = text.split(mark).map(str::parse).collect();
        parts.ok()?.try_into().ok()
    };
    let [y, m, d] = three(day, '-')?;
    let [h, mi, s] = three(time, ':')?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// Seconds since 1970 as a clock on the wall here shows them then, for `civil`.
#[cfg(unix)]
pub fn local(secs: u64) -> u64 {
    let Ok(time) = libc::time_t::try_from(secs) else { return secs };
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both outlive the call, and `tm` is only read once the call has filled it in.
    let ahead = unsafe {
        if libc::localtime_r(&time, tm.as_mut_ptr()).is_null() {
            return secs;
        }
        tm.assume_init().tm_gmtoff
    };
    #[allow(clippy::useless_conversion)]
    secs.saturating_add_signed(ahead.into())
}

#[cfg(windows)]
pub fn local(secs: u64) -> u64 {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTime};
    let (y, m, d, h, i, s) = civil(secs);
    let utc = SYSTEMTIME {
        wYear: y as u16,
        wMonth: m as u16,
        wDayOfWeek: 0,
        wDay: d as u16,
        wHour: h as u16,
        wMinute: i as u16,
        wSecond: s as u16,
        wMilliseconds: 0,
    };
    let mut here = utc;
    // SAFETY: both outlive the call, and null means this PC's time zone.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) } == 0 {
        return secs;
    }
    let day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay);
    let minutes = |t: &SYSTEMTIME| i64::from(t.wHour) * 60 + i64::from(t.wMinute);
    let days = day(&here).cmp(&day(&utc)) as i64;
    secs.saturating_add_signed((days * 24 * 60 + minutes(&here) - minutes(&utc)) * 60)
}

/// "5 Dec 2026, 14:03", in this PC's time zone.
pub fn date(secs: u64) -> String {
    wall_date(local(secs))
}

/// The same for a time that's already the wall clock's.
pub fn wall_date(secs: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, m, d, h, mi, _) = civil(secs);
    format!("{d} {} {y}, {h:02}:{mi:02}", MONTHS[(m - 1) as usize])
}

/// Frames as "1:02:03" or "2:03".
pub fn duration(frames: u32) -> String {
    let secs = frames / FPS;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Parses "ss", "m:ss" or "h:mm:ss" into frames at 60 fps.
pub fn parse_time(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    let secs: u32 = match parts.as_slice() {
        [s] => s.parse().ok()?,
        [m, s] => {
            let m: u32 = m.parse().ok()?;
            let s: u32 = s.parse().ok()?;
            if s >= 60 {
                return None;
            }
            m.checked_mul(60)?.checked_add(s)?
        }
        [h, m, s] => {
            let h: u32 = h.parse().ok()?;
            let m: u32 = m.parse().ok()?;
            let s: u32 = s.parse().ok()?;
            if m >= 60 || s >= 60 {
                return None;
            }
            h.checked_mul(3600)?
                .checked_add(m.checked_mul(60)?)?
                .checked_add(s)?
        }
        _ => return None,
    };
    secs.checked_mul(FPS)
}

/// File size as "184 KB" or "1.4 MB".
pub fn format_size(bytes: u64) -> String {
    if bytes >= 10 << 30 {
        format!("{} GB", bytes >> 30)
    } else if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}
