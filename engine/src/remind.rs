//! Which reminders ring now, and when the next one does. Google sends the
//! ones by mail itself.

use std::collections::HashMap;

use jiff::{ToSpan as _, Zoned};
use olo_calendar::dav::same_href;
use olo_protocol::calendar::{Coming, DAYS};

use crate::{
    account::{Keeper, keeper},
    book::Book,
    days::{Happening, Pick, between},
    model::{Event, Kind},
};

/// The longest time before an event that Google allows.
const LONGEST: i64 = 28;

#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    /// The same event in another calendar has the same one, and an event
    /// that moved has another.
    pub key: String,
    /// When it should have rung.
    pub at: i64,
    pub of: Happening,
}

#[derive(Debug, Default)]
pub struct Due {
    /// The earliest event first.
    pub ring: Vec<Ring>,
    pub next: Option<i64>,
}

/// The minutes before its start that this event is reminded of. An
/// all-day event has only reminders of its own: Google keeps the standard
/// ones for those out of its API, and those for a meeting would ring just
/// before midnight.
pub fn minutes(book: &Book, h: &Happening) -> Vec<i64> {
    let mut all: Vec<i64> = h
        .copies()
        .filter_map(|e| Some((e, book.calendar(&e.calendar).filter(|c| c.reminds)?)))
        .flat_map(|(e, c)| match &e.reminders {
            Some(own) => own.clone(),
            None if h.all_day || e.kind == Kind::Place => Vec::new(),
            None => c.reminders.clone(),
        })
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// `rang` is what was shown before, and until when it is put off. What
/// should have rung before `since` stays quiet: that was before Datebook
/// was there. An event that is over is not reminded of.
pub fn due(book: &Book, rang: &HashMap<String, Option<i64>>, since: i64, now: &Zoned) -> Due {
    let at = now.timestamp().as_second();
    let mut due = Due::default();
    let mut later = |t: i64| due.next = Some(due.next.map_or(t, |n| n.min(t)));
    let Ok(end) = now.checked_add((LONGEST + 1).days()) else { return Due::default() };
    let pick = Pick { calendar: &|c| c.reminds, declined: false };
    for h in between(book, now, &end, &pick) {
        // (One that is put off rings once, whichever of its times it is.)
        for m in minutes(book, &h) {
            let start = h.start.timestamp().as_second();
            let when = start - m * 60;
            let key = format!("{} {start} {m}", h.event.uid);
            match rang.get(&key) {
                Some(None) => {}
                Some(Some(until)) if *until > at => later(*until),
                None if when > at => later(when),
                None if when < since => {}
                _ => due.ring.push(Ring { key, at: when, of: h.clone() }),
            }
        }
    }
    // Two reminders of one event at once are one.
    due.ring.sort_by_key(|r| (r.of.start.timestamp(), r.of.event.uid.clone(), -r.at));
    due
}

/// Whether Olo's own Calendar reminds of the same event in the same minute.
/// It can't be told to leave every account that isn't Google's to Datebook,
/// so Datebook stays quiet then. `coming` is what it wrote down last, and
/// `address` says where an event is at its server.
///
/// It looks two weeks ahead from the day it wrote that. When that isn't
/// today, it doesn't run, and whether it will ring isn't known.
pub fn elsewhere(coming: &Coming, r: &Ring, address: impl Fn(&Event) -> Option<String>, now: &Zoned) -> bool {
    let until = now.start_of_day().and_then(|d| d.checked_add(i64::from(DAYS).days())).map_or(i64::MAX, |d| d.timestamp().as_second());
    if coming.until < until {
        return false;
    }
    let start = r.of.start.timestamp().as_second();
    let theirs: Vec<_> = coming.events.iter().filter(|e| e.start == start && e.reminds.iter().any(|t| (t - r.at).abs() < 60)).collect();
    !theirs.is_empty() && r.of.copies().filter(|e| keeper(&e.calendar.account) != Keeper::Google).filter_map(|e| address(e)).any(|a| theirs.iter().any(|e| same_href(&e.href, &a)))
}

/// A key's event and start, whichever of its reminders it is.
pub fn event_of(key: &str) -> &str {
    key.rsplit_once(' ').map_or(key, |(e, _)| e)
}
