//! Times on the page are shown in the Mac's local time zone.
//! One test per binary: it sets TZ, which is process-wide.

use diskmap_core::render::{fmt_time, fmt_time_at};

#[test]
fn times_are_local_with_zone_and_dst() {
    // Pure formatting, known answers (checked with Python's time.strftime).
    assert_eq!(fmt_time_at(0, 0, "UTC"), "1970-01-01 00:00 UTC");
    assert_eq!(fmt_time_at(1797789240, -28800, "PST"), "2026-12-20 09:54 PST");
    assert_eq!(fmt_time_at(0, -28800, "PST"), "1969-12-31 16:00 PST");
    assert_eq!(fmt_time_at(1782000000, 19800, "IST"), "2026-06-21 05:30 IST");

    // Through the system zone database, including daylight saving for the
    // date shown (June is PDT, December is PST).
    let cases = [
        ("America/Los_Angeles", 1797789240, "2026-12-20 09:54 PST"),
        ("America/Los_Angeles", 1782000000, "2026-06-20 17:00 PDT"),
        ("Asia/Kolkata", 1797789240, "2026-12-20 23:24 IST"),
        ("UTC", 1797789240, "2026-12-20 17:54 UTC"),
    ];
    for (tz, t, want) in cases {
        std::env::set_var("TZ", tz);
        assert_eq!(fmt_time(t), want, "TZ={tz}");
    }
    std::env::remove_var("TZ");
}
