//! What happens between two moments, as a person sees it: series worked
//! out into days, and an event that is in two calendars once.

use std::{collections::HashMap, sync::Arc};

use jiff::{ToSpan as _, Zoned, civil::Date, tz::TimeZone};
use olo_calendar::event::occurrences;

use crate::{
    book::{Book, Events},
    change::Parts,
    model::{Access, CalId, Calendar, Event, Kind, Reply, Rgb, Status},
    status,
};

/// An event at one of its times.
#[derive(Debug, Clone, PartialEq)]
pub struct Happening {
    /// The copy that the person can do most with.
    pub event: Arc<Event>,
    /// The same event in other calendars.
    pub also: Vec<Arc<Event>>,
    /// On the person's own clock.
    pub start: Zoned,
    /// Where it ends, which isn't part of it.
    pub end: Zoned,
    pub all_day: bool,
    /// The colour of each calendar it is in.
    pub colours: Vec<Rgb>,
}

/// Which events are wanted.
pub struct Pick<'a> {
    pub calendar: &'a dyn Fn(&Calendar) -> bool,
    /// Also those the person said no to.
    pub declined: bool,
}

impl Happening {
    /// How this one is named in commands: account, calendar, event and
    /// start, "sam@example.com/sam@example.com/abc123/1799931600".
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.event.calendar.key(), self.event.id, self.start.timestamp().as_second())
    }

    /// It has a place in the hours. One of a day or longer stands above
    /// them, with the all-day events, and so does where someone works.
    pub fn in_hours(&self) -> bool {
        !self.all_day && self.event.kind != Kind::Place && self.end.timestamp().as_second() - self.start.timestamp().as_second() < 24 * 3600
    }

    pub fn first_day(&self) -> Date {
        self.start.date()
    }

    /// The last day it touches. What ends at midnight ends the day
    /// before.
    pub fn last_day(&self) -> Date {
        let end = self.end.datetime();
        let last = if end.time() == jiff::civil::Time::midnight() { end.date().yesterday().unwrap_or(end.date()) } else { end.date() };
        last.max(self.first_day())
    }

    pub fn is_over(&self, now: &Zoned) -> bool {
        // (A task that isn't done is never over.)
        if self.event.kind == Kind::Task {
            return false;
        }
        self.end <= *now && self.start < *now
    }

    pub fn is_on(&self, now: &Zoned) -> bool {
        self.start <= *now && *now < self.end
    }

    /// Whether they take each other's time.
    pub fn overlaps(&self, other: &Happening) -> bool {
        self.in_hours() && other.in_hours() && self.start < other.end && other.start < self.end
    }

    /// An event at its own time, in a calendar of this colour.
    pub fn of(event: Event, colour: Rgb, zone: &TimeZone) -> Happening {
        let (start, end) = (event.start.moment(zone), event.end.moment(zone));
        Happening { all_day: status::whole(&event, &start, &end), start, end, colours: vec![event.colour.unwrap_or(colour)], also: Vec::new(), event: Arc::new(event) }
    }

    /// The same one with parts of it changed, as it is about to be.
    pub fn with(&self, parts: &Parts, colour: Rgb) -> Happening {
        let mut event = (*self.event).clone();
        for (name, to) in parts {
            event.lay(name, to);
        }
        let mut new = self.clone();
        if parts.contains_key("when") {
            let zone = self.start.time_zone();
            (new.start, new.end) = (event.start.moment(zone), event.end.moment(zone));
            new.all_day = status::whole(&event, &new.start, &new.end);
        }
        if parts.contains_key("colorId") {
            new.colours = vec![event.colour.unwrap_or(colour)];
        }
        new.event = Arc::new(event);
        new
    }

    pub fn copies(&self) -> impl Iterator<Item = &Arc<Event>> {
        std::iter::once(&self.event).chain(&self.also)
    }
}

/// The parts of a key made by [`Happening::key`].
pub fn parse_key(key: &str) -> Option<(CalId, String, i64)> {
    let (rest, start) = key.rsplit_once('/')?;
    let (calendar, event) = rest.rsplit_once('/')?;
    Some((CalId::parse(calendar)?, event.to_owned(), start.parse().ok()?))
}

/// One calendar's events that touch the time between, before the same
/// ones of other calendars are put together. `shows` picks among them.
pub fn of_calendar(events: &Events, colour: Rgb, from: &Zoned, to: &Zoned, shows: &dyn Fn(&Event) -> bool, out: &mut Vec<Happening>) {
    let viewer = from.time_zone();
    let (near, far) = (from.timestamp().as_second(), to.timestamp().as_second());
    let mut put = |event: &Arc<Event>, start: Zoned, end: Zoned, all_day: bool| {
        if shows(event) {
            let all_day = all_day || status::whole(event, &start, &end);
            out.push(Happening { event: event.clone(), also: Vec::new(), start, end, all_day, colours: vec![event.colour.unwrap_or(colour)] });
        }
    };
    for e in events.single_between(near, far) {
        let (start, end) = (e.start.moment(viewer), e.end.moment(viewer));
        if start < *to && (end > *from || (start == end && start >= *from)) {
            put(e, start, end, e.all_day());
        }
    }
    for s in events.series_between(near, far) {
        for o in occurrences(&s.rule, &s.changed, from, to, viewer) {
            put(o.changed.map_or(&s.of, |i| &s.days[i]), o.start, o.end, o.all_day);
        }
    }
}

/// Which copy of an event stands for all: the one in the account that was
/// invited, then one that can be changed.
fn rank(c: &Calendar, e: &Event) -> u8 {
    match () {
        // (A block stands for what it isn't.)
        () if e.block.is_some() => 9,
        () if c.primary && e.reply.is_some() => 0,
        () if c.primary => 1,
        () if e.reply.is_some() && c.access >= Access::Write => 2,
        () if c.access >= Access::Write => 3,
        () => 4,
    }
}

/// Everything between two moments, in order: by start, and the longer
/// one first.
pub fn between(book: &Book, from: &Zoned, to: &Zoned, pick: &Pick) -> Vec<Happening> {
    let mut all = Vec::new();
    for c in book.calendars().filter(|c| (pick.calendar)(c)) {
        if let Some(events) = book.events(&c.id) {
            of_calendar(events, c.colour, from, to, &|e| pick.declined || e.reply != Some(Reply::No), &mut all);
        }
    }
    let mut out = merge(book, all);
    out.sort_by(|a, b| a.start.timestamp().cmp(&b.start.timestamp()).then(b.end.timestamp().cmp(&a.end.timestamp())).then_with(|| a.event.title.cmp(&b.event.title)).then_with(|| a.event.id.cmp(&b.event.id)));
    out
}

/// Where an event is that was there and that someone moved: the event itself,
/// or the same day of its series. When a series moved as a whole, that is
/// the one on the same date. None: there is no such event any more.
pub fn moved(book: &Book, was: &Event, start: &Zoned) -> Option<Happening> {
    let (events, zone) = (book.events(&was.calendar)?, start.time_zone());
    let series = was.series.as_ref().unwrap_or(&was.id);
    let day = was.original.as_ref().map_or_else(|| start.clone(), |o| o.moment(zone));
    let own = book.event(&was.calendar, &was.id).filter(|e| e.status != Status::Cancelled && e.repeat.is_empty());
    let own = own.or_else(|| events.days_of(series).find(|e| e.original.as_ref().is_some_and(|o| o.moment(zone).timestamp() == day.timestamp())));
    let there = |from: &Zoned, to: &Zoned| {
        let mut all = Vec::new();
        of_calendar(events, [0; 3], from, to, &|e| e.id == *series || e.series.as_ref() == Some(series), &mut all);
        all
    };
    if let Some(e) = own {
        if e.status == Status::Cancelled {
            return None;
        }
        let at = e.start.moment(zone);
        let all = there(&at.checked_sub(1.second()).ok()?, &at.checked_add(1.second()).ok()?);
        // (A changed day that its series left behind isn't shown.)
        if let Some(h) = all.into_iter().find(|h| h.event.id == e.id && h.start == at) {
            return Some(h);
        }
    }
    let date = day.date();
    let mut all = there(&midnight(date, zone), &midnight(date.tomorrow().ok()?, zone));
    all.retain(|h| h.start.date() == date);
    all.pop().filter(|_| all.is_empty())
}

/// The one of its series before or after this one, wherever it was moved
/// to. None: this is the first or the last.
pub fn neighbour(book: &Book, h: &Happening, after: bool, declined: bool) -> Option<Happening> {
    let wanted = |e: &Event| e.status != Status::Cancelled && (declined || e.reply != Some(Reply::No));
    let zone = h.start.time_zone();
    let now = h.start.timestamp();
    let further = |start: &Zoned| if after { start.timestamp() > now } else { start.timestamp() < now };
    let nearest = |all: Vec<Happening>| {
        let all = all.into_iter().filter(|o| further(&o.start) && wanted(&o.event));
        if after { all.min_by_key(|o| o.start.timestamp()) } else { all.max_by_key(|o| o.start.timestamp()) }
    };
    h.copies().filter(|e| e.repeats()).find_map(|e| {
        let (events, colour) = (book.events(&e.calendar)?, book.calendar(&e.calendar)?.colour);
        let id = e.series.as_ref().unwrap_or(&e.id);
        let Some(s) = events.series.get(id) else {
            // (Only some of its days are here: the person was asked for those.)
            return nearest(events.days_of(id).map(|e| Happening::of(Event::clone(e), colour, zone)).collect());
        };
        // (Most come back within weeks. What comes every few years is looked
        // for further on, and no further than its series goes.)
        [45, 400, 4 * 366, 30 * 366].into_iter().find_map(|days: i64| {
            let to = h.start.checked_add(if after { days.days() } else { -days.days() }).ok()?;
            let (from, to) = if after { (&h.start, &to) } else { (&to, &h.start) };
            let of = |o: olo_calendar::event::Occurrence| {
                let e = o.changed.map_or(&s.of, |i| &s.days[i]);
                Happening { colours: vec![e.colour.unwrap_or(colour)], event: e.clone(), also: Vec::new(), start: o.start, end: o.end, all_day: o.all_day }
            };
            nearest(occurrences(&s.rule, &s.changed, from, to, zone).into_iter().map(of).collect())
        })
    })
}

/// What waits for the person's answer, a series once, at the first of its
/// days that isn't over. An event of their own never does.
pub fn unanswered(book: &Book, now: &Zoned) -> Vec<Happening> {
    let waits = |e: &Event| e.status != Status::Cancelled && e.reply == Some(Reply::Waiting) && !e.organiser.as_ref().is_some_and(|o| o.me);
    let mut all = Vec::new();
    for c in book.calendars().filter(|c| c.access >= Access::Write && !c.closed) {
        let Some(events) = book.events(&c.id) else { continue };
        let from = now.timestamp().as_second();
        // (Forty years on is far enough.)
        for e in events.single_between(from, from + 40 * 366 * 24 * 3600).filter(|e| waits(e)) {
            let h = Happening::of(Event::clone(e), c.colour, now.time_zone());
            if !h.is_over(now) {
                all.push(h);
            }
        }
        for s in events.series_between(from, i64::MAX / 2) {
            // (Two years on there is a day of every series that goes on.)
            let far = now.checked_add(2.years()).unwrap_or_else(|_| now.clone());
            let days = || occurrences(&s.rule, &s.changed, now, &far, now.time_zone());
            let of = |o: olo_calendar::event::Occurrence, e: &Arc<Event>| Happening { event: e.clone(), also: Vec::new(), start: o.start, end: o.end, all_day: o.all_day, colours: vec![e.colour.unwrap_or(c.colour)] };
            if waits(&s.of) {
                // (A day of it that was answered says nothing of the rest.)
                all.extend(days().into_iter().find(|o| o.changed.is_none_or(|i| waits(&s.days[i]))).map(|o| of(o, &s.of)));
            } else if s.days.iter().any(|e| waits(e)) {
                all.extend(days().into_iter().filter_map(|o| o.changed.map(|i| &s.days[i]).filter(|e| waits(e)).map(|e| of(o, e))));
            }
        }
    }
    let mut out = merge(book, all);
    out.sort_by(|a, b| a.start.timestamp().cmp(&b.start.timestamp()).then_with(|| a.event.id.cmp(&b.event.id)));
    out
}

/// The same event at the same time in different calendars becomes one, and
/// so does a block with what it stands for.
fn merge(book: &Book, all: Vec<Happening>) -> Vec<Happening> {
    let mut at: HashMap<(u64, i64, bool), usize> = HashMap::new();
    let mut out: Vec<Happening> = Vec::with_capacity(all.len());
    let rank = |e: &Event| book.calendar(&e.calendar).map_or(9, |c| rank(c, e));
    for h in all {
        let key = (h.event.block.unwrap_or_else(|| crate::busy::sign(&h.event.uid)), h.start.timestamp().as_second(), h.all_day);
        match at.get(&key).copied().filter(|i| out[*i].copies().all(|e| e.calendar != h.event.calendar)) {
            Some(i) => {
                let there = &mut out[i];
                if rank(&h.event) < rank(&there.event) {
                    there.also.insert(0, std::mem::replace(&mut there.event, h.event));
                    there.colours.splice(0..0, h.colours);
                } else {
                    there.also.push(h.event);
                    there.colours.extend(h.colours);
                }
            }
            None => {
                at.insert(key, out.len());
                out.push(h);
            }
        }
    }
    for h in &mut out {
        // (Two calendars of one colour have an edge of one colour.)
        let mut seen = Vec::new();
        h.colours.retain(|c| !seen.contains(c) && (seen.push(*c), true).1);
    }
    out
}

/// Midnight at the start of a day, in the person's zone.
pub fn midnight(day: Date, zone: &TimeZone) -> Zoned {
    day.to_zoned(zone.clone()).unwrap_or_else(|_| Zoned::new(jiff::Timestamp::UNIX_EPOCH, zone.clone()))
}
