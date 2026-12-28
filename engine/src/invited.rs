//! Which event an invitation is about that came by mail: another program
//! has its ID, the address that was invited and maybe one day of it.

use std::sync::Arc;

use jiff::{ToSpan as _, tz::TimeZone};
use olo_calendar::event::{When, occurrences, same};

use crate::{
    account::login,
    book::{Book, Events},
    change::{Spot, Which, day_id},
    model::{Event, Status},
};

/// Why there is nothing to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Miss {
    /// It isn't in the person's own calendar, or not yet.
    Nowhere,
    /// It is there, and nobody asks them.
    Uninvited,
    /// These accounts are all invited.
    Several(Vec<String>),
    /// They are invited to some days of it, each by itself.
    Days,
}

/// What an answer is for.
#[derive(Debug, Clone)]
pub struct Found {
    pub event: Arc<Event>,
    pub spot: Spot,
    pub which: Which,
}

/// The event with this iCalendar ID in the calendar of whoever was invited:
/// an account, or another address of one. `at` is when a day of it is by the
/// series, wherever it went since. (A colleague's calendar that they can
/// write in has the colleague's own answer, so only the main one of each
/// account counts.)
pub fn find(book: &Book, uid: &str, invited: Option<&str>, at: Option<&When>, viewer: &TimeZone) -> Result<Found, Miss> {
    let is = |a: &str| invited.is_none_or(|i| i.eq_ignore_ascii_case(a));
    let known = invited.is_some_and(|i| book.accounts.iter().any(|a| login(&a.account.address).eq_ignore_ascii_case(i)));
    let (mut found, mut why) = (Vec::new(), Miss::Nowhere);
    for c in book.calendars().filter(|c| c.primary) {
        let Some(events) = book.events(&c.id) else { continue };
        let own = is(login(&c.id.account));
        if known && !own {
            continue;
        }
        let ours = |e: &&Arc<Event>| *e.uid == *uid && (own || e.guests.iter().any(|g| g.me && is(&g.address)));
        let all: Vec<&Arc<Event>> = events.all.values().filter(ours).collect();
        match pick(events, &all, at, viewer) {
            Ok(f) if f.event.reply.is_none() || f.event.organiser.as_ref().is_some_and(|o| o.me) => why = Miss::Uninvited,
            Ok(f) => found.push(f),
            Err(Miss::Nowhere) => {}
            Err(other) => why = other,
        }
    }
    match found.len() {
        0 => Err(why),
        1 => Ok(found.remove(0)),
        _ => Err(Miss::Several(found.iter().map(|f| f.spot.calendar.account.to_string()).collect())),
    }
}

/// The one that is meant, of all events with one ID in a calendar.
fn pick(events: &Events, all: &[&Arc<Event>], at: Option<&When>, viewer: &TimeZone) -> Result<Found, Miss> {
    let live = |e: &Event| e.status != Status::Cancelled && events.alone(e);
    let found = |e: &Arc<Event>, spot: Spot, which| Ok(Found { event: e.clone(), spot, which });
    let itself = |e: &Arc<Event>| Spot { calendar: e.calendar.clone(), id: e.id.clone(), day: e.series.clone().zip(e.original.clone()) };
    let series = all.iter().filter(|e| e.status != Status::Cancelled).find_map(|e| events.series.get(&e.id));
    let Some(at) = at else {
        if let Some(s) = series {
            // (Read as the series, and not as its first day, which may have
            // an answer of its own.)
            return found(&s.of, Spot { day: Some((s.of.id.clone(), s.of.start.clone())), ..itself(&s.of) }, Which::All);
        }
        let mut one = all.iter().filter(|e| live(e));
        return match (one.next(), one.next()) {
            (Some(e), None) => found(e, itself(e), Which::This),
            (None, _) => Err(Miss::Nowhere),
            _ => Err(Miss::Days),
        };
    };
    // (A day against a time is no match.)
    let same = |w: &When| matches!(w, When::Date(_)) == matches!(at, When::Date(_)) && same(w, at, viewer);
    if let Some(e) = all.iter().find(|e| e.original.as_ref().is_some_and(same)) {
        return if e.status == Status::Cancelled || (series.is_none() && !live(e)) { Err(Miss::Nowhere) } else { found(e, itself(e), Which::This) };
    }
    let Some(s) = series else {
        // (Someone who is asked for one day can have it as an event that
        // happens once.)
        return all.iter().find(|e| live(e) && e.series.is_none() && same(&e.start)).map_or(Err(Miss::Nowhere), |e| found(e, itself(e), Which::This));
    };
    let from = at.moment(viewer);
    let to = from.checked_add(1.minute()).map_err(|_| Miss::Nowhere)?;
    if !occurrences(&s.rule, &[], &from, &to, viewer).iter().any(|o| o.id.as_ref().is_some_and(same)) {
        return Err(Miss::Nowhere);
    }
    // (Named as the series has it, whichever zone it was asked in.)
    let original = match (&s.of.start, at) {
        (When::Zoned(first), When::Zoned(z)) => When::Zoned(z.with_time_zone(first.time_zone().clone())),
        _ => at.clone(),
    };
    found(&s.of, Spot { calendar: s.of.calendar.clone(), id: day_id(&s.of.id, &original).into(), day: Some((s.of.id.clone(), original)) }, Which::This)
}
