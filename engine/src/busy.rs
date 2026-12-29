//! A block in one calendar that stands for an event in another: colleagues
//! see that the person is busy, and not why. Google has no such thing.
//! Datebook knows a block by a number that is kept in it, made of the
//! event's own ID. It says nothing about the event.

use std::sync::Arc;

use jiff::{ToSpan as _, tz::TimeZone};
use olo_calendar::event;
use serde_json::{Value, json};

use crate::{
    book::Book,
    change::{self, Act, Change, Do, No, Parts, Spot, Which, own_days},
    days::{Happening, Pick, between},
    model::{CalId, Event, Id, Kind, Status, text, uid, when},
    shape,
    store::Store,
};

/// The private property at Google that has the number.
const NAME: &str = "datebookBusy";
/// The one that says that it was made for a whole calendar ([`crate::whole`]).
/// Only a block with both changes by itself.
const WHOLE: &str = "datebookWhole";

/// The number for an event, the same in every version of Datebook: the
/// FNV-1a hash of its ID.
pub fn sign(uid: &str) -> u64 {
    uid.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The number in a block. None: an ordinary event.
pub(crate) fn read(event: &Value) -> Option<u64> {
    u64::from_str_radix(event.pointer("/extendedProperties/private")?.get(NAME)?.as_str()?, 16).ok()
}

/// Whether a block was made for a whole calendar.
pub(crate) fn is_whole(event: &Value) -> bool {
    event.pointer("/extendedProperties/private").is_some_and(|p| p.get(WHOLE).is_some())
}

pub(crate) fn marks(number: u64, whole: bool) -> Value {
    let mut all = json!({ NAME: format!("{number:016x}") });
    if whole {
        all[WHOLE] = json!("1");
    }
    json!({ "private": all })
}

fn property(uid: &str) -> Value {
    marks(sign(uid), false)
}

/// The number as a calendar at another server has it, in a line of its own.
pub(crate) fn write(event: &mut Value, number: &str, whole: bool) {
    if let Ok(n) = u64::from_str_radix(number, 16) {
        event["extendedProperties"] = marks(n, whole);
    }
}

/// Takes the number out: a copy of a block stands for nothing.
pub(crate) fn plain(event: &mut Value) {
    if let Some(p) = event.pointer_mut("/extendedProperties/private").and_then(Value::as_object_mut) {
        p.remove(NAME);
        p.remove(WHOLE);
    }
}

/// A block, by itself or a whole series.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub calendar: CalId,
    pub id: Id,
}

/// The blocks that stand for an event, in the calendars that are here.
pub fn blocks(book: &Book, e: &Event) -> Vec<Block> {
    if e.block.is_some() {
        return Vec::new();
    }
    let n = sign(&e.uid);
    // (A day without its series here, of which there can be more: only the
    // block at its own time is its own.)
    let alone = e.series.is_some() && book.events(&e.calendar).is_some_and(|all| all.alone(e));
    let its = |b: &Event| !alone || event::same(&b.start, &e.start, &TimeZone::UTC) && event::same(&b.end, &e.end, &TimeZone::UTC);
    let of = |c: &CalId| {
        let all = book.events(c).into_iter().flat_map(|e| e.blocks(n).filter(|id| e.all.get(*id).is_some_and(|b| its(b))));
        all.map(|id| Block { calendar: c.clone(), id: id.clone() }).collect::<Vec<_>>()
    };
    book.calendars().filter(|c| c.id != e.calendar).flat_map(|c| of(&c.id)).collect()
}

/// Whether an event can have a block. (Focus time and the like are made in
/// the calendar where they count.)
pub fn may(e: &Event) -> bool {
    e.block.is_none() && e.kind == Kind::Ordinary && e.status != Status::Cancelled
}

/// The event a block stands for: any day of it, for a series.
pub fn original(book: &Book, block: &Event) -> Option<Arc<Event>> {
    let n = block.block?;
    let of = |e: &&Arc<Event>| e.block.is_none() && e.status != Status::Cancelled && sign(&e.uid) == n;
    book.calendars().filter_map(|c| book.events(&c.id)).find_map(|all| all.all.values().filter(|e| e.series.is_none()).find(of).or_else(|| all.all.values().find(of))).cloned()
}

/// Whether a calendar has the other of the two at this very time.
fn is_there(book: &Book, h: &Happening, calendar: &CalId, is: impl Fn(&Event) -> bool) -> bool {
    let Ok(to) = h.end.checked_add(1.second()) else { return false };
    let same = |x: &Happening| (&x.start, &x.end, x.all_day) == (&h.start, &h.end, h.all_day) && is(&x.event);
    between(book, &h.start, &to, &Pick { calendar: &|c| c.id == *calendar, declined: true }).iter().any(same)
}

/// The blocks of an event that are at another time than it: it was moved
/// somewhere else than here.
pub fn astray(book: &Book, h: &Happening) -> Vec<Block> {
    let n = sign(&h.event.uid);
    blocks(book, &h.event).into_iter().filter(|b| !is_there(book, h, &b.calendar, |e| e.block == Some(n))).collect()
}

/// How a block stands by its event.
#[derive(Debug, Clone, PartialEq)]
pub enum Stands {
    With(Arc<Event>),
    /// The event is at another time now.
    Astray(Arc<Event>),
    /// It isn't in the calendars that are here.
    Alone,
}

pub fn stands(book: &Book, block: &Happening) -> Stands {
    match original(book, &block.event) {
        None => Stands::Alone,
        Some(e) if is_there(book, block, &e.calendar.clone(), |x| x.uid == e.uid) => Stands::With(e),
        Some(e) => Stands::Astray(e),
    }
}

/// A block for an event, of the whole series when it repeats. `title` is
/// all that it says. That of a series begins at its first day that isn't
/// over: what was before is nobody's business.
pub fn make(store: &Store, spot: &Spot, into: &CalId, title: &str, now: i64) -> Result<Act, No> {
    let event = match spot.series(store)? {
        Some((_, series, _)) => series,
        None => spot.read(store)?,
    };
    let viewer = TimeZone::system();
    let times = shape::series_of(store, &spot.calendar, &event)?.and_then(|s| shape::plain(&s, &viewer)).ok_or(No::Gone)?;
    // (One that is over is shown as it was: the person asked for it.)
    let shape = times.from(now, &viewer).or_else(|| times.from(i64::MIN / 2, &viewer)).ok_or(No::Gone)?;
    Ok(shape::made(into, &change::new_id(), property(&uid(&event)), title, &shape))
}

/// The place in a block that goes with one in its event. None: they differ
/// too much for the one to follow the other.
fn beside(store: &Store, spot: &Spot, b: &Block) -> Result<Option<Spot>, No> {
    let Some(v) = store.event(&b.calendar, &b.id)?.filter(|v| text(v, "status") != "cancelled") else { return Ok(None) };
    let repeats = v.get("recurrence").is_some();
    Ok(match spot.series(store)? {
        Some((_, _, original)) if repeats && change::has_day(&v, &original, change::is_google(&b.calendar)) => Some(Spot { calendar: b.calendar.clone(), id: change::day_id(&b.id, &original).into(), day: Some((b.id.clone(), original)) }),
        None if !repeats => Some(Spot { calendar: b.calendar.clone(), id: b.id.clone(), day: None }),
        _ => None,
    })
}

/// Puts changes behind those of the event: they go once Google has the
/// first of these.
fn behind(act: &mut Act, more: Act) {
    let n = act.len();
    act.extend(more.into_iter().map(|c| Change { needs: Some(c.needs.map_or(0, |of| of + n)), ..c }));
}

/// How a series will be once an act is done that changes all of it.
fn after(store: &Store, act: &Act, spot: &Spot) -> Result<Option<shape::Times>, No> {
    let (Some((id, mut v, _)), Some(c)) = (spot.series(store)?, act.first()) else { return Ok(None) };
    let Do::Edit { to, day: None, lost, .. } = &c.what else { return Ok(None) };
    if *c.event != *id {
        return Ok(None);
    }
    let gone = |d: &Value| lost.iter().any(|l| l["id"] == d["id"]);
    let days: Vec<Value> = own_days(store, &spot.calendar, &v)?.into_iter().filter(|d| !gone(d)).collect();
    to.iter().for_each(|(k, x)| change::lay(&mut v, k, x));
    Ok(shape::series(&spot.calendar, &v, &days).and_then(|s| shape::plain(&s, &TimeZone::system())))
}

/// Lets the blocks go along with a change of their event.
pub fn follow(store: &Store, mut act: Act, spot: &Spot, blocks: &[Block], parts: &Parts, which: Which) -> Result<Act, No> {
    let to: Parts = parts.iter().filter(|(k, _)| matches!(k.as_str(), "when" | "recurrence")).map(|(k, v)| (k.clone(), v.clone())).collect();
    if to.is_empty() || act.is_empty() {
        return Ok(act);
    }
    // (“This and following” makes a new event, which has an ID of its own.)
    let new = act.iter().find_map(|c| if let Do::Make { event } = &c.what { Some(uid(event)) } else { None });
    // (Another repeat is said from the first day of the event, and a block
    // begins at another one.)
    let all = if which == Which::All && to.contains_key("recurrence") { after(store, &act, spot)? } else { None };
    for b in blocks {
        let more = match (&all, beside(store, spot, b)?) {
            (Some(times), _) => shape::follow(store, &b.calendar, &b.id, times, crate::clock::seconds(), &TimeZone::system()),
            (None, Some(at)) => change::alter(store, &at, to.clone(), which, None),
            (None, None) => continue,
        };
        crate::whole::look_again(store, b)?;
        let mut more = match more {
            Ok(more) => more,
            Err(No::Store(e)) => return Err(No::Store(e)),
            // (Its card says that it is at another time.)
            Err(_) => continue,
        };
        for c in &mut more {
            if let (Do::Make { event }, Some(uid)) = (&mut c.what, &new) {
                let whole = is_whole(event);
                event["extendedProperties"] = marks(sign(uid), whole);
                if whole {
                    c.event = crate::whole::id_of(uid, None);
                    event["id"] = json!(c.event);
                    if event.get("iCalUID").is_some() {
                        event["iCalUID"] = json!(c.event);
                    }
                }
            }
        }
        behind(&mut act, more);
    }
    Ok(act)
}

/// Lets the blocks go away with their event.
pub fn away(store: &Store, mut act: Act, spot: &Spot, blocks: &[Block], which: Which, now: i64) -> Result<Act, No> {
    for b in blocks {
        if let Some(at) = beside(store, spot, b)? {
            crate::whole::look_again(store, b)?;
            behind(&mut act, change::delete(store, &at, which, None, now)?);
        }
    }
    Ok(act)
}

/// The blocks of an event that goes to another calendar. One that is in
/// that very calendar isn't needed any more.
pub fn moved(store: &Store, mut act: Act, blocks: &[Block], to: &CalId, now: i64) -> Result<Act, No> {
    let new = act.iter().find_map(|c| if let Do::Make { event } = &c.what { Some(property(&uid(event))) } else { None });
    for b in blocks {
        let Some(v) = store.event(&b.calendar, &b.id)? else { continue };
        // (Nor is one of a whole calendar that the event is no longer in. The
        // calendar it goes to can have its own.)
        if b.calendar == *to || new.is_some() && is_whole(&v) {
            behind(&mut act, remove(store, b, now)?);
        } else if let Some(p) = &new {
            behind(&mut act, vec![change::edit(&b.calendar, &v, Parts::from_iter([("extendedProperties".to_owned(), p.clone())]), None, None)]);
        }
    }
    Ok(act)
}

/// Takes a block away, whole.
pub fn remove(store: &Store, b: &Block, now: i64) -> Result<Act, No> {
    let v = store.event(&b.calendar, &b.id)?.ok_or(No::Gone)?;
    let day = when(v.get("start"), None).filter(|_| v.get("recurrence").is_some()).map(|s| (b.id.clone(), s));
    change::delete(store, &Spot { calendar: b.calendar.clone(), id: b.id.clone(), day }, Which::All, None, now)
}

/// Puts a block at the time of its event again.
pub fn correct(store: &Store, spot: &Spot, b: &Block, now: i64) -> Result<Act, No> {
    let event = match spot.series(store)? {
        Some((_, series, _)) => series,
        None => spot.read(store)?,
    };
    let viewer = TimeZone::system();
    let times = shape::series_of(store, &spot.calendar, &event)?.and_then(|s| shape::plain(&s, &viewer)).ok_or(No::Gone)?;
    // (Which of its days count is looked at again after this.)
    crate::whole::look_again(store, b)?;
    shape::follow(store, &b.calendar, &b.id, &times, now, &viewer)
}
