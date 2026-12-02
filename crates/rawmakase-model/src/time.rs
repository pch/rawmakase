//! Calendar dates from Unix time, without a date library.

/// `[year, month, day, hour, minute, second]` in UTC of `seconds` since 1970.
pub fn utc(seconds: i64) -> [i64; 6] {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    [year, month, day, rest / 3600, rest % 3600 / 60, rest % 60]
}

/// Days since 1970-01-01 of a civil date: the inverse of [`utc`]'s date.
pub fn days(year: i64, month: i64, day: i64) -> i64 {
    // Days-from-civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Seconds since 1970 of a local time as capture times keep it,
/// "YYYY-MM-DDTHH:MM:SS" (a space or `T` between, `-` or `:` in the date,
/// anything after the seconds left out), taken as UTC; `None` when it isn't
/// one.
pub fn local_seconds(text: &str) -> Option<i64> {
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let shape = text.bytes().take(19).enumerate().all(|(i, b)| match i {
        4 | 7 => matches!(b, b'-' | b':'),
        10 => matches!(b, b'T' | b' '),
        13 | 16 => b == b':',
        _ => true,
    });
    // A day the month hasn't (February 30th) comes back as another date.
    let real = (1..=12).contains(&month) && utc(days(year, month, day) * 86_400)[2] == day;
    if !shape || !real || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(days(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// [`local_seconds`] back to "YYYY-MM-DDTHH:MM:SS".
pub fn local_text(seconds: i64) -> String {
    let [y, mo, d, h, mi, s] = utc(seconds);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Seconds since 1970 now.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Now in UTC as XMP writes it, e.g. "2026-09-27T06:12:22Z".
pub fn now_xmp() -> String {
    let [y, mo, d, h, mi, s] = utc(now());
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `seconds` since 1970 in UTC as catalogs store times, e.g.
/// "2026-09-27 06:12:22" (SQL's `CURRENT_TIMESTAMP` form).
pub fn utc_text(seconds: i64) -> String {
    let [y, mo, d, h, mi, s] = utc(seconds);
    // Years before 1 as SQL writes them: "-0001".
    let sign = if y < 0 { "-" } else { "" };
    let y = y.abs();
    format!("{sign}{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// Now in UTC as catalogs store times (see [`utc_text`]).
pub fn now_text() -> String {
    utc_text(now())
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts_unix_seconds_to_utc() {
        assert_eq!(super::utc(1_469_686_444), [2016, 7, 28, 6, 14, 4]);
        assert_eq!(super::utc(0), [1970, 1, 1, 0, 0, 0]);
        let now = super::now_xmp();
        assert!(now.len() == 20 && now.ends_with('Z'));
        assert_eq!(super::utc_text(1_469_686_444), "2016-07-28 06:14:04");
        assert_eq!(super::now_text().len(), 19);
    }
    #[test]
    fn local_times_round_trip_across_midnight_and_leap_days() {
        let t = super::local_seconds("2026-12-31T23:59:30").unwrap();
        assert_eq!(super::local_text(t + 60), "2027-01-01T00:00:30");
        let t = super::local_seconds("2024-03-01 00:00:10.120").unwrap();
        assert_eq!(super::local_text(t - 20), "2024-02-29T23:59:50");
        assert_eq!(super::local_seconds("2024:03:01 00:00:10"), Some(t));
        assert_eq!(super::local_seconds("2023-02-29T12:00:00"), None);
        assert!(super::local_seconds("2024-02-29T12:00:00").is_some());
        for bad in [
            "",
            "2024-13-01T00:00:00",
            "2024-03-01T24:00:00",
            "2024-03-01",
            "2024/03/01T00:00:00",
        ] {
            assert_eq!(super::local_seconds(bad), None, "{bad}");
        }
    }
    #[test]
    fn days_invert_utc_dates() {
        for seconds in [0, 951_782_400, 1_469_686_444, -86_400 * 400] {
            let [y, m, d, ..] = super::utc(seconds);
            assert_eq!(super::days(y, m, d), seconds.div_euclid(86_400));
        }
    }
}
