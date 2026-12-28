//! A block in one calendar that stands for an event in another: colleagues
//! see that the person is busy, and not why. Google has no such thing.
//! Datebook knows a block by a number that is kept in it, made of the
//! event's own ID. It says nothing about the event.

use std::sync::Arc;

use jiff::{ToSpan as _, civil::Date};
use serde_json::{Value, json};

use crate::{
    book::Book,
    change::{self, Act, Change, Day, Do, No, Parts, Spot, Which, own_days, part},
    days::{Happening, Pick, between},
    model::{CalId, Event, Id, Kind, Status, text, uid, when},
    store::Store,
};

/// The private property at Google that has the number.
const NAME: &str = "datebookBusy";

/// The number for an event, the same in every version of Datebook: the
/// FNV-1a hash of its ID.
pub fn sign(uid: &str) -> u64 {
    uid.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The number in a block. None: an ordinary event.
pub(crate) fn read(event: &Value) -> Option<u64> {
    u64::from_str_radix(event.pointer("/extendedProperties/private")?.get(NAME)?.as_str()?, 16).ok()
}

fn property(uid: &str) -> Value {
    json!({ "private": { NAME: format!("{:016x}", sign(uid)) } })
}

/// The number as a calendar at another server has it, in a line of its own.
pub(crate) fn write(event: &mut Value, number: &str) {
    if let Ok(n) = u64::from_str_radix(number, 16) {
        event["extendedProperties"] = json!({ "private": { NAME: format!("{n:016x}") } });
    }
}

/// Takes the number out: a copy of a block stands for nothing.
pub(crate) fn plain(event: &mut Value) {
    if let Some(p) = event.pointer_mut("/extendedProperties/private").and_then(Value::as_object_mut) {
        p.remove(NAME);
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
    let of = |c: &CalId| book.events(c).into_iter().flat_map(|e| e.blocks(n)).map(|id| Block { calendar: c.clone(), id: id.clone() }).collect::<Vec<_>>();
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
/// all that it says. What was changed about days before `today` is left
/// out.
pub fn make(store: &Store, spot: &Spot, into: &CalId, title: &str, today: Date) -> Result<Act, No> {
    let (event, days) = match spot.series(store)? {
        Some((_, series, _)) => {
            let days = own_days(store, &spot.calendar, &series)?;
            (series, days)
        }
        None => (spot.read(store)?, Vec::new()),
    };
    let id = change::new_id();
    let mut v = json!({
        "id": id, "status": "confirmed", "summary": title, "start": event["start"], "end": event["end"], "eventType": "default",
        "visibility": "private", "transparency": "opaque", "reminders": change::reminders(Some(&[])), "extendedProperties": property(&uid(&event)),
    });
    if event.get("recurrence").is_some_and(|r| r.as_array().is_some_and(|r| !r.is_empty())) {
        v["recurrence"] = change::with_lines(&event, change::kept_out(&event, days.iter()))["recurrence"].clone();
    }
    let mut act = change::make(into, v, None);
    for d in days.iter().filter(|d| text(d, "status") != "cancelled") {
        let Some(original) = when(d.get("originalStartTime"), None) else { continue };
        let to = part(d, "when");
        if original.local().date() < today.saturating_sub(1.day()) || change::is_done(&change::day_of(&event, &d["originalStartTime"]), "when", &to) {
            continue;
        }
        let what = Do::Edit { to: Parts::from_iter([("when".to_owned(), to)]), was: Parts::new(), day: Some(Day { series: id.clone(), original: d["originalStartTime"].clone() }), lost: Vec::new() };
        act.push(Change { calendar: into.clone(), event: change::day_id(&id, &original), what, mail: None, after: 0, needs: Some(0) });
    }
    Ok(act)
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

/// Lets the blocks go along with a change of their event.
pub fn follow(store: &Store, mut act: Act, spot: &Spot, blocks: &[Block], parts: &Parts, which: Which) -> Result<Act, No> {
    let to: Parts = parts.iter().filter(|(k, _)| matches!(k.as_str(), "when" | "recurrence")).map(|(k, v)| (k.clone(), v.clone())).collect();
    if to.is_empty() || act.is_empty() {
        return Ok(act);
    }
    // (“This and following” makes a new event, which has an ID of its own.)
    let new = act.iter().find_map(|c| if let Do::Make { event } = &c.what { Some(property(&uid(event))) } else { None });
    for b in blocks {
        let Some(at) = beside(store, spot, b)? else { continue };
        let mut more = match change::alter(store, &at, to.clone(), which, None) {
            Ok(more) => more,
            Err(No::Store(e)) => return Err(No::Store(e)),
            // (Its card says that it is at another time.)
            Err(_) => continue,
        };
        for c in &mut more {
            if let (Do::Make { event }, Some(p)) = (&mut c.what, &new) {
                event["extendedProperties"] = p.clone();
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
        if b.calendar == *to {
            behind(&mut act, remove(store, b, now)?);
        } else if let (Some(p), Some(v)) = (&new, store.event(&b.calendar, &b.id)?) {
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
pub fn correct(store: &Store, spot: &Spot, b: &Block, title: &str, today: Date, now: i64) -> Result<Act, No> {
    if let Some(at) = beside(store, spot, b)?.filter(|at| at.day.is_none()) {
        return change::alter(store, &at, Parts::from_iter([("when".to_owned(), part(&spot.read(store)?, "when"))]), Which::This, None);
    }
    // (Of a series more can differ than its time.)
    let mut act = make(store, spot, &b.calendar, title, today)?;
    behind(&mut act, remove(store, b, now)?);
    Ok(act)
}
