//! Modification times of extracted archive entries.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The minimum safe timestamp (1980-01-01T00:00:00 UTC) for filesystems like
/// exFAT that do not support timestamps before 1980.
const SAFE_MTIME_FLOOR: Duration = Duration::from_secs(315_532_800);

/// The key of the PAX extended header record that holds the modification time.
pub(crate) const PAX_MTIME_KEY: &[u8] = b"mtime";

/// The modification time to give an extracted entry, clamped to
/// [`SAFE_MTIME_FLOOR`].
///
/// The `mtime` field of a tar header only holds whole seconds. Writers like
/// Python's `tarfile`, which packed most existing conda packages, store the
/// exact time in a PAX `mtime` record and the time rounded to the nearest
/// second in the header. Python validates the bytecode a package ships
/// against the mtime of its source truncated to whole seconds, so a rounded
/// mtime makes the bytecode of about half the files stale. The PAX record is
/// therefore preferred.
///
/// A time the platform cannot represent falls back to the next candidate, so
/// a crafted archive cannot make the extraction panic.
pub(crate) fn entry_mtime(pax_mtime: Option<&[u8]>, header_mtime: Option<u64>) -> SystemTime {
    let pax_mtime = pax_mtime.and_then(parse_pax_time);
    let header_mtime = header_mtime.map(Duration::from_secs);
    pax_mtime
        .into_iter()
        .chain(header_mtime)
        .find_map(|mtime| UNIX_EPOCH.checked_add(mtime.max(SAFE_MTIME_FLOOR)))
        .unwrap_or(UNIX_EPOCH + SAFE_MTIME_FLOOR)
}

/// Parses a PAX time value, decimal seconds since the epoch with an optional
/// fraction. Times before the epoch are not supported and return `None`.
fn parse_pax_time(value: &[u8]) -> Option<Duration> {
    let value = std::str::from_utf8(value).ok()?;
    let (seconds, fraction) = value.split_once('.').unwrap_or((value, ""));
    if seconds.is_empty()
        || !seconds.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let seconds: u64 = seconds.parse().ok()?;
    // Nanosecond precision, further digits are dropped.
    let digits = &fraction.as_bytes()[..fraction.len().min(9)];
    let nanos = digits
        .iter()
        .fold(0u32, |nanos, digit| nanos * 10 + u32::from(digit - b'0'))
        * 10u32.pow(9 - digits.len() as u32);
    Some(Duration::new(seconds, nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pax_mtime_is_preferred_over_the_rounded_header_mtime() {
        // As written by Python's `tarfile` for a file modified at
        // 1793014615.9328287: the header holds the rounded time.
        let mtime = entry_mtime(Some(b"1793014615.9328287"), Some(1_793_014_616));
        assert_eq!(
            mtime,
            UNIX_EPOCH + Duration::new(1_793_014_615, 932_828_700)
        );
    }

    #[test]
    fn header_mtime_is_used_without_a_valid_pax_mtime() {
        let expected = UNIX_EPOCH + Duration::from_secs(1_793_014_616);
        assert_eq!(entry_mtime(None, Some(1_793_014_616)), expected);
        for invalid in [&b""[..], b".5", b"-1.5", b"+1", b"1e9", b"12.3x", b"\xff"] {
            assert_eq!(entry_mtime(Some(invalid), Some(1_793_014_616)), expected);
        }
    }

    #[test]
    fn pax_time_values() {
        assert_eq!(parse_pax_time(b"12"), Some(Duration::from_secs(12)));
        assert_eq!(parse_pax_time(b"12."), Some(Duration::from_secs(12)));
        assert_eq!(
            parse_pax_time(b"12.5"),
            Some(Duration::new(12, 500_000_000))
        );
        assert_eq!(
            parse_pax_time(b"12.1234567899"),
            Some(Duration::new(12, 123_456_789))
        );
    }

    #[test]
    fn unrepresentable_mtimes_do_not_panic() {
        let header = UNIX_EPOCH + Duration::from_secs(1_793_014_616);
        let max = u64::MAX.to_string();
        assert_eq!(
            entry_mtime(Some(max.as_bytes()), Some(1_793_014_616)),
            header
        );
        assert_eq!(
            entry_mtime(Some(max.as_bytes()), Some(u64::MAX)),
            UNIX_EPOCH + SAFE_MTIME_FLOOR
        );
        assert_eq!(
            entry_mtime(None, Some(u64::MAX)),
            UNIX_EPOCH + SAFE_MTIME_FLOOR
        );
    }

    #[test]
    fn mtime_is_clamped_to_the_safe_floor() {
        assert_eq!(entry_mtime(None, Some(0)), UNIX_EPOCH + SAFE_MTIME_FLOOR);
        assert_eq!(
            entry_mtime(Some(b"0.5"), None),
            UNIX_EPOCH + SAFE_MTIME_FLOOR
        );
        assert_eq!(entry_mtime(None, None), UNIX_EPOCH + SAFE_MTIME_FLOOR);
    }
}
