//! Google's objects as Datebook uses them, read from Google's JSON. The
//! JSON itself stays in the store, whole.

use std::sync::Arc;

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use olo_calendar::event::{When, zone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    account::{Keeper, keeper},
    video::{self, Video},
};

pub type Id = Arc<str>;

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn yes(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A calendar in an account. The same shared calendar in two accounts is
/// two of these.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct CalId {
    pub account: Id,
    pub id: Id,
}

impl From<CalId> for String {
    fn from(id: CalId) -> String {
        id.key()
    }
}

impl TryFrom<String> for CalId {
    type Error = &'static str;

    fn try_from(key: String) -> Result<CalId, &'static str> {
        CalId::parse(&key).ok_or("not a calendar's name")
    }
}

impl CalId {
    pub fn new(account: &str, id: &str) -> CalId {
        CalId { account: account.into(), id: id.into() }
    }

    /// As one word: "sam@example.com/family@group.calendar.google.com".
    pub fn key(&self) -> String {
        format!("{}/{}", self.account, self.id)
    }

    pub fn parse(key: &str) -> Option<CalId> {
        let (account, id) = key.split_once('/')?;
        (!account.is_empty() && !id.is_empty()).then(|| CalId::new(account, id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    /// Only when someone is busy.
    Busy,
    Read,
    Write,
    Own,
}

pub type Rgb = [u8; 3];

/// "#0b8043".
pub fn colour(s: &str) -> Option<Rgb> {
    let s = s.strip_prefix('#').filter(|s| s.len() == 6 && s.is_ascii())?;
    let at = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([at(0)?, at(2)?, at(4)?])
}

/// What an event's own `colorId` stands for: the eleven of Google's web
/// interface, which its API numbers and doesn't name.
pub const EVENT_COLOURS: [Rgb; 11] = [
    [0x79, 0x86, 0xcb],
    [0x33, 0xb6, 0x79],
    [0x8e, 0x24, 0xaa],
    [0xe6, 0x7c, 0x73],
    [0xf6, 0xbf, 0x26],
    [0xf4, 0x51, 0x1e],
    [0x03, 0x9b, 0xe5],
    [0x61, 0x61, 0x61],
    [0x3f, 0x51, 0xb5],
    [0x0b, 0x80, 0x43],
    [0xd5, 0x00, 0x00],
];

fn event_colour(id: &str) -> Option<Rgb> {
    id.parse::<usize>().ok().and_then(|n| EVENT_COLOURS.get(n.wrapping_sub(1))).copied()
}

/// How long before it a new event reminds, in a calendar at a server that has
/// no standard for that, until the person says otherwise.
const STANDARD: i64 = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Calendar {
    pub id: CalId,
    /// The person's own name for it, else its name. Empty for the main
    /// calendar of an account when that is named after the address.
    pub name: String,
    pub colour: Rgb,
    pub access: Access,
    /// The account's main calendar.
    pub primary: bool,
    /// Ticked on the web.
    pub ticked: bool,
    /// Taken out of the list on the web.
    pub hidden: bool,
    pub zone: Option<TimeZone>,
    /// Minutes before the start, for an event without reminders of its
    /// own.
    pub reminders: Vec<i64>,
    /// Datebook reminds of its events.
    pub reminds: bool,
    /// Its events couldn't be read, though the account works.
    pub closed: bool,
}

impl Calendar {
    /// From an item of Google's calendar list, and Datebook's own
    /// settings for it. At another server those have its name, its colour
    /// and its standard reminder too.
    pub fn read(account: &str, v: &Value, own: &Value, closed: bool) -> Option<Calendar> {
        let mut laid = v.clone();
        if keeper(account) != Keeper::Google
            && let Some(o) = laid.as_object_mut()
        {
            o.insert("defaultReminders".into(), json!([{ "method": "popup", "minutes": STANDARD }]));
            o.extend(own.get("list").and_then(Value::as_object).cloned().unwrap_or_default());
        }
        let v = &laid;
        let id = text(v, "id");
        if id.is_empty() {
            return None;
        }
        let named = [text(v, "summaryOverride"), text(v, "summary")].into_iter().find(|s| !s.trim().is_empty()).unwrap_or("").trim();
        let primary = yes(v, "primary");
        Some(Calendar {
            id: CalId::new(account, id),
            name: if primary && named.eq_ignore_ascii_case(crate::account::login(account)) { String::new() } else { named.to_owned() },
            colour: colour(text(v, "backgroundColor")).unwrap_or([0x61; 3]),
            access: match text(v, "accessRole") {
                "owner" => Access::Own,
                // (The second may change all but private events. Those come as
                // busy times, and Google refuses a change to them.)
                "writer" | "writerWithoutPrivateAccess" => Access::Write,
                "reader" => Access::Read,
                _ => Access::Busy,
            },
            primary,
            ticked: yes(v, "selected"),
            hidden: yes(v, "hidden"),
            zone: zone(text(v, "timeZone")),
            reminders: popups(v.get("defaultReminders")),
            reminds: own.get("reminds").and_then(Value::as_bool).unwrap_or(true),
            closed,
        })
    }
}

/// The minutes of the reminders that show on a screen. Google sends the
/// mails itself.
pub(crate) fn popups(list: Option<&Value>) -> Vec<i64> {
    let mut m: Vec<i64> =
        list.and_then(Value::as_array).into_iter().flatten().filter(|r| text(r, "method") == "popup").filter_map(|r| r.get("minutes")?.as_i64()).filter(|m| (0..=40320).contains(m)).collect();
    m.sort_unstable();
    m.dedup();
    m
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Waiting,
    Yes,
    Maybe,
    No,
}

impl Reply {
    fn read(s: &str) -> Reply {
        match s {
            "accepted" => Reply::Yes,
            "tentative" => Reply::Maybe,
            "declined" => Reply::No,
            _ => Reply::Waiting,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Reply::Waiting => "waiting",
            Reply::Yes => "yes",
            Reply::Maybe => "maybe",
            Reply::No => "no",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Guest {
    pub address: String,
    pub name: String,
    pub reply: Reply,
    /// The words sent with the reply.
    pub note: String,
    pub organiser: bool,
    /// The person themselves.
    pub me: bool,
    pub optional: bool,
    /// A room or a thing, not a person.
    pub room: bool,
    /// The mail to them couldn't go, with the server's number for why: "3.7".
    pub unreached: Option<String>,
}

impl Guest {
    pub fn read(v: &Value) -> Guest {
        Guest {
            address: text(v, "email").to_owned(),
            name: text(v, "displayName").trim().to_owned(),
            reply: Reply::read(text(v, "responseStatus")),
            note: text(v, "comment").trim().to_owned(),
            organiser: yes(v, "organizer"),
            me: yes(v, "self"),
            optional: yes(v, "optional"),
            room: yes(v, "resource") || crate::rooms::is_room(text(v, "email")),
            unreached: Some(text(v, crate::texts::UNREACHED)).filter(|s| !s.is_empty()).map(str::to_owned),
        }
    }

    /// The name, else what stands before the @.
    pub fn called(&self) -> &str {
        if self.name.is_empty() { self.address.split('@').next().unwrap_or("") } else { &self.name }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ordinary,
    /// Focus time, which can decline meetings.
    Focus,
    OutOfOffice,
    /// Where someone works that day.
    Place,
    Birthday,
    /// Not Google's: a task of Tickbox's (`tasks.rs`).
    Task,
}

/// What focus time and an absence do with invitations at that time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Decline {
    #[default]
    Nothing,
    /// Those that come from now on.
    New,
    /// Also those that are there.
    All,
}

/// How an event keeps its time free of others.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Guard {
    pub decline: Decline,
    /// What those who invite hear.
    pub words: String,
    /// Google Chat stays quiet.
    pub quiet: bool,
}

/// Where someone works.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Home,
    /// Its name, if it has one.
    Office(String),
    Elsewhere(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Confirmed,
    Tentative,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub calendar: CalId,
    pub id: Id,
    /// The same event in another calendar has the same one.
    pub uid: Id,
    /// Empty when it has none, or when only busy times are shared.
    pub title: String,
    pub place: String,
    /// As Google has them: words, or a little HTML.
    pub notes: String,
    pub start: When,
    /// Where it ends, which isn't part of it: an all-day event's is the
    /// day after its last.
    pub end: When,
    pub status: Status,
    /// What the person answered. None when they aren't invited.
    pub reply: Option<Reply>,
    pub guests: Vec<Guest>,
    /// There are more guests than Google sent.
    pub more_guests: bool,
    pub organiser: Option<Guest>,
    pub video: Option<Video>,
    /// Google makes a Meet for it when it gets the change.
    pub meet_comes: bool,
    pub colour: Option<Rgb>,
    /// It takes no time: the person is free.
    pub free: bool,
    pub private: bool,
    pub kind: Kind,
    /// It stands for an event in another calendar: that one's number.
    pub block: Option<u64>,
    /// It was made for a whole calendar, and goes along by itself.
    pub whole: bool,
    /// Of focus time and an absence.
    pub guard: Option<Guard>,
    /// Of a day at a place.
    pub work: Option<Work>,
    /// Minutes before the start. None: as the calendar has it.
    pub reminders: Option<Vec<i64>>,
    /// RRULE, EXDATE and RDATE lines, for a series.
    pub repeat: Vec<String>,
    /// The series this day was taken out of, and which day it was.
    pub series: Option<Id>,
    pub original: Option<When>,
    /// Its page in Google Calendar.
    pub link: String,
    pub files: Vec<File>,
    /// The organiser lets guests change it, and invite others.
    pub open: bool,
    pub guests_invite: bool,
    /// Google keeps its main parts as they are, whoever asks.
    pub locked: bool,
    /// Google made it from an email: a flight, a table, a parcel. Only its
    /// reminders, colour, visibility and status can be changed.
    pub from_email: bool,
}

/// What an event is called in every calendar it is in. One that Google
/// hasn't got yet gets this ID there.
pub fn uid(v: &Value) -> String {
    match text(v, "iCalUID") {
        "" => format!("{}@google.com", [text(v, "recurringEventId"), text(v, "id")].into_iter().find(|s| !s.is_empty()).unwrap_or("")),
        uid => uid.to_owned(),
    }
}

/// `{"date": …}` or `{"dateTime": …, "timeZone": …}`. A time without a
/// zone's name is in the calendar's.
pub fn when(v: Option<&Value>, home: Option<&TimeZone>) -> Option<When> {
    let v = v?;
    if let Some(d) = v.get("date").and_then(Value::as_str) {
        return d.parse::<Date>().ok().map(When::Date);
    }
    let at = v.get("dateTime").and_then(Value::as_str)?;
    let moment: Timestamp = at.parse().ok()?;
    let zone = zone(text(v, "timeZone")).filter(|_| v.get("timeZone").is_some()).or_else(|| home.cloned()).unwrap_or(TimeZone::UTC);
    Some(When::Zoned(moment.to_zoned(zone)))
}

impl Event {
    /// None: what Google sent has no time. A cancelled day of a series
    /// has only the day it was.
    pub fn read(calendar: &CalId, v: &Value, home: Option<&TimeZone>) -> Option<Event> {
        let id = text(v, "id");
        let status = match text(v, "status") {
            "cancelled" => Status::Cancelled,
            "tentative" => Status::Tentative,
            _ => Status::Confirmed,
        };
        let original = when(v.get("originalStartTime"), home);
        let start = when(v.get("start"), home).or_else(|| original.clone().filter(|_| status == Status::Cancelled))?;
        let end = when(v.get("end"), home).filter(|e| e.is_date() == start.is_date()).unwrap_or_else(|| start.clone());
        if id.is_empty() {
            return None;
        }
        let guests: Vec<Guest> = v.get("attendees").and_then(Value::as_array).into_iter().flatten().map(Guest::read).collect();
        let place = text(v, "location").trim().to_owned();
        let notes = text(v, "description").to_owned();
        let kind = match text(v, "eventType") {
            "focusTime" => Kind::Focus,
            "outOfOffice" => Kind::OutOfOffice,
            "workingLocation" => Kind::Place,
            "birthday" => Kind::Birthday,
            _ => Kind::Ordinary,
        };
        let special = crate::status::part(kind).map(|name| v.get(name).unwrap_or(&Value::Null));
        let reminders = v.get("reminders").filter(|r| !yes(r, "useDefault")).map(|r| popups(r.get("overrides")));
        Some(Event {
            uid: uid(v).into(),
            title: text(v, "summary").trim().to_owned(),
            meet_comes: v.pointer("/conferenceData/createRequest").is_some_and(|r| r.pointer("/status/statusCode").and_then(Value::as_str) != Some("failure")) && video::of(v, &place, &notes).is_none(),
            video: video::of(v, &place, &notes),
            reply: guests.iter().find(|g| g.me).map(|g| g.reply),
            guests,
            more_guests: yes(v, "attendeesOmitted"),
            organiser: v.get("organizer").map(|o| Guest { organiser: true, reply: Reply::Yes, ..Guest::read(o) }).filter(|g| !g.address.is_empty()),
            colour: event_colour(text(v, "colorId")),
            free: text(v, "transparency") == "transparent",
            private: matches!(text(v, "visibility"), "private" | "confidential"),
            kind,
            block: crate::busy::read(v),
            whole: crate::busy::is_whole(v),
            guard: special.filter(|_| crate::status::guards(kind)).map(crate::status::read_guard),
            work: special.filter(|_| kind == Kind::Place).and_then(crate::status::read_work),
            repeat: v.get("recurrence").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
            series: Some(text(v, "recurringEventId")).filter(|s| !s.is_empty()).map(Into::into),
            link: text(v, "htmlLink").to_owned(),
            files: v
                .get("attachments")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|a| File { name: text(a, "title").to_owned(), url: text(a, "fileUrl").to_owned() })
                .filter(|f| f.url.starts_with("https://"))
                .collect(),
            open: yes(v, "guestsCanModify"),
            guests_invite: v.get("guestsCanInviteOthers").and_then(Value::as_bool).unwrap_or(true),
            locked: yes(v, "locked"),
            from_email: text(v, "eventType") == crate::change::FROM_EMAIL,
            calendar: calendar.clone(),
            id: id.into(),
            place,
            notes,
            start,
            end,
            status,
            original,
            reminders,
        })
    }

    /// The same event with a part changed, as a window shows it before the
    /// copy has it. The parts are those of [`crate::change`].
    pub fn lay(&mut self, name: &str, to: &Value) {
        let words = || to.as_str().unwrap_or("");
        match name {
            "summary" => self.title = words().trim().to_owned(),
            "location" => self.place = words().trim().to_owned(),
            "description" => self.notes = words().to_owned(),
            "colorId" => self.colour = event_colour(words()),
            "transparency" => self.free = words() == "transparent",
            "workingLocationProperties" => self.work = crate::status::read_work(to),
            "focusTimeProperties" | "outOfOfficeProperties" => self.guard = Some(crate::status::read_guard(to)),
            "visibility" => self.private = matches!(words(), "private" | "confidential"),
            "reminders" => self.reminders = Some(to).filter(|r| !r.is_null() && !yes(r, "useDefault")).map(|r| popups(r.get("overrides"))),
            "recurrence" => self.repeat = to.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
            "when" => {
                let home = if let When::Zoned(z) = &self.start { Some(z.time_zone().clone()) } else { None };
                if let (Some(a), Some(b)) = (when(to.get("start"), home.as_ref()), when(to.get("end"), home.as_ref())) {
                    (self.start, self.end) = (a, b);
                }
            }
            "guests" => {
                let list = |k: &str| to.get(k).and_then(Value::as_array).into_iter().flatten().map(Guest::read).collect::<Vec<_>>();
                let (add, gone) = (list("add"), list("remove"));
                let is = |a: &Guest, b: &Guest| a.address.eq_ignore_ascii_case(&b.address);
                self.guests.retain(|g| !gone.iter().any(|x| is(x, g)));
                for g in add {
                    if !self.guests.iter().any(|x| is(x, &g)) {
                        self.guests.push(g);
                    }
                }
            }
            "reply" => {
                let answer = Guest::read(&serde_json::json!({ "responseStatus": to.get("responseStatus"), "comment": to.get("comment") }));
                self.reply = Some(answer.reply);
                if let Some(g) = self.guests.iter_mut().find(|g| g.me) {
                    (g.reply, g.note) = (answer.reply, answer.note);
                }
            }
            "meet" => {
                self.meet_comes = to.get("new").is_some();
                self.video = to.get("link").and_then(Value::as_str).filter(|l| !l.is_empty()).map(|l| Video { name: video::name(l).to_owned(), url: l.to_owned() });
            }
            _ => {}
        }
    }

    pub fn all_day(&self) -> bool {
        self.start.is_date()
    }

    /// Guests that aren't the person and aren't rooms.
    pub fn others(&self) -> impl Iterator<Item = &Guest> {
        self.guests.iter().filter(|g| !g.me && !g.room)
    }

    /// Someone else keeps it: their name is on it, and they don't let
    /// their guests change it.
    pub fn kept_by(&self) -> Option<&Guest> {
        self.organiser.as_ref().filter(|o| !o.me && !self.open)
    }

    pub fn repeats(&self) -> bool {
        !self.repeat.is_empty() || self.series.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_as_google_writes_them() {
        let home = TimeZone::get("Europe/Amsterdam").unwrap();
        let at = |v: Value| when(Some(&v), Some(&home)).unwrap();
        assert_eq!(at(json!({ "date": "2027-01-13" })), When::Date(jiff::civil::date(2027, 1, 13)));
        let When::Zoned(z) = at(json!({ "dateTime": "2027-01-13T09:00:00-05:00", "timeZone": "America/New_York" })) else { panic!() };
        assert_eq!(z.to_string(), "2027-01-13T09:00:00-05:00[America/New_York]");
        // No name of a zone: the calendar's own.
        let When::Zoned(z) = at(json!({ "dateTime": "2027-01-13T14:00:00Z" })) else { panic!() };
        assert_eq!(z.to_string(), "2027-01-13T15:00:00+01:00[Europe/Amsterdam]");
        assert!(when(Some(&json!({ "dateTime": "soon" })), None).is_none());
    }

    #[test]
    fn an_event_with_only_what_google_must_send() {
        let cal = CalId::new("sam@example.com", "sam@example.com");
        let e = Event::read(&cal, &json!({ "id": "a", "status": "cancelled", "recurringEventId": "s", "originalStartTime": { "date": "2027-01-13" } }), None).unwrap();
        assert_eq!((e.status, e.all_day(), e.series.as_deref()), (Status::Cancelled, true, Some("s")));
        assert!(Event::read(&cal, &json!({ "id": "a", "status": "cancelled" }), None).is_none());
        let e = Event::read(&cal, &json!({ "id": "b", "start": { "date": "2027-01-13" }, "end": { "date": "2027-01-14" }, "reminders": { "useDefault": false } }), None).unwrap();
        assert_eq!(e.reminders, Some(vec![]));
    }

    /// What a window shows before the copy has a change is what the copy
    /// shows after it.
    #[test]
    fn a_changed_part_shows_as_it_will_be() {
        let cal = CalId::new("sam@example.com", "sam@example.com");
        let guest = |a: &str| json!({ "email": a, "responseStatus": "needsAction" });
        let old = json!({ "id": "a", "summary": "Lunch", "start": { "dateTime": "2027-01-14T12:30:00+01:00", "timeZone": "Europe/Amsterdam" }, "end": { "dateTime": "2027-01-14T13:30:00+01:00", "timeZone": "Europe/Amsterdam" },
            "attendees": [{ "email": "sam@example.com", "self": true, "responseStatus": "needsAction" }, guest("Joost@harbour.example")], "colorId": "3" });
        for (name, to) in [
            ("summary", json!("Dinner")),
            ("location", json!("De Kas")),
            ("description", json!("Bring the <b>proofs</b>")),
            ("colorId", json!("11")),
            ("colorId", Value::Null),
            ("transparency", json!("transparent")),
            ("visibility", json!("private")),
            ("reminders", crate::change::reminders(Some(&[30, 10]))),
            ("reminders", crate::change::reminders(None)),
            ("recurrence", json!(["RRULE:FREQ=WEEKLY"])),
            ("when", json!({ "start": { "date": "2027-01-15" }, "end": { "date": "2027-01-16" } })),
            ("guests", json!({ "add": [guest("mona@harbour.example")], "remove": [guest("joost@harbour.example")] })),
            ("reply", json!({ "responseStatus": "tentative", "comment": "in at 13:00" })),
        ] {
            let mut shown = Event::read(&cal, &old, None).unwrap();
            shown.lay(name, &to);
            let mut json = old.clone();
            crate::change::lay(&mut json, name, &to);
            assert_eq!(shown, Event::read(&cal, &json, None).unwrap(), "{name}");
        }
    }
}
