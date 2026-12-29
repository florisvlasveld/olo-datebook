//! Calendar files (`.ics`), as other programs hand them over: what is in
//! them, as events that a calendar of the person's can take.
//!
//! An event from a file is the person's own copy. Nobody who is named in
//! the file is invited by it, so nobody hears of it. The copy keeps the UID
//! that the file has, in a property only this account sees, so that the
//! same file opened again finds the event that is there. (Google gives
//! what it makes a UID of its own, and says of its way to import one with
//! another UID nothing about whom it mails.)

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use jiff::{
    Span, ToSpan as _, Zoned,
    civil::{DateTime, Time},
    tz::TimeZone,
};
use olo_calendar::{
    event::{self, Status, When, zone},
    ical::{self, Component, Line},
    rrule::{Rule, Until, civil},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Store,
    account::Account,
    book,
    change::{self, Act, Change, Day, Do, Draft, Mail, No, Parts, day_id, day_of, has_day, is_done, reminders, span, written},
    days::Happening,
    model::{CalId, Event, text, when},
    store::Trouble,
    video,
};

/// A larger file isn't read.
pub const LARGEST: u64 = 16 * 1024 * 1024;

/// So many events are added at a time. More is a whole calendar, which is
/// better off as one of its own.
pub const MOST: usize = 500;

/// Google doesn't take longer notes.
const NOTES: usize = 8000;

/// The property with the UID a file had, and how long its value can be.
pub(crate) const NAME: &str = "datebookUid";
const LONG: usize = 1000;

/// An event in a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Empty when the file gives none.
    pub uid: String,
    /// As Google writes one, but for an ID.
    pub event: Value,
    /// Days of a series that aren't as the others: when the series has the
    /// day, and what is different.
    pub days: Vec<(Value, Parts)>,
    /// Who it names, address and name: who holds it first.
    pub people: Vec<(String, String)>,
    /// It asks people to come, and this is who asks.
    pub from: Option<String>,
}

/// Why there is no event to add in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nothing {
    /// It is no calendar file, or one from before 1998.
    Unreadable,
    /// It has tasks, or busy times, or nothing.
    Empty,
    /// It is someone's answer to an invitation.
    Answer,
    /// It says that its event is off.
    Cancelled,
}

impl Found {
    pub fn title(&self) -> &str {
        text(&self.event, "summary")
    }

    pub fn place(&self) -> &str {
        text(&self.event, "location")
    }

    pub fn notes(&self) -> &str {
        text(&self.event, "description")
    }

    pub fn repeats(&self) -> bool {
        self.event.get("recurrence").is_some()
    }

    fn span(&self) -> Option<(When, When)> {
        Some((when(self.event.get("start"), None)?, when(self.event.get("end"), None)?))
    }

    /// The event that New Event makes of it: what the person has there now,
    /// and from the file what New Event doesn't show, with the days that are
    /// otherwise. At another time a series moves as a whole, and its days
    /// with it.
    pub fn made(&self, d: &Draft) -> Result<(Value, Vec<(Value, Parts)>), No> {
        let mut v = d.event();
        for k in ["status", "visibility", "extendedProperties"] {
            if let Some(own) = self.event.get(k) {
                v[k] = own.clone();
            }
        }
        let (start, end) = self.span().ok_or(No::Gone)?;
        if d.start.is_date() == start.is_date() {
            change::lay(&mut v, "transparency", self.event.get("transparency").unwrap_or(&Value::Null));
        }
        let stays = same(&d.start, &start) && same(&d.end, &end);
        // (On the clock that the file has it on, for its summers and
        // winters.)
        let there = |w: &When| match (&start, w) {
            (When::Zoned(own), When::Zoned(w)) => When::Zoned(w.with_time_zone(own.time_zone().clone())),
            _ => w.clone(),
        };
        let time = if stays { span(&start, &end) } else { span(&there(&d.start), &there(&d.end)) };
        // (A series that was typed goes by the clock it was typed on.)
        if d.repeat.is_some() {
            return Ok((v, Vec::new()));
        }
        change::lay(&mut v, "when", &time);
        if !self.repeats() || stays {
            if let Some(lines) = self.event.get("recurrence") {
                v["recurrence"] = lines.clone();
            }
            return Ok((v, self.days.clone()));
        }
        let (time, lines) = change::moved(&self.event, &start, &time)?;
        change::lay(&mut v, "when", &time);
        v["recurrence"] = json!(lines);
        Ok((v, Vec::new()))
    }
}

/// The words of a file. Most are in UTF-8, and old ones in Latin.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
    }
}

/// The events of these files together, in the order they have there.
/// `home`: the person's zone, for a time without one.
pub fn read(files: &[String], home: &TimeZone) -> Result<Vec<Found>, Nothing> {
    let mut why = Nothing::Unreadable;
    // (Of a few reasons the one that says most.)
    let mut because = |n: Nothing| {
        let rank = |n| [Nothing::Unreadable, Nothing::Empty, Nothing::Answer, Nothing::Cancelled].iter().position(|x| *x == n);
        if rank(n) > rank(why) {
            why = n;
        }
    };
    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for mut c in files.iter().flat_map(|f| ical::parse(f)).filter(|c| c.name == "VCALENDAR") {
        if c.text("VERSION").is_some_and(|v| v.trim() == "1.0") {
            continue;
        }
        because(Nothing::Empty);
        let method = c.text("METHOD").unwrap_or_default().trim().to_ascii_uppercase();
        if matches!(method.as_str(), "REPLY" | "REFRESH" | "COUNTER" | "DECLINECOUNTER") {
            because(Nothing::Answer);
            continue;
        }
        name_zones(&mut c, home);
        for e in c.children_named("VEVENT") {
            let Some(read) = event::Event::read(e) else { continue };
            let one = One { asks: method == "REQUEST", off: method == "CANCEL" || read.status == Status::Cancelled, read, raw: e.clone() };
            let n = match one.read.uid.trim() {
                "" => groups.len(),
                uid => *at.entry(uid.to_owned()).or_insert(groups.len()),
            };
            if n == groups.len() {
                groups.push(Group::default());
            }
            groups[n].put(one);
        }
    }
    let mut out = Vec::new();
    for g in groups {
        match g.found(home) {
            some if some.is_empty() => because(Nothing::Cancelled),
            some => out.extend(some),
        }
    }
    if out.is_empty() { Err(why) } else { Ok(out) }
}

/// A `VEVENT`, read and as it stands there.
struct One {
    read: event::Event,
    raw: Component,
    asks: bool,
    off: bool,
}

/// What a file says of one UID: the event or the series, and days of it.
#[derive(Default)]
struct Group {
    whole: Option<One>,
    days: Vec<One>,
}

impl Group {
    /// The last word on the same thing counts: the one with the highest
    /// number, else what comes last.
    fn put(&mut self, one: One) {
        let later = |old: &One| one.read.sequence >= old.read.sequence;
        match &one.read.recurrence_id {
            None if self.whole.as_ref().is_none_or(later) => self.whole = Some(one),
            None => {}
            Some(_) => match self.days.iter_mut().find(|d| d.read.recurrence_id == one.read.recurrence_id) {
                Some(old) if later(old) => *old = one,
                Some(_) => {}
                None => self.days.push(one),
            },
        }
    }

    fn found(self, home: &TimeZone) -> Vec<Found> {
        let Some(whole) = self.whole else {
            // (Someone who is asked for one day of a series gets that day.)
            return self.days.iter().filter(|d| !d.off).map(|d| d.found(home, &[])).collect();
        };
        if whole.off {
            return Vec::new();
        }
        let first = settled(&whole.read.start, home, true);
        let original = |d: &One| d.read.recurrence_id.as_ref().map(|id| as_first(id, &first, home));
        let off: Vec<When> = self.days.iter().filter(|d| d.off).filter_map(original).collect();
        // (Some programs take a changed day out of the series as well.)
        let live: Vec<(When, &One)> = self.days.iter().filter(|d| !d.off).filter_map(|d| Some((original(d)?, d))).collect();
        let mut found = whole.found(home, &off);
        let there = |line: &str| Line::parse(line).filter(|l| l.name == "EXDATE").and_then(|l| When::read(&l)).is_some_and(|x| live.iter().any(|(o, _)| same(o, &x)));
        if let Some(lines) = found.event.get_mut("recurrence").and_then(Value::as_array_mut) {
            lines.retain(|l| !l.as_str().is_some_and(there));
        }
        let mut others = Vec::new();
        for (original, d) in live {
            let own = d.found(home, &[]);
            let repeats = found.event.get("recurrence").is_some();
            if !repeats || !has_day(&found.event, &original, true) {
                others.push(own);
                continue;
            }
            let original = written(&original);
            let usual = day_of(&found.event, &original);
            let of = |k: &str| match k {
                "when" => json!({ "start": own.event["start"], "end": own.event["end"] }),
                _ => own.event.get(k).cloned().unwrap_or(Value::Null),
            };
            let to: Parts = ["when", "summary", "location", "description", "transparency", "visibility", "status"].into_iter().map(|k| (k.to_owned(), of(k))).filter(|(k, v)| !is_done(&usual, k, v)).collect();
            if !to.is_empty() {
                found.days.push((original, to));
            }
        }
        [found].into_iter().chain(others).collect()
    }
}

impl One {
    /// The event as Google writes one. `out`: days that a series hasn't.
    fn found(&self, home: &TimeZone, out: &[When]) -> Found {
        let (e, c) = (&self.read, &self.raw);
        let lines = [c.get("RRULE"), c.get("RDATE")].iter().any(Option::is_some) && e.recurrence_id.is_none();
        let start = settled(&e.start, home, lines);
        let end = ends(&start, settled(&e.end, home, lines));
        let words = |s: &str| s.trim().to_owned();
        let title = words(&e.summary).split_whitespace().collect::<Vec<_>>().join(" ");
        let (mut place, mut notes) = (words(&e.location).split_whitespace().collect::<Vec<_>>().join(" "), words(&e.description));
        for link in [words(&e.url), c.text("X-GOOGLE-CONFERENCE").unwrap_or_default()].iter().map(|l| l.trim()).filter(|l| l.starts_with("https://") || l.starts_with("http://")) {
            match () {
                () if place.contains(link) || notes.contains(link) => {}
                () if place.is_empty() && video::is_meeting(link) => place = link.to_owned(),
                () if notes.is_empty() => notes = link.to_owned(),
                () => notes = format!("{notes}\n\n{link}"),
            }
        }
        if notes.chars().count() > NOTES {
            notes = notes.chars().take(NOTES).chain(['…']).collect();
        }
        let mut v = json!({ "status": if e.status == Status::Tentative { "tentative" } else { "confirmed" }, "summary": title, "eventType": "default", "reminders": reminders(None) });
        change::lay(&mut v, "when", &span(&start, &end));
        for (k, words) in [("location", place), ("description", notes)] {
            if !words.is_empty() {
                v[k] = json!(words);
            }
        }
        // (A whole day that says nothing of it is free time, as every new
        // one here.)
        if e.free || start.is_date() && c.get("TRANSP").is_none() {
            v["transparency"] = json!("transparent");
        }
        if c.text("CLASS").is_some_and(|k| matches!(k.trim().to_ascii_uppercase().as_str(), "PRIVATE" | "CONFIDENTIAL")) {
            v["visibility"] = json!("private");
        }
        if lines {
            v["recurrence"] = json!(repeats(e, c, &start, home, out));
        }
        let uid = words(&e.uid);
        if !uid.is_empty() && uid.len() <= LONG {
            v["extendedProperties"] = json!({ "private": { NAME: uid } });
        }
        let mut people: Vec<(String, String)> = Vec::new();
        for p in e.organizer.iter().chain(&e.attendees) {
            let (address, name) = (p.address.trim().to_lowercase(), p.name.split_whitespace().collect::<Vec<_>>().join(" "));
            match people.iter_mut().find(|x| x.0 == address) {
                Some(x) if x.1.is_empty() => x.1 = name,
                Some(_) => {}
                None if address.is_empty() && name.is_empty() => {}
                None => people.push((address, name)),
            }
        }
        let from = people.first().filter(|_| self.asks && e.organizer.is_some()).map(|(a, n)| if n.is_empty() { a } else { n }.clone());
        Found { uid, event: v, days: Vec::new(), people, from }
    }
}

/// A time with a zone: without one it is the person's. What was written in
/// UTC is theirs as well, unless it repeats: a series keeps to its clock.
pub(crate) fn settled(w: &When, home: &TimeZone, repeats: bool) -> When {
    match w {
        When::Date(_) => w.clone(),
        When::Floating(_) => When::Zoned(w.moment(home)),
        When::Zoned(z) if !repeats && *z.time_zone() == TimeZone::UTC => When::Zoned(z.with_time_zone(home.clone())),
        When::Zoned(_) => w.clone(),
    }
}

/// An end that fits its start: of the same kind, and not before it.
pub(crate) fn ends(start: &When, end: When) -> When {
    match (start, end) {
        (When::Date(a), end) => {
            let next = a.tomorrow().unwrap_or(*a);
            When::Date(end.local().date().max(next))
        }
        (_, When::Date(d)) => ends(start, start.at(d.to_datetime(Time::midnight()))),
        (When::Zoned(a), When::Zoned(b)) if b < *a => When::Zoned(a.clone()),
        (_, end) => end,
    }
}

/// One of a series' times as its first day has them: of the same kind, on
/// the same clock.
pub(crate) fn as_first(w: &When, first: &When, home: &TimeZone) -> When {
    match (first, w) {
        (When::Date(_), w) => When::Date(w.local().date()),
        (_, When::Date(d)) => first.at(d.to_datetime(first.local().time())),
        (When::Zoned(f), w) => When::Zoned(w.moment(home).with_time_zone(f.time_zone().clone())),
        (_, w) => w.clone(),
    }
}

pub(crate) fn same(a: &When, b: &When) -> bool {
    event::same(a, b, &TimeZone::UTC)
}

/// The lines of a series, as Google wants them.
pub(crate) fn repeats(e: &event::Event, c: &Component, first: &When, home: &TimeZone, out: &[When]) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(l) = c.get("RRULE") {
        // (One that isn't worked out here goes as it is. Google may know it.)
        let rule = Rule::parse(&l.value).map(|r| Rule { until: r.until.map(|u| until(u, first)), ..r }.write()).unwrap_or_else(|| l.value.trim().to_owned());
        lines.push(format!("RRULE:{rule}"));
    }
    let line = |name: &str, w: &When| w.line(name).write().trim_end().to_owned();
    // (A period has its end behind a stroke.)
    let periods = c.all("RDATE").filter(|l| l.value.contains('/')).flat_map(|l| {
        let params: Vec<_> = l.params.iter().filter(|p| p.0 != "VALUE").cloned().collect();
        l.value.split(',').filter_map(|v| When::read(&Line { name: l.name.clone(), params: params.clone(), value: v.split('/').next()?.trim().to_owned() })).collect::<Vec<_>>()
    });
    let mut more: Vec<String> = e.rdates.iter().cloned().chain(periods).map(|w| line("RDATE", &as_first(&w, first, home))).collect();
    more.extend(e.exdates.iter().map(|w| as_first(w, first, home)).chain(out.iter().cloned()).map(|w| line("EXDATE", &w)));
    for l in more {
        if !lines.contains(&l) {
            lines.push(l);
        }
    }
    lines
}

/// The last moment of a rule in the way that goes with its first day:
/// Google wants a day for whole days, and UTC for times.
fn until(u: Until, first: &When) -> Until {
    let local = match u {
        Until::Date(d) => d.at(23, 59, 59, 0),
        Until::Local(t) => t,
        Until::Instant(s) => return if first.is_date() { Until::Date(moment(s).date()) } else { u },
    };
    match first {
        When::Date(_) => Until::Date(local.date()),
        other => Until::Instant(other.at(local).moment(&TimeZone::UTC).timestamp().as_second()),
    }
}

fn moment(seconds: i64) -> DateTime {
    jiff::Timestamp::from_second(seconds).unwrap_or_default().to_zoned(TimeZone::UTC).datetime()
}

// Zones that a file names in its own way.

/// Gives the zones of a calendar names that are known, going by the rules
/// it has for them. What has neither a name nor rules is read as a time
/// without a zone.
pub(crate) fn name_zones(c: &mut Component, home: &TimeZone) {
    let known = zone_names(c, home);
    if known.is_empty() {
        return;
    }
    for l in c.children.iter_mut().filter(|e| e.name == "VEVENT").flat_map(|e| &mut e.lines) {
        name_zone(l, &known);
    }
}

/// The names of the zones that a calendar calls otherwise.
pub(crate) fn zone_names(c: &Component, home: &TimeZone) -> HashMap<String, String> {
    let mut first: BTreeMap<String, DateTime> = BTreeMap::new();
    for l in c.children_named("VEVENT").flat_map(|e| &e.lines) {
        if let (Some(id), Some(at)) = (l.param("TZID"), civil(l.value.split([',', '/']).next().unwrap_or(""))) {
            let first = first.entry(id.to_owned()).or_insert(at);
            *first = at.min(*first);
        }
    }
    first
        .into_iter()
        .filter(|(id, _)| zone(id).is_none())
        .filter_map(|(id, at)| {
            let rules = c.children_named("VTIMEZONE").find(|z| z.text("TZID").is_some_and(|t| t.trim() == id.trim()))?;
            let named = rules.text("X-LIC-LOCATION").and_then(|n| zone(&n)).or_else(|| like(rules, at, home))?;
            Some((id, named.iana_name()?.to_owned()))
        })
        .collect()
}

pub(crate) fn name_zone(l: &mut Line, known: &HashMap<String, String>) {
    for (_, v) in l.params.iter_mut().filter(|p| p.0 == "TZID") {
        if let Some(name) = v.first().and_then(|id| known.get(id)) {
            *v = vec![name.clone()];
        }
    }
}

/// The zone that keeps time as these rules do from then on for a year: the
/// person's own if it does, else the first by name. None does: one with the
/// same time then.
fn like(rules: &Component, from: DateTime, home: &TimeZone) -> Option<TimeZone> {
    let at: Vec<(DateTime, i32)> = [0, 91, 182, 273].iter().filter_map(|n| Some((from.saturating_add(n.days()), offset(rules, from.saturating_add(n.days()))?))).collect();
    let first = at.first()?;
    let keeps = |z: &TimeZone, (t, o): &(DateTime, i32)| t.to_zoned(z.clone()).is_ok_and(|t| t.offset().seconds() == *o);
    let all = || std::iter::once(home.clone()).chain(jiff::tz::db().available().filter(|n| n.as_str().contains('/')).filter_map(|n| TimeZone::get(n.as_str()).ok()));
    all().find(|z| at.iter().all(|a| keeps(z, a))).or_else(|| all().find(|z| keeps(z, first)))
}

/// How far from UTC a `VTIMEZONE` is at a time on its clock, in seconds.
pub(crate) fn offset(rules: &Component, at: DateTime) -> Option<i32> {
    let seconds = |c: &Component, name: &str| -> Option<i32> {
        let t = c.text(name)?;
        let (sign, digits) = match t.trim().split_at_checked(1)? {
            ("-", d) => (-1, d),
            ("+", d) => (1, d),
            _ => return None,
        };
        let n = |i: usize| digits.get(i..i + 2)?.parse::<i32>().ok();
        Some(sign * (n(0)? * 3600 + n(2)? * 60 + n(4).unwrap_or(0)))
    };
    let parts: Vec<&Component> = rules.children.iter().filter(|c| matches!(c.name.as_str(), "STANDARD" | "DAYLIGHT")).collect();
    // When each part began last before then.
    let since = |c: &Component| -> Option<DateTime> {
        let first = civil(&c.get("DTSTART")?.value)?;
        let by_rule = || {
            let r = Rule::parse(&c.get("RRULE")?.value)?;
            let ended = |t: DateTime| match r.until {
                Some(Until::Date(d)) => t.date() > d,
                Some(Until::Local(u)) => t > u,
                Some(Until::Instant(s)) => t > moment(s).saturating_add(Span::new().hours(14)),
                None => false,
            };
            let near = first.max(at.saturating_sub(800.days()));
            r.starts_from(first, near, ended).take_while(|t| *t <= at).last()
        };
        let days = c.all("RDATE").flat_map(|l| l.value.split(',').filter_map(civil).collect::<Vec<_>>());
        days.chain(by_rule()).chain([first]).filter(|t| *t <= at).max()
    };
    match parts.iter().filter_map(|c| Some((since(c)?, *c))).max_by_key(|x| x.0) {
        Some((_, c)) => seconds(c, "TZOFFSETTO"),
        None => parts.iter().filter_map(|c| Some((civil(&c.get("DTSTART")?.value)?, *c))).min_by_key(|x| x.0).and_then(|(_, c)| seconds(c, "TZOFFSETFROM")),
    }
}

// Into a calendar.

/// The changes that add these to a calendar, as one step. `mail`: whether
/// those that the person invites themselves hear of it.
pub fn act<'a>(found: impl IntoIterator<Item = (&'a Value, &'a [(Value, Parts)])>, calendar: &CalId, mail: Option<Mail>) -> Act {
    let mut act = Act::new();
    for (event, days) in found {
        let (id, n) = (change::new_id(), act.len());
        let mut v = event.clone();
        v["id"] = json!(id);
        act.extend(change::make(calendar, v, mail));
        for (original, to) in days {
            let Some(at) = when(Some(original), None) else { continue };
            let what = Do::Edit { to: to.clone(), was: Parts::new(), day: Some(Day { series: id.clone(), original: original.clone() }), lost: Vec::new() };
            act.push(Change { calendar: calendar.clone(), event: day_id(&id, &at), what, mail, after: 0, needs: Some(n), own: false });
        }
    }
    act
}

// What is there already.

/// The UID that a file had for this event, or that Google has.
pub(crate) fn uids(v: &Value) -> impl Iterator<Item = &str> {
    [v.get("iCalUID"), v.pointer("/extendedProperties/private").and_then(|p| p.get(NAME))].into_iter().flatten().filter_map(Value::as_str)
}

/// Where a person has an event of a file already.
#[derive(Debug, Clone)]
pub struct There {
    pub h: Happening,
    /// It is at the same time.
    pub same: bool,
}

/// Where the person has these already, one by one. Only calendars of these
/// accounts that show in Datebook count.
pub fn known(store: &Store, accounts: &[Account], found: &[Found], now: &Zoned) -> Result<Vec<Option<There>>, Trouble> {
    let wanted: HashSet<String> = found.iter().map(|f| f.uid.clone()).filter(|u| !u.is_empty()).collect();
    if wanted.is_empty() {
        return Ok(found.iter().map(|_| None).collect());
    }
    let mut calendars = Vec::new();
    for a in accounts {
        calendars.extend(store.calendars(&a.address)?.into_iter().map(|c| c.id));
    }
    let mut all = store.with_uids(&wanted)?;
    let place = |c: &CalId| calendars.iter().position(|x| x == c);
    all.retain(|(c, _)| place(c).is_some());
    all.sort_by_key(|(c, _)| place(c));
    let mut by: HashMap<&str, Vec<&(CalId, Value)>> = HashMap::new();
    for one in &all {
        uids(&one.1).for_each(|u| by.entry(u).or_default().push(one));
    }
    Ok(found.iter().map(|f| there(f, by.get(&*f.uid)?, &all, now)).collect())
}

/// The place of `f` among the events with its UID. `all` has the days of
/// their series too.
fn there(f: &Found, its: &[&(CalId, Value)], all: &[(CalId, Value)], now: &Zoned) -> Option<There> {
    let viewer = now.time_zone();
    let start = when(f.event.get("start"), Some(viewer))?;
    let at = start.moment(viewer);
    let is = |h: &Happening| h.all_day == start.is_date() && h.start == at;
    let event = |(c, v): &(CalId, Value)| Event::read(c, v, Some(viewer));
    let events = its.iter().filter(|x| text(&x.1, "status") != "cancelled").filter_map(|x| event(x));
    // (A day of a series has the UID of the series.)
    let (series, single): (Vec<Event>, Vec<Event>) = events.partition(|e| !e.repeat.is_empty());
    let repeats = f.event.get("recurrence").is_some();
    let mut other = None;
    for e in single.into_iter().filter(|e| !repeats || e.series.is_none()) {
        let alone = e.series.is_none();
        let h = Happening::of(e, [0; 3], viewer);
        if is(&h) {
            return Some(There { h, same: true });
        }
        if alone {
            other.get_or_insert(h);
        }
    }
    for e in series {
        // (A day that a series lost says of itself only which one it was.)
        let of = |x: &&(CalId, Value)| x.0 == e.calendar && text(&x.1, "recurringEventId") == &*e.id;
        let (own, e) = (all.iter().filter(of).filter_map(event).map(Arc::new).collect::<Vec<_>>(), Arc::new(e));
        let between = |from: &Zoned, to: Zoned| book::of_series(&e, &own, from, &to);
        let its = between(&at, at.saturating_add(1.minute())).into_iter().find(is);
        // (The next one that comes, else the first.)
        let next = || between(now, now.saturating_add(2.years())).into_iter().next().unwrap_or_else(|| Happening::of(Event::clone(&e), [0; 3], viewer));
        match its {
            Some(h) => return Some(There { h: if repeats { next() } else { h }, same: true }),
            None => _ = other.get_or_insert_with(next),
        }
    }
    other.map(|h| There { h, same: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    fn file(more: &str, events: &[&str]) -> String {
        let events: String = events.iter().map(|e| format!("BEGIN:VEVENT\n{e}\nEND:VEVENT\n")).collect();
        format!("BEGIN:VCALENDAR\nVERSION:2.0\n{more}\n{events}END:VCALENDAR\n")
    }

    fn found(more: &str, events: &[&str]) -> Vec<Found> {
        read(&[file(more, events)], &home()).unwrap()
    }

    fn one(more: &str, event: &str) -> Found {
        let mut all = found(more, &[event]);
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    fn times(v: &Value) -> [&str; 2] {
        ["start", "end"].map(|k| [text(&v[k], "dateTime"), text(&v[k], "date")].into_iter().find(|s| !s.is_empty()).unwrap_or(""))
    }

    fn lines(f: &Found) -> Vec<&str> {
        f.event["recurrence"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
    }

    #[test]
    fn an_event_becomes_one_of_googles() {
        let f = one("METHOD:REQUEST", "UID:abc@fair.example\nSUMMARY:Fair\\, day one\nDTSTART;TZID=America/New_York:20270119T090000\nDTEND;TZID=America/New_York:20270119T103000\nLOCATION:Hall 3\\nPier 4\nDESCRIPTION:Bring:\\n- a badge\nURL:https://fair.example/1\nCLASS:PRIVATE\nTRANSP:TRANSPARENT\nORGANIZER;CN=Eva Bos:mailto:Eva@fair.example\nATTENDEE;CN=\"Eva Bos\":mailto:eva@fair.example\nATTENDEE:mailto:sam@example.com\nBEGIN:VALARM\nTRIGGER:-PT1H\nEND:VALARM");
        let v = &f.event;
        assert_eq!((text(v, "summary"), text(v, "location"), text(v, "description")), ("Fair, day one", "Hall 3 Pier 4", "Bring:\n- a badge\n\nhttps://fair.example/1"));
        assert_eq!((times(v), text(&v["start"], "timeZone")), (["2027-01-19T09:00:00-05:00", "2027-01-19T10:30:00-05:00"], "America/New_York"));
        assert_eq!((text(v, "visibility"), text(v, "transparency"), &v["reminders"]), ("private", "transparent", &json!({ "useDefault": true })));
        // Who is in it is known, and nobody is in the event.
        assert_eq!(f.people, [("eva@fair.example".to_owned(), "Eva Bos".to_owned()), ("sam@example.com".into(), String::new())]);
        assert_eq!((f.from.as_deref(), f.uid.as_str()), (Some("Eva Bos"), "abc@fair.example"));
        assert!(v.get("attendees").is_none() && v.get("organizer").is_none() && v.get("recurrence").is_none());
        let act = act([(&f.event, &*f.days)], &CalId::new("sam@example.com", "sam@example.com"), None);
        let Do::Make { event } = &act[0].what else { panic!() };
        assert!(act.len() == 1 && act[0].mail.is_none() && event.get("attendees").is_none() && text(event, "id") == act[0].event);
        assert_eq!(uids(event).collect::<Vec<_>>(), ["abc@fair.example"]);
    }

    #[test]
    fn times_are_the_persons_own_when_the_file_has_no_zone() {
        // On the wall's clock, and in UTC: winter and summer.
        assert_eq!(times(&one("", "DTSTART:20270119T090000\nDURATION:PT45M").event), ["2027-01-19T09:00:00+01:00", "2027-01-19T09:45:00+01:00"]);
        let f = one("", "DTSTART:20270719T090000Z\nDTEND:20270719T100000Z");
        assert_eq!((times(&f.event), text(&f.event["start"], "timeZone")), (["2027-07-19T11:00:00+02:00", "2027-07-19T12:00:00+02:00"], "Europe/Amsterdam"));
        // A series keeps to the clock it was made on.
        let f = one("", "DTSTART:20270719T090000Z\nRRULE:FREQ=WEEKLY");
        assert_eq!(text(&f.event["start"], "timeZone"), "UTC");
        // Days end after they begin, whatever the file says.
        for end in ["", "\nDTEND;VALUE=DATE:20270119", "\nDTEND:20270119T120000"] {
            let f = one("", &format!("DTSTART;VALUE=DATE:20270119{end}"));
            assert_eq!((times(&f.event), text(&f.event, "transparency")), (["2027-01-19", "2027-01-20"], "transparent"), "{end}");
        }
        assert!(one("", "DTSTART;VALUE=DATE:20270119\nTRANSP:OPAQUE").event.get("transparency").is_none());
        assert_eq!(times(&one("", "DTSTART:20270119T090000\nDTEND:20270119T080000").event)[1], "2027-01-19T09:00:00+01:00");
        assert_eq!(times(&one("", "DTSTART:20270119T220000\nDTEND;VALUE=DATE:20270120").event)[1], "2027-01-20T00:00:00+01:00");
    }

    /// A zone by a name of the file's own, with its rules.
    fn own_zone(name: &str, winter: &str, summer: &str) -> String {
        format!(
            "BEGIN:VTIMEZONE\nTZID:{name}\nBEGIN:STANDARD\nDTSTART:16010101T030000\nTZOFFSETFROM:{summer}\nTZOFFSETTO:{winter}\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:{winter}\nTZOFFSETTO:{summer}\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE"
        )
    }

    #[test]
    fn a_zone_with_a_name_of_its_own_is_known_by_its_rules() {
        let at = |zone: &str, name: &str| one(zone, &format!("DTSTART;TZID=\"{name}\":20270719T090000\nRRULE:FREQ=WEEKLY\nEXDATE;TZID=\"{name}\":20270726T090000"));
        // As it is at home.
        let f = at(&own_zone("Customized Time Zone", "+0100", "+0200"), "Customized Time Zone");
        assert_eq!((times(&f.event)[0], text(&f.event["start"], "timeZone")), ("2027-07-19T09:00:00+02:00", "Europe/Amsterdam"));
        assert_eq!(lines(&f), ["RRULE:FREQ=WEEKLY", "EXDATE;TZID=Europe/Amsterdam:20270726T090000"]);
        // Elsewhere: some place that keeps the same time all year.
        let f = at(&own_zone("(UTC+02:00) Somewhere", "+0200", "+0300"), "(UTC+02:00) Somewhere");
        assert_eq!(times(&f.event)[0], "2027-07-19T09:00:00+03:00");
        let there = zone(text(&f.event["start"], "timeZone")).unwrap();
        assert_eq!("2027-01-19T09:00".parse::<DateTime>().unwrap().to_zoned(there).unwrap().offset().seconds(), 2 * 3600);
        // A name with no rules: on the wall's clock.
        assert_eq!(times(&at("", "Nowhere").event)[0], "2027-07-19T09:00:00+02:00");
        // What another program says the zone is called.
        let named = "BEGIN:VTIMEZONE\nTZID:mine\nX-LIC-LOCATION:Asia/Tokyo\nEND:VTIMEZONE";
        assert_eq!(times(&at(named, "mine").event)[0], "2027-07-19T09:00:00+09:00");
    }

    #[test]
    fn a_series_has_its_lines_as_google_wants_them() {
        let rule = |event: &str| lines(&one("", event)).join(" ");
        // The last day of a rule: in UTC for times, a day for days.
        assert_eq!(rule("DTSTART;TZID=Europe/Amsterdam:20270106T180000\nRRULE:FREQ=WEEKLY;UNTIL=20270203"), "RRULE:FREQ=WEEKLY;UNTIL=20270203T225959Z");
        assert_eq!(rule("DTSTART;TZID=Europe/Amsterdam:20270106T180000\nRRULE:FREQ=WEEKLY;UNTIL=20270203T180000"), "RRULE:FREQ=WEEKLY;UNTIL=20270203T170000Z");
        assert_eq!(rule("DTSTART;VALUE=DATE:20270106\nRRULE:FREQ=WEEKLY;UNTIL=20270203T000000Z;BYDAY=WE"), "RRULE:FREQ=WEEKLY;UNTIL=20270203;BYDAY=WE");
        // Days that are out, however they are written.
        assert_eq!(rule("DTSTART;TZID=Europe/Amsterdam:20270106T180000\nRRULE:FREQ=WEEKLY\nEXDATE:20270113T170000Z\nEXDATE;VALUE=DATE:20270120"), "RRULE:FREQ=WEEKLY EXDATE;TZID=Europe/Amsterdam:20270113T180000 EXDATE;TZID=Europe/Amsterdam:20270120T180000");
        // Days without a rule, and one with its end.
        assert_eq!(rule("DTSTART:20270106T180000Z\nRDATE;VALUE=PERIOD:20270108T180000Z/PT1H,20270110T180000Z/20270110T190000Z"), "RDATE:20270108T180000Z RDATE:20270110T180000Z");
        // A rule that isn't worked out here goes as it is.
        assert_eq!(rule("DTSTART:20270106T180000Z\nRRULE:FREQ=HOURLY;COUNT=3"), "RRULE:FREQ=HOURLY;COUNT=3");
    }

    const ROWING: &str = "UID:rowing\nSUMMARY:Rowing\nLOCATION:Boathouse\nDTSTART;TZID=Europe/Amsterdam:20270106T180000\nDTEND;TZID=Europe/Amsterdam:20270106T193000\nRRULE:FREQ=WEEKLY;COUNT=6";

    #[test]
    fn a_series_keeps_the_days_that_are_otherwise() {
        let day = |id: &str, more: &str| format!("UID:rowing\nSUMMARY:Rowing\nLOCATION:Boathouse\nRECURRENCE-ID;TZID=Europe/Amsterdam:{id}\n{more}");
        let moved = day("20270113T180000", "DTSTART;TZID=Europe/Amsterdam:20270114T190000\nDTEND;TZID=Europe/Amsterdam:20270114T203000");
        let off = day("20270120T180000", "DTSTART;TZID=Europe/Amsterdam:20270120T180000\nSTATUS:CANCELLED");
        let as_usual = day("20270127T180000", "DTSTART;TZID=Europe/Amsterdam:20270127T180000\nDTEND;TZID=Europe/Amsterdam:20270127T193000");
        let astray = day("20270301T180000", "DTSTART;TZID=Europe/Amsterdam:20270301T180000");
        // (In any order, and with the moved day taken out of the rule too.)
        let whole = format!("{ROWING}\nEXDATE;TZID=Europe/Amsterdam:20270113T180000");
        let all = found("", &[&moved, &off, &whole, &as_usual, &astray]);
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(lines(&all[0]), ["RRULE:FREQ=WEEKLY;COUNT=6", "EXDATE;TZID=Europe/Amsterdam:20270120T180000"]);
        let [(original, to)] = &*all[0].days else { panic!("{:?}", all[0].days) };
        assert_eq!((text(original, "dateTime"), to.keys().map(String::as_str).collect::<Vec<_>>()), ("2027-01-13T18:00:00+01:00", vec!["when"]));
        assert_eq!(times(&all[1].event)[0], "2027-03-01T18:00:00+01:00");
        // In one step, the day after its series.
        let act = act(all.iter().map(|f| (&f.event, &*f.days)), &CalId::new("a", "a"), None);
        assert_eq!(act.iter().map(|c| (matches!(c.what, Do::Make { .. }), c.needs)).collect::<Vec<_>>(), [(true, None), (false, Some(0)), (true, None)]);
        assert_eq!(act[1].event, format!("{}_20270113T170000Z", act[0].event));
        // One day that someone was asked for is that day alone.
        let f = one("METHOD:REQUEST", &moved);
        assert!(f.event.get("recurrence").is_none() && f.uid == "rowing");
    }

    #[test]
    fn new_event_can_change_what_a_file_says() {
        let z = |t: &str| When::Zoned(format!("{t}[Europe/Amsterdam]").parse().unwrap());
        let draft = |a: &str, b: &str| Draft { title: "Other".into(), ..Draft::new(CalId::new("a", "a"), z(a), z(b)) };
        // At the same moment it keeps its own clock and all it had.
        let fair = one("", "UID:f\nSUMMARY:Fair\nDTSTART;TZID=America/New_York:20270119T090000\nDTEND;TZID=America/New_York:20270119T100000\nCLASS:PRIVATE\nTRANSP:TRANSPARENT\nSTATUS:TENTATIVE");
        let (v, _) = fair.made(&draft("2027-01-19T15:00:00+01:00", "2027-01-19T16:00:00+01:00")).unwrap();
        assert_eq!((times(&v)[0], text(&v["start"], "timeZone"), text(&v, "summary")), ("2027-01-19T09:00:00-05:00", "America/New_York", "Other"));
        assert_eq!((text(&v, "visibility"), text(&v, "transparency"), text(&v, "status"), uids(&v).next()), ("private", "transparent", "tentative", Some("f")));
        // Made a whole day, it is free time as any other.
        let day = |d: &str| When::Date(d.parse().unwrap());
        let whole = Draft::new(CalId::new("a", "a"), day("2027-01-19"), day("2027-01-20"));
        assert_eq!(times(&fair.made(&whole).unwrap().0), ["2027-01-19", "2027-01-20"]);
        // A series moves with all its lines, and its own days go with it.
        let series = found("", &[&format!("{ROWING}\nEXDATE;TZID=Europe/Amsterdam:20270120T180000"), "UID:rowing\nSUMMARY:Rowing in the dark\nRECURRENCE-ID;TZID=Europe/Amsterdam:20270113T180000\nDTSTART;TZID=Europe/Amsterdam:20270113T180000\nDTEND;TZID=Europe/Amsterdam:20270113T193000"]).remove(0);
        let as_it_is = draft("2027-01-06T18:00:00+01:00", "2027-01-06T19:30:00+01:00");
        let (v, days) = series.made(&as_it_is).unwrap();
        assert_eq!((v["recurrence"].clone(), days.len()), (series.event["recurrence"].clone(), 1));
        let (v, days) = series.made(&draft("2027-01-07T19:00:00+01:00", "2027-01-07T20:00:00+01:00")).unwrap();
        assert_eq!((times(&v)[0], days.len()), ("2027-01-07T19:00:00+01:00", 0));
        assert_eq!(v["recurrence"], json!(["RRULE:FREQ=WEEKLY;COUNT=6", "EXDATE;TZID=Europe/Amsterdam:20270121T190000"]));
        // What is typed about a series takes the place of the file's.
        let (v, days) = series.made(&Draft { repeat: Some("FREQ=DAILY".into()), ..as_it_is }).unwrap();
        assert_eq!((v["recurrence"].clone(), days.len()), (json!(["RRULE:FREQ=DAILY"]), 0));
    }

    #[test]
    fn the_last_word_on_an_event_counts() {
        let v = |n: u8, title: &str| format!("UID:x\nSEQUENCE:{n}\nSUMMARY:{title}\nDTSTART:20270119T090000");
        let all = read(&[file("", &[&v(1, "Second"), &v(0, "First")]), file("", &[&v(1, "Third")])], &home()).unwrap();
        assert_eq!(all.iter().map(|f| text(&f.event, "summary")).collect::<Vec<_>>(), ["Third"]);
        // Without a UID each is one by itself.
        assert_eq!(found("", &["DTSTART:20270119T090000", "DTSTART:20270119T090000"]).len(), 2);
    }

    #[test]
    fn a_file_without_events_says_why() {
        let e = "UID:x\nDTSTART:20270119T090000";
        let why = |s: &str| read(&[s.to_owned()], &home()).unwrap_err();
        assert_eq!(why("Dear Sam,\nBEGIN with this: no"), Nothing::Unreadable);
        assert_eq!(why("BEGIN:VCALENDAR\nVERSION:1.0\nBEGIN:VEVENT\nDTSTART:20270119T090000\nEND:VEVENT\nEND:VCALENDAR"), Nothing::Unreadable);
        assert_eq!(why(&file("BEGIN:VTODO\nSUMMARY:Paint\nEND:VTODO", &[])), Nothing::Empty);
        assert_eq!(why(&file("METHOD:REPLY", &[e])), Nothing::Answer);
        assert_eq!(why(&file("METHOD:CANCEL", &[e])), Nothing::Cancelled);
        assert_eq!(why(&file("", &[&format!("{e}\nSTATUS:CANCELLED")])), Nothing::Cancelled);
        assert_eq!(decode(b"\xef\xbb\xbfa"), "a");
        assert_eq!(decode(b"Caf\xe9"), "Caf\u{e9}");
    }

    #[test]
    fn what_is_there_already_is_found() {
        let now: Zoned = "2027-01-13T13:52:00+01:00[Europe/Amsterdam]".parse().unwrap();
        let cal = CalId::new("a", "a");
        let folder = std::env::temp_dir().join(format!("datebook-files-{}-{}", std::process::id(), change::new_id()));
        let store = Store::open(&folder).unwrap();
        store.keep_calendars("a", &[json!({ "id": "a", "primary": true, "accessRole": "owner" }), json!({ "id": "b", "accessRole": "owner", "hidden": true })], None, true).unwrap();
        let accounts = [Account { address: "a".into(), allowed: true, ticked: false }];
        let look = |f: &Found| known(&store, &accounts, std::slice::from_ref(f), &now).unwrap().remove(0).map(|t| (t.h.key(), t.same));
        let key = |id: &str, t: &str| format!("a/a/{id}/{}", format!("{t}[Europe/Amsterdam]").parse::<Zoned>().unwrap().timestamp().as_second());
        let put = |c: &CalId, v: Value| store.answered(c, text(&v, "id"), Some(&v)).unwrap();
        let single = |t: &str| one("", &format!("UID:fair@x\nSUMMARY:Fair\nDTSTART:{t}"));
        assert_eq!(look(&single("20270119T090000")), None);
        // An invitation that Google has, by the UID it came with. In a
        // calendar that doesn't show it isn't there.
        let at = |t: &str| json!({ "dateTime": t, "timeZone": "Europe/Amsterdam" });
        let fair = json!({ "id": "e1", "iCalUID": "fair@x", "summary": "Fair", "start": at("2027-01-19T09:00:00+01:00"), "end": at("2027-01-19T10:00:00+01:00") });
        put(&CalId::new("a", "b"), fair.clone());
        assert_eq!(look(&single("20270119T090000")), None);
        put(&cal, fair);
        assert_eq!(look(&single("20270119T090000")), Some((key("e1", "2027-01-19T09:00:00+01:00"), true)));
        assert_eq!(look(&single("20270120T090000")), Some((key("e1", "2027-01-19T09:00:00+01:00"), false)));
        // A series that came from a file, before Google has it, with a day
        // that was moved. It opens at the next day that comes.
        let series = found("", &[ROWING, "UID:rowing\nSUMMARY:Rowing\nRECURRENCE-ID;TZID=Europe/Amsterdam:20270113T180000\nDTSTART;TZID=Europe/Amsterdam:20270114T190000"]).remove(0);
        assert_eq!(look(&series), None);
        let done = store.put(&act([(&series.event, &*series.days)], &cal, None)).unwrap();
        let id = done.act[0].event.clone();
        assert_eq!(look(&series), Some((key(&done.act[1].event, "2027-01-14T19:00:00+01:00"), true)));
        let day = |t: &str| one("", &format!("UID:rowing\nRECURRENCE-ID;TZID=Europe/Amsterdam:{t}\nDTSTART;TZID=Europe/Amsterdam:{t}"));
        assert_eq!(look(&day("20270127T180000")), Some((key(&id, "2027-01-27T18:00:00+01:00"), true)));
        assert!(look(&day("20270128T180000")).is_some_and(|t| !t.1));
        // Taken back, it is gone.
        store.take_back(&done).unwrap();
        assert_eq!(look(&series), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
