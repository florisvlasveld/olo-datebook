//! A time zone's rules as iCalendar has them. The standard wants them beside
//! each zone that an event names, for a program that doesn't know the name.

use jiff::{
    ToSpan as _,
    civil::{DateTime, Time, Weekday, date},
    tz::{Offset, TimeZone},
};
use olo_calendar::{
    event::zone,
    rrule::{Freq, Rule, civil_text},
};

/// A clock that goes forward or back.
#[derive(Clone)]
struct Step {
    /// On the clock from before it.
    at: DateTime,
    from: Offset,
    to: Offset,
    name: String,
    summer: bool,
}

/// This many years show whether a zone does the same each year: the days of
/// the week come round in 28.
const LOOK: i16 = 40;
/// A zone that doesn't settle has this many years written out.
const APART: i16 = 25;

fn seconds(o: Offset) -> String {
    let (n, sign) = (o.seconds().unsigned_abs(), if o.seconds() < 0 { '-' } else { '+' });
    let rest = if n.is_multiple_of(60) { String::new() } else { format!("{:02}", n % 60) };
    format!("{sign}{:02}{:02}{rest}", n / 3600, n / 60 % 60)
}

fn part(s: &Step, rule: Option<String>) -> String {
    let kind = if s.summer { "DAYLIGHT" } else { "STANDARD" };
    let rule = rule.map(|r| format!("RRULE:{r}\r\n")).unwrap_or_default();
    format!("BEGIN:{kind}\r\nDTSTART:{}\r\n{rule}TZOFFSETFROM:{}\r\nTZOFFSETTO:{}\r\nTZNAME:{}\r\nEND:{kind}\r\n", civil_text(s.at, false), seconds(s.from), seconds(s.to), s.name)
}

/// The steps of so many years from the first of January on.
fn steps(z: &TimeZone, year: i16, years: i16) -> Vec<Step> {
    let start = |y: i16| date(y, 1, 1).to_zoned(TimeZone::UTC).map(|t| t.timestamp()).unwrap_or_default();
    let end = start(year.saturating_add(years).min(9998));
    let mut all = Vec::new();
    for t in z.following(start(year)).take_while(|t| t.timestamp() < end) {
        let from = z.to_offset(t.timestamp().saturating_sub(1.second()).unwrap_or_default());
        if from != t.offset() {
            all.push(Step { at: from.to_datetime(t.timestamp()), from, to: t.offset(), name: t.abbreviation().to_owned(), summer: t.dst().is_dst() });
        }
    }
    all
}

/// The rule that all of these go by, one in each year. None: they don't.
fn rule(all: &[&Step]) -> Option<Rule> {
    let first = all.first()?;
    let like = |s: &Step| (s.at.month(), s.at.weekday(), s.at.time(), s.from, s.to, s.name.clone(), s.summer);
    if all.iter().any(|s| like(s) != like(first)) {
        return None;
    }
    let days: Vec<i8> = all.iter().map(|s| s.at.day()).collect();
    let (low, high) = (*days.iter().min()?, *days.iter().max()?);
    let yearly = Rule { by_month: vec![first.at.month()], ..Rule::every(Freq::Yearly) };
    let on = |n: Option<i8>, w: Weekday| vec![(n, w)];
    let w = first.at.weekday();
    match () {
        () if all.iter().all(|s| s.at.day() > s.at.date().days_in_month() - 7) => Some(Rule { by_day: on(Some(-1), w), ..yearly }),
        () if (low - 1) / 7 == (high - 1) / 7 => Some(Rule { by_day: on(Some((low - 1) / 7 + 1), w), ..yearly }),
        // (Such as the first Sunday after the first.)
        () if high - low < 7 => Some(Rule { by_day: on(None, w), by_month_day: (low..low + 7).collect(), ..yearly }),
        () => None,
    }
}

/// The rules from a year on, if the zone does the same each year since then.
fn settled(all: &[Step], year: i16) -> Option<Vec<(Step, String)>> {
    let of = |y: i16| all.iter().filter(move |s| s.at.year() == y).collect::<Vec<_>>();
    let years: Vec<Vec<&Step>> = (year..year + LOOK).map(of).collect();
    let n = years.first()?.len();
    if n == 0 || years.iter().any(|y| y.len() != n) {
        return None;
    }
    (0..n).map(|i| Some((years[0][i].clone(), rule(&years.iter().map(|y| y[i]).collect::<Vec<_>>())?.write()))).collect()
}

/// The `VTIMEZONE` for a zone by its name, right for every time from this
/// year on. None: it has no such name, or it is UTC, which needs none.
pub(crate) fn rules(name: &str, year: i16) -> Option<String> {
    let z = zone(name).filter(|z| *z != TimeZone::UTC)?;
    let year = year.clamp(1900, 9000) - 1;
    let since = date(year, 1, 1).to_zoned(TimeZone::UTC).ok()?.timestamp();
    // (The one that counts when the year begins.)
    let now = z.to_offset_info(since);
    let before = z.preceding(since).next().map(|t| z.to_offset(t.timestamp().saturating_sub(1.second()).unwrap_or_default())).unwrap_or(now.offset());
    let mut text = part(&Step { at: date(year, 1, 1).to_datetime(Time::midnight()), from: before, to: now.offset(), name: now.abbreviation().to_owned(), summer: now.dst().is_dst() }, None);
    let all = steps(&z, year, APART + LOOK);
    let (from, regular) = (year..year + APART).find_map(|y| Some((y, settled(&all, y)?))).unwrap_or((year + APART, Vec::new()));
    text.extend(all.iter().filter(|s| s.at.year() < from).map(|s| part(s, None)));
    text.extend(regular.into_iter().map(|(s, r)| part(&s, Some(r))));
    Some(format!("BEGIN:VTIMEZONE\r\nTZID:{name}\r\n{text}END:VTIMEZONE\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::offset;
    use olo_calendar::ical;

    #[test]
    fn a_zone_with_summers() {
        let text = rules("Europe/Amsterdam", 2027).unwrap();
        for has in ["TZID:Europe/Amsterdam\r\n", "BEGIN:DAYLIGHT\r\nDTSTART:20260329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nTZNAME:CEST\r\n", "DTSTART:20261025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\n"] {
            assert!(text.contains(has), "{has} in {text}");
        }
        assert!(rules("UTC", 2027).is_none() && rules("Our time", 2027).is_none());
    }

    /// Whoever reads the rules has the same time as whoever knows the name.
    #[test]
    fn every_zone_reads_back_the_same() {
        let names: Vec<String> = jiff::tz::db().available().map(|n| n.as_str().to_owned()).filter(|n| n.contains('/') && !n.starts_with("Etc/") && !n.starts_with("right/") && !n.starts_with("posix/")).collect();
        assert!(names.len() > 300, "{} zones", names.len());
        for (n, name) in names.iter().enumerate() {
            let z = TimeZone::get(name).unwrap();
            // (An event of long ago too, for some of them.)
            let year = if n % 5 == 0 { 1996 } else { 2027 };
            let text = rules(name, year).unwrap();
            assert!(text.len() < 12_000, "{name}: {} bytes", text.len());
            let read = ical::parse(&text).remove(0);
            for i in 0..80 {
                let at = date(year, 1, 5).at(12, 0, 0, 0).saturating_add((i * 83).days());
                let Ok(there) = at.to_zoned(z.clone()) else { continue };
                assert_eq!(offset(&read, at), Some(there.offset().seconds()), "{name} on {at}\n{text}");
            }
        }
    }
}
