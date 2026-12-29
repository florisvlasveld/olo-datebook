//! When an event takes time, and the block that says so elsewhere
//! ([`crate::busy`]): the same times, from the first day that isn't over,
//! and nothing else.
//!
//! A block is changed where it stands. What was changed about one day of a
//! series is one day of the block, and the rest of it isn't touched.

use jiff::{
    SignedDuration, Timestamp, ToSpan as _, Zoned,
    civil::{DateTime, Weekday},
    tz::TimeZone,
};
use olo_calendar::{
    event::When,
    ical::Line,
    rrule::{Freq, Rule, Until},
};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::{
    book::{self, Series},
    busy,
    change::{self, Act, Change, Day, Do, No, Parts, Spot, Which, is_google, own_days},
    model::{CalId, Event, Status, text, when},
    people::{Hours, Span},
    store::Store,
};

/// The hours in which an event counts.
pub(crate) struct Within {
    hours: Hours,
    viewer: TimeZone,
    now: Zoned,
}

/// How far ahead is looked for a day in someone's hours. All days of the week
/// come by at every time of the year.
const AHEAD: i64 = 371;
const DAY: i64 = 24 * 3600;

impl Within {
    pub fn new(hours: Hours, now: &Zoned) -> Within {
        Within { hours, viewer: now.time_zone().clone(), now: now.clone() }
    }

    /// Whether a part of this time is in them.
    fn has(&self, (from, to): Span) -> bool {
        // (Every day of the week is in the first eight.)
        let to = to.min(from + 8 * DAY);
        let day = |t: i64| Timestamp::from_second(t).map(|t| t.to_zoned(self.viewer.clone()).date());
        let (Ok(a), Ok(b)) = (day(from), day(to)) else { return false };
        self.hours.spans(a, b, &self.viewer).iter().any(|s| s.0 < to && from < s.1)
    }
}

/// A moment as a number: days are at midnight in Greenwich, so that the same
/// day is the same number everywhere.
fn mark(w: &When) -> i64 {
    match w {
        When::Zoned(z) => z.timestamp().as_second(),
        other => other.local().to_zoned(TimeZone::UTC).map_or(0, |z| z.timestamp().as_second()),
    }
}

fn seconds(w: &When, viewer: &TimeZone) -> i64 {
    w.moment(viewer).timestamp().as_second()
}

/// A time as every server can have it: a floating one is on the person's own
/// clock, and so is one in a zone without a name.
fn fixed(w: &When, viewer: &TimeZone) -> When {
    match w {
        When::Zoned(z) if z.time_zone().iana_name().is_some() => w.clone(),
        When::Date(_) => w.clone(),
        other => When::Zoned(other.moment(viewer)),
    }
}

/// A day of a series on the clock of the series. None: they are of another
/// kind.
fn as_in(series: &When, w: &When, viewer: &TimeZone) -> Option<When> {
    match (series, w) {
        (When::Zoned(_), When::Date(_)) => None,
        (When::Zoned(s), other) => Some(When::Zoned(other.moment(viewer).with_time_zone(s.time_zone().clone()))),
        (_, When::Date(d)) => Some(When::Date(*d)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Often {
    Once,
    /// With its last day, if it has one, and never with a number of times.
    Rule(Rule),
    /// One that can't be worked out: its lines as they are.
    Words(Vec<String>),
}

/// The times of an event that count.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Times {
    start: When,
    end: When,
    often: Often,
    /// Days beside the rule.
    more: Vec<When>,
    /// Days of the series that don't count.
    out: Vec<When>,
    /// Days at another time: which, and from when to when.
    moved: Vec<(When, When, When)>,
}

/// The same from some day on, as an event has it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    pub start: When,
    pub end: When,
    pub lines: Vec<String>,
    pub out: Vec<When>,
    pub moved: Vec<(When, When, When)>,
}

/// Whether an event counts, days of a series each by themselves.
pub(crate) struct Counts<'a> {
    pub takes: &'a dyn Fn(&Event) -> bool,
    pub within: Option<&'a Within>,
    pub viewer: &'a TimeZone,
}

/// The times that are left of a rule, at the kind of time of its series.
fn until(start: &When, u: Until) -> Until {
    let date = |s: i64| Timestamp::from_second(s).map(|t| t.to_zoned(TimeZone::UTC).date()).unwrap_or(jiff::civil::Date::MAX);
    match (start, u) {
        (When::Date(_), Until::Date(d)) => Until::Date(d),
        (When::Date(_), Until::Local(t)) => Until::Date(t.date()),
        (When::Date(_), Until::Instant(s)) => Until::Date(date(s)),
        (_, Until::Date(d)) => Until::Instant(mark(&start.at(d.at(23, 59, 59, 0)))),
        (_, Until::Local(t)) => Until::Instant(mark(&start.at(t))),
        (_, u) => u,
    }
}

/// The rule's own days from `near` on, and its first.
fn starts<'a>(rule: &'a Rule, start: &'a When, near: DateTime) -> impl Iterator<Item = When> + 'a {
    let last = rule.until;
    let ended = move |t: DateTime| match last {
        Some(Until::Date(d)) => t.date() > d,
        Some(Until::Local(u)) => t > u,
        Some(Until::Instant(s)) => mark(&start.at(t)) > s,
        None => false,
    };
    rule.starts_from(start.local(), near, ended).map(|t| start.at(t))
}

/// The last day that a rule allows, on the clock of its series.
fn last_day(start: &When, r: &Rule) -> Option<jiff::civil::Date> {
    Some(match r.until? {
        Until::Date(d) => d,
        Until::Local(t) => t.date(),
        Until::Instant(s) => {
            let zone = if let When::Zoned(z) = start { z.time_zone().clone() } else { TimeZone::UTC };
            let t = Timestamp::from_second(s).ok()?.to_zoned(zone).datetime();
            if t.time() < start.local().time() { t.date().yesterday().ok()? } else { t.date() }
        }
    })
}

/// Whether two rules have the same days. (A last day can be written in more
/// ways than one.)
fn same_rule(start: &When, a: &Rule, b: &Rule) -> bool {
    let plain = |r: &Rule| {
        let mut r = Rule { until: None, ..r.clone() };
        r.by_day.sort_by_key(|d| (d.0, d.1.to_monday_zero_offset()));
        r.by_month_day.sort_unstable();
        r.by_month.sort_unstable();
        r
    };
    plain(a) == plain(b) && last_day(start, a) == last_day(start, b)
}

impl Times {
    /// Those of an event that happens once.
    pub fn once(e: &Event, c: &Counts) -> Option<Times> {
        let (start, end) = (fixed(&e.start, c.viewer), fixed(&e.end, c.viewer));
        let t = (seconds(&start, c.viewer), seconds(&end, c.viewer));
        ((c.takes)(e) && c.within.is_none_or(|w| w.has(t))).then(|| Times { start, end, often: Often::Once, more: Vec::new(), out: Vec::new(), moved: Vec::new() })
    }

    /// Those of a series, and the days of it that count by themselves: the
    /// person said yes to that day alone, or it was moved to where the series
    /// has none.
    pub fn of(s: &Series, c: &Counts) -> (Option<Times>, Vec<(When, Times)>) {
        let all = Times::series(s, c);
        let is_in = |o: &When| all.as_ref().is_some_and(|t| t.has_day(o));
        let alone = s.days.iter().filter(|d| d.status != Status::Cancelled).filter_map(|d| {
            let o = d.original.as_ref()?;
            let at = as_in(&fixed(&s.of.start, c.viewer), o, c.viewer).unwrap_or_else(|| o.clone());
            (!is_in(&at)).then(|| Times::once(d, c)).flatten().map(|t| (at, t))
        });
        let alone = alone.collect();
        (all, alone)
    }

    fn series(s: &Series, c: &Counts) -> Option<Times> {
        let e = &s.of;
        let (mut start, mut end) = (fixed(&e.start, c.viewer), fixed(&e.end, c.viewer));
        if !(c.takes)(e) {
            return None;
        }
        let ends = |at: &When| change::after(at, &start, &end);
        let fits = |a: &When, b: &When| c.within.is_none_or(|w| w.has((seconds(a, c.viewer), seconds(b, c.viewer))));
        let words = || e.repeat.iter().filter(|l| Line::parse(l).is_some_and(|l| l.name.eq_ignore_ascii_case("RRULE"))).cloned().collect::<Vec<_>>();
        let often = match &s.rule.rule {
            None if words().is_empty() => Often::Once,
            None => Often::Words(e.repeat.clone()),
            Some(r) => {
                let mut r = r.clone();
                // (A number of times is counted from the first day, and a
                // block begins later.)
                if let Some(n) = r.count.take() {
                    r.until = if n > book::MOST_COUNTED { None } else { Rule { count: Some(n), ..r.clone() }.starts(start.local(), |_| false).last().map(Until::Local) };
                }
                r.until = r.until.map(|u| until(&start, u));
                let (r, first) = self::limited(r, &start, &ends, c)?;
                if let Some(first) = first {
                    (end, start) = (change::after(&first, &start, &end), first);
                }
                Often::Rule(r)
            }
        };
        let ends = |at: &When| change::after(at, &start, &end);
        let read = |all: &[When]| all.iter().filter_map(|w| as_in(&start, w, c.viewer)).collect::<Vec<_>>();
        let mut t = Times { more: Vec::new(), out: read(&s.rule.exdates), moved: Vec::new(), often, start: start.clone(), end: end.clone() };
        if matches!(t.often, Often::Words(_)) {
            (t.out, t.more) = (Vec::new(), Vec::new());
        } else {
            t.more = read(&s.rule.rdates).into_iter().filter(|w| fits(w, &ends(w))).collect();
        }
        for d in &s.days {
            let Some(o) = d.original.as_ref().and_then(|o| as_in(&start, o, c.viewer)).filter(|o| t.has_day(o)) else { continue };
            let (a, b) = (fixed(&d.start, c.viewer), fixed(&d.end, c.viewer));
            if d.status == Status::Cancelled || !(c.takes)(d) || !fits(&a, &b) {
                t.out.push(o);
            } else if (mark(&a), mark(&b), a.is_date()) != (mark(&o), mark(&ends(&o)), o.is_date()) {
                t.moved.push((o, a, b));
            }
        }
        t.out.sort_by_key(mark);
        t.out.dedup_by_key(|w| mark(w));
        t.more.retain(|w| !t.out.iter().any(|o| mark(o) == mark(w)));
        t.moved.sort_by_key(|m| mark(&m.0));
        Some(t)
    }

    fn end_of(&self, at: &When) -> When {
        change::after(at, &self.start, &self.end)
    }

    /// Whether the series has a day then, whatever was changed about it.
    fn has_day(&self, o: &When) -> bool {
        let n = mark(o);
        if o.is_date() != self.start.is_date() {
            return false;
        }
        self.more.iter().any(|w| mark(w) == n)
            || match &self.often {
                Often::Once => n == mark(&self.start),
                Often::Words(_) => true,
                Often::Rule(r) => starts(r, &self.start, o.local()).take_while(|s| mark(s) <= n).any(|s| mark(&s) == n),
            }
    }

    /// The days from about a moment on, with the time each is at, before
    /// those that don't count are taken out.
    fn near(&self, near: i64) -> impl Iterator<Item = (When, When, When)> + '_ {
        let lasts = mark(&self.end) - mark(&self.start);
        let local = Timestamp::from_second(near).map(|t| t.to_zoned(TimeZone::UTC).datetime()).unwrap_or(DateTime::MIN);
        // (Two clocks are never further apart.)
        let local = local.checked_sub(SignedDuration::from_secs(lasts.max(0) + 2 * DAY)).unwrap_or(DateTime::MIN);
        let of_rule: Box<dyn Iterator<Item = When>> = match &self.often {
            Often::Rule(r) => Box::new(starts(r, &self.start, local)),
            _ => Box::new(std::iter::once(self.start.clone())),
        };
        of_rule.map(|o| match self.moved.iter().find(|m| mark(&m.0) == mark(&o)) {
            Some(m) => m.clone(),
            None => (o.clone(), o.clone(), self.end_of(&o)),
        })
    }

    fn is_out(&self, o: &When) -> bool {
        self.out.iter().any(|x| mark(x) == mark(o))
    }

    /// The days that aren't over at a moment: which each is, and from when to
    /// when. The first is the earliest of them, but for one that was moved.
    fn to_come<'a>(&'a self, now: i64, viewer: &'a TimeZone) -> impl Iterator<Item = (When, When, When)> + 'a {
        let not_over = move |d: &(When, When, When)| seconds(&d.2, viewer) > now;
        // (One can be moved from a day that is over to a later one.)
        let early = self.moved.iter().filter(move |d| not_over(d) && seconds(&self.end_of(&d.0), viewer) <= now).cloned();
        let more = self.more.iter().map(|w| (w.clone(), w.clone(), self.end_of(w)));
        let of_rule = self.near(now).filter(move |d| !self.moved.iter().any(|m| mark(&m.0) == mark(&d.0)) || seconds(&self.end_of(&d.0), viewer) > now);
        early.chain(more.collect::<Vec<_>>()).chain(of_rule).filter(move |d| not_over(d) && !self.is_out(&d.0))
    }

    /// When the first of them begins that isn't over. None: all are.
    pub fn next(&self, now: i64, viewer: &TimeZone) -> Option<i64> {
        let few = self.more.len() + self.moved.len() + 1;
        self.to_come(now, viewer).take(few).map(|d| seconds(&d.1, viewer)).min()
    }

    /// Those of the coming days, and at least one: from, to, and whether it is
    /// whole days.
    pub fn coming(&self, now: i64, days: i64, viewer: &TimeZone) -> Vec<(i64, i64, bool)> {
        let all = self.to_come(now, viewer).map(|d| (seconds(&d.1, viewer), seconds(&d.2, viewer), d.1.is_date()));
        let (mut out, far) = (Vec::new(), now + days * DAY);
        for d in all.take(200) {
            if d.0 > far && !out.is_empty() {
                break;
            }
            out.push(d);
        }
        out
    }

    /// The same from the first day on that isn't over at a moment. None: all
    /// of them are.
    pub fn from(&self, since: i64, viewer: &TimeZone) -> Option<Shape> {
        let once = |a: &When, b: &When| Shape { start: a.clone(), end: b.clone(), lines: Vec::new(), out: Vec::new(), moved: Vec::new() };
        if let (Often::Once, true) = (&self.often, self.more.is_empty()) {
            return (seconds(&self.end, viewer) > since && !self.is_out(&self.start)).then(|| self.moved.first().map_or_else(|| once(&self.start, &self.end), |m| once(&m.1, &m.2)));
        }
        if let Often::Words(lines) = &self.often {
            return Some(Shape { lines: lines.clone(), ..once(&self.start, &self.end) });
        }
        let first = self.to_come(since, viewer).filter(|d| !self.more.iter().any(|w| mark(w) == mark(&d.0))).map(|d| d.0).take(self.moved.len() + 1).min_by_key(mark);
        let mut more: Vec<When> = self.more.iter().filter(|w| seconds(&self.end_of(w), viewer) > since).cloned().collect();
        more.sort_by_key(mark);
        // (The rule can be over while a day beside it isn't.)
        let (first, rule) = match (first, &self.often) {
            (Some(f), Often::Rule(r)) => (f, Some(r)),
            (Some(f), _) => (f, None),
            (None, _) if more.is_empty() => return None,
            (None, _) => (more.remove(0), None),
        };
        let later = |w: &When| mark(w) >= mark(&first);
        let out: Vec<When> = self.out.iter().filter(|w| later(w)).cloned().collect();
        let line = |w: &When, name: &str| w.line(name).write().trim_end().to_owned();
        let mut lines: Vec<String> = rule.iter().map(|r| format!("RRULE:{}", r.write())).collect();
        lines.extend(more.iter().map(|w| line(w, "RDATE")));
        if !lines.is_empty() {
            lines.extend(out.iter().map(|w| line(w, "EXDATE")));
        }
        let moved = self.moved.iter().filter(|m| later(&m.0)).cloned().collect();
        Some(Shape { end: self.end_of(&first), start: first, lines, out, moved })
    }

    /// All of it in words, to tell later whether it is another.
    pub fn text(&self) -> String {
        let one = |w: &When| w.line("X").write().trim_end()[1..].to_owned();
        let many = |all: &[When]| all.iter().map(one).collect::<Vec<_>>().join(",");
        let often = match &self.often {
            Often::Once => String::new(),
            Often::Rule(r) => r.write(),
            Often::Words(l) => l.join(" "),
        };
        let moved: Vec<String> = self.moved.iter().map(|(o, a, b)| format!("{}={}/{}", one(o), one(a), one(b))).collect();
        [one(&self.start), one(&self.end), often, many(&self.more), many(&self.out), moved.join(",")].join("|")
    }
}

/// A rule without the days of the week that are never in someone's hours.
/// None: none of its days is. What repeats by the month or the year keeps all
/// of its days as soon as one of the coming year's is. And the day it begins
/// on then, when that is another.
fn limited(mut r: Rule, start: &When, ends: &dyn Fn(&When) -> When, c: &Counts) -> Option<(Rule, Option<When>)> {
    let Some(within) = c.within else { return Some((r, None)) };
    let has = |at: &When| within.has((seconds(at, c.viewer), seconds(&ends(at), c.viewer)));
    let today = within.now.date();
    if !matches!(r.freq, Freq::Daily | Freq::Weekly) {
        let near = today.at(0, 0, 0, 0);
        let far = near.saturating_add(AHEAD.days());
        let is = {
            let mut coming = starts(&r, start, near).filter(|s| s.local() >= near);
            // (What is over is said elsewhere.)
            coming.next().is_none_or(|f| has(&f) || coming.take_while(|s| s.local() <= far).any(|s| has(&s)))
        };
        return is.then_some((r, None));
    }
    // (On another clock the hour differs with the season.)
    let weeks = if matches!(start, When::Zoned(z) if z.time_zone() != c.viewer) { AHEAD / 7 } else { 1 };
    let week = |d: Weekday| {
        let first = (0..7).map(|n| today.saturating_add(n.days())).find(|x| x.weekday() == d).unwrap_or(today);
        (0..weeks).any(|n| has(&start.at(first.saturating_add((7 * n).days()).to_datetime(start.local().time()))))
    };
    let mut on: Vec<Weekday> = r.by_day.iter().map(|d| d.1).collect();
    if on.is_empty() {
        on = if r.freq == Freq::Weekly { vec![start.local().weekday()] } else { Weekday::Monday.cycle_forward().take(7).collect() };
    }
    on.sort_by_key(|d| d.to_monday_zero_offset());
    on.dedup();
    let good: Vec<Weekday> = on.iter().copied().filter(|d| week(*d)).collect();
    let first = start.local().weekday();
    if !r.by_set_pos.is_empty() {
        return (!good.is_empty() || week(first)).then_some((r, None));
    }
    // (The first day counts, also when the rule itself hasn't got it.)
    if good.contains(&first) || !on.contains(&first) && week(first) {
        if good.len() < on.len() {
            r.by_day = if good.is_empty() { vec![(None, first)] } else { good.into_iter().map(|d| (None, d)).collect() };
        }
        return Some((r, None));
    }
    if good.is_empty() {
        return None;
    }
    let next = starts(&r, start, start.local()).find(|s| good.contains(&s.local().weekday()))?;
    r.by_day = good.into_iter().map(|d| (None, d)).collect();
    Some((r, Some(next)))
}

// Blocks.

/// An event with the days of it that were changed, as the window has them.
pub(crate) fn series(cal: &CalId, v: &Value, days: &[Value]) -> Option<Series> {
    let of = Event::read(cal, v, None)?;
    Some(book::series(Arc::new(of), days.iter().filter_map(|d| Event::read(cal, d, None)).map(Arc::new).collect()))
}

/// The same for one of the copy.
pub(crate) fn series_of(store: &Store, cal: &CalId, v: &Value) -> Result<Option<Series>, No> {
    let days = if v.get("recurrence").is_some_and(|r| !r.is_null()) { own_days(store, cal, v)? } else { Vec::new() };
    Ok(series(cal, v, &days))
}

/// The times of an event, whatever it is about and whenever they are.
pub(crate) fn plain(s: &Series, viewer: &TimeZone) -> Option<Times> {
    let c = Counts { takes: &|e| e.status != Status::Cancelled, within: None, viewer };
    if s.of.repeat.is_empty() { Times::once(&s.of, &c) } else { Times::series(s, &c) }
}

/// The days of a block that were changed, are still to come, and are no days
/// of it any more.
pub(crate) fn strays<'a>(s: &'a Series, now: i64, viewer: &TimeZone) -> impl Iterator<Item = &'a Arc<Event>> {
    let times = plain(s, viewer);
    let to_come = move |d: &&Arc<Event>, viewer: &TimeZone| d.status != Status::Cancelled && seconds(&d.end, viewer) > now;
    let viewer = viewer.clone();
    s.days.iter().filter(move |d| to_come(d, &viewer) && times.as_ref().is_some_and(|t| d.original.as_ref().is_some_and(|o| !t.has_day(o))))
}

fn when_edit(cal: &CalId, now: &Value, to: Parts, original: &When, series: &str) -> Change {
    change::edit(cal, now, to, Some(Day { series: series.to_owned(), original: change::written(original) }), None)
}

/// A new block of these times.
pub(crate) fn made(into: &CalId, id: &str, marks: Value, title: &str, shape: &Shape) -> Act {
    let mut v = json!({
        "id": id, "status": "confirmed", "summary": title, "start": change::written(&shape.start), "end": change::written(&shape.end), "eventType": "default",
        "visibility": "private", "transparency": "opaque", "reminders": change::reminders(Some(&[])), "extendedProperties": marks,
    });
    if !shape.lines.is_empty() {
        v["recurrence"] = json!(shape.lines);
    }
    let mut act = change::make(into, v, None);
    for (o, a, b) in &shape.moved {
        let day = Day { series: id.to_owned(), original: change::written(o) };
        let what = Do::Edit { to: Parts::from_iter([("when".to_owned(), change::span(a, b))]), was: Parts::new(), day: Some(day), lost: Vec::new() };
        act.push(Change { calendar: into.clone(), event: change::day_id(id, o), what, mail: None, after: 0, needs: Some(0), own: false });
    }
    act
}

/// What its lines say: the rule, the days beside it, and those out of it.
fn lines_of(v: &Value, start: &When) -> (Option<String>, Vec<i64>, Vec<i64>) {
    let (mut rule, mut more, mut out) = (None, Vec::new(), Vec::new());
    for l in v["recurrence"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(Line::parse) {
        let times = || l.value.split(',').filter_map(|d| When::read(&Line { value: d.trim().to_owned(), ..l.clone() })).map(|w| if let (When::Zoned(z), When::Floating(t)) = (start, &w) { t.to_zoned(z.time_zone().clone()).map(When::Zoned).unwrap_or(w) } else { w }).map(|w| mark(&w));
        match l.name.to_ascii_uppercase().as_str() {
            "RRULE" => rule = Some(l.value.clone()),
            "RDATE" => more.extend(times()),
            "EXDATE" => out.extend(times()),
            _ => {}
        }
    }
    more.sort_unstable();
    out.sort_unstable();
    (rule, more, out)
}

/// The changes that give a block these times, from its own first day on if
/// that is before now. None are needed when it has them.
pub(crate) fn follow(store: &Store, into: &CalId, id: &str, times: &Times, now: i64, viewer: &TimeZone) -> Result<Act, No> {
    let v = store.event(into, id)?.ok_or(No::Gone)?;
    let begins = when(v.get("start"), None).ok_or(No::Gone)?;
    let from = seconds(&begins, viewer);
    let mut shape = times.from(now.min(from), viewer);
    // (Days that reach into the next: it still begins where it began.)
    while let Some(s) = shape.as_ref().filter(|s| from < now && seconds(&s.start, viewer) < from && !s.lines.is_empty()) {
        shape = times.from(seconds(&s.end, viewer), viewer);
    }
    let Some(shape) = shape else { return away(store, into, id, now, viewer) };
    let google = is_google(into);
    let days = if v.get("recurrence").is_some() { own_days(store, into, &v)? } else { Vec::new() };
    let at = change::span(&shape.start, &shape.end);
    let (rule, more, out) = lines_of(&v, &begins);
    let (new_rule, new_more, new_out) = lines_of(&json!({ "recurrence": shape.lines }), &shape.start);
    let same = match (&rule, &new_rule) {
        (None, None) => true,
        (Some(a), Some(b)) => match (Rule::parse(a), Rule::parse(b)) {
            (Some(a), Some(b)) => same_rule(&shape.start, &a, &b),
            _ => a == b,
        },
        _ => false,
    };
    let mut to = Parts::new();
    if !change::is_done(&v, "when", &at) {
        to.insert("when".into(), at);
    }
    // (A day that comes back can be out by a line of its own.)
    let back = out.iter().any(|t| !new_out.contains(t) && *t >= mark(&shape.start));
    if !same || more != new_more || back || !to.is_empty() && !shape.lines.is_empty() {
        let lines = if shape.lines.is_empty() { Value::Null } else { json!(shape.lines) };
        if !change::is_done(&v, "recurrence", &lines) {
            to.insert("recurrence".into(), lines);
        }
    }
    let to_is_empty = to.is_empty();
    let mut act: Act = Vec::new();
    let mut new = v.clone();
    to.iter().for_each(|(k, x)| change::lay(&mut new, k, x));
    let original = |d: &Value| when(d.get("originalStartTime"), None);
    let stays = |d: &Value| !shape.lines.is_empty() && original(d).is_some_and(|o| change::has_day(&new, &o, google));
    let all_out: Vec<i64> = if to.contains_key("recurrence") { new_out.clone() } else { out };
    if !to.is_empty() {
        let mut c = change::edit(into, &v, to, None, None);
        if let Do::Edit { lost, .. } = &mut c.what {
            *lost = days.iter().filter(|d| !stays(d)).cloned().collect();
        }
        act.push(c);
    }
    let needs = (!act.is_empty()).then_some(0);
    let mut put = |c: Change| act.push(Change { needs, ..c });
    let own: Vec<(i64, &Value)> = days.iter().filter(|d| stays(d)).filter_map(|d| Some((mark(&original(d)?), d))).collect();
    let confirmed = |d: &Value| text(d, "status") != "cancelled";
    for o in &shape.out {
        let there = own.iter().find(|d| d.0 == mark(o)).map(|d| d.1);
        let is_out = there.map_or_else(|| all_out.contains(&mark(o)), |d| !confirmed(d));
        if !is_out {
            let day = there.cloned().unwrap_or_else(|| change::day_of(&new, &change::written(o)));
            put(when_edit(into, &day, Parts::from_iter([("status".to_owned(), json!("cancelled"))]), o, id));
        }
    }
    for (o, a, b) in &shape.moved {
        let day = own.iter().find(|d| d.0 == mark(o)).map_or_else(|| change::day_of(&new, &change::written(o)), |d| d.1.clone());
        let mut to = Parts::new();
        let at = change::span(a, b);
        if !confirmed(&day) {
            to.insert("status".into(), json!("confirmed"));
        }
        if !to.is_empty() || !change::is_done(&day, "when", &at) {
            to.insert("when".into(), at);
            put(when_edit(into, &day, to, o, id));
        }
    }
    // A day that the block no longer has, and that someone changed after that:
    // two computers were at it. (One that goes with this change needs no word.)
    for d in days.iter().filter(|d| to_is_empty && confirmed(d) && !stays(d)) {
        let ends = when(d.get("end"), None).map(|e| seconds(&e, viewer));
        if let (Some(o), true) = (original(d), ends.is_some_and(|e| e > now)) {
            put(when_edit(into, d, Parts::from_iter([("status".to_owned(), json!("cancelled"))]), &o, id));
        }
    }
    // What is an ordinary day again.
    for (n, d) in &own {
        if shape.out.iter().any(|o| mark(o) == *n) || shape.moved.iter().any(|m| mark(&m.0) == *n) || *n < mark(&shape.start) {
            continue;
        }
        let Some(o) = original(d) else { continue };
        let usual = change::part(&change::day_of(&new, &change::written(&o)), "when");
        let mut to = Parts::new();
        if !confirmed(d) {
            to.insert("status".into(), json!("confirmed"));
        }
        if !to.is_empty() || !change::is_done(d, "when", &usual) {
            to.insert("when".into(), usual);
            put(when_edit(into, d, to, &o, id));
        }
    }
    Ok(act)
}

/// Takes a block away from the first of its days on that isn't over. What is
/// over stays.
pub(crate) fn away(store: &Store, into: &CalId, id: &str, now: i64, viewer: &TimeZone) -> Result<Act, No> {
    let v = store.event(into, id)?.ok_or(No::Gone)?;
    let Some(s) = series_of(store, into, &v)? else { return Ok(Vec::new()) };
    let Some(times) = plain(&s, viewer) else { return Ok(Vec::new()) };
    if times.next(now, viewer).is_none() {
        return Ok(Vec::new());
    }
    let block = busy::Block { calendar: into.clone(), id: id.into() };
    let first = times.to_come(now, viewer).map(|d| d.0).take(times.moved.len() + times.more.len() + 1).min_by_key(mark);
    let before = times.from(i64::MIN / 2, viewer).map(|s| s.start);
    let mut act = match (first, before) {
        (Some(f), Some(b)) if !s.of.repeat.is_empty() && mark(&b) < mark(&f) && !matches!(times.often, Often::Words(_)) => {
            change::delete(store, &Spot { calendar: into.clone(), id: change::day_id(id, &f).into(), day: Some((id.into(), f)) }, Which::Following, None, now)?
        }
        _ => busy::remove(store, &block, now)?,
    };
    act.iter_mut().for_each(|c| c.after = 0);
    Ok(act)
}
