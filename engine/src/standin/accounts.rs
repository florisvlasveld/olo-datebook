//! The invented accounts. Their events are around the present week, or
//! around the one that `DATEBOOK_NOW` is in. Every name and address is
//! made up.

use jiff::{ToSpan as _, civil::Date, tz::TimeZone};
use serde_json::{Value, json};

use super::{
    Account, Cal, State, dav,
    people::Other,
    rooms::{Kind, Room},
};
use crate::{model::text, zones};

pub const PRIVATE: &str = "sam@example.com";
pub const STUDIO: &str = "sam@harbour.example";

/// The studio's shared calendar.
pub const SHARED: &str = "studio@group.calendar.google.com";

/// The meeting rooms of the studio, with "rooms".
pub const QUAY: &str = "c_quay@resource.calendar.google.com";
pub const LOFT: &str = "c_loft@resource.calendar.google.com";
/// It says no to everyone.
pub const BOX: &str = "c_box@resource.calendar.google.com";
/// Someone else has it on Thursday, until half past two.
pub const STUDIO_1: &str = "c_studio1@resource.calendar.google.com";
/// Nobody sees when it is taken.
pub const CANTEEN: &str = "c_canteen@resource.calendar.google.com";
/// Google puts another in its place when it is taken, as it is on Thursday.
/// No event has had it yet.
pub const PIER: &str = "c_pier@resource.calendar.google.com";

/// - "ordinary": a private account and one of a small studio.
/// - "one": the private one alone. "empty": one with nothing in it.
/// - "off": as ordinary, with the Calendar API off for the studio.
/// - "readers": one where nothing can be changed.
/// - "full": as ordinary, with twenty thousand events more.
/// - "rooms": as ordinary, with meeting rooms at the studio.
/// - "none": no account at all.
pub(super) fn fill(s: &mut State, which: &str) {
    let w = Week::now();
    match which {
        "none" => {}
        "one" => _ = s.accounts.insert(PRIVATE.into(), private(&w)),
        "empty" => _ = s.accounts.insert(PRIVATE.into(), Account { calendars: vec![w.calendar(PRIVATE, PRIVATE, "#0b8043", "owner", true, vec![])], settings: settings(&w), ..Account::default() }),
        "ordinary" | "off" | "full" | "rooms" => {
            s.accounts.insert(PRIVATE.into(), private(&w));
            s.accounts.insert(STUDIO.into(), Account { off: which == "off", ..studio(&w) });
            s.people = others(&w);
            if which == "full" {
                full(s, &w);
            }
            if which == "rooms" {
                rooms(s, &w);
            }
        }
        "readers" => {
            let mut of = private(&w);
            for c in &mut of.calendars {
                c.item["accessRole"] = json!("reader");
            }
            s.accounts.insert(PRIVATE.into(), of);
        }
        other => panic!("no accounts are called {other}"),
    }
    s.change = 1;
}

fn settings(w: &Week) -> Value {
    json!({ "weekStart": "1", "timezone": w.zone, "format24HourTime": "true", "defaultEventLength": "60", "locale": "en" })
}

struct Week {
    monday: Date,
    zone: String,
}

/// Hours as a clock shows them: 9.3 is half past nine.
fn clock(h: f64) -> jiff::civil::Time {
    let minutes = (h * 100.0).round() as i64;
    jiff::civil::time((minutes / 100) as i8, (minutes % 100) as i8, 0, 0)
}

impl Week {
    fn now() -> Week {
        let now = crate::clock::now();
        let today = now.date();
        let monday = today.checked_sub(i64::from(today.weekday().to_monday_zero_offset()).days()).unwrap_or(today);
        Week { monday, zone: now.time_zone().iana_name().unwrap_or("Europe/Amsterdam").to_owned() }
    }

    fn day(&self, n: i64) -> Date {
        self.monday.checked_add(n.days()).unwrap()
    }

    fn at(&self, day: i64, h: f64) -> Value {
        let z = self.day(day).to_datetime(clock(h)).to_zoned(TimeZone::get(&self.zone).unwrap_or(TimeZone::UTC)).unwrap();
        json!({ "dateTime": z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(), "timeZone": self.zone })
    }

    fn calendar(&self, id: &str, name: &str, colour: &str, access: &str, ticked: bool, events: Vec<Value>) -> Cal {
        let primary = id == PRIVATE || id == STUDIO;
        let mut item = json!({ "kind": "calendar#calendarListEntry", "etag": "\"1\"", "id": id, "summary": name, "timeZone": self.zone, "backgroundColor": colour, "foregroundColor": "#ffffff",
            "accessRole": access, "selected": ticked, "defaultReminders": if primary || id == SHARED { json!([{ "method": "popup", "minutes": 10 }]) } else { json!([]) } });
        if primary {
            item["primary"] = json!(true);
        }
        let events = events
            .into_iter()
            .map(|mut e| {
                if e.get("organizer").is_none() {
                    e["organizer"] = json!({ "email": id, "displayName": name, "self": true });
                }
                (e["id"].as_str().unwrap().to_owned(), (e, 1))
            })
            .collect();
        Cal { item, changed: 1, events, ..Cal::default() }
    }

    /// An event on a day of this week, from and to these hours.
    fn event(&self, day: i64, from: f64, to: f64, title: &str, more: Value) -> Value {
        self.make(title, self.at(day, from), self.at(day, to), &format!("{day}"), more)
    }

    /// One of whole days.
    fn days(&self, day: i64, days: i64, title: &str, more: Value) -> Value {
        self.make(title, json!({ "date": self.day(day).to_string() }), json!({ "date": self.day(day + days).to_string() }), &format!("{day}d"), more)
    }

    fn make(&self, title: &str, start: Value, end: Value, mark: &str, more: Value) -> Value {
        // (Google's IDs are letters up to v and digits.)
        let id: String = format!("{title}{mark}").to_lowercase().replace('-', "0").chars().filter(|c| matches!(c, 'a'..='v' | '0'..='9')).collect();
        let mut e = json!({ "kind": "calendar#event", "etag": "\"1\"", "id": id, "iCalUID": format!("{id}@google.com"), "status": "confirmed", "summary": title, "start": start, "end": end,
            "htmlLink": format!("https://www.google.com/calendar/event?eid={id}"), "reminders": { "useDefault": true }, "eventType": "default" });
        for (k, v) in more.as_object().into_iter().flatten() {
            e[k] = v.clone();
        }
        e
    }
}

fn guest(name: &str, address: &str, reply: &str) -> Value {
    json!({ "email": address, "displayName": name, "responseStatus": reply })
}

/// Sam, who the accounts belong to.
fn me(address: &str, reply: &str) -> Value {
    json!({ "email": address, "displayName": "Sam", "responseStatus": reply, "self": true })
}

fn with(mut a: Value, b: Value) -> Value {
    for (k, v) in b.as_object().into_iter().flatten() {
        a[k] = v.clone();
    }
    a
}

fn private(w: &Week) -> Account {
    let at = |place: &str| json!({ "location": place });
    let every = |rule: &str| json!({ "recurrence": [format!("RRULE:{rule}")] });
    let main = vec![
        w.event(1, 12.3, 13.3, "Lunch with Eva", at("Café Noord")),
        w.event(2, 14.3, 15.3, "Dentist", at("Kade 12")),
        w.event(3, 20.0, 21.0, "Call Dad", json!({ "visibility": "private" })),
        // (Also in the studio's calendar.)
        w.event(4, 12.3, 13.3, "Team lunch", json!({ "location": "Canteen", "iCalUID": "teamlunch@google.com", "organizer": { "email": "mona@harbour.example", "displayName": "Mona Visser" }, "attendees": [me(PRIVATE, "accepted")] })),
        w.event(-3, 20.0, 22.3, "Film with Eva", json!({})),
        w.event(10, 18.0, 18.45, "Haircut", at("Kapsalon Noord")),
        w.event(11, 19.3, 22.3, "Dinner at Eva’s", json!({})),
    ];
    let family = vec![
        w.event(2, 19.0, 20.3, "Parents’ evening", at("School")),
        w.event(5, 15.0, 17.3, "Noor’s party", at("Climbing hall")),
        w.event(6, 11.0, 13.0, "Walk in the dunes", at("Bergen")),
        with(w.days(4 - 28, 1, "Paper bin out", json!({})), every("FREQ=WEEKLY;INTERVAL=2")),
        w.event(-1, 14.0, 16.3, "Museum", json!({})),
        w.event(17, 19.0, 20.3, "School concert", at("School")),
        w.days(12, 2, "Weekend in Ghent", json!({})),
    ];
    let rowing = vec![
        with(w.event(0 - 7 * 20, 18.0, 19.3, "Rowing", at("Boathouse")), every("FREQ=WEEKLY;BYDAY=MO")),
        with(w.event(5 - 7 * 20, 9.3, 11.3, "Rowing", at("Boathouse")), every("FREQ=WEEKLY;BYDAY=SA")),
    ];
    let birthday = json!({ "eventType": "birthday", "transparency": "transparent", "visibility": "private", "recurrence": ["RRULE:FREQ=YEARLY"] });
    let born = |day: i64, title: &str, years: i16| {
        let d = w.day(day);
        let d = d.with().year(d.year() - years).build().unwrap_or(d);
        let to = d.tomorrow().unwrap();
        w.make(title, json!({ "date": d.to_string() }), json!({ "date": to.to_string() }), "b", birthday.clone())
    };
    Account {
        calendars: vec![
            w.calendar(PRIVATE, PRIVATE, "#0b8043", "owner", true, main),
            w.calendar("family@group.calendar.google.com", "Family", "#f4511e", "owner", true, family),
            w.calendar("rowing@group.calendar.google.com", "Rowing club", "#8e24aa", "reader", true, rowing),
            w.calendar("birthdays@group.v.calendar.google.com", "Birthdays", "#d81b60", "reader", true, vec![born(5, "Noor’s birthday", 8), born(-13, "Eva’s birthday", 30)]),
            w.calendar("en.dutch#holiday@group.v.calendar.google.com", "Holidays", "#616161", "reader", false, vec![w.days(-10, 1, "New Year’s Day", json!({ "transparency": "transparent" }))]),
        ],
        settings: settings(w),
        ..Account::default()
    }
}

fn studio(w: &Week) -> Account {
    let at = |place: &str| json!({ "location": place });
    let meet = |code: &str| {
        json!({ "hangoutLink": format!("https://meet.google.com/{code}"), "conferenceData": { "conferenceId": code, "conferenceSolution": { "name": "Google Meet", "key": { "type": "hangoutsMeet" } },
            "entryPoints": [{ "entryPointType": "video", "uri": format!("https://meet.google.com/{code}"), "label": format!("meet.google.com/{code}") }] } })
    };
    let mona = || json!({ "email": "mona@harbour.example", "displayName": "Mona Visser" });
    let main = vec![
        w.event(0, 10.3, 12.0, "Budget with Mona", with(at("Room 1"), json!({ "organizer": { "email": STUDIO, "displayName": "Sam", "self": true }, "attendees": [me(STUDIO, "accepted"), guest("Mona Visser", "mona@harbour.example", "accepted")] }))),
        w.event(0, 14.0, 15.0, "Brand book", meet("brd-book-abc")),
        w.event(1, 11.0, 12.0, "Interview", at("Room 2")),
        w.event(1, 15.0, 17.0, "Write the website copy", json!({})),
        w.event(2, 10.3, 12.0, "Call with the ferry company", json!({ "description": "Join: https://harbour.zoom.us/j/9812345678?pwd=ab" })),
        w.event(3, 10.0, 11.0, "Print proofs", json!({})),
        w.days(3, 2, "Trade fair, Utrecht", json!({ "transparency": "transparent" })),
        w.event(4, 10.0, 12.0, "Focus time", json!({ "eventType": "focusTime", "transparency": "opaque", "focusTimeProperties": { "autoDeclineMode": "declineOnlyNewConflictingInvitations", "chatStatus": "doNotDisturb", "declineMessage": "I’m in focus time then." } })),
        w.event(
            4,
            14.0,
            15.0,
            "Walk with Joost",
            with(at("Harbour"), json!({ "organizer": { "email": "joost@harbour.example", "displayName": "Joost Bakker" }, "attendees": [me(STUDIO, "tentative"), guest("Joost Bakker", "joost@harbour.example", "accepted")] })),
        ),
        w.days(2, 1, "Working from home", json!({ "eventType": "workingLocation", "transparency": "transparent", "visibility": "public", "workingLocationProperties": { "type": "homeOffice", "homeOffice": {} } })),
        w.event(3, 16.0, 17.0, "Printer demo", json!({ "organizer": mona(), "attendees": [me(STUDIO, "declined"), guest("Mona Visser", "mona@harbour.example", "accepted")] })),
        w.event(-5, 10.0, 11.3, "Quarter plan", json!({})),
        w.event(8, 14.0, 15.3, "Supplier visit", at("Haarlem")),
        w.event(15, 11.0, 13.0, "Photo shoot", at("Studio")),
        w.event(18, 13.0, 14.0, "Hand over the site", json!({})),
    ];
    let review = json!({ "email": STUDIO, "self": true });
    let shared = vec![
        with(w.event(-7 * 12, 9.3, 9.45, "Stand-up", json!({})), json!({ "recurrence": ["RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"] })),
        with(
            w.event(2 - 14 * 4, 14.0, 15.0, "Design review", at("Room 2")),
            with(
                meet("dsg-revw-abc"),
                json!({ "recurrence": ["RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=WE"], "organizer": mona(), "creator": mona(), "description": "Bring the two cover versions and <a href=\"https://harbour.example/board\">the board</a>.",
                    "attendees": [with(guest("Mona Visser", "mona@harbour.example", "accepted"), json!({ "organizer": true })), with(guest("Sam", STUDIO, "accepted"), review), guest("Eva de Wit", "eva@harbour.example", "accepted"),
                        with(guest("Joost Bakker", "joost@harbour.example", "tentative"), json!({ "comment": "in at 14:30" })), guest("Karim Aziz", "karim@harbour.example", "needsAction")] }),
            ),
        ),
        w.event(
            3,
            15.0,
            16.0,
            "Plan the spring fair",
            json!({ "organizer": { "email": "joost@harbour.example", "displayName": "Joost Bakker" }, "attendees": [with(guest("Joost Bakker", "joost@harbour.example", "accepted"), json!({ "organizer": true })), with(guest("Sam", STUDIO, "needsAction"), json!({ "self": true })),
                guest("Mona Visser", "mona@harbour.example", "accepted")] }),
        ),
        w.days(0, 2, "Joost away", json!({ "transparency": "transparent" })),
        w.event(4, 12.3, 13.3, "Team lunch", json!({ "location": "Canteen", "iCalUID": "teamlunch@google.com" })),
        w.event(4, 17.0, 18.0, "Drinks", with(at("Office"), json!({ "attendees": [guest("Mona Visser", "mona@harbour.example", "accepted"), guest("Joost Bakker", "joost@harbour.example", "needsAction")] }))),
        w.event(-6, 13.0, 14.0, "New year lunch", at("Canteen")),
        w.days(9, 3, "Studio move", json!({})),
    ];
    let rooms = vec![w.event(2, 14.0, 15.0, "Room 2: Design review", json!({})), w.event(0, 10.3, 12.0, "Room 1: Budget", json!({}))];
    Account {
        calendars: vec![
            w.calendar(STUDIO, STUDIO, "#3f51b5", "owner", true, main),
            w.calendar(SHARED, "Studio", "#009688", "writer", true, shared),
            w.calendar("rooms@group.calendar.google.com", "Meeting rooms", "#616161", "reader", false, rooms),
        ],
        settings: settings(w),
        hours: hours(9, 18),
        ..Account::default()
    }
}

/// Hours as Google writes them, the same on every day from Monday to
/// Friday.
fn hours(from: i64, to: i64) -> Value {
    let days = ["monday", "tuesday", "wednesday", "thursday", "friday"];
    json!({ "workingHoursEnabled": true, "availableTimes": days.map(|d| json!({ "dayOfWeek": d, "periodStart": from * 60, "periodEnd": to * 60 })) })
}

/// The people around Sam. What they have together with Sam is in Sam's own
/// calendars.
fn others(w: &Week) -> Vec<Other> {
    let private = || json!({ "visibility": "private" });
    let busy = |all: &[(i64, f64, f64)]| all.iter().map(|(d, a, b)| w.event(*d, *a, *b, &format!("Busy{a}"), private())).collect::<Vec<_>>();
    let other = |account: &str, address: &str, name: &str, shares: &str, hours: Value, events: Vec<Value>| Other {
        account: account.into(),
        address: address.into(),
        shares: shares.into(),
        hours,
        calendar: w.calendar(address, name, "#616161", "reader", false, events),
    };
    let mut mona = vec![
        with(w.event(-7 * 12, 9.3, 9.45, "Stand-up", json!({})), json!({ "recurrence": ["RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"] })),
        w.event(2, 15.0, 17.0, "Cover shoot", json!({})),
        w.event(3, 11.0, 12.0, "Printer, on site", json!({})),
        w.event(4, 9.45, 10.3, "Payroll", json!({})),
        w.event(7, 10.0, 11.0, "Week plan", json!({})),
        w.event(8, 9.45, 12.0, "Interviews", json!({})),
        w.event(8, 13.0, 14.0, "Lunch with the printer", json!({})),
        w.days(14, 5, "Holiday", json!({ "eventType": "outOfOffice" })),
        w.event(3, 14.0, 15.0, "Maybe a walk", json!({ "transparency": "transparent" })),
    ];
    mona.extend(busy(&[(3, 12.3, 13.3), (4, 16.3, 17.0), (7, 14.0, 15.0)]));
    let joost = busy(&[(3, 10.0, 10.45), (3, 13.0, 14.0), (4, 10.0, 12.3), (7, 13.0, 14.3), (8, 9.0, 10.3), (8, 16.0, 17.0)]);
    let karim = busy(&[(3, 9.3, 11.0), (3, 13.0, 13.3), (3, 17.0, 19.0), (4, 13.3, 15.0), (7, 9.0, 10.3), (7, 16.3, 17.3), (8, 11.0, 12.0)]);
    let eva = vec![w.event(1, 9.0, 16.0, "Teaching", json!({})), w.event(3, 9.0, 13.0, "Teaching", json!({})), w.event(4, 19.0, 22.0, "Choir", json!({}))];
    vec![
        other(STUDIO, "mona@harbour.example", "Mona Visser", "details", hours(9, 17), mona),
        other(STUDIO, "joost@harbour.example", "Joost Bakker", "busy", Value::Null, joost),
        other(STUDIO, "karim@harbour.example", "Karim Aziz", "busy", Value::Null, karim),
        other(PRIVATE, "eva@example.com", "Eva de Wit", "details", Value::Null, eva),
    ]
}

/// The rooms, what is in them, and the events of the past months that the
/// studio had them for.
fn rooms(s: &mut State, w: &Week) {
    let named = [
        (QUAY, "HAR-1-Quay Room (8) [Screen]", Kind::Ordinary),
        (LOFT, "HAR-2-Loft (14) [Screen]", Kind::Ordinary),
        (BOX, "HAR-1-Box (2)", Kind::Nobody),
        (STUDIO_1, "HAR-2-Studio 1 (6)", Kind::Ordinary),
        (CANTEEN, "HAR-0-Canteen (40)", Kind::Ordinary),
        (PIER, "HAR-3-Pier, North (10) [Screen, Phone]", Kind::Replaced),
    ];
    let has = |room: &str| match room {
        STUDIO_1 => vec![w.event(3, 13.0, 14.3, "Workshop", json!({}))],
        PIER => vec![w.event(3, 9.0, 18.0, "Open day", json!({}))],
        LOFT => vec![w.event(4, 9.0, 11.0, "Print class", json!({}))],
        _ => Vec::new(),
    };
    s.rooms = named.iter().map(|(a, n, kind)| Room { account: STUDIO.into(), address: (*a).into(), name: (*n).into(), shares: *a != CANTEEN, kind: *kind, calendar: w.calendar(a, n, "#616161", "reader", false, has(a)) }).collect();
    let name = |room: &str| named.iter().find(|n| n.0 == room).map_or("", |n| n.1);
    let booked = |rooms: &[&str]| {
        let place = rooms.iter().map(|r| name(r)).collect::<Vec<_>>().join(", ");
        let me = with(me(STUDIO, "accepted"), json!({ "organizer": true }));
        let all: Vec<Value> = std::iter::once(me).chain(rooms.iter().map(|r| with(guest(name(r), r, "accepted"), json!({ "resource": true })))).collect();
        json!({ "location": place, "attendees": all })
    };
    let of = &mut s.accounts.get_mut(STUDIO).unwrap().calendars;
    let past = [(-7, "Paper samples", vec![QUAY]), (-14, "Paper samples", vec![QUAY]), (-21, "Cover choice", vec![QUAY, LOFT]), (-28, "Press day", vec![LOFT]), (-35, "Call with the bank", vec![BOX]), (-42, "Sketches", vec![STUDIO_1]), (-49, "New year drinks", vec![CANTEEN])];
    for (day, title, rooms) in past {
        let e = with(w.event(day, 13.0, 14.0, title, booked(&rooms)), json!({ "organizer": { "email": STUDIO, "displayName": STUDIO, "self": true } }));
        of[0].events.insert(text(&e, "id").to_owned(), (e, 1));
    }
    // (The design review is in one, and the loft's own calendar is in the list.)
    if let Some((e, _)) = of[1].events.values_mut().find(|(e, _)| text(e, "summary") == "Design review") {
        e["location"] = json!(name(QUAY));
        e["attendees"].as_array_mut().unwrap().push(with(guest(name(QUAY), QUAY, "accepted"), json!({ "resource": true })));
    }
    of.push(w.calendar(LOFT, name(LOFT), "#795548", "reader", false, has(LOFT)));
}

/// Years of a busy person: twenty thousand events more in the studio's
/// main calendar, up to nine a day, from ten years ago to a year ahead.
fn full(s: &mut State, w: &Week) {
    const TITLES: [&str; 8] = ["Call", "Review", "Interview", "Site visit", "Planning", "Budget", "Workshop", "Coffee"];
    let events = &mut s.accounts.get_mut(STUDIO).unwrap().calendars[0].events;
    let mut seed = 3u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % n
    };
    let mut n = 0;
    let mut day = -3650;
    while n < 20_000 {
        for _ in 0..3 + next(7) {
            let (from, long) = (8 + next(10), 1 + next(2));
            let title = format!("{} {}", TITLES[next(8) as usize], n % 97);
            let guests: Vec<Value> = (0..next(6)).map(|g| guest(&format!("Guest {g}"), &format!("guest{g}@harbour.example"), "accepted")).collect();
            let mut e = w.event(day, f64::from(from) + f64::from(next(4)) * 0.15, f64::from(from + long), &title, json!({ "attendees": guests, "description": "What we said last time, and what comes next." }));
            let id = format!("full{n}");
            e["iCalUID"] = json!(format!("{id}@google.com"));
            e["id"] = json!(id);
            events.insert(id, (e, 1));
            n += 1;
        }
        day += 1;
        if day > 365 {
            day = -3650;
        }
    }
}

// Accounts at other servers. Their events are texts, as different programs
// write them.

impl Week {
    /// A time on the clock of this place.
    fn line(&self, name: &str, day: i64, h: f64) -> String {
        format!("{name};TZID={}:{}", self.zone, self.day(day).to_datetime(clock(h)).strftime("%Y%m%dT%H%M%S"))
    }

    fn date(&self, name: &str, day: i64) -> String {
        format!("{name};VALUE=DATE:{}", self.day(day).strftime("%Y%m%d"))
    }

    fn part(&self, uid: &str, day: i64, from: f64, to: f64, title: &str, more: &[&str]) -> String {
        part(uid, &self.line("DTSTART", day, from), &self.line("DTEND", day, to), title, more)
    }
}

fn part(uid: &str, start: &str, end: &str, title: &str, more: &[&str]) -> String {
    let more: String = more.iter().map(|l| format!("{l}\r\n")).collect();
    format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260101T000000Z\r\n{start}\r\n{end}\r\nSUMMARY:{title}\r\n{more}END:VEVENT")
}

fn ics(parts: &[String]) -> String {
    let all = parts.join("\r\n");
    // (As servers have them, with what their zone is.)
    let zone = all.split_once("TZID=").and_then(|(_, l)| zones::rules(l.split(':').next()?, 2020)).unwrap_or_default();
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Stand-in//EN\r\n{zone}{all}\r\nEND:VCALENDAR\r\n")
}

fn folder(path: &str, name: &str, colour: &str, access: &'static str, items: Vec<(&str, String)>) -> dav::Cal {
    let items = items.into_iter().map(|(f, text)| (f.to_owned(), dav::Item { etag: "\"1\"".into(), text, unlisted: false })).collect();
    dav::Cal { path: super::unescape(path), name: name.into(), colour: colour.into(), access, items, ..dav::Cal::default() }
}

pub(super) fn dav() -> Vec<(String, dav::Account)> {
    let w = Week::now();
    let alarm = "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:-PT15M\r\nEND:VALARM";
    let dinner = [
        "LOCATION:Kade 40",
        "DESCRIPTION:We cook\\, you bring something to drink.",
        "ORGANIZER;CN=Lena Smit:mailto:lena@example.net",
        "ATTENDEE;CN=Lena Smit;PARTSTAT=ACCEPTED:mailto:lena@example.net",
        "ATTENDEE;CN=Sam;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:sam@example.org",
        "ATTENDEE;CN=\"Smit, Tom\";PARTSTAT=TENTATIVE:mailto:tom@example.net",
    ];
    let club = w.part("9C1E-club", -13, 20.0, 21.3, "Book club", &["RRULE:FREQ=WEEKLY;INTERVAL=2", "CONFERENCE;VALUE=URI;FEATURE=VIDEO:https://meet.jit.si/OurBookClub"]);
    // (One that was held an hour later.)
    let later = w.part("9C1E-club", 1, 21.0, 22.0, "Book club, at Tom’s", &[&w.line("RECURRENCE-ID", 1, 20.0)]);
    let day = |n: i64| w.day(n).to_datetime(clock(6.4)).strftime("%Y%m%dT%H%M%SZ").to_string();
    let flight = part("5f0d1c", &format!("DTSTART:{}", day(9)), &format!("DTEND:{}", day(9).replace("T0640", "T0930")), "Flight to Lisbon", &["LOCATION:Schiphol", "STATUS:CONFIRMED", "X-SOMEONE-ELSES-LINE:keep me"]);
    let tasks = dav::Cal { tasks: true, ..folder("/dav/calendars/user/sam%40example.org/tasks/", "Tasks", "", "owner", vec![("one.ics", "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Buy paint\r\nEND:VTODO\r\nEND:VCALENDAR\r\n".into())]) };
    // (Whose days Fastmail tells of: Lena at work, and Tom on two evenings.)
    let taken = |all: &[(i64, f64, f64)]| {
        let at = |day: i64, t: f64| w.day(day).to_datetime(clock(t)).to_zoned(crate::clock::now().time_zone().clone()).unwrap().with_time_zone(jiff::tz::TimeZone::UTC).strftime("%Y%m%dT%H%M%SZ").to_string();
        all.iter().map(|(d, a, b)| (at(*d, *a), at(*d, *b))).collect::<Vec<_>>()
    };
    let work: Vec<(i64, f64, f64)> = (0..12).filter(|d| d % 7 < 4).flat_map(|d| [(d, 9.0, 12.3), (d, 13.3, 16.0)]).collect();
    let others = [("lena@example.net".to_owned(), taken(&work)), ("tom@example.net".to_owned(), taken(&[(1, 19.0, 23.0), (8, 19.0, 23.0), (3, 10.0, 11.0)]))].into();
    let fastmail = dav::Account {
        others,
        password: dav::PASSWORD.into(),
        principal: "/dav/principals/user/sam@example.org/".into(),
        home: "/dav/calendars/user/sam@example.org/".into(),
        addresses: vec![dav::FASTMAIL.into(), "sam@example.net".into()],
        full: true,
        cals: vec![
            folder(
                dav::PERSONAL,
                "Personal",
                "#0072ceff",
                "owner",
                vec![
                    ("physio2.ics", ics(&[w.part("physio2", 1, 8.3, 9.0, "Physio", &["LOCATION:Dijk 3", alarm])])),
                    ("3F2504E0-4F89-11D3-9A0C-0305E82C3301.ics", ics(&[w.part("3F2504E0-4F89-11D3-9A0C-0305E82C3301", 3, 18.3, 22.0, "Dinner with the neighbours", &dinner)])),
                    ("9C1E-club.ics", ics(&[club, later])),
                    ("dayoff.ics", ics(&[part("dayoff", &w.date("DTSTART", 11), &w.date("DTEND", 12), "Day off", &["TRANSP:TRANSPARENT"])])),
                    ("5f0d1c.ics", ics(&[flight])),
                ],
            ),
            folder(
                dav::CHOIR,
                "Choir",
                "#c2410c",
                "writer",
                vec![
                    ("rehearsal.ics", ics(&[w.part("rehearsal", 2 - 7 * 30, 20.45, 22.0, "Rehearsal", &["RRULE:FREQ=WEEKLY;BYDAY=WE", "LOCATION:Old church"])])),
                    ("concert.ics", ics(&[w.part("concert", 13, 15.0, 17.0, "Concert", &["LOCATION:Old church"])])),
                ],
            ),
            folder(dav::TERMS, "School terms", "", "reader", vec![("half.ics", ics(&[part("half", &w.date("DTSTART", 14), &w.date("DTEND", 19), "Half term", &[])]))]),
            tasks,
        ],
    };
    let cloud = dav::Account {
        password: dav::PASSWORD.into(),
        principal: "/remote.php/dav/principals/users/sam/".into(),
        home: "/remote.php/dav/calendars/sam/".into(),
        addresses: Vec::new(),
        full: false,
        others: Default::default(),
        cals: vec![folder(
            dav::GARDEN,
            "Garden",
            "#4d7c0f",
            "owner",
            vec![
                ("beds.ics", ics(&[w.part("beds", 0 - 7 * 10, 7.3, 8.0, "Water the beds", &["RRULE:FREQ=WEEKLY;BYDAY=MO,TH"])])),
                ("compost.ics", ics(&[w.part("compost", 5, 12.0, 13.0, "Compost delivery", &["LOCATION:Gate"])])),
                ("open garden 1.ics", ics(&[part("open-1", &w.date("DTSTART", 6), &w.date("DTEND", 7), "Open garden", &[])])),
            ],
        )],
    };
    vec![(dav::FASTMAIL.into(), fastmail), (dav::CLOUD.into(), cloud)]
}
