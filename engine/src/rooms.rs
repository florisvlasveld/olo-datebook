//! Meeting rooms at Google. A room is a guest with an address of its own,
//! which answers by itself. Which rooms there are is worked out from the
//! events that are here: nothing else is asked or kept for it.

use std::collections::HashMap;

use jiff::{ToSpan as _, Zoned, tz::TimeZone};
use olo_calendar::rrule::{Rule, Until};

use crate::{
    Book,
    account::{self, login},
    days::Happening,
    find::fold,
    model::{Access, CalId, Event, Guest, Reply, Status},
    net::Fault,
    people::{self, Span, together},
    server::Server,
};

/// What the address of every room at Google ends in.
const ROOMS: &str = "@resource.calendar.google.com";

/// So many of the first times of a series are looked at, and none further
/// away than this.
const TIMES: usize = 8;
const FAR: i64 = 180;

/// How many rooms go in one question to Google, and how long a time.
const AT_ONCE: usize = 50;
const WINDOW: i64 = 60 * 24 * 3600;

pub fn is_room(address: &str) -> bool {
    address.len() > ROOMS.len() && address.to_ascii_lowercase().ends_with(ROOMS)
}

/// A room of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub address: String,
    /// As Google writes it: “HAR-1-Quay Room (8) [Screen]”. Empty when only
    /// its address is known.
    pub name: String,
    /// In how many of the person's events.
    pub times: usize,
}

impl Room {
    /// Its name without what it has, or its address.
    pub fn called(&self) -> &str {
        if self.name.is_empty() { &self.address } else { parts(&self.name).0 }
    }
}

/// A name, how many people fit, and what else the room has. Google makes a
/// name of a building, a floor, a section, the room's own name, a number in
/// brackets and a list in square ones.
pub fn parts(name: &str) -> (&str, Option<u32>, &str) {
    let name = name.trim();
    let (rest, has) = match name.strip_suffix(']').and_then(|n| n.rsplit_once('[')) {
        Some((rest, has)) => (rest.trim_end(), has.trim()),
        None => (name, ""),
    };
    let seats = rest.strip_suffix(')').and_then(|n| n.rsplit_once('(')).and_then(|(rest, n)| Some((rest.trim_end(), n.trim().parse::<u32>().ok()?)));
    match seats {
        Some((called, n)) if !called.is_empty() => (called, Some(n), has),
        _ if rest.is_empty() => (name, None, ""),
        _ => (rest, None, has),
    }
}

/// The room's own name, for where there is little place: what stands behind
/// its building and floor.
pub fn short(name: &str) -> &str {
    let called = parts(name).0;
    let own = called.rsplit('-').next().unwrap_or(called).trim();
    if called.matches('-').count() < 2 || own.is_empty() { called } else { own }
}

/// The rooms of an account, those that the person has most first: those in
/// their events of the past year and after it, and the calendars of rooms that
/// they have in their list.
pub fn known(book: &Book, account: &str, now: &Zoned) -> Vec<Room> {
    let since = now.checked_sub(1.year()).map_or(0, |t| t.timestamp().as_second());
    let mut all: HashMap<String, (Room, i64)> = HashMap::new();
    for c in book.of(account) {
        if is_room(&c.id.id) {
            let address = c.id.id.to_lowercase();
            let of = all.entry(address.clone()).or_insert_with(|| (Room { address, name: String::new(), times: 0 }, i64::MIN));
            // (The person can call a calendar what they like. In an event a
            // room has its own name.)
            if of.0.name.is_empty() {
                of.0.name.clone_from(&c.name);
            }
            continue;
        }
        // (A calendar that one only reads tells of someone else's rooms.)
        if c.access < Access::Write {
            continue;
        }
        for e in book.events(&c.id).into_iter().flat_map(|e| e.all.values()).filter(|e| e.guests.iter().any(|g| g.room)) {
            let at = e.start.moment(&TimeZone::UTC).timestamp().as_second();
            if e.status == Status::Cancelled || at < since && !goes_on(e, since) {
                continue;
            }
            for g in e.guests.iter().filter(|g| g.room && is_room(&g.address)) {
                let address = g.address.to_lowercase();
                let of = all.entry(address.clone()).or_insert_with(|| (Room { address, name: String::new(), times: 0 }, i64::MIN));
                of.0.times += 1;
                if !g.name.is_empty() && at > of.1 {
                    (of.0.name, of.1) = (g.name.clone(), at);
                }
            }
        }
    }
    let mut all: Vec<Room> = all.into_values().map(|r| r.0).collect();
    all.sort_by(|a, b| b.times.cmp(&a.times).then_with(|| a.called().cmp(b.called())).then_with(|| a.address.cmp(&b.address)));
    all
}

/// Whether a series has days after this moment.
fn goes_on(e: &Event, since: i64) -> bool {
    let rule = || e.repeat.iter().filter_map(|l| l.strip_prefix("RRULE:")).find_map(Rule::parse);
    !e.repeat.is_empty()
        && rule().is_none_or(|r| match r.until {
            None => true,
            Some(Until::Instant(t)) => t >= since,
            Some(Until::Date(d)) => d.at(0, 0, 0, 0).to_zoned(TimeZone::UTC).is_ok_and(|t| t.timestamp().as_second() >= since),
            Some(Until::Local(t)) => t.to_zoned(TimeZone::UTC).is_ok_and(|t| t.timestamp().as_second() >= since),
        })
}

/// Those whose names have all the typed words. Each begins where a word of the
/// name does.
pub fn matching<'a>(rooms: &'a [Room], typed: &str) -> impl Iterator<Item = &'a Room> {
    let words: Vec<String> = fold(typed).split_whitespace().map(str::to_owned).collect();
    rooms.iter().filter(move |r| {
        let name = fold(if r.name.is_empty() { &r.address } else { &r.name });
        words.iter().all(|w| name.match_indices(w.as_str()).any(|(i, _)| !name[..i].ends_with(char::is_alphanumeric) || !w.starts_with(char::is_alphanumeric)))
    })
}

/// The room that a typed place is about: its whole name, or what it is called
/// behind its building and floor. Of two, the one that the person has more.
pub fn named<'a>(rooms: &'a [Room], place: &str) -> Option<&'a Room> {
    let place = fold(place.trim());
    let is = |name: &str| fold(name) == place;
    rooms.iter().filter(|r| !place.is_empty() && !r.name.is_empty()).find(|r| is(&r.name) || is(r.called()) || is(short(&r.name)))
}

/// Where the names of rooms stand in a place, in their order. Google puts them
/// there itself, each between commas.
fn spots(place: &str, names: &[&str]) -> Vec<(usize, usize)> {
    let mut names: Vec<&str> = names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).collect();
    // (One name can be the beginning of another.)
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut found: Vec<(usize, usize)> = Vec::new();
    for n in names {
        let alone = |i: usize| {
            let (before, after) = (place[..i].trim_end(), place[i + n.len()..].trim_start());
            (before.is_empty() || before.ends_with([',', ';'])) && (after.is_empty() || after.starts_with([',', ';']))
        };
        let free = |i: usize| !found.iter().any(|f| i < f.1 && f.0 < i + n.len());
        if let Some((i, _)) = place.match_indices(n).find(|(i, _)| alone(*i) && free(*i)) {
            found.push((i, i + n.len()));
        }
    }
    found.sort_unstable();
    found
}

/// A place without the names of these rooms: an address, or nothing.
pub fn without(place: &str, names: &[&str]) -> String {
    let found = spots(place, names);
    if found.is_empty() {
        return place.trim().to_owned();
    }
    let mut rest: Vec<&str> = Vec::new();
    let mut from = 0;
    for (a, b) in found.into_iter().chain([(place.len(), place.len())]) {
        rest.push(place[from..a].trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';')));
        from = b;
    }
    rest.retain(|r| !r.is_empty());
    rest.join(", ")
}

/// What a place becomes when the person types `rest` for all of it but the
/// names of these rooms.
pub fn with(place: &str, names: &[&str], rest: &str) -> String {
    let kept: Vec<&str> = spots(place, names).into_iter().map(|(a, b)| &place[a..b]).collect();
    kept.into_iter().chain([rest.trim()]).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ")
}

/// The rooms of an event.
pub fn of(e: &Event) -> impl Iterator<Item = &Guest> {
    e.guests.iter().filter(|g| g.room)
}

/// Their names as they can stand in its place.
pub fn names(e: &Event) -> Vec<&str> {
    of(e).map(|g| g.name.as_str()).filter(|n| !n.is_empty()).collect()
}

/// Whether what is in the calendar is a room's time.
pub fn is_calendar(c: &CalId) -> bool {
    is_room(&c.id)
}

/// Whether an event is only in the calendars of rooms, and the person isn't in
/// it: it takes none of their time.
pub fn only(book: &Book, h: &Happening) -> bool {
    let mine = |g: &Guest| book.accounts.iter().any(|a| login(&a.account.address).eq_ignore_ascii_case(&g.address));
    h.copies().all(|e| is_calendar(&e.calendar)) && !h.event.guests.iter().chain(&h.event.organiser).any(|g| mine(g) && g.reply != Reply::No)
}

/// The times that a room is asked for: the event's own, or the first ones of
/// its series from this one on.
pub fn times(h: &Happening, repeat: &[String]) -> Vec<Span> {
    let at = |z: &Zoned| z.timestamp().as_second();
    let (from, to) = (at(&h.start), at(&h.end));
    let long = (to - from).max(1);
    let Some(rule) = repeat.iter().filter_map(|l| l.strip_prefix("RRULE:")).find_map(Rule::parse) else { return vec![(from, from + long)] };
    // (Whole days are those of whoever looks.)
    let zone = match &h.event.start {
        olo_calendar::event::When::Zoned(z) => z.time_zone().clone(),
        _ => h.start.time_zone().clone(),
    };
    let first = h.start.with_time_zone(zone.clone()).datetime();
    let last = from + FAR * 24 * 3600;
    let mut all: Vec<Span> = rule.starts(first, |_| false).take(TIMES).filter_map(|t| t.to_zoned(zone.clone()).ok()).map(|z| at(&z)).take_while(|t| *t <= last).map(|t| (t, t + long)).collect();
    if all.first().is_none_or(|f| f.0 != from) {
        all.insert(0, (from, from + long));
        all.truncate(TIMES);
    }
    all
}

/// A question about when rooms are taken.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Question {
    pub who: Vec<String>,
    /// In order.
    pub times: Vec<Span>,
    /// The event's own times until now, for the rooms that have it then. It
    /// takes nobody's time from itself.
    pub own: Vec<Span>,
    pub with: Vec<String>,
}

/// The same, with the account by its key.
pub fn ask_from(account: &str, q: &Question) -> Result<Vec<Option<Vec<Span>>>, Fault> {
    ask(&*account::connect(account), q)
}

/// When rooms are taken, as far as the account that books them can see it.
/// None: it can't. What is in them isn't asked.
pub fn ask(server: &dyn Server, q: &Question) -> Result<Vec<Option<Vec<Span>>>, Fault> {
    let mut windows: Vec<Span> = Vec::new();
    for t in &q.times {
        match windows.last_mut() {
            Some(w) if t.1 - w.0 <= WINDOW => w.1 = w.1.max(t.1),
            _ => windows.push(*t),
        }
    }
    let mut out: Vec<Option<Vec<Span>>> = vec![Some(Vec::new()); q.who.len()];
    for w in windows {
        for (who, out) in q.who.chunks(AT_ONCE).zip(out.chunks_mut(AT_ONCE)) {
            let said = server.busy(&who.iter().map(String::as_str).collect::<Vec<_>>(), w)?.unwrap_or_else(|| vec![None; who.len()]);
            for (all, times) in out.iter_mut().zip(said) {
                match (all.as_mut(), times) {
                    (Some(all), Some(times)) => all.extend(times),
                    _ => *all = None,
                }
            }
        }
    }
    let own = together(q.own.clone());
    let has = |a: &String| q.with.iter().any(|w| w.eq_ignore_ascii_case(a));
    Ok(out.into_iter().zip(&q.who).map(|(busy, a)| busy.map(together).map(|b| if has(a) { people::without(&b, &own) } else { b })).collect())
}

/// How a room stands with the times that it is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Free {
    Yes,
    /// Until when what is in it then goes on.
    Until(i64),
    /// So many of these times.
    Some(usize, usize),
}

/// `busy` is in order and apart.
pub fn free(busy: &[Span], times: &[Span]) -> Free {
    let taken = |t: &&Span| busy.iter().any(|b| b.0 < t.1 && t.0 < b.1);
    match (times, times.iter().filter(taken).count()) {
        (_, 0) => Free::Yes,
        ([one], _) => Free::Until(busy.iter().filter(|b| b.0 < one.1 && one.0 < b.1).map(|b| b.1).max().unwrap_or(one.1)),
        (all, n) => Free::Some(n, all.len()),
    }
}

/// A room of an event of the person's own that said no, while no other room
/// has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    /// The room, the event and when it begins: at another time it was asked
    /// again.
    pub key: String,
    pub room: Guest,
    pub of: Happening,
    /// Of the same series, how many days more.
    pub more: usize,
}

/// All of those that are still to come. Of an event with a change that isn't
/// sent nothing is known.
pub fn refused(book: &Book, account: &str, now: &Zoned) -> Vec<Refused> {
    let at = now.timestamp().as_second();
    let mut out: Vec<Refused> = Vec::new();
    for c in book.of(account).into_iter().filter(|c| c.access >= Access::Write && !c.closed && !is_calendar(&c.id)) {
        for e in book.events(&c.id).into_iter().flat_map(|e| e.all.values()) {
            let own = e.status != Status::Cancelled && e.organiser.as_ref().is_none_or(|o| o.me);
            let none = of(e).next().is_some() && of(e).all(|g| g.reply == Reply::No);
            if !own || !none || book.waits(e).is_some() {
                continue;
            }
            let h = Happening::of(Event::clone(e), c.colour, now.time_zone());
            if h.end.timestamp().as_second() <= at && e.repeat.is_empty() {
                continue;
            }
            // (A day of a series is told of with the series.)
            let series = e.series.as_ref().and_then(|s| book.event(&c.id, s)).is_some_and(|s| s.status != Status::Cancelled && of(s).next().is_some() && of(s).all(|g| g.reply == Reply::No));
            if series {
                continue;
            }
            for g in of(e) {
                out.push(Refused { key: format!("room {} {} {}", e.uid, h.start.timestamp().as_second(), g.address.to_lowercase()), room: g.clone(), of: h.clone(), more: 0 });
            }
        }
    }
    out.sort_by_key(|r| r.of.start.timestamp().as_second());
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_name_in_its_parts() {
        for (name, is) in [
            ("HAR-1-Quay Room (8) [Screen]", ("HAR-1-Quay Room", Some(8), "Screen")),
            ("HAR-2-North-Loft (4)", ("HAR-2-North-Loft", Some(4), "")),
            ("Quay Room (8) [Screen, Whiteboard]", ("Quay Room", Some(8), "Screen, Whiteboard")),
            ("Quay (old) [Phone]", ("Quay (old)", None, "Phone")),
            ("Quay Room", ("Quay Room", None, "")),
            ("(8)", ("(8)", None, "")),
            ("[Screen]", ("[Screen]", None, "")),
            ("", ("", None, "")),
        ] {
            assert_eq!(parts(name), is, "{name}");
        }
        for (name, is) in [("HAR-1-Quay Room (8) [Screen]", "Quay Room"), ("Quay-side (8)", "Quay-side"), ("Quay Room", "Quay Room"), ("HAR-1-", "HAR-1-")] {
            assert_eq!(short(name), is, "{name}");
        }
        assert!(is_room("c_18@Resource.calendar.google.com") && !is_room("@resource.calendar.google.com") && !is_room("rooms@group.calendar.google.com"));
    }

    #[test]
    fn the_words_that_find_a_room() {
        let room = |name: &str| Room { address: "c_1@resource.calendar.google.com".into(), name: name.into(), times: 0 };
        let all = [room("HAR-1-Quay Room (8) [Screen]"), room("HAR-2-Lóft (4)"), room("HAR-1-Quay Side")];
        let found = |typed: &str| matching(&all, typed).map(|r| r.called().to_owned()).collect::<Vec<_>>();
        assert_eq!(found("quay"), ["HAR-1-Quay Room", "HAR-1-Quay Side"]);
        assert_eq!((found("room qu"), found("har-2"), found("loft"), found("-1-quay si")), (vec!["HAR-1-Quay Room".to_owned()], vec!["HAR-2-Lóft".to_owned()], vec!["HAR-2-Lóft".to_owned()], vec!["HAR-1-Quay Side".to_owned()]));
        assert_eq!((found("uay"), found("").len()), (Vec::<String>::new(), 3));
        let is = |place: &str| named(&all, place).map(Room::called);
        assert_eq!((is("quay room"), is("har-1-quay side"), is("Loft"), is("Quay"), is(" ")), (Some("HAR-1-Quay Room"), Some("HAR-1-Quay Side"), Some("HAR-2-Lóft"), None, None));
    }

    #[test]
    fn the_names_in_a_place() {
        let (quay, loft) = ("HAR-1-Quay Room (8) [Screen, Phone]", "HAR-2-Loft (4)");
        for (place, rest) in [
            (quay.to_owned(), ""),
            (format!("{quay}, {loft}"), ""),
            (format!("{quay}, Kade 12, Haarlem"), "Kade 12, Haarlem"),
            (format!("Kade 12; {loft}"), "Kade 12"),
            (format!("Kade 12, {loft}, second floor"), "Kade 12, second floor"),
            (format!("Behind {loft}"), &*format!("Behind {loft}")),
            ("Kade 12, ".to_owned(), "Kade 12,"),
        ] {
            assert_eq!(without(&place, &[loft, quay, ""]), rest, "{place}");
        }
        assert_eq!(with(&format!("{quay}, Kade 12"), &[quay, loft], "Kade 40"), format!("{quay}, Kade 40"));
        assert_eq!(with(&format!("Kade 12, {quay}, {loft}"), &[quay, loft], " "), format!("{quay}, {loft}"));
        assert_eq!((with("Kade 12", &[quay], "Kade 40"), with("", &[quay], "")), ("Kade 40".into(), String::new()));
        // One that is the beginning of another.
        assert_eq!(without("Quay, Quay Room", &["Quay", "Quay Room"]), "");
    }

    #[test]
    fn a_series_is_looked_at_for_its_first_times() {
        let of = |start: &str, end: &str, rule: &str| {
            let v = json!({ "id": "a", "start": { "dateTime": start, "timeZone": "Europe/Amsterdam" }, "end": { "dateTime": end, "timeZone": "Europe/Amsterdam" } });
            let zone = TimeZone::get("Europe/Amsterdam").unwrap();
            times(&Happening::of(Event::read(&CalId::new("a", "a"), &v, None).unwrap(), [0; 3], &zone), &[rule.to_owned()])
        };
        let (start, end) = ("2027-03-24T14:00:00+01:00", "2027-03-24T15:00:00+01:00");
        let first = start.parse::<jiff::Timestamp>().unwrap().as_second();
        assert_eq!(of(start, end, ""), [(first, first + 3600)]);
        let weekly = of(start, end, "RRULE:FREQ=WEEKLY");
        // (The clocks change in between.)
        assert_eq!((weekly.len(), weekly[0].0, weekly[1].0), (8, first, first + 7 * 24 * 3600 - 3600));
        assert_eq!((of(start, end, "RRULE:FREQ=WEEKLY;COUNT=3").len(), of(start, end, "RRULE:FREQ=MONTHLY").len(), of(start, end, "RRULE:FREQ=YEARLY").len()), (3, 6, 1));
        let busy = [(first - 600, first + 600), (first + 1800, first + 5400), (weekly[1].0, weekly[1].1)];
        assert_eq!(free(&busy, &weekly[..1]), Free::Until(first + 5400));
        assert_eq!((free(&busy, &weekly), free(&busy, &weekly[2..]), free(&busy, &[(first + 600, first + 1800)])), (Free::Some(2, 8), Free::Yes, Free::Yes));
    }
}
