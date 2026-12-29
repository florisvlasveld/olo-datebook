//! Writes into the text that a CalDAV server has for an event. Only the
//! lines of what changed are touched. Every other line stays letter by
//! letter, with its place and its folds: programs put things there that
//! Datebook doesn't know.

use std::collections::{BTreeSet, HashMap};

use jiff::{Timestamp, tz::TimeZone};
use olo_calendar::{
    event::{self, When, duration_text, zone},
    ical::{self, Component, Line},
    rrule::{civil, civil_text},
};
use serde_json::{Map, Value, json};

use crate::{
    busy,
    change::{day_id, day_of, has_day, is_done, lay, plain_lines, written},
    files::{as_first, name_zone, same, settled, zone_names},
    model::{text as word, when},
    net::Fault,
    texts::{self, Text},
    video, zones,
};

/// What is said of a text that isn't as the standard has it.
pub(crate) fn odd() -> Fault {
    Fault::Refused(0, "this event is written in a way Datebook can’t change".into())
}

/// `BEGIN`, what is inside, and `END`.
#[derive(Debug, Clone)]
struct Sheet {
    name: String,
    begin: String,
    inside: Vec<Piece>,
    end: String,
}

#[derive(Debug, Clone)]
enum Piece {
    /// A line as it was written, and what it says.
    Line(String, Option<Line>),
    Part(Sheet),
}

/// A line of our own. (No text of anyone can begin another line in it.)
fn paper(l: &Line) -> String {
    ical::fold(&l.write().chars().filter(|c| !c.is_control() || *c == '\t').collect::<String>())
}

impl Sheet {
    /// None: it isn't one calendar with everything closed that was opened.
    /// Such a text is shown as well as it goes, and never written into.
    fn read(text: &str) -> Option<Sheet> {
        let mut raw: Vec<String> = Vec::new();
        for l in text.trim_start_matches('\u{feff}').split_inclusive('\n') {
            let goes_on = l.starts_with([' ', '\t']) || l.trim_end_matches(['\r', '\n']).is_empty();
            match raw.last_mut() {
                Some(last) if goes_on => last.push_str(l),
                None if goes_on => {}
                _ => raw.push(l.to_owned()),
            }
        }
        let (mut open, mut whole): (Vec<Sheet>, Option<Sheet>) = (Vec::new(), None);
        for r in raw {
            let line = ical::unfold(&r).first().and_then(|l| Line::parse(l));
            let named = |n: &str| line.as_ref().filter(|l| l.name == n).map(|l| l.value.trim().to_ascii_uppercase());
            if let Some(name) = named("BEGIN") {
                open.push(Sheet { name, begin: r, inside: Vec::new(), end: String::new() });
            } else if let Some(name) = named("END") {
                let mut s = open.pop().filter(|s| s.name == name)?;
                s.end = r;
                match open.last_mut() {
                    Some(over) => over.inside.push(Piece::Part(s)),
                    None if whole.is_some() => return None,
                    None => whole = Some(s),
                }
            } else {
                open.last_mut()?.inside.push(Piece::Line(r, line));
            }
        }
        whole.filter(|s| open.is_empty() && s.name == "VCALENDAR")
    }

    fn write_into(&self, out: &mut String) {
        out.push_str(&self.begin);
        for p in &self.inside {
            match p {
                Piece::Line(raw, _) => out.push_str(raw),
                Piece::Part(s) => s.write_into(out),
            }
        }
        out.push_str(&self.end);
        // (The last line of a text can be without its end.)
        if !self.end.ends_with('\n') {
            out.push('\n');
        }
    }

    /// (An answer in XML has lost what the standard wants at a line's end.)
    fn write(&self) -> String {
        let mut out = String::new();
        self.write_into(&mut out);
        whole(&out)
    }

    fn component(&self) -> Component {
        let mut c = Component::new(&self.name);
        for p in &self.inside {
            match p {
                Piece::Line(_, l) => c.lines.extend(l.clone()),
                Piece::Part(s) => c.children.push(s.component()),
            }
        }
        c
    }

    fn lines(&self) -> impl Iterator<Item = &Line> {
        self.inside.iter().filter_map(|p| if let Piece::Line(_, l) = p { l.as_ref() } else { None })
    }

    fn get(&self, name: &str) -> Option<&Line> {
        self.lines().find(|l| l.name == name)
    }

    fn is(p: &Piece, name: &str) -> bool {
        matches!(p, Piece::Line(_, Some(l)) if l.name == name)
    }

    fn drop(&mut self, name: &str) {
        self.inside.retain(|p| !Sheet::is(p, name));
    }

    /// Behind the last line of its name, else behind all lines.
    fn add(&mut self, l: Line) {
        let last = self.inside.iter().rposition(|p| Sheet::is(p, &l.name)).map(|i| i + 1);
        let at = last.or_else(|| self.inside.iter().position(|p| matches!(p, Piece::Part(_)))).unwrap_or(self.inside.len());
        self.inside.insert(at, Piece::Line(paper(&l), Some(l)));
    }

    /// In the place of the first of its name.
    fn put(&mut self, l: Line) {
        let Some(at) = self.inside.iter().position(|p| Sheet::is(p, &l.name)) else { return self.add(l) };
        let mut n = 0;
        self.inside.retain(|p| {
            n += usize::from(Sheet::is(p, &l.name));
            !Sheet::is(p, &l.name) || n == 1
        });
        if self.get(&l.name) != Some(&l) {
            self.inside[at] = Piece::Line(paper(&l), Some(l));
        }
    }
}

/// The clocks that a text uses.
struct Clocks {
    /// Each by what the text calls it, and the name everyone knows.
    names: HashMap<String, String>,
    home: TimeZone,
    /// Those that need their rules written down.
    new: BTreeSet<String>,
    /// The event is at a time without a zone, so its days are too.
    floats: bool,
}

impl Clocks {
    fn of(c: &Component, home: &TimeZone) -> Clocks {
        let mut names = zone_names(c, home);
        let said = c.children_named("VEVENT").flat_map(|e| &e.lines).filter_map(|l| l.param("TZID").map(str::to_owned)).chain(c.children_named("VTIMEZONE").filter_map(|z| z.text("TZID")));
        for id in said {
            if let Some(n) = zone(&id).as_ref().and_then(TimeZone::iana_name) {
                names.insert(id, n.to_owned());
            }
        }
        Clocks { names, home: home.clone(), new: BTreeSet::new(), floats: false }
    }

    fn named(&self, l: &Line) -> Line {
        let mut l = l.clone();
        name_zone(&mut l, &self.names);
        l
    }

    /// The times in a line. (A period has its end behind a stroke.)
    fn times(&self, l: &Line) -> Vec<Option<When>> {
        let mut l = self.named(l);
        l.params.retain(|p| p.0 != "VALUE" || p.1.first().is_some_and(|v| v.eq_ignore_ascii_case("DATE")));
        l.value.split(',').map(|v| When::read(&Line { value: v.split('/').next().unwrap_or("").trim().to_owned(), ..l.clone() })).collect()
    }

    fn line(&mut self, name: &str, w: &When, like: Option<&Line>) -> Line {
        let When::Zoned(z) = w else { return w.line(name) };
        let Some(known) = z.time_zone().iana_name().filter(|_| *z.time_zone() != TimeZone::UTC) else { return w.line(name) };
        if self.floats && self.home.iana_name() == Some(known) {
            return When::Floating(z.datetime()).line(name);
        }
        let own = like.and_then(|l| l.param("TZID")).filter(|id| self.names.get(*id).is_some_and(|n| n == known));
        let id = own.or_else(|| self.names.iter().filter(|(_, n)| *n == known).map(|(id, _)| id.as_str()).min()).map(str::to_owned);
        let id = id.unwrap_or_else(|| {
            self.new.insert(known.to_owned());
            self.names.insert(known.to_owned(), known.to_owned());
            known.to_owned()
        });
        Line::new(name, civil_text(z.datetime(), false)).with("TZID", id)
    }
}

/// One `VEVENT` of a text.
struct One {
    /// Which piece of the calendar it is.
    at: usize,
    read: event::Event,
}

/// The events in a calendar: the one that is the event itself, or the whole
/// series, and those for a day by itself. (Of two about the same, the last
/// word counts.)
fn events(sheet: &Sheet, clocks: &Clocks) -> Option<(Option<One>, Vec<One>)> {
    let (mut whole, mut days): (Option<One>, Vec<One>) = (None, Vec::new());
    for (at, p) in sheet.inside.iter().enumerate() {
        let Piece::Part(s) = p else { continue };
        if s.name != "VEVENT" {
            continue;
        }
        let mut c = s.component();
        c.lines.iter_mut().for_each(|l| name_zone(l, &clocks.names));
        let one = One { at, read: event::Event::read(&c)? };
        let later = |old: &One| one.read.sequence >= old.read.sequence;
        match &one.read.recurrence_id {
            None if whole.as_ref().is_none_or(later) => whole = Some(one),
            None => {}
            Some(day) => match days.iter_mut().find(|d| d.read.recurrence_id.as_ref() == Some(day)) {
                Some(old) if later(old) => *old = one,
                Some(_) => {}
                None => days.push(one),
            },
        }
    }
    Some((whole, days))
}

/// Which day an ID of ours is of, in a series that begins at `first`.
fn day(id: &str, first: &When) -> Option<When> {
    let said = id.rsplit_once('_')?.1;
    let at = civil(said)?;
    match first {
        When::Zoned(f) if said.ends_with('Z') => at.to_zoned(TimeZone::UTC).ok().map(|z| When::Zoned(z.with_time_zone(f.time_zone().clone()))),
        When::Date(_) if !said.contains('T') => Some(When::Date(at.date())),
        _ => None,
    }
}

fn first_of(v: &Value) -> Option<When> {
    when(v.get("start"), None)
}

/// Whether a series leaves a day out.
fn is_out(series: &Value, day: &When) -> bool {
    let lines = series.get("recurrence").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    lines.filter_map(Line::parse).filter(|l| l.name == "EXDATE").flat_map(|l| l.value.split(',').filter_map(|v| When::read(&Line { value: v.trim().to_owned(), ..l.clone() })).collect::<Vec<_>>()).any(|w| same(&w, day))
}

/// A `VEVENT` that was taken out of this text before, if it is for this day.
fn of_day(kept: Option<&str>, sheet: &Sheet, clocks: &Clocks, id: &str, event: &str, first: &When) -> Option<(Sheet, event::Event, Component)> {
    let s = Sheet::read(&format!("BEGIN:VCALENDAR\n{}\nEND:VCALENDAR\n", kept?.trim_end()))?;
    let part = s.inside.into_iter().find_map(|p| if let Piece::Part(s) = p { Some(s).filter(|s| s.name == "VEVENT") } else { None })?;
    let uid = |s: &Sheet| s.get("UID").map(|l| l.value.trim().to_owned());
    let theirs = sheet.inside.iter().find_map(|p| if let Piece::Part(s) = p { uid(s) } else { None });
    let mut c = part.component();
    c.lines.iter_mut().for_each(|l| name_zone(l, &clocks.names));
    let e = event::Event::read(&c)?;
    let day = day_id(id, &as_first(e.recurrence_id.as_ref()?, first, &clocks.home));
    (uid(&part) == theirs && day == event).then_some((part, e, c))
}

/// An event in a text as it is now: also a day that is as its series has
/// it, and one that was left out, which is cancelled. `kept`: that day as it
/// was before. None: there is no such day.
pub(crate) fn seen(text: &Text, event: &str, kept: Option<&str>, home: &TimeZone) -> Option<Value> {
    let events = text.events.as_ref()?;
    let of = |id: &str| events.iter().find(|v| word(v, "id") == id);
    if let Some(v) = of(event) {
        return Some(v.clone());
    }
    let series = of(&text.id)?;
    let first = first_of(series)?;
    let at = day(event, &first).filter(|at| event.starts_with(&text.id) && has_day(series, at, false))?;
    let mut v = day_of(series, &written(&at));
    if is_out(series, &at) {
        let before = Sheet::read(&text.text).and_then(|s| {
            let clocks = Clocks::of(&s.component(), home);
            let (_, e, c) = of_day(kept, &s, &clocks, &text.id, event, &first)?;
            Some(texts::one(&e, &c, &[], home))
        });
        if let Some(mut b) = before {
            for k in ["id", "recurringEventId", "originalStartTime"] {
                b[k] = v[k].clone();
            }
            v = b;
        }
        v["status"] = json!("cancelled");
    }
    Some(v)
}

/// A text after a change.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Changed {
    pub text: String,
    /// The days that were changed by themselves and that it doesn't have any
    /// more, each with what it said.
    pub taken: Vec<(String, String)>,
}

/// The parts of an event, by the names that a change has for them, from the
/// fields that would go to Google.
fn parts(body: &Value) -> Map<String, Value> {
    let mut to = body.as_object().cloned().unwrap_or_default();
    if let (Some(start), Some(end)) = (to.remove("start"), to.remove("end")) {
        to.insert("when".into(), json!({ "start": start, "end": end }));
    }
    to
}

/// The person, as an invitation of theirs names them.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Host {
    /// Empty: the server doesn't say which address is theirs.
    pub address: String,
    pub name: String,
}

/// Changes parts of an event in its text. `event` can be a day of it.
pub(crate) fn changed(text: &Text, event: &str, body: &Value, kept: Option<&str>, host: &Host, home: &TimeZone, now: Timestamp) -> Result<Changed, Fault> {
    let mut sheet = Sheet::read(&text.text).ok_or_else(odd)?;
    let mut clocks = Clocks::of(&sheet.component(), home);
    let (whole, days) = events(&sheet, &clocks).ok_or_else(odd)?;
    let of = |id: &str| text.events.iter().flatten().find(|v| word(v, "id") == id);
    let to = parts(body);
    let mut taken = Vec::new();
    let first = whole.as_ref().or(days.first()).map(|o| settled(&o.read.start, home, true)).ok_or_else(odd)?;
    clocks.floats = whole.as_ref().or(days.first()).is_some_and(|o| matches!(o.read.start, When::Floating(_)));
    // Each with the day it is for.
    let days: Vec<(usize, When)> = days.iter().filter_map(|d| Some((d.at, as_first(d.read.recurrence_id.as_ref()?, &first, home)))).collect();
    let raw = |sheet: &Sheet, at: usize| {
        let mut s = String::new();
        if let Piece::Part(p) = &sheet.inside[at] {
            p.write_into(&mut s);
        }
        s
    };
    if event == text.id {
        let (at, now_is) = (whole.ok_or_else(odd)?.at, of(event).ok_or_else(odd)?);
        let mut gone = BTreeSet::new();
        if to.contains_key("when") || to.contains_key("recurrence") {
            let mut new = now_is.clone();
            to.iter().for_each(|(k, v)| lay(&mut new, k, v));
            // Google does the same with a day that its series hasn't any
            // more.
            gone.extend(days.iter().filter(|(_, o)| !has_day(&new, o, false)).map(|d| d.0));
        }
        let stay: Vec<When> = days.iter().filter(|d| !gone.contains(&d.0)).map(|d| d.1.clone()).collect();
        if let Piece::Part(e) = &mut sheet.inside[at] {
            fill(e, now_is, &to, &stay, &mut clocks, host, now)?;
        }
        // (Who is invited to a series, or no longer, is so for the days that
        // have a part of their own too.)
        if let Some(l) = to.get("attendees") {
            let list = List::of(now_is, l);
            for (at, _) in days.iter().filter(|d| !gone.contains(&d.0)) {
                if let Piece::Part(e) = &mut sheet.inside[*at] {
                    list.others(e, host)?;
                }
            }
        }
        taken.extend(days.iter().filter(|d| gone.contains(&d.0)).map(|(at, o)| (day_id(&text.id, o), raw(&sheet, *at))));
        remove(&mut sheet, &gone);
    } else {
        let at = day(event, &first).filter(|_| event.starts_with(&text.id)).ok_or_else(odd)?;
        let own = days.iter().find(|d| same(&d.1, &at)).map(|d| d.0);
        let off = to.get("status").is_some_and(|s| s == "cancelled");
        match (own, &whole) {
            (_, Some(w)) if off => {
                if let Piece::Part(e) = &mut sheet.inside[w.at]
                    && !of(&text.id).is_some_and(|s| is_out(s, &at))
                {
                    let l = clocks.line("EXDATE", &at, e.get("DTSTART").cloned().as_ref());
                    e.add(l);
                    stamp(e, now, true);
                }
                if let Some(at) = own {
                    taken.push((event.to_owned(), raw(&sheet, at)));
                    remove(&mut sheet, &BTreeSet::from([at]));
                }
            }
            (Some(i), _) => {
                let now_is = of(event).ok_or_else(odd)?.clone();
                if let Piece::Part(e) = &mut sheet.inside[i] {
                    fill(e, &now_is, &to, &[], &mut clocks, host, now)?;
                }
            }
            (None, None) => return Err(odd()),
            (None, Some(w)) => {
                let series = of(&text.id).ok_or_else(odd)?;
                let before = of_day(kept, &sheet, &clocks, &text.id, event, &first);
                let was_kept = before.is_some();
                let (mut e, now_is) = match before {
                    Some((s, e, c)) => (s, texts::one(&e, &c, &[], home)),
                    None => {
                        let Piece::Part(s) = &sheet.inside[w.at] else { return Err(odd()) };
                        let now_is = day_of(series, &written(&at));
                        let mut e = s.clone();
                        let id = clocks.line("RECURRENCE-ID", &at, e.get("DTSTART").cloned().as_ref());
                        alone(&mut e, &now_is, &mut clocks);
                        e.put(id);
                        (e, now_is)
                    }
                };
                // (Back as it was in the series: no part of its own.)
                if was_kept || to.iter().any(|(k, v)| !is_done(&now_is, k, v)) {
                    fill(&mut e, &now_is, &to, &[], &mut clocks, host, now)?;
                    let last = sheet.inside.iter().rposition(|p| matches!(p, Piece::Part(s) if s.name == "VEVENT")).map_or(sheet.inside.len(), |i| i + 1);
                    sheet.inside.insert(last, Piece::Part(e));
                }
                if let Piece::Part(e) = &mut sheet.inside[w.at]
                    && is_out(series, &at)
                {
                    let is = |w: &When| same(&as_first(w, &first, home), &at);
                    sift(e, "EXDATE", &clocks, |w| !is(w));
                    stamp(e, now, true);
                }
            }
        }
    }
    hosted(&mut sheet);
    add_zones(&mut sheet, &clocks, &first);
    Ok(Changed { text: sheet.write(), taken })
}

/// Makes a series one of its days.
fn alone(e: &mut Sheet, day: &Value, clocks: &mut Clocks) {
    ["RRULE", "EXRULE", "RDATE", "EXDATE"].iter().for_each(|n| e.drop(n));
    times(e, day, clocks);
}

fn remove(sheet: &mut Sheet, gone: &BTreeSet<usize>) {
    let mut n = 0;
    sheet.inside.retain(|_| {
        n += 1;
        !gone.contains(&(n - 1))
    });
}

/// The rules of the zones that weren't there, before the first event. Each
/// has the name that the text knows it by.
fn add_zones(sheet: &mut Sheet, clocks: &Clocks, first: &When) {
    let at = sheet.inside.iter().position(|p| matches!(p, Piece::Part(_))).unwrap_or(sheet.inside.len());
    for id in clocks.new.iter().rev() {
        let part = |s: Sheet| s.inside.into_iter().find_map(|p| if let Piece::Part(z) = p { Some(z) } else { None });
        let Some(name) = clocks.names.get(id) else { continue };
        if let Some(mut z) = zones::rules(name, first.local().year()).and_then(|r| part(Sheet::read(&format!("BEGIN:VCALENDAR\r\n{r}END:VCALENDAR\r\n"))?)) {
            z.put(Line::new("TZID", id.clone()));
            sheet.inside.insert(at, Piece::Part(z));
        }
    }
}

/// The text without one of its events: a day of someone else's series, of
/// which the person has nothing more. None: nothing would be left.
pub(crate) fn without(text: &Text, event: &str, home: &TimeZone) -> Result<Option<String>, Fault> {
    let mut sheet = Sheet::read(&text.text).ok_or_else(odd)?;
    let (whole, days) = events(&sheet, &Clocks::of(&sheet.component(), home)).ok_or_else(odd)?;
    if whole.is_some() || days.len() < 2 {
        return Ok(None);
    }
    let first = settled(&days[0].read.start, home, true);
    let gone: BTreeSet<usize> = days.iter().filter(|d| d.read.recurrence_id.as_ref().is_some_and(|r| day_id(&text.id, &as_first(r, &first, home)) == event)).map(|d| d.at).collect();
    if gone.is_empty() {
        return Err(Fault::Unknown);
    }
    remove(&mut sheet, &gone);
    Ok(Some(sheet.write()))
}

/// Where a new event comes from: one that is in the copy, with all that its
/// text has.
pub(crate) struct From<'a> {
    pub text: &'a Text,
    pub event: &'a str,
    /// The days that were changed by themselves come along.
    pub days: bool,
}

/// The parts of a new event that are written down.
const ALL: [&str; 11] = ["when", "summary", "recurrence", "location", "description", "status", "visibility", "transparency", "reminders", "extendedProperties", "conferenceData"];

/// The text of a new event. Of those who were invited to what it comes from,
/// only who is on its own list is, and each has to answer anew.
pub(crate) fn new(event: &Value, from: Option<&From>, host: &Host, home: &TimeZone, now: Timestamp) -> Result<String, Fault> {
    let first = first_of(event).ok_or_else(odd)?;
    let empty = concat!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Datebook//Datebook ", env!("CARGO_PKG_VERSION"), "//EN\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
    // (One that can't be written into is made from what is known of it.)
    let (mut sheet, was, mut clocks) = from
        .and_then(|f| like(f, home))
        .or_else(|| {
            let s = Sheet::read(empty)?;
            let clocks = Clocks::of(&s.component(), home);
            Some((s, json!({}), clocks))
        })
        .ok_or_else(odd)?;
    let uid = Some(word(event, "iCalUID").trim()).filter(|u| !u.is_empty()).unwrap_or_else(|| word(event, "id"));
    let at = format!("{}Z", civil_text(now.to_zoned(TimeZone::UTC).datetime(), false));
    let mut all: Vec<&mut Sheet> = sheet.inside.iter_mut().filter_map(|p| if let Piece::Part(s) = p { Some(s).filter(|s| s.name == "VEVENT") } else { None }).collect();
    for e in &mut all {
        ["ATTENDEE", "ORGANIZER", "REQUEST-STATUS", "SEQUENCE"].iter().for_each(|n| e.drop(n));
        e.put(Line::new("UID", uid));
        ["DTSTAMP", "CREATED", "LAST-MODIFIED"].iter().for_each(|n| e.put(Line::new(n, at.clone())));
    }
    let main = all.iter().position(|e| e.get("RECURRENCE-ID").is_none()).unwrap_or(0);
    let stay: Vec<When> = all.iter().filter_map(|e| clocks.times(e.get("RECURRENCE-ID")?).pop().flatten()).map(|w| as_first(&w, &first, home)).collect();
    let e = all.into_iter().nth(main).ok_or_else(odd)?;
    clocks.floats = e.get("DTSTART").and_then(|l| clocks.times(l).pop().flatten()).is_some_and(|w| matches!(w, When::Floating(_)));
    if event.get("recurrence").is_none() {
        ["RRULE", "EXRULE", "RDATE", "EXDATE"].iter().for_each(|n| e.drop(n));
    }
    let to: Map<String, Value> = ALL.iter().map(|k| ((*k).to_owned(), crate::change::part(event, k))).collect();
    lay_in(e, &was, &to, &stay, &mut clocks);
    links(e, event);
    List::of(&Value::Null, &event["attendees"]).others(e, host)?;
    hosted(&mut sheet);
    // (Not every program describes the zones it uses, and a new event has
    // to.)
    let all = sheet.component();
    let there: Vec<String> = all.children_named("VTIMEZONE").filter_map(|z| z.text("TZID")).collect();
    let used = all.children_named("VEVENT").flat_map(|e| &e.lines).filter_map(|l| l.param("TZID"));
    clocks.new = used.filter(|id| !there.iter().any(|t| t == id)).map(str::to_owned).collect();
    add_zones(&mut sheet, &clocks, &first);
    Ok(sheet.write())
}

/// The text that a new event begins with, without the other events in it,
/// and what the event is in there.
fn like(f: &From, home: &TimeZone) -> Option<(Sheet, Value, Clocks)> {
    let was = seen(f.text, f.event, None, home)?;
    let mut s = Sheet::read(&f.text.text)?;
    let mut clocks = Clocks::of(&s.component(), home);
    let (whole, days) = events(&s, &clocks)?;
    let start = settled(&whole.as_ref().or(days.first())?.read.start, home, true);
    let of = |d: &One| Some(day_id(&f.text.id, &as_first(d.read.recurrence_id.as_ref()?, &start, home)));
    let own = days.iter().find(|d| of(d).as_deref() == Some(f.event)).map(|d| d.at);
    let main = own.or(whole.map(|w| w.at))?;
    let mut n = 0;
    s.inside.retain(|p| {
        n += 1;
        !matches!(p, Piece::Part(s) if s.name == "VEVENT") || n - 1 == main || f.days && days.iter().any(|d| d.at == n - 1)
    });
    s.drop("METHOD");
    if let Some(Piece::Part(e)) = s.inside.iter_mut().find(|p| matches!(p, Piece::Part(s) if s.name == "VEVENT")).filter(|_| !f.days && f.event != f.text.id) {
        e.drop("RECURRENCE-ID");
        alone(e, &was, &mut clocks);
    }
    Some((s, was, clocks))
}

/// Lays parts into an event, and says when.
fn fill(e: &mut Sheet, now_is: &Value, to: &Map<String, Value>, stay: &[When], clocks: &mut Clocks, host: &Host, now: Timestamp) -> Result<(), Fault> {
    let left = |k: &str| to.get(k).is_some_and(|v| !is_done(now_is, k, v));
    // (Only the host counts the versions of a meeting.)
    let theirs = now_is.get("organizer").is_some_and(|o| !crate::model::yes(o, "self"));
    let more = !theirs && to.keys().any(|k| !matches!(k.as_str(), "reminders" | "transparency") && left(k));
    // (Who said yes to one time hasn't to another. Google does this by
    // itself. That it ends sooner is no other time.)
    let often = |v: &Value| plain_lines(v).into_iter().filter(|l| l.contains("FREQ=")).map(|l| l.split(';').filter(|p| !p.starts_with("UNTIL=") && !p.starts_with("COUNT=")).collect::<Vec<_>>().join(";")).collect::<Vec<_>>();
    if !theirs && (left("when") || to.get("recurrence").is_some_and(|r| often(r) != often(&now_is["recurrence"]))) {
        let own: Vec<String> = guests(now_is).filter(|g| crate::model::yes(g, "self")).map(|g| word(g, "email").to_lowercase()).collect();
        each_guest(e, |l| if !own.contains(&texts::address(l)) { answers(l, "NEEDS-ACTION") });
    }
    if let Some(l) = to.get("attendees") {
        let list = List::of(now_is, l);
        list.others(e, host)?;
        if let Some((who, answer)) = &list.answer {
            each_guest(e, |l| if texts::address(l) == *who { answers(l, answer) });
        }
    }
    lay_in(e, now_is, to, stay, clocks);
    stamp(e, now, more);
    Ok(())
}

// Who is invited.

fn guests(v: &Value) -> impl Iterator<Item = &Value> {
    v.get("attendees").and_then(Value::as_array).into_iter().flatten()
}

/// What changes in a list of guests.
struct List<'a> {
    add: Vec<&'a Value>,
    gone: Vec<String>,
    /// The person's own address and answer, when that is another.
    answer: Option<(String, &'static str)>,
}

impl List<'_> {
    fn of<'a>(now_is: &'a Value, to: &'a Value) -> List<'a> {
        let to: Vec<&Value> = to.as_array().into_iter().flatten().collect();
        let (who, own) = (|g: &Value| word(g, "email").trim().to_lowercase(), |g: &&Value| crate::model::yes(g, "self"));
        let said = |g: &Value| match word(g, "responseStatus") {
            "accepted" => "ACCEPTED",
            "declined" => "DECLINED",
            "tentative" => "TENTATIVE",
            _ => "NEEDS-ACTION",
        };
        let is_in = |all: &[&Value], g: &Value| all.iter().any(|x| who(x) == who(g));
        let was: Vec<&Value> = guests(now_is).collect();
        List {
            add: to.iter().filter(|g| !own(g) && !is_in(&was, g)).copied().collect(),
            gone: was.iter().filter(|g| !own(g) && !is_in(&to, g)).map(|g| who(g)).collect(),
            answer: to.iter().find(|g| own(g)).filter(|g| was.iter().any(|w| who(w) == who(g) && said(w) != said(g))).map(|g| (who(g), said(g))),
        }
    }

    /// Those who come on the list, and those who go off it. With the first
    /// guest the person is its host, and comes themselves.
    fn others(&self, e: &mut Sheet, host: &Host) -> Result<(), Fault> {
        e.inside.retain(|p| !matches!(p, Piece::Line(_, Some(l)) if l.name == "ATTENDEE" && self.gone.contains(&texts::address(l))));
        for g in &self.add {
            let (who, name) = (word(g, "email").trim(), word(g, "displayName").trim());
            if !is_address(who) {
                return Err(Fault::Refused(0, format!("“{who}” isn’t an address that can be invited")));
            }
            let there: Vec<String> = e.lines().filter(|l| l.name == "ATTENDEE").map(texts::address).collect();
            if there.contains(&who.to_lowercase()) {
                continue;
            }
            if e.get("ORGANIZER").is_none() {
                if !is_address(&host.address) {
                    return Err(Fault::Refused(0, "the server doesn’t say which address is yours".into()));
                }
                let named = |l: Line| if host.name.is_empty() { l } else { l.with("CN", &*host.name) };
                e.put(named(Line::new("ORGANIZER", format!("mailto:{}", host.address))));
                if !there.contains(&host.address.to_lowercase()) {
                    e.add(named(Line::new("ATTENDEE", format!("mailto:{}", host.address))).with("ROLE", "CHAIR").with("PARTSTAT", "ACCEPTED"));
                }
            }
            let l = Line::new("ATTENDEE", format!("mailto:{who}"));
            let l = if name.is_empty() { l } else { l.with("CN", name) };
            let l = l.with("CUTYPE", if crate::model::yes(g, "resource") { "ROOM" } else { "INDIVIDUAL" });
            let l = l.with("ROLE", if crate::model::yes(g, "optional") { "OPT-PARTICIPANT" } else { "REQ-PARTICIPANT" });
            e.add(l.with("PARTSTAT", "NEEDS-ACTION").with("RSVP", "TRUE"));
        }
        Ok(())
    }
}

/// Whether mail can go there, as far as that shows. Nothing in it ends the
/// address or begins something else.
fn is_address(a: &str) -> bool {
    a.split_once('@').is_some_and(|(who, at)| !who.is_empty() && !at.is_empty() && !at.contains('@')) && !a.chars().any(|c| c.is_whitespace() || c.is_control() || ",;:<>\"()[]\\".contains(c))
}

fn each_guest(e: &mut Sheet, mut to: impl FnMut(&mut Line)) {
    for p in &mut e.inside {
        if let Piece::Line(raw, Some(l)) = p
            && l.name == "ATTENDEE"
        {
            let old = l.clone();
            to(l);
            if *l != old {
                *raw = paper(l);
            }
        }
    }
}

fn answers(l: &mut Line, to: &str) {
    match l.params.iter_mut().find(|(n, _)| n == "PARTSTAT") {
        Some((_, v)) => *v = vec![to.to_owned()],
        None => l.params.push(("PARTSTAT".into(), vec![to.to_owned()])),
    }
}

/// Every part of a series names its host, or none does: the server mails
/// nobody when only a day of it has one.
fn hosted(sheet: &mut Sheet) {
    let mut all: Vec<&mut Sheet> = sheet.inside.iter_mut().filter_map(|p| if let Piece::Part(s) = p { Some(s).filter(|s| s.name == "VEVENT") } else { None }).collect();
    let Some(host) = all.iter().find_map(|e| e.get("ORGANIZER")).cloned() else { return };
    for e in all.iter_mut().filter(|e| e.get("ORGANIZER").is_none()) {
        e.put(host.clone());
    }
}

/// `more`: it says something else than before to others too.
fn stamp(e: &mut Sheet, now: Timestamp, more: bool) {
    let at = format!("{}Z", civil_text(now.to_zoned(TimeZone::UTC).datetime(), false));
    e.put(Line::new("DTSTAMP", at.clone()));
    e.put(Line::new("LAST-MODIFIED", at));
    if more {
        let n: u32 = e.get("SEQUENCE").and_then(|l| l.value.trim().parse().ok()).unwrap_or(0);
        e.put(Line::new("SEQUENCE", (n + 1).to_string()));
    }
}

/// Start and end. A line that says the same stays.
fn times(e: &mut Sheet, to: &Value, clocks: &mut Clocks) {
    for (name, k) in [("DTSTART", "start"), ("DTEND", "end")] {
        let Some(w) = when(to.get(k), None) else { continue };
        let old = e.get(name).cloned();
        let was = old.as_ref().and_then(|l| clocks.times(l).pop().flatten()).map(|o| settled(&o, &clocks.home, true));
        if was.is_none_or(|o| o.is_date() != w.is_date() || !same(&o, &w)) {
            let start = e.get("DTSTART").cloned();
            e.put(clocks.line(name, &w, old.as_ref().or(start.as_ref())));
        }
    }
    e.drop("DURATION");
}

fn lay_in(e: &mut Sheet, now_is: &Value, to: &Map<String, Value>, stay: &[When], clocks: &mut Clocks) {
    for (k, v) in to.iter().filter(|(k, v)| !is_done(now_is, k, v)) {
        let words = v.as_str().unwrap_or("").trim();
        match k.as_str() {
            "summary" | "location" | "description" => {
                // (What says the same in another way would now say something
                // else.)
                let (name, also): (_, &[&str]) = match k.as_str() {
                    "summary" => ("SUMMARY", &[]),
                    "location" => ("LOCATION", &["GEO", "X-APPLE-STRUCTURED-LOCATION"]),
                    _ => ("DESCRIPTION", &["X-ALT-DESC"]),
                };
                also.iter().for_each(|n| e.drop(n));
                let language = e.get(name).and_then(|l| l.param("LANGUAGE")).map(str::to_owned);
                match (words, language) {
                    ("", _) => e.drop(name),
                    (w, Some(l)) => e.put(Line::text(name, w).with("LANGUAGE", l)),
                    (w, None) => e.put(Line::text(name, w)),
                }
            }
            "when" => times(e, v, clocks),
            "recurrence" => repeat(e, now_is, v, stay, clocks),
            "transparency" => {
                e.drop("X-MICROSOFT-CDO-BUSYSTATUS");
                match words {
                    "transparent" => e.put(Line::new("TRANSP", "TRANSPARENT")),
                    _ if e.get("TRANSP").is_some() => e.put(Line::new("TRANSP", "OPAQUE")),
                    _ => {}
                }
            }
            "visibility" => match words {
                "private" | "confidential" => e.put(Line::new("CLASS", words.to_ascii_uppercase())),
                _ => e.drop("CLASS"),
            },
            "status" => e.put(Line::new("STATUS", if words == "tentative" { "TENTATIVE" } else { "CONFIRMED" })),
            "reminders" => remind(e, now_is, v),
            "extendedProperties" => {
                let marked = json!({ "extendedProperties": v });
                match busy::read(&marked) {
                    Some(n) => e.put(Line::new(texts::BUSY, format!("{n:016x}"))),
                    None => e.drop(texts::BUSY),
                }
                if busy::is_whole(&marked) { e.put(Line::new(texts::WHOLE, "1")) } else { e.drop(texts::WHOLE) }
            }
            _ => {}
        }
    }
}

/// The lines about how it repeats. `stay`: days that have a part of their
/// own. Some programs take those out of the series as well.
fn repeat(e: &mut Sheet, now_is: &Value, to: &Value, stay: &[When], clocks: &mut Clocks) {
    let lines: Vec<Line> = to.as_array().into_iter().flatten().filter_map(|l| Line::parse(l.as_str()?)).collect();
    let rule = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_str).find(|l| l.to_ascii_uppercase().starts_with("RRULE:")).map(str::to_owned);
    match lines.iter().find(|l| l.name == "RRULE") {
        None => e.drop("RRULE"),
        Some(l) => {
            if rule(&now_is["recurrence"]).is_none_or(|old| plain_lines(&json!([old])) != plain_lines(&json!([l.write()]))) {
                let mut l = l.clone();
                if clocks.floats {
                    // (Without a zone its last moment has none either.)
                    let local = |p: &str| {
                        let at = civil(p.strip_prefix("UNTIL=")?.strip_suffix('Z')?)?.to_zoned(TimeZone::UTC).ok()?;
                        Some(format!("UNTIL={}", civil_text(at.with_time_zone(clocks.home.clone()).datetime(), false)))
                    };
                    l.value = l.value.split(';').map(|p| local(p).unwrap_or_else(|| p.to_owned())).collect::<Vec<_>>().join(";");
                }
                e.put(l);
            }
        }
    }
    let Some(first) = first_of(now_is).or_else(|| e.get("DTSTART").and_then(|l| clocks.times(l).pop().flatten()).map(|w| settled(&w, &clocks.home, true))) else { return };
    let home = clocks.home.clone();
    for name in ["RDATE", "EXDATE"] {
        let wanted: Vec<When> = lines.iter().filter(|l| l.name == name).flat_map(|l| l.value.split(',').filter_map(|v| When::read(&Line { value: v.trim().to_owned(), ..l.clone() })).collect::<Vec<_>>()).collect();
        let mut there: Vec<When> = Vec::new();
        sift(e, name, clocks, |w| {
            let w = as_first(w, &first, &home);
            let stays = wanted.iter().any(|x| same(x, &w)) || name == "EXDATE" && stay.iter().any(|x| same(x, &w));
            if stays {
                there.push(w);
            }
            stays
        });
        for w in wanted.iter().filter(|w| !there.iter().any(|x| same(x, w))) {
            let l = clocks.line(name, w, e.get("DTSTART").cloned().as_ref());
            e.add(l);
        }
    }
}

/// Leaves some times out of the lines of a name. A line of which all stay
/// isn't touched.
fn sift(e: &mut Sheet, name: &str, clocks: &Clocks, mut stays: impl FnMut(&When) -> bool) {
    let mut out = Vec::with_capacity(e.inside.len());
    for p in std::mem::take(&mut e.inside) {
        let Piece::Line(raw, Some(l)) = p else {
            out.push(p);
            continue;
        };
        if l.name != name {
            out.push(Piece::Line(raw, Some(l)));
            continue;
        }
        let read = clocks.times(&l);
        // (One that can't be read isn't ours to take away.)
        let left: Vec<&str> = l.value.split(',').zip(&read).filter(|(_, w)| w.as_ref().is_none_or(&mut stays)).map(|(v, _)| v).collect();
        if left.len() == read.len() {
            out.push(Piece::Line(raw, Some(l)));
        } else if !left.is_empty() {
            let l = Line { value: left.join(","), ..l.clone() };
            out.push(Piece::Line(paper(&l), Some(l)));
        }
    }
    e.inside = out;
}

/// The reminders on a screen. What else rings or mails stays as it is.
fn remind(e: &mut Sheet, now_is: &Value, to: &Value) {
    if crate::model::yes(to, "useDefault") || to.is_null() {
        return;
    }
    let wanted: Vec<i64> = to.get("overrides").and_then(Value::as_array).into_iter().flatten().filter_map(|o| o["minutes"].as_i64()).collect();
    let mut there = Vec::new();
    e.inside.retain(|p| {
        let Piece::Part(a) = p else { return true };
        let Some(m) = Some(a).filter(|a| a.name == "VALARM").and_then(|a| texts::alarm(&a.component())) else { return true };
        there.push(m);
        wanted.contains(&m)
    });
    let title = Some(word(now_is, "summary")).filter(|t| !t.is_empty()).map(str::to_owned).or_else(|| e.get("SUMMARY").map(Line::as_text)).unwrap_or_else(|| "Reminder".into());
    for m in wanted.iter().filter(|m| !there.contains(m)) {
        let line = |l: Line| Piece::Line(paper(&l), Some(l));
        e.inside.push(Piece::Part(Sheet {
            name: "VALARM".into(),
            begin: "BEGIN:VALARM\r\n".into(),
            inside: vec![line(Line::new("ACTION", "DISPLAY")), line(Line::text("DESCRIPTION", &title)), line(Line::new("TRIGGER", duration_text(-m * 60)))],
            end: "END:VALARM\r\n".into(),
        }));
    }
}

/// The meeting and the files of an event from elsewhere.
fn links(e: &mut Sheet, event: &Value) {
    let has = |e: &Sheet, url: &str| e.lines().any(|l| l.value.trim() == url || l.name == "LOCATION" && l.as_text().contains(url));
    let meets = video::of(&json!({ "conferenceData": event.get("conferenceData"), "hangoutLink": event.get("hangoutLink") }), "", "").map(|v| v.url);
    if let Some(url) = meets.filter(|u| !has(e, u)) {
        // (The first is for programs that know no other way.)
        if e.get("URL").is_none() {
            e.put(Line::new("URL", url.clone()));
        }
        e.add(Line::new("CONFERENCE", url).with("VALUE", "URI").with("FEATURE", "VIDEO"));
    }
    for f in event.get("attachments").and_then(Value::as_array).into_iter().flatten() {
        let (name, url) = (word(f, "title"), word(f, "fileUrl"));
        if url.starts_with("https://") && !has(e, url) {
            let l = Line::new("ATTACH", url);
            e.add(if name.is_empty() { l } else { l.with("FILENAME", name) });
        }
    }
}

/// A text with the ends that the standard wants its lines to have.
pub(crate) fn whole(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

// When others are busy.

/// The question for the outbox: when these people are busy.
pub(crate) fn who_is_busy(me: &str, who: &[&str], (from, to): (i64, i64), now: Timestamp) -> String {
    let at = |t: i64| format!("{}Z", civil_text(Timestamp::from_second(t).unwrap_or_default().to_zoned(TimeZone::UTC).datetime(), false));
    let asked: String = who.iter().filter(|a| is_address(a)).map(|a| paper(&Line::new("ATTENDEE", format!("mailto:{a}")))).collect();
    format!(
        concat!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Datebook//Datebook ", env!("CARGO_PKG_VERSION"), "//EN\r\nMETHOD:REQUEST\r\nBEGIN:VFREEBUSY\r\nUID:{}-{}\r\nDTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\n{}{}END:VFREEBUSY\r\nEND:VCALENDAR\r\n"),
        now.as_second(),
        from,
        at(now.as_second()),
        at(from),
        at(to),
        paper(&Line::new("ORGANIZER", format!("mailto:{me}"))),
        asked
    )
}

/// The times in an answer about one person. None: it has none to tell.
pub(crate) fn busy_times(text: &str) -> Option<Vec<(i64, i64)>> {
    let all = ical::parse(text);
    let mut said = all.iter().flat_map(|c| c.children_named("VFREEBUSY")).peekable();
    said.peek()?;
    let moment = |s: &str| Some(When::read(&Line::new("DTSTART", s.trim()))?.moment(&TimeZone::UTC).timestamp().as_second());
    let span = |p: &str| {
        let (from, to) = p.split_once('/')?;
        let from = moment(from)?;
        Some((from, if to.trim_start().starts_with(['P', '+']) { from + event::duration(to.trim())? } else { moment(to)? }))
    };
    let busy = said.flat_map(|c| c.all("FREEBUSY").filter(|l| l.param("FBTYPE").is_none_or(|t| !t.eq_ignore_ascii_case("FREE"))).flat_map(|l| l.value.split(',').filter_map(span).collect::<Vec<_>>()).collect::<Vec<_>>());
    Some(crate::people::together(busy.collect()))
}

// What the guard asks of what goes out.

/// Everyone whom a text names as its host or a guest. It doesn't matter
/// whether the rest of it can be read, and a line that can't be is nobody
/// known.
pub(crate) fn everyone(text: &str) -> Vec<String> {
    named(text, &["ATTENDEE", "ORGANIZER"])
}

fn named(text: &str, names: &[&str]) -> Vec<String> {
    let is = |l: &str| names.iter().any(|n| l.get(..n.len()).is_some_and(|x| x.eq_ignore_ascii_case(n)));
    let who = |l: &str| Line::parse(l).map_or_else(|| l.to_owned(), |l| l.value.trim().to_lowercase().trim_start_matches("mailto:").trim().to_owned());
    ical::unfold(text).iter().map(|l| l.trim_start()).filter(|l| is(l)).map(who).collect()
}

/// Whether a text names anyone but the person. `me`: their own addresses.
pub(crate) fn has_others(text: &str, me: &[String]) -> bool {
    everyone(text).iter().any(|a| !me.contains(a))
}

/// Whether it is someone else's, and the person is their guest. (Where they
/// are neither by the names that the server has for them, it can know more
/// than it said.)
pub(crate) fn is_theirs(text: &str, me: &[String]) -> bool {
    let (hosts, guests) = (named(text, &["ORGANIZER"]), named(text, &["ATTENDEE"]));
    !hosts.is_empty() && !hosts.iter().any(|h| me.contains(h)) && guests.iter().any(|g| me.contains(g))
}

/// Whether two texts differ in nothing but what is the person's alone: their
/// reminders and, in someone else's event, whether it shows them as busy. A
/// server mails nobody about those. (Tried with Cyrus on 2026-12-28.) A day
/// of a series that gets a part of its own for them is else as its series
/// has it.
pub(crate) fn only_own(old: &str, new: &str, me: &[String]) -> bool {
    let theirs = is_theirs(old, me) && is_theirs(new, me);
    let bare = |text: &str| -> Option<(Component, Vec<Component>)> {
        let mut c = Sheet::read(text)?.component();
        let (mut events, rest) = std::mem::take(&mut c.children).into_iter().partition::<Vec<_>, _>(|e| e.name == "VEVENT");
        c.children = rest;
        for e in &mut events {
            e.children.retain(|a| a.name != "VALARM");
            e.lines.retain(|l| !matches!(&*l.name, "DTSTAMP" | "LAST-MODIFIED") && !(theirs && matches!(&*l.name, "TRANSP" | "X-MICROSOFT-CDO-BUSYSTATUS")));
        }
        Some((c, events))
    };
    let (Some((a, old)), Some((b, new))) = (bare(old), bare(new)) else { return false };
    let day = |e: &Component| e.get("RECURRENCE-ID").cloned();
    let as_series = |e: &Component| {
        let Some(series) = old.iter().find(|s| day(s).is_none()) else { return false };
        let same_lines = |e: &Component| e.lines.iter().filter(|l| !matches!(&*l.name, "RECURRENCE-ID" | "DTSTART" | "DTEND" | "DURATION" | "RRULE" | "EXRULE" | "RDATE" | "EXDATE")).cloned().collect::<Vec<_>>();
        let (Some(s), Some(d)) = (olo_calendar::event::Event::read(series), olo_calendar::event::Event::read(e)) else { return false };
        let long = |e: &olo_calendar::event::Event| e.end.local().since(e.start.local()).ok().map(|s| s.fieldwise());
        let on = |w: &When| (w.is_date(), w.moment(&TimeZone::UTC).timestamp());
        same_lines(series) == same_lines(e) && series.children == e.children && long(&s).is_some() && long(&s) == long(&d) && d.recurrence_id.as_ref().is_some_and(|r| on(r) == on(&d.start))
    };
    a == b && old.iter().all(|e| new.iter().any(|x| day(x) == day(e))) && new.iter().all(|e| old.iter().find(|x| day(x) == day(e)).map_or_else(|| as_series(e), |x| x == e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::{reminders, span};

    fn home() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    fn now() -> Timestamp {
        "2027-01-10T09:00:00Z".parse().unwrap()
    }

    fn at(day: i8, hour: i8) -> When {
        When::Zoned(jiff::civil::date(2027, 1, day).at(hour, 0, 0, 0).to_zoned(home()).unwrap())
    }

    fn host() -> Host {
        Host { address: "sam@example.org".into(), name: "Sam".into() }
    }

    /// As a server has it, with a name that is an ID.
    fn held(text: &str) -> Text {
        Text::new("/cal/abcde.ics", "\"1\"", text.to_owned(), &[], &home())
    }

    fn held_as(text: &str) -> Text {
        held(&text.trim_start().replace('\n', "\r\n"))
    }

    fn of<'a>(t: &'a Text, id: &str) -> &'a Value {
        t.events.as_ref().unwrap().iter().find(|v| word(v, "id") == id).unwrap_or_else(|| panic!("no {id} in {}", t.text))
    }

    /// The lines that went and those that came, but for the three that say
    /// when and how often it changed. All others are still in their order.
    fn news(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
        let own = |l: &&str| !["DTSTAMP", "LAST-MODIFIED", "SEQUENCE"].iter().any(|n| l.starts_with(n));
        let (old, new): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').filter(own).collect(), new.split_inclusive('\n').filter(own).collect());
        // The longest run that both have.
        let mut long = vec![vec![0usize; new.len() + 1]; old.len() + 1];
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                long[i][j] = if old[i] == new[j] { long[i + 1][j + 1] + 1 } else { long[i + 1][j].max(long[i][j + 1]) };
            }
        }
        let (mut i, mut j, mut gone, mut come) = (0, 0, Vec::new(), Vec::new());
        while i < old.len() || j < new.len() {
            if i < old.len() && j < new.len() && old[i] == new[j] {
                (i, j) = (i + 1, j + 1);
            } else if j == new.len() || i < old.len() && long[i + 1][j] >= long[i][j + 1] {
                gone.push(old[i].trim_end().to_owned());
                i += 1;
            } else {
                assert!(new[j].ends_with("\r\n"), "{:?}", new[j]);
                come.push(new[j].trim_end().to_owned());
                j += 1;
            }
        }
        (gone, come)
    }

    /// With what other programs write: lines that Datebook doesn't know,
    /// small letters, folds of their own, a zone by another name, lines
    /// behind an alarm.
    const FULL: &str = "
BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Someone//Else 3.1//EN
X-WR-CALNAME:Sam
BEGIN:VTIMEZONE
TZID:Our time
X-LIC-LOCATION:Europe/Amsterdam
BEGIN:STANDARD
DTSTART:19701025T030000
RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU
TZOFFSETFROM:+0200
TZOFFSETTO:+0100
END:STANDARD
END:VTIMEZONE
BEGIN:VEVENT
UID:3F25-E0
DTSTAMP:20270101T080000Z
summary;language=en;X-ODD=\"a;b\":Lunch\\, wi
 th Eva
DTSTART;TZID=Our time:20270113T120000
DURATION:PT1H
LOCATION;ALTREP=\"cid:part1@example.org\":Kade 40
GEO:52.37;4.89
X-APPLE-STRUCTURED-LOCATION;VALUE=URI;X-TITLE=Kade 40:geo:52.37,4.89
DESCRIPTION:A long line that someone's program folded in a place of its o
\twn\\nand a second one
X-ALT-DESC;FMTTYPE=text/html:<p>A long line</p>
CATEGORIES:FRIENDS,FOOD
X-UNKNOWN;X-A=1,2:kept \\; as it is
COLOR:turquoise
ATTACH;FMTTYPE=text/plain;ENCODING=BASE64;VALUE=BINARY:TG9yZW0=
BEGIN:VALARM
ACTION:DISPLAY
TRIGGER:-PT15M
X-WHO:me
END:VALARM
BEGIN:VALARM
ACTION:EMAIL
TRIGGER:-P1D
SUMMARY:By mail
END:VALARM
X-AFTER-THE-ALARMS:yes
SEQUENCE:4
END:VEVENT
END:VCALENDAR
";

    #[test]
    fn only_what_changes_is_touched() {
        let t = held_as(FULL);
        let words = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let timed = |a: When, b: When| {
            let v = span(&a, &b);
            json!({ "start": v["start"], "end": v["end"] })
        };
        let cases: Vec<(Value, &[&str], &[&str])> = vec![
            (json!({ "summary": "Dinner; with Eva" }), &["summary;language=en;X-ODD=\"a;b\":Lunch\\, wi", " th Eva"], &["SUMMARY;LANGUAGE=en:Dinner\\; with Eva"]),
            (json!({ "summary": null }), &["summary;language=en;X-ODD=\"a;b\":Lunch\\, wi", " th Eva"], &[]),
            (
                json!({ "location": "Station" }),
                &["LOCATION;ALTREP=\"cid:part1@example.org\":Kade 40", "GEO:52.37;4.89", "X-APPLE-STRUCTURED-LOCATION;VALUE=URI;X-TITLE=Kade 40:geo:52.37,4.89"],
                &["LOCATION:Station"],
            ),
            (
                json!({ "description": "Bring:\n- shoes\u{7}" }),
                &["DESCRIPTION:A long line that someone's program folded in a place of its o", "\twn\\nand a second one", "X-ALT-DESC;FMTTYPE=text/html:<p>A long line</p>"],
                &["DESCRIPTION:Bring:\\n- shoes"],
            ),
            // The zone keeps the name it has there.
            (timed(at(13, 13), at(13, 14)), &["DTSTART;TZID=Our time:20270113T120000", "DURATION:PT1H"], &["DTSTART;TZID=Our time:20270113T130000", "DTEND;TZID=Our time:20270113T140000"]),
            (timed(at(13, 12), at(13, 15)), &["DURATION:PT1H"], &["DTEND;TZID=Our time:20270113T150000"]),
            (
                timed(When::Date(jiff::civil::date(2027, 1, 14)), When::Date(jiff::civil::date(2027, 1, 15))),
                &["DTSTART;TZID=Our time:20270113T120000", "DURATION:PT1H"],
                &["DTSTART;VALUE=DATE:20270114", "DTEND;VALUE=DATE:20270115"],
            ),
            (json!({ "transparency": "transparent" }), &[], &["TRANSP:TRANSPARENT"]),
            (json!({ "visibility": "private" }), &[], &["CLASS:PRIVATE"]),
            (json!({ "recurrence": ["RRULE:FREQ=WEEKLY"] }), &[], &["RRULE:FREQ=WEEKLY"]),
            (json!({ "extendedProperties": { "private": { "datebookBusy": "00000000000000ff" } } }), &[], &["X-DATEBOOK-BUSY:00000000000000ff"]),
            (json!({ "extendedProperties": { "private": { "datebookBusy": "00000000000000ff", "datebookWhole": "1" } } }), &[], &["X-DATEBOOK-BUSY:00000000000000ff", "X-DATEBOOK-WHOLE:1"]),
            // The one that mails isn't Datebook's.
            (json!({ "reminders": reminders(Some(&[15, 60])) }), &[], &["BEGIN:VALARM", "ACTION:DISPLAY", "DESCRIPTION:Lunch\\, with Eva", "TRIGGER:-PT1H", "END:VALARM"]),
            (json!({ "reminders": reminders(Some(&[])) }), &["ACTION:DISPLAY", "TRIGGER:-PT15M", "X-WHO:me", "END:VALARM", "BEGIN:VALARM"], &[]),
            // As it is already: nothing at all.
            (json!({ "summary": "Lunch, with Eva", "location": "Kade 40", "reminders": reminders(Some(&[15])), "start": of(&t, "abcde")["start"], "end": of(&t, "abcde")["end"] }), &[], &[]),
        ];
        for (body, gone, come) in cases {
            let c = changed(&t, "abcde", &body, None, &host(), &home(), now()).unwrap();
            assert_eq!(news(&t.text, &c.text), (words(gone), words(come)), "{body}");
            // And it says what was meant.
            let new = held(&c.text);
            for (k, v) in parts(&body) {
                let v = if k == "description" { json!("Bring:\n- shoes") } else { v };
                assert!(is_done(of(&new, "abcde"), &k, &v), "{k}: {}", of(&new, "abcde"));
            }
            assert!(c.taken.is_empty() && c.text.contains("DTSTAMP:20270110T090000Z\r\n") && c.text.contains("LAST-MODIFIED:20270110T090000Z\r\n"));
        }
    }

    #[test]
    fn a_change_of_ones_own_does_not_count_as_a_new_version() {
        let t = held_as(FULL);
        let version = |body: Value| changed(&t, "abcde", &body, None, &host(), &home(), now()).unwrap().text.lines().find(|l| l.starts_with("SEQUENCE")).unwrap().to_owned();
        assert_eq!((version(json!({ "summary": "Dinner" })), version(json!({ "reminders": reminders(Some(&[5])) })), version(json!({ "transparency": "transparent" }))), ("SEQUENCE:5".into(), "SEQUENCE:4".into(), "SEQUENCE:4".into()));
    }

    const SERIES: &str = "
BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VEVENT
UID:choir
DTSTART;TZID=Europe/Amsterdam:20270106T190000
DTEND;TZID=Europe/Amsterdam:20270106T210000
RRULE:FREQ=WEEKLY;BYDAY=WE
EXDATE;TZID=Europe/Amsterdam:20270113T190000,20270120T190000
SUMMARY:Choir
X-SONGS:12
BEGIN:VALARM
ACTION:DISPLAY
TRIGGER:-PT30M
END:VALARM
END:VEVENT
BEGIN:VEVENT
UID:choir
RECURRENCE-ID;TZID=Europe/Amsterdam:20270127T190000
DTSTART;TZID=Europe/Amsterdam:20270127T200000
DTEND;TZID=Europe/Amsterdam:20270127T220000
SUMMARY:Choir, an hour later
X-SONGS:7
END:VEVENT
END:VCALENDAR
";
    /// The third of February, an ordinary day of it.
    const PLAIN: &str = "abcde_20270203T180000Z";
    const MOVED: &str = "abcde_20270127T180000Z";
    const OUT: &str = "abcde_20270113T180000Z";

    fn step(t: &Text, event: &str, body: Value, kept: Option<&str>) -> (Text, Vec<(String, String)>) {
        let c = changed(t, event, &body, kept, &host(), &home(), now()).unwrap();
        (held(&c.text), c.taken)
    }

    #[test]
    fn one_day_of_a_series() {
        let t = held_as(SERIES);
        // It gets a part of its own, with all that the series says.
        let (new, _) = step(&t, PLAIN, json!({ "summary": "Choir, in church" }), None);
        let (gone, come) = news(&t.text, &new.text);
        assert!(gone.is_empty(), "{gone:?}");
        assert_eq!(come, [
            "BEGIN:VEVENT",
            "UID:choir",
            "DTSTART;TZID=Europe/Amsterdam:20270203T190000",
            "DTEND;TZID=Europe/Amsterdam:20270203T210000",
            "SUMMARY:Choir\\, in church",
            "X-SONGS:12",
            "RECURRENCE-ID;TZID=Europe/Amsterdam:20270203T190000",
            "BEGIN:VALARM",
            "ACTION:DISPLAY",
            "TRIGGER:-PT30M",
            "END:VALARM",
            "END:VEVENT",
        ]);
        assert_eq!((word(of(&new, PLAIN), "summary"), word(of(&new, "abcde"), "summary")), ("Choir, in church", "Choir"));
        // Changed once more, only that line is.
        let (more, _) = step(&new, PLAIN, json!({ "summary": "Choir, outside" }), None);
        assert_eq!(news(&new.text, &more.text), (vec!["SUMMARY:Choir\\, in church".into()], vec!["SUMMARY:Choir\\, outside".into()]));
    }

    #[test]
    fn a_day_that_goes_and_comes_back() {
        let t = held_as(SERIES);
        let off = || json!({ "status": "cancelled" });
        let on = || json!({ "status": "confirmed" });
        // An ordinary day.
        let (new, taken) = step(&t, PLAIN, off(), None);
        assert_eq!((news(&t.text, &new.text), taken), ((vec![], vec!["EXDATE;TZID=Europe/Amsterdam:20270203T190000".into()]), vec![]));
        assert_eq!(word(&seen(&new, PLAIN, None, &home()).unwrap(), "status"), "cancelled");
        let (back, _) = step(&new, PLAIN, on(), None);
        assert_eq!(news(&t.text, &back.text), (vec![], vec![]));
        // One that was changed by itself comes back as it was, with what
        // Datebook doesn't know.
        let (new, taken) = step(&t, MOVED, off(), None);
        assert_eq!((taken.len(), taken[0].0.as_str()), (1, MOVED));
        assert!(!new.text.contains("an hour later") && !new.text.contains("X-SONGS:7"));
        let kept = Some(taken[0].1.as_str());
        let v = seen(&new, MOVED, kept, &home()).unwrap();
        assert_eq!((word(&v, "status"), word(&v, "summary"), word(&v["start"], "dateTime")), ("cancelled", "Choir, an hour later", "2027-01-27T20:00:00+01:00"));
        let (back, _) = step(&new, MOVED, on(), kept);
        assert_eq!(news(&t.text, &back.text), (vec![], vec![]));
        // What was kept of another day is of no use, and neither is a day of
        // another event.
        let (back, _) = step(&new, MOVED, on(), Some(&taken[0].1.replace("20270127T19", "20270303T19")));
        assert!(!back.text.contains("X-SONGS:7") && seen(&back, MOVED, None, &home()).unwrap()["status"] == "confirmed" || word(&seen(&back, MOVED, None, &home()).unwrap(), "summary") == "Choir");
        assert!(!step(&new, MOVED, on(), Some(&taken[0].1.replace("UID:choir", "UID:other"))).0.text.contains("X-SONGS:7"));
        // One of two in a line.
        let (new, _) = step(&t, OUT, on(), None);
        assert_eq!(news(&t.text, &new.text), (vec!["EXDATE;TZID=Europe/Amsterdam:20270113T190000,20270120T190000".into()], vec!["EXDATE;TZID=Europe/Amsterdam:20270120T190000".into()]));
        // A day that the series doesn't have.
        assert_eq!(seen(&t, "abcde_20270204T180000Z", None, &home()), None);
        assert_eq!(seen(&t, "other_20270203T180000Z", None, &home()), None);
    }

    #[test]
    fn a_series_that_moves_or_ends_drops_the_days_it_has_no_more() {
        let t = held_as(SERIES);
        let series = of(&t, "abcde").clone();
        let (when_new, lines) = crate::change::moved(&series, &at(6, 19), &span(&at(6, 18), &at(6, 20))).unwrap();
        let (new, taken) = step(&t, "abcde", json!({ "start": when_new["start"], "end": when_new["end"], "recurrence": lines }), None);
        assert_eq!(taken.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), [MOVED]);
        assert_eq!(new.events.as_ref().unwrap().len(), 1);
        let (gone, come) = news(&t.text, &new.text);
        assert!(gone.contains(&"X-SONGS:7".to_owned()) && !gone.contains(&"X-SONGS:12".to_owned()) && !gone.iter().any(|l| l.starts_with("RRULE")), "{gone:?}");
        assert_eq!(come, ["DTSTART;TZID=Europe/Amsterdam:20270106T180000", "DTEND;TZID=Europe/Amsterdam:20270106T200000", "EXDATE;TZID=Europe/Amsterdam:20270113T180000", "EXDATE;TZID=Europe/Amsterdam:20270120T180000"]);
        // It ends before that day, or after it.
        let until = |u: &str| json!({ "recurrence": [format!("RRULE:FREQ=WEEKLY;BYDAY=WE;UNTIL={u}"), "EXDATE;TZID=Europe/Amsterdam:20270113T190000,20270120T190000"] });
        assert_eq!(step(&t, "abcde", until("20270126T000000Z"), None).1.len(), 1);
        let (new, taken) = step(&t, "abcde", until("20270302T000000Z"), None);
        assert_eq!((taken, news(&t.text, &new.text)), (vec![], (vec!["RRULE:FREQ=WEEKLY;BYDAY=WE".into()], vec!["RRULE:FREQ=WEEKLY;BYDAY=WE;UNTIL=20270302T000000Z".into()])));
        // It doesn't repeat any more.
        let (new, taken) = step(&t, "abcde", json!({ "recurrence": null }), None);
        assert_eq!((taken.len(), new.events.as_ref().unwrap().len(), new.text.contains("EXDATE")), (1, 1, false));
    }

    /// Some programs take a day that was changed out of the series as well.
    #[test]
    fn a_changed_day_that_is_left_out_too_stays_so() {
        let t = held(&SERIES.trim_start().replace("20270120T190000", "20270127T190000").replace('\n', "\r\n"));
        let lines = json!(["RRULE:FREQ=WEEKLY;BYDAY=WE;COUNT=9", "EXDATE;TZID=Europe/Amsterdam:20270113T190000"]);
        assert_eq!(news(&t.text, &step(&t, "abcde", json!({ "recurrence": lines }), None).0.text), (vec!["RRULE:FREQ=WEEKLY;BYDAY=WE".into()], vec!["RRULE:FREQ=WEEKLY;BYDAY=WE;COUNT=9".into()]));
    }

    #[test]
    fn a_time_without_a_zone_stays_one() {
        let t = held_as("
BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VEVENT
UID:pills
DTSTART:20270106T080000
DTEND:20270106T081500
RRULE:FREQ=DAILY
SUMMARY:Pills
END:VEVENT
END:VCALENDAR
");
        let (when_new, lines) = crate::change::moved(of(&t, "abcde"), &at(6, 8), &span(&at(6, 9), &at(6, 10))).unwrap();
        let (new, _) = step(&t, "abcde", json!({ "start": when_new["start"], "end": when_new["end"], "recurrence": lines }), None);
        assert_eq!(news(&t.text, &new.text).1, ["DTSTART:20270106T090000", "DTEND:20270106T100000"]);
        let (new, _) = step(&t, "abcde", json!({ "recurrence": ["RRULE:FREQ=DAILY;UNTIL=20270201T225959Z"] }), None);
        assert_eq!(news(&t.text, &new.text).1, ["RRULE:FREQ=DAILY;UNTIL=20270201T235959"]);
        let (new, _) = step(&t, "abcde_20270107T070000Z", json!({ "status": "cancelled" }), None);
        assert_eq!(news(&t.text, &new.text).1, ["EXDATE:20270107T080000"]);
    }

    fn event() -> Value {
        let mut v = json!({ "id": "abcde", "summary": "Lunch", "recurrence": ["RRULE:FREQ=WEEKLY"], "reminders": reminders(Some(&[10])), "location": "Kade 40", "description": "", "colorId": "4",
            "attendees": [{ "email": "eva@example.org" }], "organizer": { "email": "x", "self": true }, "conferenceData": { "entryPoints": [{ "entryPointType": "video", "uri": "https://meet.google.com/abc" }] },
            "attachments": [{ "title": "Plan; 2", "fileUrl": "https://example.org/f?a=1;b" }] });
        lay(&mut v, "when", &span(&at(13, 12), &at(13, 13)));
        v
    }

    #[test]
    fn a_new_event() {
        let text = new(&event(), None, &host(), &home(), now()).unwrap();
        let start = text.find("BEGIN:VEVENT").unwrap();
        assert!(text[..start].contains("TZID:Europe/Amsterdam\r\n") && everyone(&text) == ["sam@example.org", "sam@example.org", "eva@example.org"]);
        assert_eq!(text[start..].lines().collect::<Vec<_>>(), [
            "BEGIN:VEVENT",
            "UID:abcde",
            "DTSTAMP:20270110T090000Z",
            "CREATED:20270110T090000Z",
            "LAST-MODIFIED:20270110T090000Z",
            "DTSTART;TZID=Europe/Amsterdam:20270113T120000",
            "DTEND;TZID=Europe/Amsterdam:20270113T130000",
            "SUMMARY:Lunch",
            "RRULE:FREQ=WEEKLY",
            "LOCATION:Kade 40",
            "URL:https://meet.google.com/abc",
            "CONFERENCE;VALUE=URI;FEATURE=VIDEO:https://meet.google.com/abc",
            "ATTACH;FILENAME=\"Plan; 2\":https://example.org/f?a=1;b",
            "ORGANIZER;CN=Sam:mailto:sam@example.org",
            "ATTENDEE;CN=Sam;ROLE=CHAIR;PARTSTAT=ACCEPTED:mailto:sam@example.org",
            "ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=",
            " TRUE:mailto:eva@example.org",
            "BEGIN:VALARM",
            "ACTION:DISPLAY",
            "DESCRIPTION:Lunch",
            "TRIGGER:-PT10M",
            "END:VALARM",
            "END:VEVENT",
            "END:VCALENDAR",
        ]);
        // Nothing in it can begin a line of its own.
        let mut v = event();
        v["iCalUID"] = json!("a\r\nATTENDEE:mailto:eva@example.org");
        v["summary"] = json!("a\r\nATTENDEE:mailto:eva@example.org");
        v["recurrence"] = json!(["RRULE:FREQ=WEEKLY\r\nATTENDEE:mailto:eva@example.org"]);
        assert_eq!(everyone(&new(&v, None, &host(), &home(), now()).unwrap()).len(), 3);
        // At a time in UTC no zone is needed.
        let mut v = event();
        lay(&mut v, "when", &span(&When::Zoned("2027-01-13T11:00:00Z[UTC]".parse().unwrap()), &When::Zoned("2027-01-13T12:00:00Z[UTC]".parse().unwrap())));
        let text = new(&v, None, &host(), &home(), now()).unwrap();
        assert!(text.contains("DTSTART:20270113T110000Z\r\n") && !text.contains("VTIMEZONE"));
    }

    #[test]
    fn a_new_event_that_begins_with_another() {
        // The same event in another calendar.
        let t = held_as(FULL);
        let mut v = of(&t, "abcde").clone();
        v["id"] = json!("fghij");
        v["iCalUID"] = json!("fghij");
        let from = |text, event, days| From { text, event, days };
        let text = new(&v, Some(&from(&t, "abcde", true)), &host(), &home(), now()).unwrap();
        assert_eq!(news(&t.text, &text), (vec!["UID:3F25-E0".into()], vec!["UID:fghij".into(), "CREATED:20270110T090000Z".into()]));
        // A series with its changed days.
        let t = held_as(SERIES);
        let mut v = of(&t, "abcde").clone();
        v["iCalUID"] = json!("fghij");
        let text = new(&v, Some(&from(&t, "abcde", true)), &host(), &home(), now()).unwrap();
        // (That text doesn't say what its zone is.)
        assert_eq!(text.matches("BEGIN:VTIMEZONE\r\nTZID:Europe/Amsterdam\r\n").count(), 1);
        assert!(text.contains("X-SONGS:7") && text.matches("UID:fghij").count() == 2 && !text.contains("UID:choir"));
        assert_eq!(held(&text).events.unwrap().len(), 2);
        // One day of it as an event by itself: an ordinary one, and one that
        // was changed.
        for (id, songs) in [(PLAIN, "X-SONGS:12"), (MOVED, "X-SONGS:7")] {
            let mut v = seen(&t, id, None, &home()).unwrap();
            for k in ["recurringEventId", "originalStartTime"] {
                v.as_object_mut().unwrap().remove(k);
            }
            v["id"] = json!("abcde");
            v["iCalUID"] = json!("fghij");
            let text = new(&v, Some(&from(&t, id, false)), &host(), &home(), now()).unwrap();
            let new = held(&text);
            assert!(text.contains(songs) && text.matches("BEGIN:VEVENT").count() == 1 && !text.contains("RRULE:FREQ=WEEKLY") && !text.contains("EXDATE") && !text.contains("RECURRENCE-ID"), "{text}");
            assert!(is_done(of(&new, "abcde"), "when", &crate::change::part(&v, "when")) && word(of(&new, "abcde"), "summary") == word(&v, "summary"));
        }
    }

    #[test]
    fn what_is_not_as_it_should_be_is_left_alone() {
        let good = held_as(FULL);
        for wrong in ["", "<html>", "BEGIN:VCALENDAR\nBEGIN:VEVENT\nEND:VCALENDAR\n", "BEGIN:VCALENDAR\nEND:VCALENDAR\nBEGIN:VCALENDAR\nEND:VCALENDAR\n", "BEGIN:VEVENT\nEND:VEVENT\n"] {
            let t = Text { text: wrong.into(), ..good.clone() };
            assert!(matches!(changed(&t, "abcde", &json!({ "summary": "x" }), None, &host(), &home(), now()), Err(Fault::Refused(0, _))), "{wrong:?}");
        }
        // An answer in XML has lost the ends of its lines.
        let t = held(&FULL.trim_start().replace("\r\n", "\n"));
        assert_eq!(news(&good.text, &changed(&t, "abcde", &json!({ "transparency": "transparent" }), None, &host(), &home(), now()).unwrap().text), (vec![], vec!["TRANSP:TRANSPARENT".into()]));
    }

    #[test]
    fn who_is_named_shows_through_any_way_of_writing() {
        let me = ["sam@example.org".to_owned(), "/principals/sam/".to_owned()];
        let of = |lines: &str| format!("BEGIN:VEVENT\r\n{lines}\r\nEND:VEVENT\r\n");
        for yes in ["ATTENDEE:mailto:a@b", "attendee;CN=A:mailto:a@b", "ATTEN\r\n DEE:mailto:a@b", "X:1\nATTENDEE;X=1:mailto:a@b", "ORGANIZER:mailto:a@b", "ATTENDEE;CN=\"A", "ATTENDEE", "ATTENDEE:MAILTO:sam@example.org\r\nATTENDEE:/principals/eva/"] {
            assert!(has_others(&of(yes), &me), "{yes}");
        }
        for no in ["SUMMARY:ATTENDEE:mailto:a@b", "DESCRIPTION:x\\n\r\n ATTENDEE:mailto:a@b", "ORGANIZER:mailto:Sam@example.org\r\nATTENDEE;CN=\"A:b\":MAILTO:sam@example.org", "ATTENDEE:/principals/sam/"] {
            assert!(!has_others(&of(no), &me), "{no}");
        }
        assert!(is_theirs(&of("ORGANIZER:mailto:a@b\r\nATTENDEE:mailto:sam@example.org"), &me));
        assert!(!is_theirs(&of("ORGANIZER:mailto:sam@example.org\r\nATTENDEE:mailto:a@b"), &me) && !is_theirs(&of("ATTENDEE:mailto:a@b"), &me) && !is_theirs(&of("ORGANIZER:mailto:c@d\r\nATTENDEE:mailto:a@b"), &me));
    }

    /// The person, by both names that the server has for them.
    fn me() -> [String; 1] {
        [host().address]
    }

    fn held_by_me(text: &str) -> Text {
        Text::new("/cal/abcde.ics", "\"1\"", text.trim_start().replace("\r\n", "\n").replace('\n', "\r\n"), &me(), &home())
    }

    fn put(t: &Text, event: &str, name: &str, to: Value) -> Text {
        put_as(t, event, name, to, &host()).unwrap()
    }

    /// As a change goes out: the whole list, and not only who is new.
    fn put_as(t: &Text, event: &str, name: &str, to: Value, host: &Host) -> Result<Text, Fault> {
        let mut new = seen(t, event, None, &home()).unwrap();
        lay(&mut new, name, &to);
        let body = crate::change::body(&new, &Map::from_iter([(name.to_owned(), to)]));
        Ok(held_by_me(&changed(t, event, &body, None, host, &home(), now())?.text))
    }

    fn guest(a: &str) -> Value {
        crate::change::guest(a, "")
    }

    const PLAINLY: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:u\nSEQUENCE:4\nDTSTART:20270113T130000Z\nDTEND:20270113T140000Z\nSUMMARY:Lunch\nEND:VEVENT\nEND:VCALENDAR\n";

    #[test]
    fn who_comes_on_a_list_and_who_goes_off_it() {
        let t = held_by_me(PLAINLY);
        let add = |of: &[Value]| json!({ "add": of, "remove": [] });
        let new = put(&t, "abcde", "guests", add(&[crate::change::guest("Eva@example.org", "Eva, of the \"choir\""), guest("tom@example.org")]));
        let come = [
            "ORGANIZER;CN=Sam:mailto:sam@example.org",
            "ATTENDEE;CN=Sam;ROLE=CHAIR;PARTSTAT=ACCEPTED:mailto:sam@example.org",
            "ATTENDEE;CN=\"Eva, of the 'choir'\";CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:Eva@example.org",
            "ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:tom@example.org",
        ];
        assert_eq!(news(&t.text, &ical::unfold(&new.text).iter().map(|l| format!("{l}\r\n")).collect::<String>()), (vec![], come.map(str::to_owned).to_vec()));
        assert!(new.text.contains("SEQUENCE:5\r\n"));
        // One more, one less, and someone who is there already.
        let more = put(&new, "abcde", "guests", json!({ "add": [guest("mona@example.org"), guest("EVA@example.org")], "remove": [{ "email": "Tom@example.org" }] }));
        assert_eq!(everyone(&more.text), ["sam@example.org", "sam@example.org", "eva@example.org", "mona@example.org"]);
        // Nobody left: the host stays, as the server wants.
        let none = put(&more, "abcde", "guests", json!({ "add": [], "remove": [guest("eva@example.org"), guest("mona@example.org")] }));
        assert!(!has_others(&none.text, &me()) && none.text.contains("ORGANIZER"));
        // What could begin another line, or end the address, isn't one.
        for odd in ["eva", "eva@example.org\r\nATTENDEE:mailto:x@y", "e va@example.org", "eva@example.org,tom@example.org", "@example.org", "eva@", "a@b@c"] {
            assert!(put_as(&t, "abcde", "guests", add(&[guest(odd)]), &host()).is_err(), "{odd}");
        }
        assert!(put_as(&t, "abcde", "guests", add(&[guest("eva@example.org")]), &Host::default()).is_err());
    }

    const MEETING: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:u\nSEQUENCE:4\nDTSTART:20270113T130000Z\nDTEND:20270113T140000Z\nRRULE:FREQ=WEEKLY\nSUMMARY:Lunch\nORGANIZER:mailto:HOST\nATTENDEE;PARTSTAT=ACCEPTED;X-A=1:mailto:sam@example.org\nATTENDEE;PARTSTAT=ACCEPTED;SCHEDULE-STATUS=\"5.1\":mailto:eva@example.org\nATTENDEE:mailto:tom@example.org\nEND:VEVENT\nEND:VCALENDAR\n";
    const ITS_DAY: &str = "abcde_20270120T130000Z";

    fn meeting(host: &str) -> Text {
        held_by_me(&MEETING.replace("HOST", host))
    }

    #[test]
    fn another_time_has_to_be_answered_anew() {
        let t = meeting("sam@example.org");
        let states = |t: &Text| ical::unfold(&t.text).iter().filter(|l| l.starts_with("ATTENDEE")).map(|l| Line::parse(l).unwrap().param("PARTSTAT").unwrap_or("").to_owned()).collect::<Vec<_>>();
        let when = |h| span(&at(13, h), &at(13, h + 1));
        assert_eq!(states(&put(&t, "abcde", "when", when(16))), ["ACCEPTED", "NEEDS-ACTION", "NEEDS-ACTION"]);
        let day = put(&t, ITS_DAY, "when", span(&at(20, 16), &at(20, 17)));
        assert_eq!(states(&day), ["ACCEPTED", "ACCEPTED", "", "ACCEPTED", "NEEDS-ACTION", "NEEDS-ACTION"]);
        // The same time, other words, or that it ends sooner: no question.
        assert_eq!(states(&put(&t, "abcde", "when", when(14))), states(&t));
        assert_eq!(states(&put(&t, "abcde", "summary", json!("Dinner"))), states(&t));
        assert_eq!(states(&put(&t, "abcde", "recurrence", json!(["RRULE:FREQ=WEEKLY;UNTIL=20270301T000000Z"]))), states(&t));
        assert_eq!(states(&put(&t, "abcde", "recurrence", json!(["RRULE:FREQ=DAILY"]))), ["ACCEPTED", "NEEDS-ACTION", "NEEDS-ACTION"]);
    }

    #[test]
    fn an_answer_changes_the_persons_line_alone() {
        let t = meeting("lena@example.org");
        let no = |t: &Text, id: &str| put(t, id, "reply", json!({ "responseStatus": "declined", "comment": "I'm away" }));
        assert_eq!(news(&t.text, &no(&t, "abcde").text), (vec!["ATTENDEE;PARTSTAT=ACCEPTED;X-A=1:mailto:sam@example.org".into()], vec!["ATTENDEE;PARTSTAT=DECLINED;X-A=1:mailto:sam@example.org".into()]));
        // Only a host counts the versions, and nobody else says anything.
        let day = no(&t, ITS_DAY);
        assert!(day.text.matches("SEQUENCE:4\r\n").count() == 2 && day.text.matches("PARTSTAT=DECLINED").count() == 1 && !day.text.contains("away"));
        assert!(!only_own(&t.text, &day.text, &me()));
    }

    #[test]
    fn guests_of_a_series() {
        // A day with a part of its own, before anyone was invited.
        let t = put(&held_by_me(&PLAINLY.replace("SUMMARY", "RRULE:FREQ=WEEKLY\nSUMMARY")), ITS_DAY, "summary", json!("Dinner"));
        let add = json!({ "add": [guest("eva@example.org")], "remove": [] });
        // To one day: the whole series says whose it is. Without that, Cyrus
        // mails nobody.
        let day = put(&t, ITS_DAY, "guests", add.clone());
        assert_eq!((day.text.matches("ORGANIZER").count(), day.text.matches("mailto:eva@example.org").count()), (2, 1));
        // To all: that day too, and no longer in the same way.
        let all = put(&t, "abcde", "guests", add);
        assert_eq!((all.text.matches("ORGANIZER").count(), all.text.matches("mailto:eva@example.org").count()), (2, 2));
        let none = put(&all, "abcde", "guests", json!({ "add": [], "remove": [guest("eva@example.org")] }));
        assert!(!has_others(&none.text, &me()));
    }

    #[test]
    fn what_is_the_persons_alone() {
        let own = |t: &Text, new: &Text| only_own(&t.text, &new.text, &me());
        let rings = || reminders(Some(&[5]));
        for (host, free) in [("sam@example.org", false), ("lena@example.org", true)] {
            let t = meeting(host);
            for day in ["abcde", ITS_DAY] {
                assert!(own(&t, &put(&t, day, "reminders", rings())), "{host} {day}");
                assert_eq!(own(&t, &put(&t, day, "transparency", json!("transparent"))), free, "{host} {day}");
                for (k, v) in [("summary", json!("Dinner")), ("status", json!("cancelled")), ("guests", json!({ "add": [], "remove": [guest("tom@example.org")] })), ("when", span(&at(20, 16), &at(20, 17))), ("description", json!("x"))] {
                    if (day, k) != ("abcde", "status") {
                        assert!(!own(&t, &put(&t, day, k, v)), "{host} {day} {k}");
                    }
                }
            }
            // Together with something else, also in another part of it.
            let both = put(&put(&t, ITS_DAY, "reminders", rings()), "abcde", "summary", json!("Dinner"));
            assert!(!own(&t, &both) && !own(&both, &t));
            let day = put(&t, ITS_DAY, "reminders", rings());
            assert!(own(&day, &day) && !own(&day, &t), "a day that goes isn't the person's alone");
        }
        assert!(!only_own("", "", &me()) && !only_own(PLAINLY, "<html>", &me()));
    }

    #[test]
    fn what_became_of_the_mail() {
        let of = |t: &Text| guests(of(t, "abcde")).map(|g| word(g, texts::UNREACHED).to_owned()).collect::<Vec<_>>();
        assert_eq!(of(&meeting("sam@example.org")), ["", "5.1", ""]);
        for well in ["1.1", "1.2", "2.0"] {
            assert_eq!(of(&held_by_me(&MEETING.replace("5.1", well))), ["", "", ""]);
        }
        // An answer that didn't arrive is said where the host is.
        let t = held_by_me(&MEETING.replace("ORGANIZER:mailto:HOST", "ORGANIZER;SCHEDULE-STATUS=5.3:mailto:tom@example.org"));
        assert_eq!(of(&t), ["", "5.1", "5.3"]);
    }

    #[test]
    fn a_new_meeting() {
        let mut v = json!({ "id": "new1", "summary": "Lunch", "attendees": [crate::change::guest("eva@example.org", "Eva")], "reminders": reminders(Some(&[10])) });
        lay(&mut v, "when", &span(&at(13, 14), &at(13, 15)));
        let t = held_by_me(&new(&v, None, &host(), &home(), now()).unwrap());
        assert_eq!(everyone(&t.text), ["sam@example.org", "sam@example.org", "eva@example.org"]);
        assert!(!only_own("", &t.text, &me()));
        // From one with others, who aren't on this one's list.
        let old = meeting("sam@example.org");
        let t = new(&v, Some(&From { text: &old, event: "abcde", days: false }), &host(), &home(), now()).unwrap();
        assert_eq!(everyone(&t), ["sam@example.org", "sam@example.org", "eva@example.org"]);
    }

    #[test]
    fn when_people_are_busy() {
        let ask = who_is_busy("sam@example.org", &["eva@example.org", "no address", "tom@example.org"], (1799337600, 1799424000), now());
        assert_eq!(everyone(&ask), ["sam@example.org", "eva@example.org", "tom@example.org"]);
        assert!(ask.contains("METHOD:REQUEST\r\n") && ask.contains("DTSTART:20270107T160000Z\r\nDTEND:20270108T160000Z\r\n"), "{ask}");
        let of = |lines: &str| busy_times(&format!("BEGIN:VCALENDAR\nBEGIN:VFREEBUSY\n{lines}\nEND:VFREEBUSY\nEND:VCALENDAR\n"));
        let t = 1799337600;
        assert_eq!(of("FREEBUSY:20270107T160000Z/20270107T170000Z,20270107T170000Z/PT1H\nFREEBUSY;FBTYPE=FREE:20270108T160000Z/PT1H\nFREEBUSY;FBTYPE=BUSY-TENTATIVE:20270107T200000Z/20270107T201500Z"), Some(vec![(t, t + 7200), (t + 14400, t + 15300)]));
        assert_eq!((of(""), busy_times("BEGIN:VCALENDAR\nEND:VCALENDAR\n")), (Some(vec![]), None));
    }
}
