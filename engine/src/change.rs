//! What a person changes, as the queue keeps it: which parts of an event,
//! what each becomes and what it was. The parts are laid over what Google
//! last said, so an answer of Google's can never undo one that waits.
//!
//! Most parts are fields of Google's event by their own names ("summary",
//! "location"). Four are put together here:
//!
//! - "when": start and end, which change as one.
//! - "guests": who comes on the list and who goes off it. The others'
//!   answers stay as Google has them.
//! - "reply": the person's own answer.
//! - "meet": the video meeting.

use jiff::{
    Span, ToSpan as _,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use olo_calendar::{
    event::{self, When},
    ical::Line,
    rrule::{Freq, Rule, Until, civil_text},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    Store, account,
    book::{as_google, is_past},
    dav,
    days::Happening,
    files,
    model::{CalId, Id, Reply, popups, text, when, yes},
    notes, remind, rooms, status,
    store::Trouble,
    video,
};

/// A deletion waits this long before it goes to Google, so that undo can
/// take it back without a trace.
pub const DELETE_WAIT: i64 = 10;

/// Who Google mails about a change. Google's own standard is never used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mail {
    All,
    Nobody,
}

/// Parts of an event and their values. Null: it goes.
pub type Parts = Map<String, Value>;

pub fn is_google(calendar: &CalId) -> bool {
    account::keeper(&calendar.account) == account::Keeper::Google
}

/// Whether a change is for this computer alone: a calendar's name, its colour
/// or its standard reminder at a server where they would change for everyone.
pub(crate) fn stays_here(c: &Change) -> bool {
    matches!(c.what, Do::List { .. }) && !is_google(&c.calendar)
}

/// Which day of a series an event is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub series: String,
    /// When the series has it: Google's `originalStartTime`.
    pub original: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Do {
    /// A new event, whole, with an ID Datebook chose.
    Make { event: Value },
    /// Parts of an event, and what each was.
    Edit {
        to: Parts,
        was: Parts,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        day: Option<Day>,
        /// Days that were changed by themselves, or taken out, and that
        /// Google drops when their series ends sooner or moves. Undo has
        /// them from here.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lost: Vec<Value>,
    },
    Delete {
        title: String,
        /// The same for a series that goes: when it comes back, Google puts
        /// the days back that were taken out.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lost: Vec<Value>,
        /// The person's answer, when it is someone else's event. Removing
        /// it says No, and an answer is what brings it back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<Value>,
    },
    /// To another calendar of the same account.
    Move {
        to: String,
        title: String,
    },
    /// A calendar's own name or colour in this account's list.
    List { to: Parts, was: Parts },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub calendar: CalId,
    /// Empty for a change of the calendar itself.
    pub event: String,
    pub what: Do,
    /// Who hears of it. None: nobody was asked, because it has no guests.
    pub mail: Option<Mail>,
    /// Not sent before then.
    #[serde(default)]
    pub after: i64,
    /// Which other change of the same act has to be done first.
    #[serde(default)]
    pub needs: Option<usize>,
    /// Datebook made it by itself, for a block of a whole calendar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
}

/// What one step of the person changes: all of it is undone at once.
pub type Act = Vec<Change>;

/// How much of a series a change is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    This,
    Following,
    All,
}

/// Why a change can't be made.
#[derive(Debug, Clone, PartialEq)]
pub enum No {
    /// It isn't there any more.
    Gone,
    /// The series can't follow to that day: its rule names others. Or it
    /// is someone else's, and only they can end it or split it.
    Rule,
    /// Google didn't send all its guests, so its list can't be changed.
    Guests,
    /// It has guests, or one of its days does, and they would get a
    /// cancellation if it went to another account.
    Meeting,
    /// It has a room, which another account may not be able to book.
    Room,
    /// Changes are off, or off for this calendar.
    Off,
    Store(Trouble),
}

impl From<Trouble> for No {
    fn from(t: Trouble) -> No {
        No::Store(t)
    }
}

impl std::fmt::Display for No {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            No::Gone => f.write_str("this event isn't there any more"),
            No::Rule => f.write_str("this event repeats in a way that can't follow to that day"),
            No::Guests => f.write_str("this event has more guests than Google sends"),
            No::Meeting => f.write_str("this event has guests, or one of its days does"),
            No::Room => f.write_str("this event has a room, or one of its days does"),
            No::Off => f.write_str("changes are off"),
            No::Store(t) => t.fmt(f),
        }
    }
}

/// An ID of our own: 32 of the characters Google allows in one.
pub fn new_id() -> String {
    event::new_uid().chars().filter(char::is_ascii_hexdigit).collect()
}

/// A time as Google writes it.
pub fn written(w: &When) -> Value {
    match w {
        When::Date(d) => json!({ "date": d.to_string() }),
        When::Floating(t) => written(&When::Zoned(w.moment(&TimeZone::system()).with().time(t.time()).build().unwrap_or_else(|_| w.moment(&TimeZone::UTC)))),
        When::Zoned(z) => {
            let mut v = json!({ "dateTime": z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string() });
            if let Some(name) = z.time_zone().iana_name() {
                v["timeZone"] = json!(name);
            }
            v
        }
    }
}

/// The part "when".
pub fn span(start: &When, end: &When) -> Value {
    json!({ "start": written(start), "end": written(end) })
}

/// Whether two of those are the same.
pub fn same_when(a: &Value, b: &Value) -> bool {
    same_time(&a["start"], &b["start"]) && same_time(&a["end"], &b["end"])
}

fn same_time(a: &Value, b: &Value) -> bool {
    match (when(Some(a), None), when(Some(b), None)) {
        (Some(When::Zoned(x)), Some(When::Zoned(y))) => x.timestamp() == y.timestamp(),
        (Some(x), Some(y)) => x == y,
        (None, None) => true,
        _ => false,
    }
}

fn address(v: &Value) -> String {
    text(v, "email").to_lowercase()
}

fn guests(event: &Value) -> impl Iterator<Item = &Value> {
    event.get("attendees").and_then(Value::as_array).into_iter().flatten()
}

fn is_room(guest: &Value) -> bool {
    yes(guest, "resource") || rooms::is_room(text(guest, "email"))
}

/// Whether anyone else is invited: people, and not rooms.
pub fn has_guests(event: &Value) -> bool {
    guests(event).any(|g| !yes(g, "self") && !is_room(g))
}

/// Whether a room is asked for it.
pub fn has_rooms(event: &Value) -> bool {
    guests(event).any(is_room)
}

/// The names of its rooms, which Google writes in its place by itself, and
/// takes out again.
fn room_names(event: &Value) -> Vec<&str> {
    guests(event).filter(|g| is_room(g)).map(|g| text(g, "displayName")).filter(|n| !n.is_empty()).collect()
}

/// A place without the names of these rooms.
fn take_out(event: &mut Value, names: &[&str]) {
    let place = text(event, "location");
    let rest = rooms::without(place, names);
    if names.is_empty() || rest == place {
        return;
    }
    if rest.is_empty() {
        _ = event.as_object_mut().map(|o| o.remove("location"));
    } else {
        event["location"] = json!(rest);
    }
}

/// Whether an event names anyone but the person: also a room, or a host who
/// isn't on the list. A server that mails by itself mails them all.
pub(crate) fn has_others(event: &Value) -> bool {
    guests(event).chain(event.get("organizer")).any(|g| !yes(g, "self"))
}

/// Someone else's event, that the person was invited to.
pub fn is_theirs(event: &Value) -> bool {
    event.get("organizer").is_some_and(|o| !yes(o, "self")) && guests(event).any(|g| yes(g, "self"))
}

/// The person's answer to someone else's event.
fn answer_to(event: &Value) -> Option<Value> {
    Some(part(event, "reply")).filter(|r| is_theirs(event) && !r.is_null())
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Reminders written in one way: Google leaves an empty list out, and
/// has an order of its own.
fn plain_reminders(v: &Value) -> Value {
    if v.is_null() || yes(v, "useDefault") {
        return json!({ "useDefault": true });
    }
    let mut all: Vec<Value> = list(v, "overrides").cloned().collect();
    all.sort_by_key(|o| (o["minutes"].as_i64(), text(o, "method").to_owned()));
    json!({ "useDefault": false, "overrides": all })
}

/// The lines of a series in one order and one writing: Google puts the
/// days left out before the rule.
pub(crate) fn plain_lines(v: &Value) -> Vec<String> {
    let mut all = Vec::new();
    for text in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        match Line::parse(text) {
            Some(l) if l.name == "RRULE" => {
                let mut parts: Vec<String> = l.value.split(';').map(str::to_ascii_uppercase).filter(|p| !p.is_empty()).collect();
                parts.sort();
                all.push(parts.join(";"));
            }
            Some(l) if matches!(&*l.name, "EXDATE" | "RDATE") => all.extend(l.value.split(',').map(|day| match When::read(&Line { value: day.trim().to_owned(), ..l.clone() }) {
                Some(When::Zoned(z)) => format!("{} {}", l.name, z.timestamp()),
                _ => format!("{} {day}", l.name),
            })),
            _ => all.push(text.to_owned()),
        }
    }
    all.sort();
    all
}

/// What a part of an event is now, as an edit says what it was.
pub fn part(event: &Value, name: &str) -> Value {
    match name {
        "when" => json!({ "start": event.get("start"), "end": event.get("end") }),
        "guests" => json!({}),
        "reply" => guests(event)
            .find(|g| yes(g, "self"))
            .map_or(Value::Null, |g| json!({ "responseStatus": text(g, "responseStatus"), "comment": text(g, "comment") })),
        "meet" => match event.get("conferenceData") {
            Some(c) => json!({ "data": c, "link": event.get("hangoutLink") }),
            None => Value::Null,
        },
        "reminders" => plain_reminders(event.get("reminders").unwrap_or(&Value::Null)),
        "status" => json!(Some(text(event, "status")).filter(|s| !s.is_empty()).unwrap_or("confirmed")),
        _ => event.get(name).cloned().unwrap_or(Value::Null),
    }
}

/// Puts a part into an event.
pub fn lay(event: &mut Value, name: &str, to: &Value) {
    if name == "guests" {
        // (A room that goes off the list goes out of the place.)
        let old = event.clone();
        let gone: Vec<String> = list(to, "remove").map(address).collect();
        let names: Vec<&str> = guests(&old).filter(|g| is_room(g) && gone.contains(&address(g))).map(|g| text(g, "displayName")).collect();
        take_out(event, &names);
    }
    if name == "location" && has_rooms(event) {
        // (The person sees and types what is beside the names of rooms.)
        let names = room_names(event);
        let new = rooms::with(text(event, name), &names, &rooms::without(to.as_str().unwrap_or(""), &names));
        event[name] = json!(new);
        return;
    }
    let Some(of) = event.as_object_mut() else { return };
    match name {
        "when" => {
            of.insert("start".into(), to["start"].clone());
            of.insert("end".into(), to["end"].clone());
        }
        "guests" => {
            let gone: Vec<String> = list(to, "remove").map(address).collect();
            let mut now: Vec<Value> = guests(&Value::Object(of.clone())).filter(|g| !gone.contains(&address(g))).cloned().collect();
            for g in list(to, "add") {
                if !now.iter().any(|x| address(x) == address(g)) {
                    now.push(g.clone());
                }
            }
            of.insert("attendees".into(), Value::Array(now));
        }
        "reply" => {
            for g in of.get_mut("attendees").and_then(Value::as_array_mut).into_iter().flatten().filter(|g| yes(g, "self")) {
                g["responseStatus"] = to["responseStatus"].clone();
                match text(to, "comment") {
                    "" => _ = g.as_object_mut().map(|g| g.remove("comment")),
                    words => g["comment"] = json!(words),
                }
            }
        }
        "meet" => {
            of.remove("conferenceData");
            of.remove("hangoutLink");
            if let Some(id) = to.get("new") {
                of.insert("conferenceData".into(), json!({ "createRequest": { "requestId": id, "conferenceSolutionKey": { "type": "hangoutsMeet" } } }));
            } else if let Some(data) = to.get("data") {
                of.insert("conferenceData".into(), data.clone());
                if let Some(link) = to.get("link").filter(|l| l.is_string()) {
                    of.insert("hangoutLink".into(), link.clone());
                }
            }
        }
        _ if to.is_null() => _ = of.remove(name),
        _ => _ = of.insert(name.to_owned(), to.clone()),
    }
}

/// Whether a place says the same as the event's, apart from the rooms.
fn same_place(event: &Value, to: &Value) -> bool {
    let names = room_names(event);
    let rest = |v: &Value| if names.is_empty() { v.as_str().unwrap_or("").to_owned() } else { rooms::without(v.as_str().unwrap_or(""), &names) };
    rest(&event["location"]) == rest(to)
}

/// Whether two values of a part say the same. A server leaves out what goes
/// without saying: no words, busy, and as private as the calendar is.
fn alike(name: &str, a: &Value, b: &Value) -> bool {
    let none = |v: &Value| match (name, v.as_str()) {
        ("summary" | "location" | "description", Some("")) | ("transparency", Some("opaque")) | ("visibility", Some("default")) => true,
        _ => v.is_null(),
    };
    a == b || none(a) && none(b)
}

/// Whether Google's event has the part as it was to become: nothing is
/// left to send.
pub fn is_done(event: &Value, name: &str, to: &Value) -> bool {
    match name {
        "when" => same_when(event, to),
        "guests" => {
            let on = |g: &Value| guests(event).any(|x| address(x) == address(g));
            list(to, "add").all(on) && !list(to, "remove").any(on)
        }
        "meet" => match to.get("new") {
            Some(_) => event.get("conferenceData").is_some(),
            None => part(event, name).get("data") == to.get("data"),
        },
        "reminders" => part(event, name) == plain_reminders(to),
        n if status::is_part(n) => status::plain(n, &event[n]) == status::plain(n, to),
        "recurrence" => plain_lines(&event[name]) == plain_lines(to),
        "location" => same_place(event, to),
        _ => alike(name, &part(event, name), to),
    }
}

/// Whether someone else changed the same part meanwhile. Lists of guests
/// and answers have no such thing: each person is by themselves.
pub fn clashes(event: &Value, name: &str, was: &Value, to: &Value) -> bool {
    match name {
        "guests" | "reply" | "meet" | "status" => false,
        "when" => !same_when(event, was) && !is_done(event, name, to),
        "reminders" => part(event, name) != plain_reminders(was) && !is_done(event, name, to),
        "recurrence" => plain_lines(&event[name]) != plain_lines(was) && !is_done(event, name, to),
        "location" => !same_place(event, was) && !is_done(event, name, to),
        n if status::is_part(n) => status::plain(n, &event[n]) != status::plain(n, was) && !is_done(event, name, to),
        _ => !alike(name, &part(event, name), was) && !is_done(event, name, to),
    }
}

/// What is sent for these parts: the fields of the event with the parts
/// laid in, and null for what goes.
pub fn body(event: &Value, parts: &Parts) -> Value {
    let mut out = Map::new();
    let field = |k: &str| event.get(k).cloned().unwrap_or(Value::Null);
    for name in parts.keys() {
        match name.as_str() {
            "when" => {
                // (A day that becomes an hour leaves its date behind, unless
                // it is told to go.)
                for k in ["start", "end"] {
                    let v = field(k);
                    let of = |f: &str| v.get(f).cloned().unwrap_or(Value::Null);
                    out.insert(k.into(), json!({ "date": of("date"), "dateTime": of("dateTime"), "timeZone": of("timeZone") }));
                }
            }
            "guests" => _ = out.insert("attendees".into(), field("attendees")),
            "reply" if yes(event, "attendeesOmitted") => {
                out.insert("attendeesOmitted".into(), json!(true));
                out.insert("attendees".into(), guests(event).filter(|g| yes(g, "self")).cloned().collect());
            }
            "reply" => _ = out.insert("attendees".into(), field("attendees")),
            "meet" => _ = out.insert("conferenceData".into(), field("conferenceData")),
            n if status::is_part(n) => _ = out.insert(name.clone(), status::sent(n, &field(n))),
            other => _ = out.insert(other.into(), field(other)),
        }
    }
    Value::Object(out)
}

/// Two changes of a guest list as one.
pub fn joined(a: &Value, b: &Value) -> Value {
    let all = |v: &Value, k: &str| list(v, k).cloned().collect::<Vec<_>>();
    let without = |l: Vec<Value>, of: &[Value]| l.into_iter().filter(|g| !of.iter().any(|x| address(x) == address(g))).collect::<Vec<_>>();
    let (mut add, mut remove) = (without(all(a, "add"), &all(b, "remove")), without(all(a, "remove"), &all(b, "add")));
    add.extend(all(b, "add"));
    remove.extend(all(b, "remove"));
    json!({ "add": add, "remove": remove })
}

/// Parts that are the person's alone: nobody else sees them, so nobody
/// is asked who may hear of it.
pub fn is_private(name: &str) -> bool {
    matches!(name, "colorId" | "reminders")
}

impl Change {
    pub fn is_edit(&self) -> bool {
        matches!(self.what, Do::Edit { .. })
    }

    /// The series the event is a day of.
    pub fn series(&self) -> Option<&str> {
        match &self.what {
            Do::Edit { day: Some(d), .. } => Some(&d.series),
            _ => None,
        }
    }

    /// Whether it is the person's answer, and nothing else.
    pub(crate) fn answers(&self) -> bool {
        matches!(&self.what, Do::Edit { to, .. } if to.len() == 1 && to.contains_key("reply"))
    }

    /// The change that takes this one back, once Google has it.
    pub fn inverse(&self) -> Change {
        let (mut calendar, mut event) = (self.calendar.clone(), self.event.clone());
        let what = match &self.what {
            Do::Make { event: e } => {
                event = text(e, "id").to_owned();
                gone(text(e, "summary"))
            }
            // (Google keeps a deleted event for a while, and it comes back
            // when it is said to be confirmed.)
            Do::Delete { reply, .. } => {
                let (mut to, mut was) = (one("status", json!("confirmed")), one("status", json!("cancelled")));
                if let Some(r) = reply {
                    to.insert("reply".into(), r.clone());
                    was.insert("reply".into(), json!({ "responseStatus": "declined", "comment": "" }));
                }
                Do::Edit { to, was, day: None, lost: Vec::new() }
            }
            Do::Edit { to, was, day, .. } => {
                let mut back = was.clone();
                if let Some(g) = to.get("guests") {
                    back.insert("guests".into(), json!({ "add": g.get("remove"), "remove": g.get("add") }));
                }
                let mut from = to.clone();
                if from.contains_key("guests") {
                    from.insert("guests".into(), json!({}));
                }
                Do::Edit { to: back, was: from, day: day.clone(), lost: Vec::new() }
            }
            Do::Move { to, title } => {
                calendar = CalId { account: calendar.account.clone(), id: to.as_str().into() };
                Do::Move { to: self.calendar.id.to_string(), title: title.clone() }
            }
            Do::List { to, was } => Do::List { to: was.clone(), was: to.clone() },
        };
        Change { calendar, event, what, mail: self.mail, after: 0, needs: None, own: self.own }
    }
}

/// The days that go with a change of their series.
pub(crate) fn lost(c: &Change) -> &[Value] {
    match &c.what {
        Do::Edit { lost, .. } | Do::Delete { lost, .. } => lost,
        _ => &[],
    }
}

/// The changes that make those days as they were, once the series is.
/// They don't say what each part was: Google can have the day as an
/// ordinary one again, and that is no change by anyone else.
pub(crate) fn found_again(c: &Change) -> Vec<Change> {
    let again = |v: &Value| {
        let parts = match text(v, "status") {
            "cancelled" => &OWN[..1],
            // (Of someone else's event only this is the person's.)
            _ if is_theirs(v) => &["status", "reply", "colorId", "reminders"],
            _ => &OWN[..],
        };
        let to: Parts = parts.iter().map(|k| ((*k).to_owned(), part(v, k))).collect();
        let day = Day { series: text(v, "recurringEventId").to_owned(), original: v["originalStartTime"].clone() };
        Change { event: text(v, "id").to_owned(), what: Do::Edit { was: Parts::new(), to, day: Some(day), lost: Vec::new() }, after: 0, needs: None, ..c.clone() }
    };
    lost(c).iter().map(again).collect()
}

fn one(name: &str, value: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), value)])
}

/// What a day of a series can say for itself.
const OWN: [&str; 9] = ["status", "when", "summary", "location", "description", "colorId", "reminders", "transparency", "visibility"];

// From one server to another.

/// What belongs to focus time and the like, which only Google has.
const KINDS: [&str; 5] = ["eventType", "focusTimeProperties", "outOfOfficeProperties", "workingLocationProperties", "birthdayProperties"];

/// What Google calls an event that it made from an email in Gmail. Nobody else
/// can make one, and it goes to no other calendar.
pub const FROM_EMAIL: &str = "fromGmail";

/// The most reminders that Google takes for one event, and the longest time
/// before it.
const MOST: usize = 5;
const EARLIEST: i64 = 40320;

/// Parts of an event as they are in a calendar at another server, which has
/// other ways for some of them.
fn over(v: &mut Parts, from: &CalId, to: &CalId) {
    match (is_google(from), is_google(to)) {
        (true, false) => {
            if let Some(words) = v.get_mut("description")
                && let Some(s) = words.as_str()
            {
                *words = json!(notes::plain(s));
            }
            KINDS.iter().for_each(|k| _ = v.remove(*k));
        }
        (false, true) => {
            // (Google takes no link of someone else's meeting in its own
            // field, and as a file only what is in its Drive.)
            let event = Value::Object(v.clone());
            let link = video::of(&event, "", "").map(|v| (String::new(), v.url));
            let files = list(&event, "attachments").map(|f| (text(f, "title").to_owned(), text(f, "fileUrl").to_owned()));
            ["conferenceData", "hangoutLink", "attachments"].iter().for_each(|k| _ = v.remove(*k));
            for (name, url) in link.into_iter().chain(files).filter(|f| !f.1.is_empty()) {
                let said = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let (place, words) = (said("location"), said("description"));
                if place.contains(&url) || words.contains(&url) {
                    continue;
                }
                if name.is_empty() && place.is_empty() {
                    v.insert("location".into(), json!(url));
                    continue;
                }
                let line = if name.is_empty() || url.contains(&name) { url } else { format!("{name}: {url}") };
                v.insert("description".into(), json!([words.trim_end(), &line].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n")));
            }
            if let Some(r) = v.get_mut("reminders").filter(|r| !yes(r, "useDefault")) {
                *r = reminders(Some(&popups(r.get("overrides")).into_iter().filter(|m| *m <= EARLIEST).take(MOST).collect::<Vec<_>>()));
            }
        }
        _ => {}
    }
    fit(v, to);
}

/// Without what a server other than Google's can't have.
fn fit(v: &mut Parts, to: &CalId) {
    if is_google(to) {
        return;
    }
    v.remove("colorId");
    if v.get("conferenceData").is_some_and(|c| c.get("createRequest").is_some()) {
        v.remove("conferenceData");
    }
    // (Google sends its reminders by mail itself.)
    if let Some(r) = v.get_mut("reminders").filter(|r| !r.is_null() && !yes(r, "useDefault")) {
        *r = reminders(Some(&popups(r.get("overrides"))));
    }
}

/// A new event in a calendar. All that are made go through here.
fn making(calendar: &CalId, mut event: Value, mail: Option<Mail>) -> Change {
    let id = text(&event, "id").to_owned();
    if let Some(v) = event.as_object_mut().filter(|_| !is_google(calendar)) {
        fit(v, calendar);
        // (Who its host is goes into its text on the way there, and that they
        // come themselves.)
        v.remove("organizer");
        if let Some(all) = v.remove("attendees").and_then(|a| a.as_array().cloned()) {
            let others: Vec<Value> = all.into_iter().filter(|g| !yes(g, "self")).collect();
            if !others.is_empty() {
                v.insert("attendees".into(), Value::Array(others));
            }
        }
        // It is known by this from the start, so that a block stands for it
        // before and after it is sent.
        let uid = files::uids(&Value::Object(v.clone())).last().unwrap_or(&id).to_owned();
        v.insert("iCalUID".into(), json!(uid));
    }
    change(calendar, &id, Do::Make { event }, mail)
}

/// Where both are texts, the new one begins with the old one's: it has what
/// Datebook doesn't know too. `days`: those of a series that were changed
/// come along.
fn begins(new: &mut Value, cal: &CalId, id: &str, to: &CalId, days: bool) {
    if !is_google(cal) && !is_google(to) {
        new[dav::FROM] = json!({ "account": &*cal.account, "calendar": &*cal.id, "id": id, "days": days });
    }
}

// Series.

/// The ID Google gives to a day of a series.
pub fn day_id(series: &str, original: &When) -> String {
    match original {
        When::Zoned(z) => format!("{series}_{}Z", civil_text(z.with_time_zone(TimeZone::UTC).datetime(), false)),
        other => format!("{series}_{}", civil_text(other.local(), true)),
    }
}

/// A day of a series as an event of its own, as Google would send it.
pub fn day_of(series: &Value, original: &Value) -> Value {
    let mut v = series.clone();
    let Some(at) = when(Some(original), when_zone(series).as_ref()) else { return v };
    let (Some(start), Some(end)) = (when(series.get("start"), None), when(series.get("end"), None)) else { return v };
    let id = day_id(text(series, "id"), &at);
    if let Some(o) = v.as_object_mut() {
        for k in ["recurrence", "etag", "sequence"] {
            o.remove(k);
        }
    }
    v["recurringEventId"] = json!(text(series, "id"));
    v["id"] = json!(id);
    v["originalStartTime"] = original.clone();
    lay(&mut v, "when", &span(&at, &after(&at, &start, &end)));
    v
}

fn when_zone(event: &Value) -> Option<TimeZone> {
    event.pointer("/start/timeZone").and_then(Value::as_str).and_then(event::zone)
}

/// The end of an event that starts `at` and lasts from `start` to `end`.
pub fn after(at: &When, start: &When, end: &When) -> When {
    match (at, start, end) {
        (When::Zoned(z), When::Zoned(a), When::Zoned(b)) => {
            let long = b.timestamp().as_second() - a.timestamp().as_second();
            let there = z.saturating_add(Span::new().seconds(long));
            // (Its end can be on another clock: a flight.)
            When::Zoned(if b.time_zone() == a.time_zone() { there } else { there.with_time_zone(b.time_zone().clone()) })
        }
        _ => at.at(at.local().saturating_add(end.local().since(start.local()).unwrap_or_default())),
    }
}

/// An event as the person points at it: which one, and which day of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub calendar: CalId,
    pub id: Id,
    /// For a day of a series: the series, and when that has it.
    pub day: Option<(Id, When)>,
}

impl Spot {
    pub fn of(h: &Happening) -> Spot {
        let e = &h.event;
        let day = match (&e.series, &e.original) {
            (Some(s), Some(o)) => Some((s.clone(), o.clone())),
            _ if !e.repeat.is_empty() => Some((
                e.id.clone(),
                match &e.start {
                    When::Zoned(z) => When::Zoned(h.start.with_time_zone(z.time_zone().clone())),
                    other => other.at(h.start.datetime()),
                },
            )),
            _ => None,
        };
        let id = match &day {
            Some((series, original)) if e.series.is_none() => day_id(series, original).into(),
            _ => e.id.clone(),
        };
        Spot { calendar: e.calendar.clone(), id, day }
    }

    /// The event as it is now: that day of it, for a series.
    pub fn read(&self, store: &Store) -> Result<Value, No> {
        if let Some(v) = store.event(&self.calendar, &self.id)? {
            return Ok(v);
        }
        let (_, series, original) = self.series(store)?.ok_or(No::Gone)?;
        Ok(day_of(&series, &written(&original)))
    }

    /// The series it is a day of, if that is here: someone can be invited
    /// to one day alone.
    pub(crate) fn series(&self, store: &Store) -> Result<Option<(Id, Value, When)>, No> {
        let Some((id, original)) = &self.day else { return Ok(None) };
        Ok(store.event(&self.calendar, id)?.filter(|v| text(v, "status") != "cancelled").map(|v| (id.clone(), v, original.clone())))
    }

    /// Whether the person has to say how much of the series they mean.
    pub fn asks(&self, store: &Store) -> bool {
        matches!(self.series(store), Ok(Some(_)))
    }
}

/// The value of a series's rule, and the other lines as they are.
fn rule_of(series: &Value) -> (Option<String>, Vec<String>) {
    let (mut rule, mut rest) = (None, Vec::new());
    for l in list(series, "recurrence").filter_map(Value::as_str) {
        match Line::parse(l).filter(|p| p.name == "RRULE") {
            Some(p) if rule.is_none() => rule = Some(p.value),
            _ => rest.push(l.to_owned()),
        }
    }
    (rule, rest)
}

/// The rule with an UNTIL, whatever other parts it has.
fn ending(rule: &str, until: &str) -> String {
    let mut parts: Vec<&str> = rule.split(';').filter(|p| !matches!(p.split('=').next().map(str::to_ascii_uppercase).as_deref(), Some("UNTIL" | "COUNT") | None) && !p.is_empty()).collect();
    let last = format!("UNTIL={until}");
    parts.push(&last);
    parts.join(";")
}

/// The rule for a series that moves from one day to another.
fn follow(rule: &Rule, from: Date, to: Date) -> Option<Rule> {
    let mut r = rule.clone();
    let days = to.since(from).ok()?.get_days();
    if days == 0 {
        return Some(r);
    }
    if !r.by_set_pos.is_empty() {
        return None;
    }
    // (Not every month has a fifth Friday, or a 31st. So what is chosen as the
    // last stays the last there, and is counted from the first elsewhere.)
    let nth = |old: Option<i8>| match (old?, (to.day() - 1) / 7 + 1) {
        (-1, _) if to.day() > to.days_in_month() - 7 => Some(-1),
        (5, 5) => Some(5),
        (n, 5) if n > 0 => Some(-1),
        (n, now) if n > 0 || n == -1 => Some(now),
        _ => None,
    };
    match r.freq {
        Freq::Daily if r.by_day.is_empty() && r.by_month_day.is_empty() && r.by_month.is_empty() => {}
        Freq::Weekly if r.by_month_day.is_empty() && r.by_month.is_empty() => {
            for d in &mut r.by_day {
                d.1 = d.1.wrapping_add(i64::from(days));
            }
        }
        Freq::Monthly if r.by_month.is_empty() => match (r.by_day.as_slice(), r.by_month_day.as_slice()) {
            ([], []) => {}
            ([], [d]) if *d == from.day() => r.by_month_day = vec![to.day()],
            ([], [-1]) if from.day() == from.days_in_month() => r.by_month_day = vec![if to.day() == to.days_in_month() { -1 } else { to.day() }],
            ([(n, wd)], []) if *wd == from.weekday() => r.by_day = vec![(Some(nth(*n)?), to.weekday())],
            _ => return None,
        },
        Freq::Yearly if r.by_day.is_empty() => {
            match r.by_month.as_slice() {
                [] => {}
                [m] if *m == from.month() => r.by_month = vec![to.month()],
                _ => return None,
            }
            match r.by_month_day.as_slice() {
                [] => {}
                [d] if *d == from.day() => r.by_month_day = vec![to.day()],
                _ => return None,
            }
        }
        _ => return None,
    }
    Some(r)
}

/// A series that moves along with one of its days: new start and end of
/// the series, and its lines.
pub(crate) fn moved(series: &Value, original: &When, to: &Value) -> Result<(Value, Vec<String>), No> {
    let home = when_zone(series);
    let first = when(series.get("start"), home.as_ref()).ok_or(No::Gone)?;
    let (start, end) = (when(to.get("start"), home.as_ref()).ok_or(No::Gone)?, when(to.get("end"), home.as_ref()).ok_or(No::Gone)?);
    let days = start.local().date().since(original.local().date()).map_err(|_| No::Rule)?.get_days();
    // Its first day moves by as many days, to the same time of the day.
    let day = first.local().date().saturating_add(i64::from(days).days());
    let new = start.at(day.to_datetime(start.local().time()));
    let when_new = span(&new, &after(&new, &start, &end));
    let (rule, rest) = rule_of(series);
    let shifted = |at: DateTime| -> DateTime {
        let to = at.date().saturating_add(i64::from(days).days());
        // (A line for the old time of the day is for the new one.)
        if at.time() == first.local().time() { to.to_datetime(start.local().time()) } else { to.to_datetime(at.time()) }
    };
    let mut lines = Vec::new();
    if let Some(text) = rule {
        let read = Rule::parse(&text);
        let mut r = match &read {
            Some(r) => follow(r, original.local().date(), start.local().date()).ok_or(No::Rule)?,
            // A rule we can't work out stays as it is while its days do.
            None if days == 0 && first.is_date() == new.is_date() => {
                lines.push(format!("RRULE:{text}"));
                lines.extend(rest);
                return Ok((when_new, lines));
            }
            None => return Err(No::Rule),
        };
        r.until = match (r.until, &new) {
            (None, _) => None,
            (Some(Until::Date(d)), When::Date(_)) => Some(Until::Date(d.saturating_add(i64::from(days).days()))),
            (Some(u), _) => {
                let last = match u {
                    Until::Date(d) => d.at(23, 59, 59, 0),
                    Until::Local(t) => t,
                    Until::Instant(s) => jiff::Timestamp::from_second(s).map(|t| t.to_zoned(home.clone().unwrap_or(TimeZone::UTC)).datetime()).unwrap_or(DateTime::MAX),
                };
                // (The whole of its last day: the time of the day can move
                // past the old limit. A limit before that time is for the
                // day before: "this and following" ends a series so.)
                let last = if last.time() < first.local().time() { last.saturating_sub(1.day()) } else { last };
                let last = last.date().saturating_add(i64::from(days).days());
                Some(match &new {
                    When::Date(_) => Until::Date(last),
                    other => Until::Instant(other.at(last.at(23, 59, 59, 0)).moment(&TimeZone::UTC).timestamp().as_second()),
                })
            }
        };
        lines.push(format!("RRULE:{}", r.write()));
    }
    for l in rest {
        let times = Line::parse(&l).filter(|p| matches!(p.name.as_str(), "EXDATE" | "RDATE")).map(|p| {
            let read: Vec<When> = p.value.split(',').filter_map(|v| When::read(&Line { value: v.trim().to_owned(), ..p.clone() })).collect();
            read.iter().map(|w| new.at(shifted(match (w, &first) { (When::Zoned(z), When::Zoned(f)) => z.with_time_zone(f.time_zone().clone()).datetime(), _ => w.local() })).line(&p.name).write().trim_end().to_owned()).collect::<Vec<_>>()
        });
        match times {
            Some(t) => lines.extend(t),
            None => lines.push(l),
        }
    }
    Ok((when_new, lines))
}

/// How many times a series happens before `original`.
fn before(series: &Value, rule: &Rule, original: &When) -> u32 {
    let Some(first) = when(series.get("start"), when_zone(series).as_ref()) else { return 0 };
    let (start, stop) = (first.local(), original.local());
    rule.starts(start, |_| false).take_while(|t| *t < stop).count() as u32
}

/// The series that ends before `original`.
fn cut(series: &Value, original: &When) -> Vec<String> {
    let (rule, rest) = rule_of(series);
    let until = match original {
        When::Zoned(z) => format!("{}Z", civil_text(z.with_time_zone(TimeZone::UTC).datetime().saturating_sub(1.second()), false)),
        other => civil_text(other.local().saturating_sub(1.day()), true),
    };
    let mut lines: Vec<String> = rule.iter().map(|r| format!("RRULE:{}", ending(r, &until))).collect();
    lines.extend(rest);
    lines
}

/// When a series has a day that was changed by itself.
fn original_of(day: &Value, series: &Value) -> Option<When> {
    when(day.get("originalStartTime"), when_zone(series).as_ref())
}

/// Whether a series has a day at this time. Google keeps what was changed
/// about one day for as long as this is so, and drops it otherwise. (A day
/// that was left out counts as one it has.) `google`: by Google's own ways of
/// repeating, else by the standard.
pub(crate) fn has_day(series: &Value, original: &When, google: bool) -> bool {
    let Some(first) = when(series.get("start"), when_zone(series).as_ref()) else { return false };
    let at = match (&first, original) {
        (When::Zoned(f), When::Zoned(o)) => o.with_time_zone(f.time_zone().clone()).datetime(),
        (When::Zoned(_), _) | (_, When::Zoned(_)) => return false,
        _ => original.local(),
    };
    let (rule, rest) = rule_of(series);
    // (More days can be named beside the rule.)
    let named = || {
        let lines = rest.iter().filter_map(|l| Line::parse(l)).filter(|l| l.name == "RDATE");
        lines.flat_map(|l| l.value.split(',').filter_map(|v| When::read(&Line { value: v.trim().to_owned(), ..l.clone() })).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    if !google {
        let named = named();
        if named.iter().any(|w| event::same(w, original, &TimeZone::UTC)) {
            return true;
        }
        if rule.is_none() && named.is_empty() {
            return false;
        }
    }
    match rule.map(|text| Rule::parse(&text)) {
        None => at == first.local(),
        // (One we can't work out: it stays as it is, and so do its days.)
        Some(None) => true,
        Some(Some(r)) => {
            let r = if google { as_google(r, &first) } else { r };
            !is_past(&r, original) && r.starts_from(first.local(), at, |t| t > at).any(|t| t == at)
        }
    }
}

/// The days of a series that aren't as the series has them, without what
/// Google dropped before: changed ones, and those taken out.
pub(crate) fn own_days(store: &Store, cal: &CalId, series: &Value) -> Result<Vec<Value>, No> {
    let live = |v: &Value| text(v, "status") != "cancelled" || original_of(v, series).is_some_and(|o| has_day(series, &o, is_google(cal)));
    Ok(store.days_of(cal, text(series, "id"))?.into_iter().filter(live).collect())
}

/// Lines that keep days out of a series that moves, or of a new one. Each
/// is at its time in the series as it is before that.
pub(crate) fn kept_out<'a>(series: &Value, days: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let home = when_zone(series);
    let days = days.filter(|v| text(v, "status") == "cancelled").filter_map(|v| original_of(v, series));
    days.map(|o| match (o, &home) {
        (When::Zoned(z), Some(home)) => When::Zoned(z.with_time_zone(home.clone())),
        (o, _) => o,
    })
    .map(|o| o.line("EXDATE").write().trim_end().to_owned())
    .collect()
}

pub(crate) fn with_lines(series: &Value, lines: Vec<String>) -> Value {
    let mut v = series.clone();
    if let Some(all) = v.get_mut("recurrence").and_then(Value::as_array_mut) {
        all.extend(lines.into_iter().map(Value::String));
    }
    v
}

/// The change that leaves one day out of a series, by a line of its own.
fn without(cal: &CalId, series: &Value, original: &When) -> Change {
    let line = original.line("EXDATE").write().trim_end().to_owned();
    edit(cal, series, one("recurrence", with_lines(series, vec![line])["recurrence"].clone()), None, None)
}

/// The change that ends a series before `original`.
fn cutting(store: &Store, cal: &CalId, series: &Value, original: &When, mail: Option<Mail>) -> Result<Change, No> {
    let mut c = edit(cal, series, one("recurrence", json!(cut(series, original))), None, mail);
    let from = original.moment(&TimeZone::UTC);
    let after = |v: &Value| original_of(v, series).is_some_and(|o| o.moment(&TimeZone::UTC) >= from);
    if let Do::Edit { lost, .. } = &mut c.what {
        *lost = own_days(store, cal, series)?.into_iter().filter(after).collect();
    }
    Ok(c)
}

/// An event's JSON for making it anew: without what only Google writes.
pub fn anew(event: &Value) -> Value {
    let mut v = event.clone();
    let from_email = text(event, "eventType") == FROM_EMAIL;
    if let Some(o) = v.as_object_mut() {
        // (The copy is an event as any other.)
        if from_email {
            o.remove("eventType");
        }
        for k in ["etag", "iCalUID", "htmlLink", "created", "updated", "creator", "organizer", "sequence", "kind", "recurringEventId", "originalStartTime", "privateCopy", "locked", "attendeesOmitted", dav::FROM] {
            o.remove(k);
        }
    }
    v["id"] = json!(new_id());
    v["status"] = json!("confirmed");
    v
}

/// The same with a Meet of its own, if it had one: Google warns against
/// two events with one meeting. (Elsewhere a link to a meeting is a link.)
fn own_meet(v: &mut Value, from: &CalId, to: &CalId) {
    if !is_google(from) {
        return;
    }
    if !is_google(to) {
        lay(v, "meet", &Value::Null);
    } else if part(v, "meet").pointer("/data/conferenceSolution/key/type").and_then(Value::as_str) == Some("hangoutsMeet") || v.get("hangoutLink").is_some() {
        lay(v, "meet", &json!({ "new": new_id() }));
    } else {
        lay(v, "meet", &Value::Null);
    }
}

/// The deletion of an event of the person's own, of which nothing else goes.
fn gone(title: &str) -> Do {
    Do::Delete { title: title.to_owned(), lost: Vec::new(), reply: None }
}

fn change(calendar: &CalId, event: &str, what: Do, mail: Option<Mail>) -> Change {
    Change { calendar: calendar.clone(), event: event.to_owned(), what, mail, after: 0, needs: None, own: false }
}

pub(crate) fn edit(calendar: &CalId, now: &Value, to: Parts, day: Option<Day>, mail: Option<Mail>) -> Change {
    let was = to.keys().map(|k| (k.clone(), part(now, k))).collect();
    change(calendar, text(now, "id"), Do::Edit { to, was, day, lost: Vec::new() }, mail)
}

/// A change of parts that were something else when the person began: that is
/// what they changed. What someone else made of them meanwhile isn't written
/// over, and the person is asked. `now` is when the event is at present: the
/// change can be of its whole series, which begins on another day.
pub fn began_with(act: &mut Act, first: &Parts, now: &Value) {
    for c in act {
        let Do::Edit { was, .. } = &mut c.what else { continue };
        for (k, v) in first {
            match was.get_mut(k) {
                Some(w) if k == "when" => {
                    if let Some(before) = before_that(w, v, now) {
                        *w = before;
                    }
                }
                Some(w) => w.clone_from(v),
                None => {}
            }
        }
    }
}

/// When a series was, one day of which went from `then` to `now` with it.
fn before_that(series: &Value, then: &Value, now: &Value) -> Option<Value> {
    if same_when(series, now) {
        return Some(then.clone());
    }
    let back = |k: &str| {
        let of = |v: &Value| when(v.get(k), None);
        match (of(series)?, of(then)?, of(now)?) {
            (When::Zoned(s), When::Zoned(a), When::Zoned(b)) => Some(When::Zoned(s.checked_sub(b.timestamp().since(a.timestamp()).ok()?).ok()?)),
            (When::Date(s), When::Date(a), When::Date(b)) => Some(When::Date(s.checked_sub(b.since(a).ok()?).ok()?)),
            // (From hours to days, or back: that it differs is what counts.)
            _ => None,
        }
    };
    Some(span(&back("start")?, &back("end")?))
}

/// Reminders with those that Google sends by mail, which a window doesn't show:
/// to change one that rings is not to give those up.
fn with_mails(to: &mut Value, now: &Value) {
    if let Some(all) = to.get_mut("overrides").and_then(Value::as_array_mut).filter(|a| !a.is_empty() && !a.iter().any(|r| text(r, "method") == "email")) {
        let room = MOST.saturating_sub(all.len());
        all.extend(now.get("reminders").into_iter().flat_map(|r| list(r, "overrides")).filter(|r| text(r, "method") == "email").take(room).cloned());
    }
}

/// The change of some parts. Those that are as they were are left out,
/// and nothing at all is an empty act.
pub fn alter(store: &Store, spot: &Spot, mut to: Parts, which: Which, mail: Option<Mail>) -> Result<Act, No> {
    let now = spot.read(store)?;
    let days = spot.series(store)?;
    // (Only Google has a place for words with an answer.)
    if let Some(r) = to.get_mut("reply").filter(|_| !is_google(&spot.calendar)) {
        r["comment"] = json!("");
    }
    // (An answer for all is for the days that say otherwise too, also when
    // it is given on one that says so already.)
    let all = which == Which::All && days.is_some();
    if let Some(r) = to.get_mut("reply").filter(|_| !all) {
        *r = worded(&now, r);
    }
    if let Some(r) = to.get_mut("reminders") {
        with_mails(r, &now);
    }
    to.retain(|k, v| (all && k == "reply") || !is_done(&now, k, v));
    if to.contains_key("guests") && yes(&now, "attendeesOmitted") {
        return Err(No::Guests);
    }
    if to.is_empty() {
        return Ok(Vec::new());
    }
    status::along(&now, &mut to);
    let cal = &spot.calendar;
    let Some((_, series, original)) = days else {
        if status::is_another(&now, &to, false).ok_or(No::Rule)? {
            let mut new = anew(&now);
            to.iter().for_each(|(k, v)| lay(&mut new, k, v));
            return Ok(instead(cal, new, change(cal, &spot.id, gone(text(&now, "summary")), None)));
        }
        return Ok(vec![edit(cal, &now, to, None, mail)]);
    };
    let first = when(series.get("start"), when_zone(&series).as_ref()).ok_or(No::Gone)?;
    match which {
        Which::This => {
            let day = Day { series: text(&series, "id").to_owned(), original: written(&original) };
            to.remove("recurrence");
            if status::is_another(&now, &to, true).ok_or(No::Rule)? {
                let mut new = anew(&now);
                to.iter().for_each(|(k, v)| lay(&mut new, k, v));
                let old = if status::is_whole_place(&series) { without(cal, &series, &original) } else { edit(cal, &now, one("status", json!("cancelled")), Some(day), None) };
                return Ok(instead(cal, new, old));
            }
            Ok(if to.is_empty() { Vec::new() } else { vec![edit(cal, &now, to, Some(day), mail)] })
        }
        Which::Following if !event::same(&first, &original, &TimeZone::UTC) => {
            if is_theirs(&series) {
                return Err(No::Rule);
            }
            let mut old = cutting(store, cal, &series, &original, mail)?;
            // (What was taken out stays out of the new one.)
            let mut new = anew(&with_lines(&series, kept_out(&series, lost(&old).iter())));
            for g in new.get_mut("attendees").and_then(Value::as_array_mut).into_iter().flatten().filter(|g| !yes(g, "self") && !yes(g, "organizer")) {
                g["responseStatus"] = json!("needsAction");
                _ = g.as_object_mut().map(|g| g.remove("comment"));
            }
            own_meet(&mut new, cal, cal);
            begins(&mut new, cal, text(&series, "id"), cal, false);
            let end = when(series.get("end"), None).ok_or(No::Gone)?;
            lay(&mut new, "when", &span(&original, &after(&original, &first, &end)));
            // What is left of a number of times.
            let (rule, rest) = rule_of(&new);
            if let Some(mut r) = rule.as_deref().and_then(Rule::parse)
                && let Some(n) = r.count
            {
                r.count = Some(n.saturating_sub(before(&series, &r, &original)).max(1));
                let mut lines = vec![format!("RRULE:{}", r.write())];
                lines.extend(rest);
                new["recurrence"] = json!(lines);
            }
            if let Some(at) = to.get("when").cloned() {
                let (when_new, lines) = moved(&new, &original, &at)?;
                lay(&mut new, "when", &when_new);
                new["recurrence"] = json!(lines);
            }
            for (k, v) in to.iter().filter(|(k, _)| *k != "when") {
                lay(&mut new, k, v);
            }
            // (First the new one: a crash halfway leaves a day double, and
            // never lost.)
            old.needs = Some(0);
            Ok(vec![making(cal, new, mail), old])
        }
        _ => {
            let own = if ["when", "recurrence"].iter().any(|k| to.contains_key(*k)) { own_days(store, cal, &series)? } else { Vec::new() };
            let stays = |v: &Value, in_: &Value| original_of(v, &series).is_some_and(|o| has_day(in_, &o, is_google(cal)));
            let with = |to: &Parts| {
                let mut v = series.clone();
                to.iter().for_each(|(k, x)| lay(&mut v, k, x));
                v
            };
            if let Some(at) = to.get("when").cloned() {
                let (when_new, mut lines) = moved(&series, &original, &at)?;
                to.insert("when".into(), when_new);
                if !to.contains_key("recurrence") {
                    to.insert("recurrence".into(), json!(lines));
                    // Google puts a day that was taken out back when the
                    // series leaves its time. At the new one it stays out.
                    let new = with(&to);
                    let out = kept_out(&series, own.iter().filter(|v| !stays(v, &new)));
                    if !out.is_empty() {
                        lines = moved(&with_lines(&series, out), &original, &at)?.1;
                        to.insert("recurrence".into(), json!(lines));
                    }
                }
            }
            let answers = answered(store, cal, &series, to.get("reply"), mail)?;
            if let Some(r) = to.get_mut("reply") {
                *r = worded(&series, r);
            }
            to.retain(|k, v| !is_done(&series, k, v));
            if to.is_empty() {
                return Ok(answers);
            }
            let new = with(&to);
            if status::is_another(&series, &to, false).ok_or(No::Rule)? {
                return Ok(instead(cal, anew(&new), change(cal, text(&series, "id"), Do::Delete { title: text(&series, "summary").to_owned(), lost: own_days(store, cal, &series)?, reply: None }, None)));
            }
            let mut c = edit(cal, &series, to, None, mail);
            if let Do::Edit { lost, .. } = &mut c.what {
                *lost = own.into_iter().filter(|v| !stays(v, &new)).collect();
            }
            let mut act = vec![c];
            act.extend(answers.into_iter().map(|a| Change { needs: Some(0), ..a }));
            Ok(act)
        }
    }
}

/// An answer for a whole series, for the days that have one of their own.
/// Google does the same with them, and then nothing is left to send. Undo
/// has here what each was. (What is over stays as it was answered.)
fn answered(store: &Store, cal: &CalId, series: &Value, to: Option<&Value>, mail: Option<Mail>) -> Result<Act, No> {
    let Some(to) = to else { return Ok(Vec::new()) };
    let now = crate::clock::seconds();
    let comes = |v: &Value| text(v, "status") != "cancelled" && when(v.get("start"), None).is_some_and(|s| s.moment(&TimeZone::UTC).timestamp().as_second() > now);
    let day = |v: &Value| Day { series: text(series, "id").to_owned(), original: v["originalStartTime"].clone() };
    let days = own_days(store, cal, series)?.into_iter().filter(|v| comes(v) && !part(v, "reply").is_null() && !is_done(v, "reply", &worded(v, to)));
    Ok(days.map(|v| edit(cal, &v, one("reply", worded(&v, to)), Some(day(&v)), mail)).collect())
}

/// An answer that says nothing of a note leaves the one that was there.
fn worded(event: &Value, to: &Value) -> Value {
    let mut to = to.clone();
    if to.get("comment").is_none() {
        to["comment"] = part(event, "reply").get("comment").cloned().unwrap_or_else(|| json!(""));
    }
    to
}

/// A new event in the place of one that Google doesn't change so. (First
/// the new one: a crash halfway leaves a day double, and never lost.)
fn instead(cal: &CalId, new: Value, mut old: Change) -> Act {
    let mut all = make(cal, new, None);
    old.needs = Some(0);
    all.push(old);
    all
}

/// Takes an event away, or a part of its series.
pub fn delete(store: &Store, spot: &Spot, which: Which, mail: Option<Mail>, now: i64) -> Result<Act, No> {
    let event = spot.read(store)?;
    let cal = &spot.calendar;
    let whole = |v: &Value, lost: Vec<Value>| change(cal, text(v, "id"), Do::Delete { title: text(v, "summary").to_owned(), lost, reply: answer_to(v) }, mail);
    let mut c = match spot.series(store)? {
        None => whole(&event, Vec::new()),
        Some((_, series, original)) => {
            let first = when(series.get("start"), when_zone(&series).as_ref()).ok_or(No::Gone)?;
            match which {
                Which::This if status::is_whole_place(&series) => without(cal, &series, &original),
                Which::This => {
                    let day = Day { series: text(&series, "id").to_owned(), original: written(&original) };
                    let mut c = edit(cal, &event, one("status", json!("cancelled")), Some(day), mail);
                    if let (Do::Edit { was, .. }, Some(r)) = (&mut c.what, answer_to(&event)) {
                        was.insert("reply".into(), r);
                    }
                    c
                }
                Which::Following if !event::same(&first, &original, &TimeZone::UTC) => {
                    if is_theirs(&series) {
                        return Err(No::Rule);
                    }
                    cutting(store, cal, &series, &original, mail)?
                }
                _ => whole(&series, own_days(store, cal, &series)?),
            }
        }
    };
    c.after = now + DELETE_WAIT;
    Ok(vec![c])
}

/// What else changes about an event that goes from hours to whole days, or
/// back. As in Google's own calendar, whole days don't take the person's time.
/// `own`: the reminders that it has itself.
pub fn turned(whole: bool, own: Option<&[i64]>) -> Parts {
    let mut to = one("transparency", json!(if whole { "transparent" } else { "opaque" }));
    if let Some(m) = own.filter(|m| !m.is_empty()) {
        to.insert("reminders".into(), reminders(Some(&if whole { remind::for_days(m) } else { remind::for_hours(m) })));
    }
    to
}

/// The same event once more, with these parts as they are here: another time,
/// for one. It has no guests, so that a copy never mails anyone.
pub fn copy(store: &Store, spot: &Spot, to: &Parts, into: &CalId) -> Result<Act, No> {
    let mut new = anew(&spot.read(store)?);
    // (At the same time in another calendar the place is still where it is.)
    if *into == spot.calendar || to.contains_key("when") {
        let old = new.clone();
        take_out(&mut new, &room_names(&old));
    }
    if let Some(o) = new.as_object_mut() {
        o.remove("attendees");
        o.remove("recurrence");
        // (Focus time and the like are for an account's own calendar. In
        // another one, and a birthday anywhere, it becomes an event.)
        if into.id != into.account || o.get("eventType").and_then(Value::as_str) == Some("birthday") {
            KINDS.iter().for_each(|k| _ = o.remove(*k));
        }
    }
    own_meet(&mut new, &spot.calendar, into);
    begins(&mut new, &spot.calendar, &spot.id, into, false);
    crate::busy::plain(&mut new);
    if let Some(o) = new.as_object_mut() {
        over(o, &spot.calendar, into);
    }
    if !is_google(into)
        && let Some(p) = new.pointer_mut("/extendedProperties/private").and_then(Value::as_object_mut)
    {
        // (It isn't the event that came from the file.)
        p.remove(files::NAME);
    }
    for (k, v) in to {
        let mut v = v.clone();
        if k == "reminders" {
            with_mails(&mut v, &new);
        }
        lay(&mut new, k, &v);
    }
    Ok(vec![making(into, new, None)])
}

/// Whether an event goes to another calendar as one step, which only Google
/// has, between those of one account.
pub fn is_one_move(from: &CalId, to: &CalId) -> bool {
    from.account == to.account && is_google(from)
}

/// To another calendar: a series as a whole. In another account, and at
/// another server than Google's, it is made there first and then taken away
/// here. That isn't for one with guests, who would get a cancellation, and not
/// for one with a room, which another account may not be able to book.
pub fn transfer(store: &Store, spot: &Spot, to: &CalId, mail: Option<Mail>) -> Result<Act, No> {
    let cal = &spot.calendar;
    let (event, days) = match spot.series(store)? {
        Some((_, series, _)) => {
            let days = own_days(store, cal, &series)?;
            (series, days)
        }
        None => (spot.read(store)?, Vec::new()),
    };
    let (id, title) = (text(&event, "id").to_owned(), text(&event, "summary").to_owned());
    if *cal == *to {
        return Ok(Vec::new());
    }
    if is_one_move(cal, to) {
        return Ok(vec![change(cal, &id, Do::Move { to: to.id.to_string(), title }, mail)]);
    }
    let all = || [&event].into_iter().chain(&days);
    if all().any(has_guests) {
        return Err(No::Meeting);
    }
    if all().any(has_rooms) {
        return Err(No::Room);
    }
    let out: Vec<String> = kept_out(&event, days.iter()).into_iter().filter(|l| !plain_lines(&event["recurrence"]).contains(&plain_lines(&json!([l])).concat())).collect();
    let mut new = anew(&with_lines(&event, out));
    new.as_object_mut().map(|o| o.remove("attendees"));
    if is_google(to) {
        own_meet(&mut new, cal, to);
    }
    begins(&mut new, cal, &id, to, true);
    if let Some(o) = new.as_object_mut() {
        over(o, cal, to);
    }
    let made = text(&new, "id").to_owned();
    let mut act = vec![making(to, new.clone(), None)];
    // Its days that were changed by themselves.
    for d in days.iter().filter(|d| text(d, "status") != "cancelled") {
        let Some(at) = original_of(d, &event) else { continue };
        let plain = day_of(&new, &d["originalStartTime"]);
        let mut parts: Parts = OWN.iter().map(|k| ((*k).to_owned(), part(d, k))).collect();
        over(&mut parts, cal, to);
        parts.retain(|k, v| !is_done(&plain, k, v));
        if !parts.is_empty() {
            let day = Day { series: made.clone(), original: d["originalStartTime"].clone() };
            act.push(Change { needs: Some(act.len() - 1), ..change(to, &day_id(&made, &at), Do::Edit { to: parts, was: Parts::new(), day: Some(day), lost: Vec::new() }, None) });
        }
    }
    // (It goes away here when all of it is there.)
    act.push(Change { needs: Some(act.len() - 1), ..change(cal, &id, Do::Delete { title, lost: days, reply: None }, None) });
    Ok(act)
}

/// The person's answer. The organiser hears of it.
pub fn reply(store: &Store, spot: &Spot, answer: Reply, words: &str, which: Which) -> Result<Act, No> {
    reply_as(store, spot, answer, Some(words), which, Mail::All)
}

/// The same, and whether Google mails it: who told the organiser already
/// doesn't tell them twice. Without words, what was said before stays.
pub fn reply_as(store: &Store, spot: &Spot, answer: Reply, words: Option<&str>, which: Which, mail: Mail) -> Result<Act, No> {
    let status = match answer {
        Reply::Yes => "accepted",
        Reply::Maybe => "tentative",
        Reply::No => "declined",
        Reply::Waiting => "needsAction",
    };
    // (An answer for the days from here on would split the organiser's
    // series, so it is for this day or for all.)
    let which = if which == Which::Following { Which::All } else { which };
    let mut to = json!({ "responseStatus": status });
    if let Some(words) = words {
        to["comment"] = json!(words.trim());
    }
    alter(store, spot, one("reply", to), which, Some(mail))
}

/// A calendar's own name or colour, for this account alone.
pub fn list_entry(store: &Store, id: &CalId, to: Parts) -> Result<Act, No> {
    let now = store.calendar_json(id)?.ok_or(No::Gone)?;
    let was = to.keys().map(|k| (k.clone(), now.get(k).cloned().unwrap_or(Value::Null))).collect();
    Ok(vec![change(id, "", Do::List { to, was }, None)])
}

/// A new event, as New Event and `--add` fill it in.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub calendar: CalId,
    pub title: String,
    pub start: When,
    pub end: When,
    pub place: String,
    pub notes: String,
    /// Address, and the name if it is known.
    pub guests: Vec<(String, String)>,
    /// None: as the calendar has it.
    pub reminders: Option<Vec<i64>>,
    /// An RRULE's value.
    pub repeat: Option<String>,
    pub meet: bool,
}

impl Draft {
    pub fn new(calendar: CalId, start: When, end: When) -> Draft {
        Draft { calendar, title: String::new(), start, end, place: String::new(), notes: String::new(), guests: Vec::new(), reminders: None, repeat: None, meet: false }
    }

    /// The new event as Google writes one.
    pub fn event(&self) -> Value {
        let mut v = json!({ "id": new_id(), "status": "confirmed", "summary": self.title.trim(), "start": written(&self.start), "end": written(&self.end), "eventType": "default",
            "reminders": reminders(self.reminders.as_deref()) });
        for (k, words) in [("location", &self.place), ("description", &self.notes)] {
            if !words.trim().is_empty() {
                v[k] = json!(words.trim());
            }
        }
        // (As Google's own calendar has it: whole days are free time.)
        if matches!(self.start, When::Date(_)) {
            v["transparency"] = json!("transparent");
        }
        if let Some(r) = &self.repeat {
            v["recurrence"] = json!([format!("RRULE:{r}")]);
        }
        if self.meet {
            lay(&mut v, "meet", &json!({ "new": new_id() }));
        }
        if !self.guests.is_empty() {
            v["attendees"] = self.guests.iter().map(|(a, n)| guest(a, n)).collect();
        }
        v
    }

    /// `mail` only counts when there are guests.
    pub fn act(&self, mail: Option<Mail>) -> Act {
        make(&self.calendar, self.event(), mail)
    }
}

/// A new event in a calendar. The person who invites others is on the
/// list themselves, as Google has it.
pub fn make(calendar: &CalId, event: Value, mail: Option<Mail>) -> Act {
    let all = status::apart(&event).unwrap_or_else(|| vec![event]);
    all.into_iter().map(|e| make_one(calendar, e, mail)).collect()
}

fn make_one(calendar: &CalId, mut event: Value, mail: Option<Mail>) -> Change {
    let others = has_guests(&event);
    if !is_google(calendar) {
        // (Who its host is goes into its text, on the way.)
        let mail = mail.filter(|_| others || has_others(&event));
        return making(calendar, event, mail);
    }
    event["organizer"] = json!({ "email": &*calendar.id, "self": true });
    if let Some(of) = event.as_object_mut() {
        let mut all: Vec<Value> = of.remove("attendees").and_then(|a| a.as_array().cloned()).unwrap_or_default();
        all.retain(|g| !yes(g, "self"));
        if (others || all.iter().any(is_room)) && calendar.id == calendar.account {
            all.insert(0, json!({ "email": &*calendar.account, "responseStatus": "accepted", "organizer": true, "self": true }));
        }
        if !all.is_empty() {
            of.insert("attendees".into(), Value::Array(all));
        }
    }
    making(calendar, event, mail.filter(|_| others))
}

pub fn guest(address: &str, name: &str) -> Value {
    let mut v = json!({ "email": address, "responseStatus": "needsAction" });
    if !name.is_empty() {
        v["displayName"] = json!(name);
    }
    if rooms::is_room(address) {
        v["resource"] = json!(true);
    }
    v
}

/// The reminders of an event: its own, or as its calendar has them.
pub fn reminders(own: Option<&[i64]>) -> Value {
    match own {
        None => json!({ "useDefault": true }),
        Some(m) => json!({ "useDefault": false, "overrides": m.iter().map(|m| json!({ "method": "popup", "minutes": m })).collect::<Vec<_>>() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> When {
        When::Zoned(s.parse().unwrap())
    }

    fn series(rule: &str, start: &str, end: &str) -> Value {
        json!({ "id": "s", "summary": "Rowing", "start": written(&at(start)), "end": written(&at(end)), "recurrence": [format!("RRULE:{rule}")] })
    }

    #[test]
    fn the_last_of_a_month_stays_the_last_when_its_series_moves() {
        let day = |s: &str| s.parse::<Date>().unwrap();
        let on = |rule: &str, from: &str, to: &str| follow(&Rule::parse(rule).unwrap(), day(from), day(to)).map(|r| r.write());
        let is = |rule: &str| Some(Rule::parse(rule).unwrap().write());
        let last = "FREQ=MONTHLY;BYDAY=-1FR";
        assert_eq!(on(last, "2027-01-29", "2027-01-28"), is("FREQ=MONTHLY;BYDAY=-1TH"));
        assert_eq!(on(last, "2027-01-29", "2027-01-20"), is("FREQ=MONTHLY;BYDAY=3WE"));
        // No month is skipped because of a fifth that it hasn't.
        assert_eq!(on("FREQ=MONTHLY;BYDAY=4FR", "2027-01-22", "2027-01-29"), is(last));
        assert_eq!(on("FREQ=MONTHLY;BYDAY=2WE", "2027-01-13", "2027-01-14"), is("FREQ=MONTHLY;BYDAY=2TH"));
        // Who chose the fifth keeps it.
        assert_eq!(on("FREQ=MONTHLY;BYDAY=5FR", "2027-01-29", "2027-01-30"), is("FREQ=MONTHLY;BYDAY=5SA"));
        let end = "FREQ=MONTHLY;BYMONTHDAY=-1";
        assert_eq!(on(end, "2027-01-31", "2027-02-28"), is(end));
        assert_eq!(on(end, "2027-01-31", "2027-01-30"), is("FREQ=MONTHLY;BYMONTHDAY=30"));
    }

    #[test]
    fn a_series_follows_one_of_its_days() {
        let s = series("FREQ=WEEKLY;UNTIL=20270201T170000Z;BYDAY=MO,WE", "2027-01-04T18:00:00+01:00[Europe/Amsterdam]", "2027-01-04T19:30:00+01:00[Europe/Amsterdam]");
        let to = span(&at("2027-01-14T19:00:00+01:00[Europe/Amsterdam]"), &at("2027-01-14T20:00:00+01:00[Europe/Amsterdam]"));
        let (new, lines) = moved(&s, &at("2027-01-13T18:00:00+01:00[Europe/Amsterdam]"), &to).unwrap();
        assert_eq!(new["start"]["dateTime"], "2027-01-05T19:00:00+01:00");
        assert_eq!(new["end"]["dateTime"], "2027-01-05T20:00:00+01:00");
        // Its days and its last one move along, and none falls off the end.
        assert_eq!(lines, ["RRULE:FREQ=WEEKLY;UNTIL=20270202T225959Z;BYDAY=TU,TH"]);
        // One that was cut off just before a day doesn't get that day back.
        let s = series("FREQ=WEEKLY;UNTIL=20270125T165959Z", "2027-01-04T18:00:00+01:00[Europe/Amsterdam]", "2027-01-04T19:30:00+01:00[Europe/Amsterdam]");
        let later = span(&at("2027-01-11T19:00:00+01:00[Europe/Amsterdam]"), &at("2027-01-11T20:30:00+01:00[Europe/Amsterdam]"));
        assert_eq!(moved(&s, &at("2027-01-11T18:00:00+01:00[Europe/Amsterdam]"), &later).unwrap().1, ["RRULE:FREQ=WEEKLY;UNTIL=20270124T225959Z"]);
        // The second Wednesday of the month becomes the third Thursday.
        let s = series("FREQ=MONTHLY;BYDAY=2WE", "2027-01-13T18:00:00+01:00[Europe/Amsterdam]", "2027-01-13T19:00:00+01:00[Europe/Amsterdam]");
        let to = span(&at("2027-01-21T18:00:00+01:00[Europe/Amsterdam]"), &at("2027-01-21T19:00:00+01:00[Europe/Amsterdam]"));
        assert_eq!(moved(&s, &at("2027-01-13T18:00:00+01:00[Europe/Amsterdam]"), &to).unwrap().1, ["RRULE:FREQ=MONTHLY;BYDAY=3TH"]);
        // One that names more than we understand doesn't go to another day.
        let s = series("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", "2027-01-29T18:00:00+01:00[Europe/Amsterdam]", "2027-01-29T19:00:00+01:00[Europe/Amsterdam]");
        assert_eq!(moved(&s, &at("2027-01-29T18:00:00+01:00[Europe/Amsterdam]"), &to), Err(No::Rule));
    }

    #[test]
    fn a_series_keeps_its_hour_through_the_change_of_the_clocks() {
        // A day in winter moves a series that began in summer.
        let s = series("FREQ=WEEKLY", "2026-07-06T10:00:00+02:00[Europe/Amsterdam]", "2026-07-06T11:00:00+02:00[Europe/Amsterdam]");
        let to = span(&at("2027-01-11T09:00:00+01:00[Europe/Amsterdam]"), &at("2027-01-11T10:00:00+01:00[Europe/Amsterdam]"));
        let (new, _) = moved(&s, &at("2027-01-11T10:00:00+01:00[Europe/Amsterdam]"), &to).unwrap();
        assert_eq!(new["start"]["dateTime"], "2026-07-06T09:00:00+02:00");
    }

    #[test]
    fn guests_come_and_go_without_touching_the_others() {
        let mut e = json!({ "attendees": [{ "email": "Mona@harbour.example", "responseStatus": "accepted" }, { "email": "joost@harbour.example", "responseStatus": "tentative" }] });
        let to = json!({ "add": [guest("eva@harbour.example", "Eva"), guest("mona@harbour.example", "")], "remove": [{ "email": "joost@harbour.example" }] });
        lay(&mut e, "guests", &to);
        assert_eq!(e["attendees"], json!([{ "email": "Mona@harbour.example", "responseStatus": "accepted" }, { "email": "eva@harbour.example", "displayName": "Eva", "responseStatus": "needsAction" }]));
        assert!(is_done(&e, "guests", &to));
    }

    /// The answer to a change got lost. What the server left out isn't a
    /// change by someone else.
    #[test]
    fn what_goes_without_saying_is_no_clash() {
        let e = json!({ "summary": "Lunch" });
        for (name, was, to) in [("transparency", json!("transparent"), json!("opaque")), ("location", json!("Kade 40"), json!("")), ("visibility", json!("private"), json!("default"))] {
            assert!(is_done(&e, name, &to) && !clashes(&e, name, &was, &to), "{name}");
        }
        assert!(clashes(&e, "location", &json!("Kade 40"), &json!("Station")) && !is_done(&json!({ "transparency": "transparent" }), "transparency", &json!("opaque")));
    }

    #[test]
    fn a_day_that_becomes_an_hour_leaves_nothing_behind() {
        let mut e = json!({ "start": { "date": "2027-01-13" }, "end": { "date": "2027-01-14" } });
        let to = one("when", span(&at("2027-01-13T09:00:00+01:00[Europe/Amsterdam]"), &at("2027-01-13T10:00:00+01:00[Europe/Amsterdam]")));
        lay(&mut e, "when", &to["when"]);
        assert_eq!(body(&e, &to)["start"], json!({ "date": null, "dateTime": "2027-01-13T09:00:00+01:00", "timeZone": "Europe/Amsterdam" }));
    }
}
