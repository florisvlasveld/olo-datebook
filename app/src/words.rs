//! Datebook's words in the person's language, the one Olo is set to, and
//! how it says dates, times and repeats. The words it shares with Olo's own
//! programs (Cancel, Quit, Copy) are in Olo's catalogs and the kit finds
//! them. Its own are in `words/CODE.txt` in this crate, in the format of
//! Olo's, because a program beside Olo can't add to Olo's catalogs.
//!
//! A word a person reads is handed over as [`w`], [`say!`] or [`count`]
//! with the English as a literal. The test below finds them so in the
//! code, and checks each is in every language.

use std::{collections::HashMap, fmt::Display, sync::OnceLock};

use datebook_core::{
    days::Happening,
    model::{Decline, Event, Kind, Work},
};
use jiff::{
    ToSpan as _, Zoned,
    civil::{Date, Time, Weekday},
    tz::TimeZone,
};
use olo_calendar::{
    ical::Line,
    rrule::{Freq, Rule, Until},
};
use olo_kit::{SharedString, clock, words as kit};

const CATALOGS: [(&str, &str); 12] = [
    ("de", include_str!("../words/de.txt")),
    ("es", include_str!("../words/es.txt")),
    ("fr", include_str!("../words/fr.txt")),
    ("hi", include_str!("../words/hi.txt")),
    ("it", include_str!("../words/it.txt")),
    ("ja", include_str!("../words/ja.txt")),
    ("ko", include_str!("../words/ko.txt")),
    ("nl", include_str!("../words/nl.txt")),
    ("pt-BR", include_str!("../words/pt-BR.txt")),
    ("ru", include_str!("../words/ru.txt")),
    ("zh-Hans", include_str!("../words/zh-Hans.txt")),
    ("zh-Hant", include_str!("../words/zh-Hant.txt")),
];

/// `english` in the language Olo is set to: from Datebook's catalog, else
/// from Olo's, else as it is.
pub fn w(english: &'static str) -> SharedString {
    if marks() {
        return SharedString::from(format!("⟦{english}⟧"));
    }
    let language = kit::current();
    if language.code != "en"
        && let Some([first, ..]) = own(language.code).and_then(|words| words.get(english)).map(Vec::as_slice)
    {
        // (Not a literal: the kit shows it as it is, and doesn't look it
        // up again in Olo's catalog.)
        return SharedString::new(*first);
    }
    kit::of(english)
}

/// The tag of the language the windows are in.
pub fn language() -> &'static str {
    kit::current().code
}

/// `DATEBOOK_WORDS=marks` puts marks around every word that comes from
/// here, in a debug build. What a window shows without them can't be
/// translated.
fn marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions) && *ON.get_or_init(|| std::env::var("DATEBOOK_WORDS").is_ok_and(|v| v == "marks"))
}

/// Why a place to work can't repeat in some way.
pub const BY_DATE: &str = "A working location for whole days repeats by weekday, not by date.";

/// A sentence with its parts put in: `say!("Overlaps {}", title)`.
#[macro_export]
macro_rules! say {
    ($pattern:literal $(, $part:expr)* $(,)?) => {
        $crate::words::fill($crate::words::w($pattern), &[$(&$part as &dyn std::fmt::Display),*])
    };
}

pub fn fill(pattern: SharedString, parts: &[&dyn Display]) -> String {
    kit::fill(&pattern, parts)
}

/// A sentence that counts something: `one` and `other` are the English,
/// with `{n}` where the figure goes. A catalog has it under `other`, with
/// a line for each of its language's forms. When `one` has no figure
/// (“Every week”), it has words of its own in each language: many know no
/// singular, and would say “every 1 week”.
pub fn count(n: usize, one: &'static str, other: &'static str) -> String {
    let language = kit::current();
    let figure = |s: &str| s.replace("{n}", &n.to_string());
    if marks() {
        return format!("⟦{}⟧", figure(if n == 1 { one } else { other }));
    }
    if n == 1 && !one.contains('1') {
        return w(one).into();
    }
    let Some(forms) = own(language.code).and_then(|words| words.get(other)) else { return figure(if n == 1 { one } else { other }) };
    let name = match language.counting.form(n as u64) {
        kit::Form::One => "one: ",
        kit::Form::Few => "few: ",
        kit::Form::Many => "many: ",
        kit::Form::Other => "other: ",
    };
    let form = forms.iter().find_map(|f| f.strip_prefix(name)).or_else(|| forms.last().map(|f| f.split_once(": ").map_or(*f, |f| f.1)));
    figure(form.unwrap_or(other))
}

type Catalog = HashMap<&'static str, Vec<&'static str>>;

/// The words in the language with this tag, read the first time a
/// language other than English is wanted.
fn own(code: &str) -> Option<&'static Catalog> {
    static READ: OnceLock<HashMap<&'static str, Catalog>> = OnceLock::new();
    READ.get_or_init(|| CATALOGS.iter().map(|(code, text)| (*code, read(text))).collect()).get(code)
}

/// A catalog: blocks apart by an empty line, the English and then the
/// translation (or a line for each form of a count). `#` begins a
/// comment.
fn read(text: &'static str) -> Catalog {
    let mut words = HashMap::new();
    let mut block: Vec<&'static str> = Vec::new();
    for line in text.lines().chain([""]) {
        if line.trim().is_empty() {
            if block.len() > 1 {
                words.insert(block[0], block[1..].to_vec());
            }
            block.clear();
        } else if !line.starts_with('#') {
            block.push(line);
        }
    }
    words
}

/// Days on from `d`; the same day at the end of the calendar.
pub fn plus(d: Date, days: i64) -> Date {
    d.checked_add(days.days()).unwrap_or(d)
}

/// Whole days from `today` to `d`.
pub fn away(d: Date, today: Date) -> i32 {
    d.since((jiff::Unit::Day, today)).map_or(i32::MAX, |s| s.get_days())
}

pub fn weekday_name(d: Weekday, short: bool) -> String {
    alike(clock::weekday_name(d.to_monday_zero_offset() as u8, short), clock::weekday_name(2, false))
}

/// Olo has some days of a language with a capital and others without:
/// "Maandag", "dinsdag". Wednesday says how the language writes them.
fn alike(name: &str, wednesday: &str) -> String {
    if wednesday.starts_with(char::is_lowercase) { name.to_lowercase() } else { name.to_owned() }
}

/// “Thu”.
pub fn weekday_short(d: Date) -> String {
    weekday_name(d.weekday(), true)
}

/// Over a column of days: “T”, or “Tu” in a language that writes its days
/// in two letters.
pub fn weekday_letter(d: Date) -> String {
    let short = weekday_short(d);
    let two = short.trim_end_matches('.');
    if two.chars().count() <= 2 {
        return two.to_owned();
    }
    // (A letter of Hindi has its vowel with it.)
    let sign = |c: &char| matches!(c, '\u{900}'..='\u{903}' | '\u{93a}'..='\u{94f}');
    let mut all = short.chars();
    all.next().into_iter().chain(all.take_while(sign)).collect()
}

pub fn weekday_long(d: Date) -> String {
    weekday_name(d.weekday(), false)
}

/// As the first word of a heading. (Many languages write a month small.)
pub fn capital(said: &str) -> String {
    let mut all = said.chars();
    all.next().map_or_else(String::new, |c| c.to_uppercase().chain(all).collect())
}

pub fn month(d: Date) -> String {
    clock::month_name(d.month() as u8, false).to_owned()
}

/// “January 2027”, over what shows.
pub fn month_year(d: Date) -> String {
    capital(&clock::month_year(d.year().into(), d.month() as u8, false))
}

fn written(d: Date, short: bool, year: bool) -> String {
    clock::written_date(d.year().into(), d.month() as u8, d.day() as u8, short, year)
}

/// “13 January 2027”.
pub fn date_year(d: Date) -> String {
    written(d, false, true)
}

/// “13 January”, with the year when it is another one.
pub fn date(d: Date, today: Date) -> String {
    written(d, false, d.year() != today.year())
}

/// “13 January”, whatever the year is.
pub fn day_month(d: Date) -> String {
    written(d, false, false)
}

/// “Wednesday 13 January”, inside a sentence.
fn date_within(d: Date, today: Date) -> String {
    let n = d.weekday().to_monday_zero_offset() as u8;
    clock::with_weekday(n, &date(d, today), false).replacen(clock::weekday_name(n, false), &weekday_long(d), 1)
}

/// “Wednesday 13 January”, on its own or as the first words of a line.
pub fn date_long(d: Date, today: Date) -> String {
    capital(&date_within(d, today))
}

/// The same within a sentence: “tomorrow”.
pub fn day_within(d: Date, today: Date) -> String {
    if !(-1..=1).contains(&away(d, today)) {
        return date_within(d, today);
    }
    let said = day(d, today);
    let mut rest = said.chars();
    rest.next().map(|c| c.to_lowercase().chain(rest).collect()).unwrap_or_default()
}

/// “Wed 13 Jan”, for a narrow place.
pub fn date_short(d: Date) -> String {
    clock::with_weekday(d.weekday().to_monday_zero_offset() as u8, &written(d, true, false), true)
}

/// Yesterday, Today, Tomorrow, or the date with its weekday.
pub fn day(d: Date, today: Date) -> String {
    match away(d, today) {
        -1 => w("Yesterday").into(),
        0 => w("Today").into(),
        1 => w("Tomorrow").into(),
        _ => date_long(d, today),
    }
}

/// A day over a list: “Today”, “Friday 15” within a week, then the whole
/// date.
pub fn day_heading(d: Date, today: Date) -> String {
    match away(d, today) {
        -1..=1 => day(d, today),
        2..=7 => capital(&format!("{} {}", weekday_long(d), d.day())),
        _ => date_long(d, today),
    }
}

pub fn time(t: Time) -> String {
    clock::time(t.hour() as u32, t.minute() as u32, None, clock::twenty_four_hour())
}

/// “8 AM” on a clock of twelve hours: the minutes say nothing.
pub fn hour(t: Time) -> String {
    let said = time(t);
    if clock::twenty_four_hour() { said } else { said.replacen(":00", "", 1) }
}

/// A moment that has passed: “14:05” today, else with its day.
pub fn moment(seconds: i64, now: &Zoned) -> String {
    let z = jiff::Timestamp::from_second(seconds).unwrap_or_default().to_zoned(now.time_zone().clone());
    if z.date() == now.date() { time(z.time()) } else { say!("{}, {}", day(z.date(), now.date()), time(z.time())) }
}

/// “45 minutes”, “2 hours”, “1 hour 30 minutes”.
pub fn long(minutes: i64) -> String {
    let h = |n: i64| count(n as usize, "1 hour", "{n} hours");
    let m = |n: i64| count(n as usize, "1 minute", "{n} minutes");
    match (minutes / 60, minutes % 60) {
        (0, x) => m(x),
        (x, 0) => h(x),
        (x, y) => format!("{} {}", h(x), m(y)),
    }
}

/// How soon a meeting is, beside its name: “in 8 min”, “now”, “since 2
/// min”.
pub fn soon(start: &Zoned, now: &Zoned) -> String {
    // (By the minute the clock shows, not by the seconds under it.)
    let m = start.timestamp().as_second().div_euclid(60) - now.timestamp().as_second().div_euclid(60);
    match m {
        1.. => say!("in {} min", m),
        0 => w("now").into(),
        m if m > -2 => w("now").into(),
        m => say!("since {} min", -m),
    }
}

/// How long before the event a reminder comes.
pub fn before(m: i64) -> String {
    match m {
        0 => w("At the start").into(),
        m if m % (7 * 24 * 60) == 0 => count((m / (7 * 24 * 60)) as usize, "1 week before", "{n} weeks before"),
        m if m % (24 * 60) == 0 => count((m / (24 * 60)) as usize, "1 day before", "{n} days before"),
        m if m % 60 == 0 => count((m / 60) as usize, "1 hour before", "{n} hours before"),
        m => count(m.max(0) as usize, "1 minute before", "{n} minutes before"),
    }
}

/// “Today, 14:00 to 15:00”, with the day it ends on when that is another.
pub fn when(h: &Happening, today: Date) -> String {
    let (first, last) = (h.first_day(), h.last_day());
    if h.all_day {
        if first == last {
            return say!("{}, all day", day(first, today));
        }
        // (Days have a pattern of their own: Dutch has "tot" for times, and
        // "t/m" for days that all count.)
        return say!("{0} to {1}", date_long(first, today), date_within(last, today));
    }
    let (a, b) = (time(h.start.time()), time(h.end.time()));
    if h.start == h.end {
        return say!("{}, {}", day(first, today), a);
    }
    if first == last || h.in_hours() && away(last, first) <= 1 {
        return say!("{}, {} to {}", day(first, today), a, b);
    }
    say!("{}, {} to {}, {}", date_long(first, today), a, date_within(h.end.date(), today), b)
}

/// “Wed 13 Jan, 14:00” in a list, and “Wed 13 Jan” for whole days.
pub fn when_short(h: &Happening, today: Date) -> String {
    let d = h.first_day();
    let day = clock::with_weekday(d.weekday().to_monday_zero_offset() as u8, &written(d, true, d.year() != today.year()), true);
    if h.all_day { day } else { say!("{}, {}", day, time(h.start.time())) }
}

/// What an event is at the same time as. None: nothing.
pub fn overlaps(all: &[crate::win::Item]) -> Option<String> {
    let first = all.first()?;
    Some(match all.len() - 1 {
        0 => say!("Overlaps {}, {}", title(&first.h.event), times(&first.h)),
        1 => say!("Overlaps {} and {}", title(&first.h.event), title(&all[1].h.event)),
        n => say!("Overlaps {} and {} more", title(&first.h.event), n),
    })
}

/// “14:00 to 15:00”, “all day”.
pub fn times(h: &Happening) -> String {
    if h.all_day {
        return w("all day").into();
    }
    say!("{} to {}", time(h.start.time()), time(h.end.time()))
}

/// The same hours where the event has its own clock, when that isn't the
/// person's: “8:00 to 9:00 in New York”.
pub fn elsewhere(h: &Happening) -> Option<String> {
    let olo_calendar::event::When::Zoned(z) = &h.event.start else { return None };
    let zone = z.time_zone();
    let start = h.start.with_time_zone(zone.clone());
    if h.all_day || start.offset() == h.start.offset() {
        return None;
    }
    let end = h.end.with_time_zone(zone.clone());
    Some(say!("{} to {} in {}", time(start.time()), time(end.time()), place_of(zone)?))
}

/// “New York” for America/New_York.
pub fn place_of(zone: &TimeZone) -> Option<String> {
    let name = zone.iana_name()?;
    Some(name.rsplit('/').next().unwrap_or(name).replace('_', " "))
}

/// What an event is, when it isn't just an event.
pub fn kind(k: Kind) -> Option<SharedString> {
    Some(match k {
        Kind::Focus => w("Focus time"),
        Kind::OutOfOffice => w("Out of office"),
        Kind::Place => w("Working location"),
        Kind::Task => w("Task"),
        Kind::Ordinary | Kind::Birthday => return None,
    })
}

/// What it does with invitations at that time.
pub fn declines(d: Decline) -> SharedString {
    match d {
        Decline::Nothing => w("Declines nothing"),
        Decline::New => w("Declines new invitations"),
        Decline::All => w("Declines new and earlier invitations"),
    }
}

/// What people who invite hear, until the person says something else.
pub fn declined_words(k: Kind) -> SharedString {
    if k == Kind::OutOfOffice { w("I’m out of the office at that time.") } else { w("I’ve kept this time free to work by myself.") }
}

pub fn work(at: &Work) -> String {
    match at {
        Work::Home => w("Home").into(),
        Work::Office(name) if name.is_empty() => w("Office").into(),
        Work::Office(name) | Work::Elsewhere(name) => name.clone(),
    }
}

pub fn title(e: &Event) -> String {
    if !e.title.is_empty() {
        return e.title.clone();
    }
    if let Some(at) = &e.work {
        return work(at);
    }
    if e.private || e.uid.is_empty() { w("Busy").into() } else { w("No title").into() }
}

/// With the comma of the language between them.
pub fn commas(names: &[String]) -> String {
    names.iter().cloned().reduce(|a, b| say!("{}, {}", a, b)).unwrap_or_default()
}

pub fn list(names: Vec<String>) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => say!("{} and {}", commas(rest), last),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// A series' rule in words: “Every 2 weeks on Wednesday”. None for a rule
/// that can't be read.
pub fn repeat(e: &Event, today: Date) -> Option<String> {
    let line = e.repeat.iter().filter_map(|l| Line::parse(l)).find(|l| l.name.eq_ignore_ascii_case("RRULE"));
    let Some(line) = line else { return (!e.repeat.is_empty()).then(|| w("Repeats").into()) };
    let Some(r) = Rule::parse(&line.value) else { return Some(w("Repeats").into()) };
    let start = e.start.local().date();
    let n = r.interval.max(1) as usize;
    let set = !r.by_set_pos.is_empty();
    let weekdays = r.by_day.len() == 5 && r.by_day.iter().all(|(n, d)| n.is_none() && d.to_monday_zero_offset() < 5);
    let mut said = match r.freq {
        Freq::Daily => count(n, "Every day", "Every {n} days"),
        Freq::Weekly if n == 1 && weekdays => w("Every weekday").into(),
        Freq::Weekly => {
            let mut days: Vec<Weekday> = r.by_day.iter().map(|d| d.1).collect();
            days.sort_by_key(|d| d.to_monday_zero_offset());
            if days.is_empty() {
                days.push(start.weekday());
            }
            let names = list(days.into_iter().map(|d| weekday_name(d, false)).collect());
            say!("{} on {}", count(n, "Every week", "Every {n} weeks"), names)
        }
        Freq::Monthly => {
            let every = count(n, "Every month", "Every {n} months");
            match (&r.by_day[..], &r.by_month_day[..]) {
                ([(Some(k), d)], []) if !set => say!("{} on the {} {}", every, nth(*k)?, weekday_name(*d, false)),
                ([], [-1]) => say!("{} on the last day", every),
                ([], [d]) if *d > 0 => say!("{} on day {}", every, d),
                ([], []) => say!("{} on day {}", every, start.day()),
                _ => say!("{}, on set days", every),
            }
        }
        Freq::Yearly if r.by_day.is_empty() && !set => say!("{} on {}", count(n, "Every year", "Every {n} years"), written(start, false, false)),
        Freq::Yearly => say!("{}, on set days", count(n, "Every year", "Every {n} years")),
    };
    if let Some(n) = r.count {
        said = say!("{}, {}", said, count(n as usize, "1 time", "{n} times"));
    } else if let Some(u) = &r.until {
        let last = match u {
            Until::Date(d) => *d,
            Until::Local(d) => d.date(),
            Until::Instant(t) => jiff::Timestamp::from_second(*t).unwrap_or_default().to_zoned(TimeZone::system()).date(),
        };
        said = say!("{}, until {}", said, date(last, today));
    }
    Some(said)
}

fn nth(n: i8) -> Option<SharedString> {
    Some(match n {
        1 => w("first"),
        2 => w("second"),
        3 => w("third"),
        4 => w("fourth"),
        5 => w("fifth"),
        -1 => w("last"),
        _ => return None,
    })
}

/// The day someone typed: “14 jan”, “2027-03-01”, “tomorrow”, “15”. The
/// order of figures is that of the person's clock.
pub fn read_day(text: &str, today: Date) -> Option<Date> {
    let text = text.trim().to_lowercase();
    if let Ok(d) = text.parse::<Date>() {
        return Some(d);
    }
    for (word, days) in [("today", 0), ("tomorrow", 1), ("yesterday", -1)] {
        if text == word || text == w_of(word).to_lowercase() {
            return Some(plus(today, days));
        }
    }
    let named = |t: &str, name: &str| t.chars().count() >= 3 && name.to_lowercase().starts_with(t.trim_end_matches('.'));
    if let Some(d) = (0..7).map(|n| plus(today, n)).find(|d| named(&text, &weekday_long(*d)) || named(&text, &format!("{:?}", d.weekday()))) {
        return Some(d);
    }
    const ENGLISH: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    let month_of = |t: &str| (1..=12u8).find(|m| named(t, ENGLISH[*m as usize - 1]) || named(t, clock::month_name(*m, false)));
    let mut named_month = None;
    let mut figures: Vec<i16> = Vec::new();
    for part in text.split(|c: char| c.is_whitespace() || matches!(c, '/' | '-' | '.' | ',')).filter(|p| !p.is_empty()) {
        match part.parse::<i16>() {
            Ok(n) => figures.push(n),
            Err(_) => named_month = Some(month_of(part)?),
        }
    }
    let (d, m, y) = match (named_month, &figures[..]) {
        (Some(m), []) => (1, Some(m as i16), None),
        (Some(m), [d]) => (*d, Some(m as i16), None),
        (Some(m), [d, y]) => (*d, Some(m as i16), Some(*y)),
        (None, [d]) => (*d, None, None),
        (None, [a, b]) if clock::date_order() == clock::DateOrder::DayMonthYear => (*a, Some(*b), None),
        (None, [a, b]) => (*b, Some(*a), None),
        (None, [y, m, d]) if *y > 31 => (*d, Some(*m), Some(*y)),
        (None, [a, b, y]) if clock::date_order() == clock::DateOrder::DayMonthYear => (*a, Some(*b), Some(*y)),
        (None, [a, b, y]) => (*b, Some(*a), Some(*y)),
        _ => return None,
    };
    let year = y.map(|y| if y < 100 { 2000 + y } else { y });
    Date::new(year.unwrap_or(today.year()), i8::try_from(m.unwrap_or(today.month().into())).ok()?, i8::try_from(d).ok()?).ok()
}

fn w_of(word: &str) -> SharedString {
    match word {
        "today" => w("Today"),
        "tomorrow" => w("Tomorrow"),
        _ => w("Yesterday"),
    }
}

#[cfg(test)]
mod tests {
    use datebook_core::model::CalId;
    use jiff::civil::date;
    use serde_json::json;

    use super::*;

    fn rule(start: &str, rule: &str) -> String {
        let cal = CalId::new("sam@example.com", "sam@example.com");
        let e = Event::read(&cal, &json!({ "id": "a", "start": { "date": start }, "end": { "date": start }, "recurrence": [rule] }), None).unwrap();
        repeat(&e, date(2027, 1, 13)).unwrap()
    }

    #[test]
    fn repeats_in_words() {
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=WE"), "Every 2 weeks on Wednesday");
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"), "Every weekday");
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=WEEKLY;BYDAY=TH,MO,TU;COUNT=4"), "Every week on Monday, Tuesday and Thursday, 4 times");
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=MONTHLY;BYDAY=2WE"), "Every month on the second Wednesday");
        // (13 June or June 13: as the computer has it.)
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=MONTHLY;UNTIL=20270613"), format!("Every month on day 13, until {}", day_month(date(2027, 6, 13))));
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=YEARLY"), format!("Every year on {}", day_month(date(2027, 1, 13))));
        assert_eq!(rule("2027-01-13", "RRULE:FREQ=WHENEVER"), "Repeats");
    }

    #[test]
    fn days_as_people_type_them() {
        let today = date(2027, 1, 13);
        for (typed, d) in [
            ("2027-03-01", date(2027, 3, 1)),
            ("14 jan", date(2027, 1, 14)),
            ("march 3", date(2027, 3, 3)),
            ("3 march 2028", date(2028, 3, 3)),
            ("tomorrow", date(2027, 1, 14)),
            ("fri", date(2027, 1, 15)),
            ("21", date(2027, 1, 21)),
            ("may", date(2027, 5, 1)),
        ] {
            assert_eq!(read_day(typed, today), Some(d), "{typed}");
        }
        for no in ["", "soon", "31 feb", "fr", "1 2 3 4"] {
            assert_eq!(read_day(no, today), None, "{no}");
        }
    }

    /// The string that begins at `at`, and where it ends.
    fn literal(text: &str, at: usize) -> Option<(String, usize)> {
        let rest = text.get(at..)?.strip_prefix('"')?;
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((out, at + i + 2)),
                '\\' => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        None
    }

    /// The strings handed to `call`, after `before` other arguments.
    fn handed(text: &str, call: &str, before: usize) -> Vec<(String, usize)> {
        let mut found = Vec::new();
        for (i, _) in text.match_indices(call) {
            if text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let mut at = i + call.len();
            for _ in 0..before {
                at += text[at..].find(',').map_or(0, |n| n + 1);
            }
            at += text[at..].len() - text[at..].trim_start().len();
            found.extend(literal(text, at));
        }
        found
    }

    /// What begins with a capital and isn't for a person: roles in the
    /// window's tree, names on the bus, and names that are the same in every
    /// language.
    const NO_WORDS: [&str; 26] = [
        "ListItem", "Dialog", "Heading", "Button", "PopUpButton", "Label", "Cell", "CheckBox", "Tab", "Sidebar", "Datebook", "Tickbox", "Google Meet", "Etc/", "SystemV/", "Brazil/", "Canada/", "Chile/", "Mexico/",
        "About Datebook", "Keyboard Shortcuts…", "Tickbox's copy: {why}", "Activated", "NameOwnerChanged", "Register", "Response",
    ];

    /// Words that Olo's catalogs have in another meaning. Its "Home" is the
    /// folder, and its "on" isn't for days.
    const OUR_MEANING: [&str; 12] = ["Home", "{} on {}", "{}, {}", "{} taken", "busy", "you", "Busy", "Private", "Join", "Length", "At the start", "At the Start"];

    /// Every word a person reads, plain and counted, as the code has it.
    fn said() -> (Vec<String>, Vec<String>) {
        let (mut plain, mut counted, mut ones, mut loose) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
            let path = f.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            // (Only the tests at a file's end. A function for the tests alone
            // can stand anywhere, with a window's words below it.)
            let text = text.split("#[cfg(test)]\nmod ").next().unwrap();
            let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(|l| [l, "\n"]).collect();
            for (call, before) in [("w(", 0), ("say!(", 0), ("add(", 0)] {
                plain.extend(handed(&code, call, before).into_iter().map(|(s, _)| s));
            }
            // (The figure may be a sum with commas in it. What is wanted is
            // the second string after it. Olo's `style::count` draws one.)
            for (i, _) in code.match_indices("count(").filter(|(i, _)| code[..*i].ends_with([' ', '(', '\n', ':', '|', '!', '&']) && !["fn ", "style::"].iter().any(|s| code[..*i].ends_with(s))) {
                let next = |from: usize| code[from..].find('"').and_then(|n| literal(&code, from + n));
                let one = next(i);
                ones.extend(one.clone().map(|o| o.0));
                counted.extend(one.and_then(|(_, end)| next(end)).map(|(s, _)| s));
            }
            // (A word in a list is handed over by its name. Everything that
            // looks like one has to be known, or to be no word at all.)
            let quiet = ["cli.rs", "keys.rs"].iter().any(|n| path.ends_with(n));
            for (i, _) in code.match_indices('"').filter(|_| !quiet) {
                let Some((s, _)) = literal(&code, i) else { continue };
                let mut c = s.chars();
                if c.next().is_some_and(|c| c.is_ascii_uppercase()) && (c.next().is_some_and(|c| c.is_ascii_lowercase()) || s.starts_with("A ") || s.starts_with("I ")) && !s.contains("{}\n") && !s.contains('"') {
                    loose.push(s);
                }
            }
        }
        // (`count` says these as they are when it is about one.)
        plain.extend(ones.iter().filter(|o| !o.contains('1')).cloned());
        plain.extend(loose.into_iter().filter(|s| !NO_WORDS.contains(&s.as_str()) && !ones.contains(s) && !counted.contains(s)));
        plain.sort();
        plain.dedup();
        counted.sort();
        counted.dedup();
        (plain, counted)
    }

    /// "Maandag" beside "dinsdag", in one row or one sentence.
    #[test]
    fn the_days_of_a_language_begin_alike() {
        assert_eq!(alike("Maandag", "woensdag"), "maandag");
        assert_eq!(alike("dinsdag", "woensdag"), "dinsdag");
        assert_eq!(alike("Montag", "Mittwoch"), "Montag");
        assert_eq!(alike("月曜日", "水曜日"), "月曜日");
    }

    /// The examples in empty fields: each can be typed as it stands there.
    #[test]
    fn an_example_can_be_typed() {
        use datebook_core::{
            typed,
            when::{At, Context},
        };
        let now: jiff::Zoned = "2027-01-13T13:52:00+01:00[Europe/Amsterdam]".parse().unwrap();
        for (code, text) in CATALOGS.iter().copied().chain([("en", "")]) {
            let own = read(text);
            let said = |english: &'static str| own.get(english).map_or(english, |f| f[0]);
            let context = Context::new(now.clone(), code, 1, false);
            let line = |english| typed::read(said(english), &context, &[], &[], &[]);
            let alone = |english| typed::read(said(english), &Context { only: true, ..context.clone() }, &[], &[], &[]);
            let lunch = line("Lunch with Mona thu 12:30 at De Kas");
            assert!(matches!(lunch.at, Some(At::Local(l)) if (l.day(), l.hour(), l.minute()) == (14, 12, 30)) && lunch.place == "De Kas", "{code}: {lunch:?}");
            let focus = line("Focus time fri 10-12");
            assert!(matches!(focus.at, Some(At::Local(l)) if (l.day(), l.hour()) == (15, 10)) && focus.minutes == Some(120), "{code}: {focus:?}");
            let away = line("Out of office mon to wed");
            assert!(matches!((away.at, away.until), (Some(At::Day(a)), Some(At::Day(b))) if (a.day(), b.day()) == (18, 20)), "{code}: {away:?}");
            let place = line("home tomorrow, or office every monday");
            assert!(place.at.is_some() || place.repeat.is_some(), "{code}: {place:?}");
            let when = alone("fri 9-10:30 or for 2 hours");
            assert!(matches!(when.at, Some(At::Local(l)) if (l.day(), l.hour()) == (15, 9)) && when.minutes == Some(120), "{code}: {when:?}");
            let repeat = alone("every 2 weeks until june");
            assert!(repeat.repeat.as_ref().is_some_and(|r| r.end.is_some()), "{code}: {repeat:?}");
        }
    }

    /// A word that is English in another language's window.
    #[test]
    fn every_word_is_in_every_language() {
        let (plain, counted) = said();
        assert!(plain.len() > 300 && counted.len() >= 30, "{} and {}: the search found too few", plain.len(), counted.len());
        let mut missing = Vec::new();
        for (code, text) in CATALOGS {
            let own = read(text);
            let olo = std::fs::read_to_string(format!("{}/../../data/words/{code}.txt", env!("CARGO_MANIFEST_DIR"))).expect("Olo's catalog");
            let olo = read(olo.leak());
            missing.extend(plain.iter().filter(|p| !own.contains_key(p.as_str()) && (OUR_MEANING.contains(&p.as_str()) || !olo.contains_key(p.as_str()))).map(|p| format!("{code}: {p}")));
            // (`count` looks in our own only.)
            missing.extend(counted.iter().filter(|p| !own.contains_key(p.as_str())).map(|p| format!("{code}, counted: {p}")));
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    /// The app's name is Datebook in every language (asked on 2026-12-29).
    /// Olo looks its name up as well, for the menu, so it can't have a word
    /// for it either.
    #[test]
    fn the_name_of_the_app_is_never_translated() {
        let mut other = Vec::new();
        for (code, text) in CATALOGS {
            let own = read(text);
            assert!(own.keys().filter(|e| e.contains("Datebook")).count() > 20, "{code}: the search found too few");
            for (english, forms) in own {
                let names = english.matches("Datebook").count();
                other.extend(forms.iter().filter(|f| f.matches("Datebook").count() < names.min(1)).map(|f| format!("{code}: {f}")));
            }
            let olo = std::fs::read_to_string(format!("{}/../../data/words/{code}.txt", env!("CARGO_MANIFEST_DIR"))).expect("Olo's catalog");
            other.extend(read(olo.leak()).get("Datebook").map(|f| format!("{code}, Olo's: {f:?}")));
        }
        assert!(other.is_empty(), "{}", other.join("\n"));
    }

    /// A sentence that loses the name in it, or has one form of a count
    /// too few.
    #[test]
    fn a_translation_keeps_its_parts() {
        for (code, text) in CATALOGS {
            for (english, forms) in read(text) {
                let counted = english.contains("{n}");
                for f in &forms {
                    let named = ["one: ", "few: ", "many: ", "other: "].iter().any(|n| f.starts_with(n));
                    assert_eq!(counted, named, "{code}: {english}");
                    // (A language with another order names the parts: {1} before {0}.)
                    let parts = english.matches("{}").count();
                    let named = (0..parts).filter(|n| f.contains(&format!("{{{n}}}"))).count();
                    assert!(if named > 0 { named == parts && !f.contains("{}") } else { f.matches("{}").count() == parts }, "{code}: {f}");
                    assert!(!f.contains(['"', '\u{2014}', '\u{2013}']), "{code}: {f}");
                }
                let want = match code {
                    "ja" | "ko" | "zh-Hans" | "zh-Hant" => 1,
                    "ru" => 3,
                    _ => 2,
                };
                assert_eq!(forms.len(), if counted { want } else { 1 }, "{code}: {english}");
            }
        }
    }
}
