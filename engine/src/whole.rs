//! A whole calendar shown as busy in another: every event in it that takes the
//! person's time has a block there ([`crate::busy`]), and the block goes along
//! with it, whichever program changes the event.
//!
//! Colleagues see what this writes while nobody looks. So it only touches
//! blocks that it made for this, and when in doubt it leaves things as they
//! are. `docs/DESIGN.md`, section 8c, has the rules.

use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use jiff::{Timestamp, Zoned, tz::TimeZone};
use olo_calendar::event::When;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{
    book::{Book, Events, Series},
    busy::{self, Block, sign},
    change::{self, Act, Change, Do, No, Parts, is_google},
    days::of_calendar,
    model::{Access, CalId, Event, Id, Kind, Reply, Status},
    net::Mode,
    queue::{Done, Held, Waiting},
    shape::{self, Counts, Times, Within},
    store::{Standing, Store, Trouble},
    texts,
};

/// Under which name the choices are kept, on this computer alone.
const CHOICES: &str = "shown-as-busy";
/// Of the window and the service one at a time does this.
const LOCK: &str = "shown as busy";
/// This many changes go at a time, so that what the person does in the
/// meantime never waits long.
const AT_ONCE: usize = 20;
/// More than this many in a day by themselves are asked about first.
pub const A_DAY: u32 = 50;
/// Both accounts were read to the end no longer ago than this.
const FRESH: i64 = 10 * 60;
/// A server that refused this many isn't given more.
const REFUSED: usize = 5;
/// What was over for this long isn't looked at again.
const KEPT: i64 = 60 * 24 * 3600;
/// An event is at the time of others in the calendar when it is on all of its
/// days for this long.
const SOME_DAYS: i64 = 366;

/// That a calendar shows as busy in another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub from: CalId,
    pub into: CalId,
    /// Only what is in the person's working hours for a part at least.
    pub hours: bool,
    /// The person saw how many blocks there will be, and some of them are
    /// still to be made.
    #[serde(default)]
    pub begins: bool,
    /// Its blocks go. When they are gone, so is the choice.
    #[serde(default)]
    pub ends: bool,
    /// How many blocks changed by themselves on this day.
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub count: u32,
    /// So many would change now, which is too many without being asked.
    #[serde(default)]
    pub asks: u32,
}

impl Choice {
    fn of(from: &CalId, into: &CalId, hours: bool) -> Choice {
        Choice { from: from.clone(), into: into.clone(), hours, begins: true, ends: false, day: String::new(), count: 0, asks: 0 }
    }

    fn is(&self, from: &CalId, into: &CalId) -> bool {
        self.from == *from && self.into == *into
    }
}

fn read(kept: Option<&str>) -> Vec<Choice> {
    kept.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// The choices that are on. Those that end are none any more.
pub fn choices(book: &Book) -> Vec<Choice> {
    let mut all = read(book.meta.get(CHOICES).map(String::as_str));
    all.retain(|c| !c.ends);
    all
}

/// A step of the person's: a calendar shows as busy in another from now on, or
/// no longer.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub from: CalId,
    pub into: CalId,
    pub hours: bool,
    pub on: bool,
    /// When it is turned off: its blocks stay.
    pub keep: bool,
    /// What was left out before counts again.
    pub anew: bool,
}

impl Turn {
    pub fn inverse(&self) -> Turn {
        Turn { on: !self.on, anew: false, ..self.clone() }
    }
}

// What was done is written down: which block stands for which event, and the
// times it was given.

/// Made when it is first needed, so that an older Datebook can still open the
/// copy.
const TABLE: &str = "CREATE TABLE IF NOT EXISTS shown(account TEXT NOT NULL, calendar TEXT NOT NULL, key TEXT NOT NULL, source TEXT NOT NULL, event TEXT NOT NULL, block TEXT NOT NULL, times TEXT NOT NULL, ends INTEGER NOT NULL, PRIMARY KEY(account, calendar, key)) WITHOUT ROWID;";

/// The block of an event.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    source: CalId,
    event: Id,
    block: Id,
    /// Empty: it has to be looked at again.
    times: String,
    /// When it was last known to have a day to come.
    ends: i64,
}

type Rows = HashMap<String, Row>;

fn has_table(t: &Transaction) -> Result<bool, Trouble> {
    Ok(t.query_row("SELECT 1 FROM sqlite_master WHERE name='shown'", [], |_| Ok(())).optional()?.is_some())
}

fn rows(store: &Store, into: &CalId) -> Result<Rows, Trouble> {
    store.read(|t| {
        if !has_table(t)? {
            return Ok(Rows::new());
        }
        let mut of = t.prepare_cached("SELECT key, source, event, block, times, ends FROM shown WHERE account=?1 AND calendar=?2")?;
        let found = of.query_map([&*into.account, &*into.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get(4)?, r.get(5)?)))?;
        let mut all = Rows::new();
        for r in found {
            let (key, source, event, block, times, ends) = r?;
            if let Some(source) = CalId::parse(&source) {
                all.insert(key, Row { source, event: event.into(), block: block.into(), times, ends });
            }
        }
        Ok(all)
    })
}

/// Writes down what became of some events. None: nothing stands for it.
fn note(store: &Store, into: &CalId, rows: &[(String, Option<Row>)]) -> Result<(), Trouble> {
    if rows.is_empty() {
        return Ok(());
    }
    store.write(|t, _| {
        t.execute_batch(TABLE)?;
        for (key, row) in rows {
            match row {
                Some(r) => t
                    .prepare_cached("INSERT OR REPLACE INTO shown(account, calendar, key, source, event, block, times, ends) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?
                    .execute(params![&*into.account, &*into.id, key, r.source.key(), &*r.event, &*r.block, r.times, r.ends])?,
                None => t.prepare_cached("DELETE FROM shown WHERE account=?1 AND calendar=?2 AND key=?3")?.execute([&*into.account, &*into.id, key])?,
            };
        }
        Ok(((), false))
    })
}

/// A block was put right by hand, or went along with its event in a window.
/// Which of its days count is worked out again, also when the event is back
/// where it was before that.
pub(crate) fn look_again(store: &Store, b: &Block) -> Result<(), Trouble> {
    store.write(|t, _| {
        if has_table(t)? {
            t.execute("UPDATE shown SET times='' WHERE account=?1 AND calendar=?2 AND block=?3", [&*b.calendar.account, &*b.calendar.id, &*b.id])?;
        }
        Ok(((), false))
    })
}

fn choose(store: &Store, work: impl FnOnce(&mut Vec<Choice>, &Transaction) -> Result<(), Trouble>) -> Result<(), Trouble> {
    store.write(|t, _| {
        let kept: Option<String> = t.query_row("SELECT value FROM meta WHERE key=?1", [CHOICES], |r| r.get(0)).optional()?;
        let was = read(kept.as_deref());
        let mut all = was.clone();
        work(&mut all, t)?;
        if all == was {
            return Ok(((), false));
        }
        t.execute("INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=?2", [CHOICES, &serde_json::to_string(&all).unwrap_or_default()])?;
        Ok(((), true))
    })
}

fn forget(t: &Transaction, from: &CalId, into: &CalId) -> Result<(), Trouble> {
    if has_table(t)? {
        t.execute("DELETE FROM shown WHERE account=?1 AND calendar=?2 AND source=?3", [&*into.account, &*into.id, &from.key()])?;
    }
    Ok(())
}

/// Does such a step. The blocks follow with [`run`].
pub fn turn(store: &Store, to: &Turn) -> Result<Done, Trouble> {
    choose(store, |all, t| {
        let there = all.iter().position(|c| c.is(&to.from, &to.into));
        match (to.on, there) {
            (true, _) => {
                all.retain(|c| !c.is(&to.from, &to.into));
                all.push(Choice::of(&to.from, &to.into, to.hours));
                if to.anew {
                    forget(t, &to.from, &to.into)?;
                }
            }
            (false, Some(i)) if to.keep => {
                all.remove(i);
                forget(t, &to.from, &to.into)?;
            }
            (false, Some(i)) => (all[i].ends, all[i].asks) = (true, 0),
            (false, None) => {}
        }
        Ok(())
    })?;
    Ok(Done::turned(to.clone()))
}

/// The person says that more than [`A_DAY`] may change.
pub fn go_on(store: &Store, from: &CalId, into: &CalId) -> Result<(), Trouble> {
    choose(store, |all, _| {
        all.iter_mut().filter(|c| c.is(from, into)).for_each(|c| (c.begins, c.asks) = (true, 0));
        Ok(())
    })
}

// Which events have one.

/// Whether an event takes the person's time, whenever it is.
fn takes(e: &Event) -> bool {
    let comes = match e.reply {
        Some(Reply::No) => false,
        // (Who invites others comes, whatever a server says of them.)
        Some(Reply::Waiting) => e.organiser.as_ref().is_some_and(|o| o.me),
        _ => true,
    };
    e.block.is_none() && e.kind == Kind::Ordinary && e.status != Status::Cancelled && !e.free && comes && e.lasts() > 0
}

/// The ID of the block for an event, the same on every computer. `day`: one
/// day of a series that has a block of its own.
pub(crate) fn id_of(uid: &str, day: Option<&When>) -> String {
    texts::letters(&format!("busy {uid}{}", suffix(day)))
}

fn suffix(day: Option<&When>) -> String {
    day.map(|d| change::day_id("", d)).unwrap_or_default()
}

fn key_of(uid: &str, day: Option<&When>) -> String {
    format!("{:016x}{}", sign(uid), suffix(day))
}

/// An event that should have a block.
struct Want {
    /// For which of the choices.
    of: usize,
    event: Arc<Event>,
    day: Option<When>,
    times: Times,
    next: i64,
}

impl Want {
    fn id(&self) -> String {
        id_of(&self.event.uid, self.day.as_ref())
    }
}

/// What there is to look at for the blocks in one calendar.
struct Look<'a> {
    book: &'a Book,
    into: &'a CalId,
    there: &'a Arc<Events>,
    now: i64,
    viewer: TimeZone,
    clock: &'a Zoned,
    /// Worked out when it is first asked for: it takes a while.
    within: OnceCell<Within>,
    own: OnceCell<HashSet<Id>>,
    busy: OnceCell<HashSet<(i64, i64, bool, u64)>>,
}

impl<'a> Look<'a> {
    fn at(book: &'a Book, into: &'a CalId, now: &'a Zoned) -> Option<Look<'a>> {
        let there = book.events(into)?;
        let (own, busy, within) = (OnceCell::new(), OnceCell::new(), OnceCell::new());
        Some(Look { book, into, there, now: now.timestamp().as_second(), viewer: now.time_zone().clone(), clock: now, own, busy, within })
    }

    fn counts(&self, hours: bool) -> Counts<'_> {
        Counts { takes: &takes, within: hours.then(|| self.within.get_or_init(|| Within::new(self.book.hours(), self.clock))), viewer: &self.viewer }
    }

    /// Whether the other account has an event itself.
    fn has_itself(&self, uid: &Id) -> bool {
        let its = |e: &&Arc<Event>| e.block.is_none() && e.status != Status::Cancelled && e.reply != Some(Reply::No) && e.series.is_none();
        self.own.get_or_init(|| self.there.all.values().filter(its).map(|e| e.uid.clone()).collect()).contains(uid)
    }

    /// The times of an event, and of the days of it that count by themselves.
    fn times(&self, from: &Events, e: &Arc<Event>, hours: bool) -> (Option<Times>, Vec<(When, Times)>) {
        let c = self.counts(hours);
        match from.series.get(&e.id) {
            Some(s) => Times::of(s, &c),
            None => (Times::once(e, &c), Vec::new()),
        }
    }

    /// The events of a choice that should have a block, whether they have one
    /// or not.
    fn wants(&self, n: usize, from: &CalId, hours: bool, all: &mut BTreeMap<String, Want>) {
        let Some(events) = self.book.events(from) else { return };
        let mut put = |event: &Arc<Event>, day: Option<When>, times: Times| {
            let Some(next) = times.next(self.now, &self.viewer) else { return };
            if !self.has_itself(&event.uid) {
                all.entry(key_of(&event.uid, day.as_ref())).or_insert_with(|| Want { of: n, event: event.clone(), day, times, next });
            }
        };
        let far = i64::MAX / 4;
        for e in events.single_between(self.now, far) {
            // (A day of a series that isn't here: there can be more of them.)
            let day = e.series.as_ref().and(e.original.clone());
            if let Some(times) = Times::once(e, &self.counts(hours)) {
                put(e, day, times);
            }
        }
        for s in events.series_between(self.now, far) {
            let (whole, alone) = self.times(events, &s.of, hours);
            if let Some(times) = whole {
                put(&s.of, None, times);
            }
            for (day, times) in alone {
                put(&s.of, Some(day), times);
            }
        }
    }

    /// Whether something else takes the person's time there already, at the
    /// very times of an event. That needs no block, and so a program that
    /// copies blocks back calls for no more of them.
    fn is_taken(&self, w: &Want) -> bool {
        let number = sign(&w.event.uid);
        let busy = |e: &Event| e.status != Status::Cancelled && !e.free && e.reply != Some(Reply::No);
        let at = |t: i64| Timestamp::from_second(t).unwrap_or(Timestamp::MAX).to_zoned(self.viewer.clone());
        let find = |from: i64, to: i64| {
            let mut found = Vec::new();
            of_calendar(self.there, [0; 3], &at(from), &at(to), &busy, &mut found);
            found.into_iter().map(|h| (h.start.timestamp().as_second(), h.end.timestamp().as_second(), h.all_day, h.event.block.unwrap_or(0))).collect::<HashSet<_>>()
        };
        let far = self.now + SOME_DAYS * 24 * 3600;
        let soon = self.busy.get_or_init(|| find(self.now, far));
        let times = w.times.coming(self.now, SOME_DAYS, &self.viewer);
        !times.is_empty()
            && times.iter().all(|t| {
                let is = |x: &(i64, i64, bool, u64)| (x.0, x.1, x.2) == *t && x.3 != number;
                if t.1 <= far { soon.iter().any(is) } else { find(t.0, t.1).iter().any(is) }
            })
    }

    /// When a block has a day to come.
    fn next_of(&self, b: &Event) -> Option<i64> {
        let of = |s: &Series| shape::plain(s, &self.viewer)?.next(self.now, &self.viewer);
        match self.there.series.get(&b.id) {
            Some(s) => of(s),
            None => {
                let at = |w: &When| w.moment(&self.viewer).timestamp().as_second();
                (at(&b.end) > self.now).then(|| at(&b.start))
            }
        }
    }

    /// What is written down with a block beside its times: the days that it
    /// has too many. (Once they are gone it is another word.)
    fn strays(&self, b: &Event) -> String {
        let Some(s) = self.there.series.get(&b.id).filter(|s| !s.days.is_empty()) else { return String::new() };
        shape::strays(s, self.now, &self.viewer).map(|d| format!(" {}", d.id)).collect()
    }

    /// Whether an event has no day to come, whatever it is about.
    fn is_over(&self, from: &Events, e: &Arc<Event>) -> bool {
        let day = e.series.as_ref().and_then(|s| from.series.get(s));
        match from.series.get(&e.id).or(day) {
            Some(s) => shape::plain(s, &self.viewer).is_none_or(|t| t.next(self.now, &self.viewer).is_none()),
            None => e.end.moment(&self.viewer).timestamp().as_second() <= self.now,
        }
    }

    /// The changes of an event or of one of its days that wait.
    fn waits(&self, calendar: &CalId, id: &Id) -> Vec<&Waiting> {
        let of = |w: &&Waiting| w.change.calendar == *calendar && (*w.change.event == **id || w.change.series() == Some(id));
        self.book.waiting.iter().filter(of).collect()
    }
}

/// What is to be done for one event.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Make { id: String, number: u64, times: Times },
    Follow { block: Id, times: Times },
    Away { block: Id },
    /// Lets go of what was refused, or of what hasn't gone yet, and looks
    /// again.
    Again { ns: Vec<i64> },
}

struct Todo {
    of: usize,
    at: i64,
    step: Step,
    note: (String, Option<Row>),
}

#[derive(Default)]
struct Plan {
    todo: Vec<Todo>,
    /// Where nothing is to be done but to write it down.
    notes: Vec<(String, Option<Row>)>,
}

/// What differs between the blocks in a calendar and those that should be
/// there. `all`: the choices for it. Of those that aren't `ready` nothing is
/// known now, and what they made stays. `gone`: whether a server said that an
/// event was deleted.
fn plan(look: &Look, all: &[Choice], ready: &[bool], rows: &Rows, gone: &dyn Fn(&CalId, &str) -> bool) -> Plan {
    let mut out = Plan::default();
    let mut wants = BTreeMap::new();
    for (n, c) in all.iter().enumerate().filter(|(n, c)| ready[*n] && !c.ends) {
        look.wants(n, &c.from, c.hours, &mut wants);
    }
    let of_choice = |source: &CalId| all.iter().enumerate().position(|(n, c)| ready[n] && c.from == *source);
    let live = |id: &Id| look.there.all.get(id).filter(|b| b.block.is_some() && b.status != Status::Cancelled && b.series.is_none());
    // (One that someone was invited to isn't ours any more.)
    let ours = |b: &Event| b.whole && b.guests.is_empty();
    let mut used: HashSet<Id> = HashSet::new();
    let of_days: HashSet<Id> = wants.values().filter(|w| w.day.is_some()).map(|w| w.id().into()).chain(rows.iter().filter(|(k, _)| k.contains('_')).map(|(_, r)| r.block.clone())).collect();

    for (key, w) in &wants {
        let (number, derived) = (sign(&w.event.uid), w.id());
        let row = rows.get(key);
        let mut blocks: Vec<&Arc<Event>> = match &w.day {
            Some(_) => [row.map(|r| r.block.clone()), Some(Id::from(derived.as_str()))].iter().flatten().filter_map(live).collect(),
            None => look.there.blocks(number).filter(|id| !of_days.contains(*id)).filter_map(live).collect(),
        };
        // (One that the person made counts first, then the one that every
        // computer would make.)
        blocks.sort_by_key(|b| (ours(b), row.is_none_or(|r| r.block != b.id), *b.id != *derived, b.id.clone()));
        blocks.dedup_by_key(|b| b.id.clone());
        used.extend(blocks.iter().map(|b| b.id.clone()));
        let source = &all[w.of].from;
        // What the person is still changing is looked at when it has gone.
        if !look.waits(source, &w.event.id).is_empty() {
            continue;
        }
        let text = w.times.text();
        let noted = |block: &str| (key.clone(), Some(Row { source: source.clone(), event: w.event.id.clone(), block: block.into(), times: text.clone(), ends: w.next.max(look.now) }));
        // (The event went to another calendar that shows as busy here.)
        let same_event = row.is_none_or(|r| r.source == *source && r.event == w.event.id);
        let Some(b) = blocks.first() else {
            match row {
                // It was there and somebody took it away: not this one.
                Some(r) if !same_event => out.notes.push((key.clone(), Some(Row { source: source.clone(), event: w.event.id.clone(), ..r.clone() }))),
                Some(_) => {}
                // (One that goes just now is made again when it is gone.)
                None if !look.waits(look.into, &derived.as_str().into()).is_empty() || look.is_taken(w) => {}
                None => out.todo.push(Todo { of: w.of, at: w.next, note: noted(&derived), step: Step::Make { id: derived, number, times: w.times.clone() } }),
            }
            continue;
        };
        let text = text + &look.strays(b);
        let noted = |block: &str| (key.clone(), Some(Row { source: source.clone(), event: w.event.id.clone(), block: block.into(), times: text.clone(), ends: w.next.max(look.now) }));
        let waits = look.waits(look.into, &b.id);
        if waits.iter().any(|w| w.held == Held::Waits) {
            continue;
        }
        let same = same_event && row.is_some_and(|r| r.times == text && r.block == b.id);
        if !waits.is_empty() {
            // (What was refused isn't tried again before its event changes.)
            if !same && ours(b) {
                let made = waits.iter().any(|w| matches!(w.change.what, Do::Make { .. }));
                let note = if made { (key.clone(), None) } else { (key.clone(), Some(Row { times: String::new(), ..noted(&b.id).1.expect("just made") })) };
                out.todo.push(Todo { of: w.of, at: w.next, note, step: Step::Again { ns: waits.iter().map(|w| w.n).collect() } });
            }
            continue;
        }
        if !same {
            if ours(b) {
                out.todo.push(Todo { of: w.of, at: w.next.min(look.next_of(b).unwrap_or(i64::MAX)), note: noted(&b.id), step: Step::Follow { block: b.id.clone(), times: w.times.clone() } });
            } else {
                out.notes.push(noted(&b.id));
            }
        }
        // Two computers can have made one each.
        for double in blocks[1..].iter().filter(|b| ours(b) && look.waits(look.into, &b.id).is_empty()) {
            if let Some(at) = look.next_of(double) {
                out.todo.push(Todo { of: w.of, at, note: noted(&b.id), step: Step::Away { block: double.id.clone() } });
            }
        }
    }

    // Events that need none any more.
    let away = |of: usize, key: String, b: Option<&Arc<Event>>, out: &mut Plan| {
        let Some(b) = b.filter(|b| ours(b)) else { return out.notes.push((key, None)) };
        let waits = look.waits(look.into, &b.id);
        if !waits.is_empty() {
            // (Those that never went leave no trace, when the person takes the
            // whole of it back.)
            let still = waits.iter().all(|w| w.tries == 0 || w.held != Held::Waits);
            if still && (all[of].ends || waits.iter().any(|w| w.held != Held::Waits)) {
                out.todo.push(Todo { of, at: look.now, note: (key.clone(), rows.get(&key).cloned()), step: Step::Again { ns: waits.iter().map(|w| w.n).collect() } });
            }
            return;
        }
        match look.next_of(b) {
            Some(at) => out.todo.push(Todo { of, at, note: (key, None), step: Step::Away { block: b.id.clone() } }),
            None => out.notes.push((key, None)),
        }
    };
    let mut left: Vec<(&String, &Row)> = rows.iter().filter(|(k, _)| !wants.contains_key(*k)).collect();
    left.sort_by_key(|(k, _)| *k);
    for (key, row) in left {
        used.insert(row.block.clone());
        let Some(of) = of_choice(&row.source) else { continue };
        let Some(events) = look.book.events(&row.source) else { continue };
        let block = live(&row.block);
        let ended = all[of].ends;
        match events.all.get(&row.event) {
            Some(e) if !look.waits(&row.source, &e.id).is_empty() && !ended => {}
            // (It is over. That it was left out still counts, should it get
            // another time.)
            Some(e) if !ended && look.now - row.ends < KEPT && look.is_over(events, e) && block.is_none_or(|b| look.next_of(b).is_none()) => {}
            Some(_) => away(of, key.clone(), block, &mut out),
            None if ended || gone(&row.source, &row.event) => away(of, key.clone(), block, &mut out),
            // It isn't here, and no server said why.
            None => {}
        }
    }

    // Blocks that nothing was written down about: by their number.
    let lone: HashMap<u64, &Arc<Event>> = look.there.all.values().filter(|b| ours(b) && b.series.is_none() && !used.contains(&b.id) && b.status != Status::Cancelled).filter_map(|b| Some((b.block?, b))).collect();
    if !lone.is_empty() {
        for (n, c) in all.iter().enumerate().filter(|(n, _)| ready[*n]) {
            let events = look.book.events(&c.from).into_iter().flat_map(|e| e.all.values()).filter(|e| e.block.is_none() && e.series.is_none());
            let mut seen = HashSet::new();
            for e in events {
                let number = sign(&e.uid);
                if let Some(b) = lone.get(&number).filter(|_| seen.insert(number))
                    && look.waits(&c.from, &e.id).is_empty()
                    && look.next_of(b).is_some()
                {
                    away(n, key_of(&e.uid, None), Some(b), &mut out);
                }
            }
        }
    }
    out.todo.sort_by(|a, b| (a.at, &a.note.0).cmp(&(b.at, &b.note.0)));
    out
}

/// How many events a calendar would show as busy in another from now on.
pub fn count(book: &Book, from: &CalId, into: &CalId, hours: bool, now: &Zoned) -> usize {
    let Some(look) = Look::at(book, into, now) else { return 0 };
    let mut wants = BTreeMap::new();
    look.wants(0, from, hours, &mut wants);
    wants.values().filter(|w| look.there.blocks(sign(&w.event.uid)).next().is_some() || !look.is_taken(w)).count()
}

/// Whether an event should have a block by itself in a calendar, because its
/// own shows as busy there.
fn wanted(book: &Book, e: &Event, into: &CalId, now: &Zoned) -> Option<(String, Want)> {
    let c = choices(book).into_iter().find(|c| c.is(&e.calendar, into))?;
    let look = Look::at(book, into, now)?;
    let mut wants = BTreeMap::new();
    look.wants(0, &c.from, c.hours, &mut wants);
    let key = key_of(&e.uid, None);
    wants.into_iter().find(|(k, w)| *k == key || w.day.is_some() && w.event.id == e.id)
}

/// The block that an event would have by itself, made once more: the person
/// left it out, and wants it again. None: it isn't one of those.
pub fn again(book: &Book, e: &Event, into: &CalId, title: &str, now: &Zoned) -> Option<Act> {
    let series = e.series.as_ref().and_then(|s| book.event(&e.calendar, s)).map_or(e, |s| s);
    let (_, w) = wanted(book, series, into, now)?;
    let shape = w.times.from(now.timestamp().as_second(), now.time_zone())?;
    Some(shape::made(into, &w.id(), busy::marks(sign(&w.event.uid), true), title, &shape))
}

/// Blocks of whole calendars that a server refused: into which calendar, and
/// their changes.
pub fn refused(book: &Book) -> Vec<(CalId, Vec<i64>)> {
    let mut all: BTreeMap<CalId, Vec<i64>> = BTreeMap::new();
    for w in book.waiting.iter().filter(|w| w.held != Held::Waits && w.change.own) {
        all.entry(w.change.calendar.clone()).or_default().push(w.n);
    }
    all.into_iter().collect()
}

/// Whether enough is known of a calendar and its account to go by it.
fn is_fresh(book: &Book, c: &CalId, now: i64) -> bool {
    let account = book.account(&c.account).is_some_and(|a| a.account.allowed && a.state.why.is_none() && a.state.synced.is_some_and(|t| (now - t).abs() <= FRESH));
    account && book.calendar(c).is_some_and(|c| !c.closed) && book.events(c).is_some_and(|e| e.read)
}

/// What [`run`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ran {
    /// Something changed in the copy.
    pub did: bool,
    /// There is more to do as soon as the copy is read again.
    pub more: bool,
    /// Something couldn't be looked at now: after the next round then.
    pub later: bool,
}

impl Ran {
    const LATER: Ran = Ran { did: false, more: false, later: true };
}

/// Brings the blocks up to date, a few at a time. `title` is all that a block
/// says. `book` is the copy as it is now.
pub fn run(store: &Store, book: &Book, title: &str, now: &Zoned) -> Result<Ran, Trouble> {
    let all = read(book.meta.get(CHOICES).map(String::as_str));
    let mode = Mode::of(store)?;
    if all.is_empty() || mode == Mode::ReadOnly {
        return Ok(Ran::default());
    }
    let Some(_lock) = store.sync_lock(LOCK)? else { return Ok(Ran::LATER) };
    // (Another program may have done it just before.)
    if store.read(|t| Ok(t.query_row("SELECT value FROM meta WHERE key='change'", [], |r| r.get::<_, String>(0)).optional()?))?.and_then(|c| c.parse().ok()) != Some(book.read_to()) {
        return Ok(Ran { more: true, ..Ran::default() });
    }
    let mut ran = Ran::default();
    let mut intos: Vec<&CalId> = all.iter().map(|c| &c.into).collect();
    intos.sort_unstable();
    intos.dedup();
    for into in intos {
        let r = one(store, book, into, all.iter().filter(|c| c.into == *into).cloned().collect(), &mode, title, now)?;
        ran = Ran { did: ran.did || r.did, more: ran.more || r.more, later: ran.later || r.later };
    }
    Ok(ran)
}

fn one(store: &Store, book: &Book, into: &CalId, mut all: Vec<Choice>, mode: &Mode, title: &str, now: &Zoned) -> Result<Ran, Trouble> {
    let (t, viewer) = (now.timestamp().as_second(), now.time_zone());
    let was = all.clone();
    let writes = book.calendar(into).is_some_and(|c| c.access >= Access::Write) && mode.takes(into);
    let ready: Vec<bool> = all.iter().map(|c| is_fresh(book, &c.from, t)).collect();
    let (Some(look), true) = (Look::at(book, into, now), writes && is_fresh(book, into, t) && ready.contains(&true)) else { return Ok(Ran::LATER) };
    let rows = rows(store, into)?;
    let gone = |c: &CalId, id: &str| store.standing(c, id).ok().flatten() == Some(Standing::Gone);
    let Plan { mut todo, notes } = plan(&look, &all, &ready, &rows, &gone);

    // More than some in a day the person has to have seen.
    let today = now.date().to_string();
    for (n, c) in all.iter_mut().enumerate().filter(|(n, _)| ready[*n]) {
        if c.day != today {
            (c.day, c.count) = (today.clone(), 0);
        }
        let of = todo.iter().filter(|d| d.of == n && !matches!(d.step, Step::Again { .. })).count() as u32;
        c.asks = if !c.begins && !c.ends && c.count + of > A_DAY { of } else { 0 };
    }
    todo.retain(|d| all[d.of].asks == 0);

    let (mut waits, mut refused) = (0, 0);
    for w in book.waiting.iter().filter(|w| w.change.calendar == *into && w.change.own) {
        if w.held == Held::Waits { waits += 1 } else { refused += 1 }
    }
    let mut ran = Ran { later: ready.contains(&false), ..Ran::default() };
    let mut act: Act = Vec::new();
    let mut noted = notes;
    let mut done = vec![0_u32; all.len()];
    let mut open = vec![false; all.len()];
    for d in todo {
        open[d.of] = true;
        if let Step::Again { ns } = &d.step {
            if store.let_go(ns)? {
                noted.push(d.note);
                (ran.did, ran.more) = (true, true);
            }
            continue;
        }
        if waits + done.iter().sum::<u32>() as usize >= AT_ONCE || refused >= REFUSED {
            continue;
        }
        let made = match &d.step {
            Step::Make { id, number, times } => times.from(t, viewer).map(|s| shape::made(into, id, busy::marks(*number, true), title, &s)).ok_or(No::Gone),
            Step::Follow { block, times } => shape::follow(store, into, block, times, t, viewer),
            Step::Away { block } => shape::away(store, into, block, t, viewer),
            Step::Again { .. } => continue,
        };
        let made = match made {
            Ok(made) => made,
            Err(No::Store(e)) => return Err(e),
            Err(why) => {
                tracing::info!("a block stays as it is: {why:?}");
                continue;
            }
        };
        if !made.iter().all(|c| mode.allows(c)) {
            continue;
        }
        let mut note = d.note;
        // (One that was taken away before comes back, perhaps with days that
        // were changed then: it is looked at once more.)
        if let (Step::Make { id, .. }, Some(row)) = (&d.step, &mut note.1)
            && store.standing(into, id)?.is_some()
        {
            row.times = String::new();
        }
        noted.push(note);
        if made.is_empty() {
            continue;
        }
        done[d.of] += 1;
        let n = act.len();
        act.extend(made.into_iter().map(|c| Change { needs: c.needs.map(|x| x + n), what: ours_wins(c.what), own: true, ..c }));
    }
    if !act.is_empty() {
        store.put(&act)?;
        ran.did = true;
    }
    // (After the changes: without these the blocks are found by their marks.)
    note(store, into, &noted)?;

    for (n, c) in all.iter_mut().enumerate().filter(|(n, _)| ready[*n]) {
        if c.begins && !open[n] {
            c.begins = false;
        } else if !c.begins && !c.ends {
            c.count += done[n];
        }
    }
    if all != was || all.iter().enumerate().any(|(n, c)| c.ends && !open[n] && ready[n]) {
        choose(store, |kept, t| {
            for (n, (c, was)) in all.iter().zip(&was).enumerate() {
                // (What the person chose meanwhile stands.)
                let Some(i) = kept.iter().position(|k| k == was) else { continue };
                if c.ends && ready[n] && !open[n] && waits == 0 {
                    kept.remove(i);
                    forget(t, &c.from, into)?;
                } else {
                    kept[i] = c.clone();
                }
            }
            Ok(())
        })?;
    }
    Ok(ran)
}

/// A block says what its event says, whatever someone else made of the block.
fn ours_wins(what: Do) -> Do {
    match what {
        Do::Edit { to, day, lost, .. } => Do::Edit { to, was: Parts::new(), day, lost },
        other => other,
    }
}

/// Whether blocks can be made in a calendar for one of these accounts.
pub fn may(book: &Book, from: &CalId, into: &CalId) -> bool {
    from.account != into.account && book.calendar(into).is_some_and(|c| c.primary && c.access >= Access::Write && !c.closed) && (is_google(into) || !into.id.is_empty())
}
