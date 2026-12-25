//! What time it is. `DATEBOOK_NOW` sets another start for a test or a
//! picture, and the clock goes on from there.

use std::{sync::OnceLock, time::Instant};

use jiff::{Timestamp, Zoned, tz::TimeZone};

/// Now, in this computer's zone (or the one `DATEBOOK_NOW` names).
pub fn now() -> Zoned {
    static FROM: OnceLock<Option<(Zoned, Instant)>> = OnceLock::new();
    let set = FROM.get_or_init(|| Some((std::env::var("DATEBOOK_NOW").ok()?.parse().ok()?, Instant::now())));
    match set {
        Some((z, at)) => z.saturating_add(jiff::Span::new().seconds(at.elapsed().as_secs() as i64)),
        None => Timestamp::now().to_zoned(TimeZone::system()),
    }
}

/// The same in seconds since 1970.
pub fn seconds() -> i64 {
    now().timestamp().as_second()
}
