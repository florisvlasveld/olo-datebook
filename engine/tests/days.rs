//! What stands on which day: series, time zones, summer time, the same
//! event twice, search and reminders.

use std::collections::HashMap;

use datebook_core::{
    Book, CalId,
    account::Account,
    days::{Happening, Pick, between, moved, neighbour, parse_key, unanswered},
    find::find,
    remind,
    store::{CalendarRow, EventRow, News, Standing, Told, Words},
};
use jiff::Zoned;
use serde_json::{Value, json};

const ME: &str = "sam@example.com";
const WORK: &str = "sam@harbour.example";

fn event(id: &str, start: &str, end: &str, more: Value) -> Value {
    let at = |t: &str| if t.contains('T') { json!({ "dateTime": t }) } else { json!({ "date": t }) };
    let mut e = json!({ "id": id, "iCalUID": format!("{id}@google.com"), "summary": id, "start": at(start), "end": at(end), "reminders": { "useDefault": true } });
    for (k, v) in more.as_object().unwrap() {
        e[k] = v.clone();
    }
    e
}

fn rows(events: &[(&str, Value)]) -> Vec<Told> {
    let zone = jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap();
    events.iter().map(|(a, v)| EventRow { calendar: CalId::new(a, a), id: v["id"].as_str().unwrap().into(), json: Words::Read(v.clone()), standing: Standing::Known }.told(Some(&zone))).collect()
}

fn accounts() -> Vec<Account> {
    [ME, WORK].iter().map(|a| Account { address: (*a).into(), allowed: true, ticked: false }).collect()
}

/// A book with a main calendar in each of two accounts, both on the clock
/// of Amsterdam, and these events.
fn book(events: &[(&str, Value)]) -> Book {
    let calendars = [ME, WORK]
        .iter()
        .map(|a| CalendarRow {
            id: CalId::new(a, a),
            json: json!({ "id": a, "summary": a, "primary": true, "selected": true, "accessRole": "owner", "timeZone": "Europe/Amsterdam", "backgroundColor": if *a == ME { "#0b8043" } else { "#3f51b5" },
                "defaultReminders": [{ "method": "popup", "minutes": 10 }, { "method": "email", "minutes": 30 }] }),
            own: json!({}),
            standing: Standing::Known,
            closed: None,
            read: true,
        })
        .collect();
    let mut b = Book::default();
    b.take(News { change: 1, calendars, events: rows(events), ..News::default() }, accounts());
    b
}

fn at(t: &str) -> Zoned {
    format!("{t}[Europe/Amsterdam]").parse().unwrap()
}

fn all(b: &Book, from: &str, to: &str) -> Vec<Happening> {
    between(b, &at(from), &at(to), &Pick { calendar: &|_| true, declined: false })
}

fn starts(b: &Book, from: &str, to: &str) -> Vec<String> {
    all(b, from, to).iter().map(|h| h.start.strftime("%m-%d %H:%M").to_string()).collect()
}

/// Amsterdam goes to summer time on 28 March 2027 and New York on the
/// 14th. A meeting stays at its hour on the clock of its own zone.
#[test]
fn series_across_summer_time() {
    let weekly = |zone: &str, start: &str, end: &str| {
        event("m", start, end, json!({ "start": { "dateTime": start, "timeZone": zone }, "end": { "dateTime": end, "timeZone": zone }, "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=5"] }))
    };
    let b = book(&[(ME, weekly("Europe/Amsterdam", "2027-03-08T09:00:00+01:00", "2027-03-08T10:00:00+01:00"))]);
    assert_eq!(starts(&b, "2027-03-01T00:00", "2027-05-01T00:00"), ["03-08 09:00", "03-15 09:00", "03-22 09:00", "03-29 09:00", "04-05 09:00"]);
    let b = book(&[(ME, weekly("America/New_York", "2027-03-08T09:00:00-05:00", "2027-03-08T10:00:00-05:00"))]);
    assert_eq!(starts(&b, "2027-03-01T00:00", "2027-05-01T00:00"), ["03-08 15:00", "03-15 14:00", "03-22 14:00", "03-29 15:00", "04-05 15:00"]);
}

/// Seen in a real account on 2026-12-25, where Datebook showed days that
/// Google doesn't.
#[test]
fn a_rule_means_what_google_makes_of_it() {
    let every = |rule: &str| json!({ "recurrence": [format!("RRULE:{rule}")] });
    let b = book(&[
        (ME, event("birthday", "2020-03-14", "2020-03-15", every("FREQ=YEARLY;BYMONTHDAY=14"))),
        (ME, event("pills", "2025-01-01T08:00:00+01:00", "2025-01-01T08:15:00+01:00", every("FREQ=DAILY"))),
        (ME, event("walk", "2025-01-01T12:00:00+01:00", "2025-01-01T12:15:00+01:00", every("FREQ=DAILY;UNTIL=20280101T000000Z"))),
        (ME, event("rowing", "2015-01-05T18:00:00+01:00", "2015-01-05T19:00:00+01:00", every("FREQ=WEEKLY"))),
    ]);
    // Once a year, and not in every month.
    let of = |title: &str, from: &str, to: &str| all(&b, from, to).into_iter().filter(|h| h.event.title == title).map(|h| h.start.date().to_string()).collect::<Vec<_>>();
    assert_eq!(of("birthday", "2027-01-01T00:00:00+01:00", "2028-01-01T00:00:00+01:00"), ["2027-03-14"]);
    // The 730th day is the last, whether the series has an end or not.
    for title in ["pills", "walk"] {
        assert_eq!(of(title, "2026-12-29T00:00:00+01:00", "2027-02-01T00:00:00+01:00"), ["2026-12-29", "2026-12-30", "2026-12-31"], "{title}");
    }
    assert_eq!(of("rowing", "2027-01-01T00:00:00+01:00", "2027-01-12T00:00:00+01:00"), ["2027-01-04", "2027-01-11"]);
}

#[test]
fn days_of_a_series_that_were_changed() {
    let series = event("s", "2027-01-11T09:00:00+01:00", "2027-01-11T09:30:00+01:00", json!({ "recurrence": ["EXDATE;TZID=Europe/Amsterdam:20270113T090000", "RRULE:FREQ=DAILY;UNTIL=20270117T225959Z"] }));
    let day = |id: &str, original: &str, more: Value| {
        let mut e = event(id, original, original, json!({ "recurringEventId": "s", "iCalUID": "s@google.com", "originalStartTime": { "dateTime": original } }));
        for (k, v) in more.as_object().unwrap() {
            e[k] = v.clone();
        }
        e
    };
    let moved = day("s_1", "2027-01-12T09:00:00+01:00", json!({ "summary": "Later", "start": { "dateTime": "2027-01-12T15:00:00+01:00" }, "end": { "dateTime": "2027-01-12T16:00:00+01:00" } }));
    let gone = json!({ "id": "s_2", "status": "cancelled", "recurringEventId": "s", "originalStartTime": { "dateTime": "2027-01-14T09:00:00+01:00" } });
    let b = book(&[(ME, series.clone()), (ME, moved.clone()), (ME, gone)]);
    assert_eq!(starts(&b, "2027-01-11T00:00", "2027-01-25T00:00"), ["01-11 09:00", "01-12 15:00", "01-15 09:00", "01-16 09:00", "01-17 09:00"]);
    assert_eq!(all(&b, "2027-01-12T00:00", "2027-01-13T00:00")[0].event.title, "Later");
    // Someone invited to one day only has that day.
    let b = book(&[(ME, moved)]);
    assert_eq!(starts(&b, "2027-01-11T00:00", "2027-01-25T00:00"), ["01-12 15:00"]);
    // A rule nobody here can work out shows the first day, and no guesses.
    let odd = event("o", "2027-01-11T09:00:00+01:00", "2027-01-11T09:30:00+01:00", json!({ "recurrence": ["RRULE:FREQ=YEARLY;BYWEEKNO=2"] }));
    assert_eq!(starts(&book(&[(ME, odd)]), "2027-01-01T00:00", "2029-01-01T00:00"), ["01-11 09:00"]);
}

#[test]
fn the_same_event_in_two_accounts_is_one() {
    let same = |more: Value| {
        let mut e = event("lunch", "2027-01-15T12:30:00+01:00", "2027-01-15T13:30:00+01:00", json!({ "iCalUID": "one@google.com" }));
        for (k, v) in more.as_object().unwrap() {
            e[k] = v.clone();
        }
        e
    };
    let me = |address: &str, reply: &str| json!({ "attendees": [{ "email": address, "self": true, "responseStatus": reply }] });
    let b = book(&[(ME, same(json!({}))), (WORK, same(me(WORK, "accepted")))]);
    let found = all(&b, "2027-01-15T00:00", "2027-01-16T00:00");
    assert_eq!(found.len(), 1);
    assert_eq!(&*found[0].event.calendar.account, WORK, "the account that was invited stands for both");
    assert_eq!((found[0].also.len(), found[0].colours.len()), (1, 2));
    // No in one account doesn't hide it in the other.
    let b = book(&[(ME, same(json!({}))), (WORK, same(me(WORK, "declined")))]);
    let found = all(&b, "2027-01-15T00:00", "2027-01-16T00:00");
    assert_eq!((found.len(), &*found[0].event.calendar.account), (1, ME));
    // Twice in one calendar is two events.
    let twice = |id: &str| same(json!({ "id": id }));
    assert_eq!(all(&book(&[(ME, twice("a")), (ME, twice("b"))]), "2027-01-15T00:00", "2027-01-16T00:00").len(), 2);
}

#[test]
fn whole_days_and_nights() {
    let b = book(&[
        (ME, event("fair", "2027-01-14", "2027-01-16", json!({}))),
        (ME, event("night", "2027-01-14T22:00:00+01:00", "2027-01-15T02:00:00+01:00", json!({}))),
        (ME, event("trip", "2027-01-14T10:00:00+01:00", "2027-01-16T00:00:00+01:00", json!({}))),
    ]);
    let found = all(&b, "2027-01-14T00:00", "2027-01-15T00:00");
    let of = |t: &str| found.iter().find(|h| h.event.title == t).unwrap();
    assert_eq!(of("fair").last_day().to_string(), "2027-01-15");
    assert_eq!(of("night").last_day().to_string(), "2027-01-15");
    assert_eq!(of("trip").last_day().to_string(), "2027-01-15", "what ends at midnight ends the day before");
    assert!(of("night").in_hours() && !of("trip").in_hours() && !of("fair").in_hours());
    assert_eq!(all(&b, "2027-01-16T00:00", "2027-01-17T00:00").len(), 0);
    let (calendar, id, start) = parse_key(&of("night").key()).unwrap();
    assert_eq!((calendar, id.as_str(), start), (CalId::new(ME, ME), "night", at("2027-01-14T22:00").timestamp().as_second()));
}

#[test]
fn search_looks_everywhere_and_shows_each_once() {
    let b = book(&[
        (ME, event("Café Noord", "2026-03-02T12:00:00+01:00", "2026-03-02T13:00:00+01:00", json!({}))),
        (ME, event("Coffee", "2027-01-20T12:00:00+01:00", "2027-01-20T13:00:00+01:00", json!({ "location": "cafe noord" }))),
        (WORK, event("Stand-up", "2020-01-06T09:30:00+01:00", "2020-01-06T09:45:00+01:00", json!({ "recurrence": ["RRULE:FREQ=WEEKLY"], "description": "<b>Notes</b> at the café" }))),
        (WORK, event("Review", "2027-01-21T12:00:00+01:00", "2027-01-21T13:00:00+01:00", json!({ "attendees": [{ "email": "eva@harbour.example", "displayName": "Eva de Wit" }] }))),
    ]);
    let look = |w: &str| {
        let hits = find(&b, w, &at("2027-01-13T12:00"), 50);
        let t = |v: Vec<Happening>| v.into_iter().map(|h| format!("{} {}", h.event.title, h.start.date())).collect::<Vec<_>>();
        (t(hits.to_come), t(hits.were))
    };
    assert_eq!(look("CAFE noord"), (vec!["Coffee 2027-01-20".into()], vec!["Café Noord 2026-03-02".into()]));
    assert_eq!(look("notes").0, ["Stand-up 2027-01-18"], "a series is found once, at its next day");
    assert_eq!(look("wit").0, ["Review 2027-01-21"]);
    assert_eq!(look("nothing"), (vec![], vec![]));
    assert!(look("<b>").0.is_empty());
    // It knows all that have the words, also past the most it lists.
    let hits = find(&b, "cafe", &at("2027-01-13T12:00"), 1);
    let mut ids: Vec<&str> = hits.ids.iter().map(|i| &**i).collect();
    ids.sort_unstable();
    assert_eq!((hits.to_come.len(), hits.were.len(), ids), (1, 1, vec!["Café Noord", "Coffee", "Stand-up"]));
}

#[test]
fn a_hyphen_is_a_space_to_a_search() {
    let on = |title: &'static str, more: Value| (ME, event(title, "2027-01-20T12:00:00+01:00", "2027-01-20T13:00:00+01:00", more));
    let b = book(&[
        on("Kick off", json!({})),
        on("The kick\u{2011}off", json!({})),
        on("Budget – round 2", json!({})),
        on("Off to kick a ball", json!({})),
        on("Lunch", json!({ "description": "After the <b>kick</b>-off" })),
        on("“Harbour” dinner", json!({ "location": "Sint\u{a0}Jan" })),
    ]);
    let look = |w: &str| {
        let mut t: Vec<String> = find(&b, w, &at("2027-01-13T12:00"), 50).to_come.into_iter().map(|h| h.event.title.clone()).collect();
        t.sort_unstable();
        t
    };
    // Its parts stand beside each other, whatever is between them.
    for w in ["kick-off", "KICK–OFF", "kick\u{2011}off"] {
        assert_eq!(look(w), ["Kick off", "Lunch", "The kick\u{2011}off"], "{w}");
    }
    assert_eq!(look("kick off"), ["Kick off", "Lunch", "Off to kick a ball", "The kick\u{2011}off"], "two words are two");
    assert_eq!(look("budget - round"), ["Budget – round 2"]);
    assert_eq!(look("\"harbour\" sint-jan"), ["“Harbour” dinner"]);
    assert!(look("-").is_empty());
}

#[test]
fn reminders_ring_once_and_at_their_time() {
    let mut events = vec![
        (ME, event("a", "2027-01-13T14:00:00+01:00", "2027-01-13T15:00:00+01:00", json!({ "iCalUID": "both" }))),
        (WORK, event("a", "2027-01-13T14:00:00+01:00", "2027-01-13T15:00:00+01:00", json!({ "iCalUID": "both" }))),
        (ME, event("b", "2027-01-13T16:00:00+01:00", "2027-01-13T17:00:00+01:00", json!({ "reminders": { "useDefault": false, "overrides": [{ "method": "popup", "minutes": 60 }, { "method": "email", "minutes": 120 }] } }))),
        (ME, event("no", "2027-01-13T14:00:00+01:00", "2027-01-13T15:00:00+01:00", json!({ "attendees": [{ "email": ME, "self": true, "responseStatus": "declined" }] }))),
        (ME, event("day", "2027-01-14", "2027-01-15", json!({}))),
    ];
    let b = book(&events);
    let mut rang: HashMap<String, Option<i64>> = HashMap::new();
    let secs = |t: &str| at(t).timestamp().as_second();
    let since = secs("2027-01-01T00:00");
    let go = |b: &Book, rang: &HashMap<_, _>, t: &str| {
        let d = remind::due(b, rang, since, &at(t));
        (d.ring.iter().map(|r| r.of.event.title.clone()).collect::<Vec<_>>(), d.next, d.ring.first().map(|r| r.key.clone()))
    };
    assert_eq!(go(&b, &rang, "2027-01-13T13:00"), (vec![], Some(secs("2027-01-13T13:50")), None));
    let (rings, next, key) = go(&b, &rang, "2027-01-13T13:50");
    assert_eq!((rings, next), (vec!["a".to_owned()], Some(secs("2027-01-13T15:00"))), "in two accounts and rings once");
    let key = key.unwrap();
    rang.insert(key.clone(), None);
    assert!(go(&b, &rang, "2027-01-13T13:51").0.is_empty());
    // Put off for five minutes, then it rings again.
    rang.insert(key.clone(), Some(secs("2027-01-13T13:56")));
    assert_eq!(go(&b, &rang, "2027-01-13T13:51").1, Some(secs("2027-01-13T13:56")));
    assert_eq!(go(&b, &rang, "2027-01-13T13:56").0, ["a"]);
    rang.insert(key, None);
    // The computer slept through b's reminder and wakes during it: it
    // rings. After it is over it doesn't.
    assert_eq!(go(&b, &rang, "2027-01-13T16:30").0, ["b"]);
    assert!(go(&b, &rang, "2027-01-13T17:30").0.is_empty());
    // Moved to another hour: that is a new reminder.
    for e in &mut events[..2] {
        e.1["start"] = json!({ "dateTime": "2027-01-13T15:30:00+01:00" });
        e.1["end"] = json!({ "dateTime": "2027-01-13T15:45:00+01:00" });
    }
    assert_eq!(go(&book(&events), &rang, "2027-01-13T15:21").0, ["a", "b"]);
    // Nothing rings that should have before Datebook was there.
    assert!(remind::due(&b, &HashMap::new(), secs("2027-01-13T13:55"), &at("2027-01-13T13:56")).ring.is_empty());
}

/// A series is asked about once, at its next day; a day that was answered
/// apart is passed over. What is over, answered or the person's own isn't
/// asked about.
#[test]
fn what_waits_for_an_answer_is_there_once() {
    let asked = |who: &str, reply: &str| json!({ "organizer": { "email": who, "self": who == ME }, "attendees": [{ "email": ME, "self": true, "responseStatus": reply }] });
    let with = |mut a: Value, b: Value| {
        for (k, v) in b.as_object().unwrap() {
            a[k] = v.clone();
        }
        a
    };
    let mona = "mona@harbour.example";
    let b = book(&[
        (ME, event("over", "2027-01-12T10:00:00+01:00", "2027-01-12T11:00:00+01:00", asked(mona, "needsAction"))),
        (ME, event("open", "2027-01-20T10:00:00+01:00", "2027-01-20T11:00:00+01:00", asked(mona, "needsAction"))),
        (ME, event("answered", "2027-01-20T12:00:00+01:00", "2027-01-20T13:00:00+01:00", asked(mona, "accepted"))),
        (ME, event("own", "2027-01-20T14:00:00+01:00", "2027-01-20T15:00:00+01:00", asked(ME, "needsAction"))),
        (ME, event("weekly", "2027-01-06T09:00:00+01:00", "2027-01-06T10:00:00+01:00", with(asked(mona, "needsAction"), json!({ "recurrence": ["RRULE:FREQ=WEEKLY"] })))),
        (ME, event("weekly_20270113T080000Z", "2027-01-13T09:00:00+01:00", "2027-01-13T10:00:00+01:00", with(asked(mona, "accepted"), json!({ "recurringEventId": "weekly", "originalStartTime": { "dateTime": "2027-01-13T09:00:00+01:00" } })))),
        (ME, event("known", "2027-01-05T16:00:00+01:00", "2027-01-05T17:00:00+01:00", with(asked(mona, "accepted"), json!({ "recurrence": ["RRULE:FREQ=WEEKLY"] })))),
        (ME, event("known_20270126T150000Z", "2027-01-27T16:00:00+01:00", "2027-01-27T17:00:00+01:00", with(asked(mona, "needsAction"), json!({ "recurringEventId": "known", "originalStartTime": { "dateTime": "2027-01-26T16:00:00+01:00" } })))),
        // (The same event in the calendar of the other account.)
        (WORK, event("open", "2027-01-20T10:00:00+01:00", "2027-01-20T11:00:00+01:00", asked(mona, "needsAction"))),
    ]);
    let all: Vec<String> = unanswered(&b, &at("2027-01-13T08:00:00+01:00")).iter().map(|h| format!("{} {} {}", h.event.id, h.start.strftime("%m-%d"), h.copies().count())).collect();
    assert_eq!(all, ["weekly 01-20 1", "open 01-20 2", "known_20270126T150000Z 01-27 1"]);
}

/// Someone moves the first day of a series to before the series begins.
#[test]
fn a_day_that_moved_out_of_its_series_is_found() {
    let b = book(&[
        (ME, event("fair", "2027-05-10", "2027-05-11", json!({ "recurrence": ["RRULE:FREQ=YEARLY;INTERVAL=1"] }))),
        (ME, event("fair_1", "2027-04-02", "2027-04-03", json!({ "recurringEventId": "fair", "originalStartTime": { "date": "2027-05-10" } }))),
        (ME, event("walk", "2027-01-04T10:00:00+01:00", "2027-01-04T11:00:00+01:00", json!({ "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=3"] }))),
        (ME, event("walk_3", "2027-04-01T10:00:00+02:00", "2027-04-01T11:00:00+02:00", json!({ "recurringEventId": "walk", "originalStartTime": { "dateTime": "2027-01-18T10:00:00+01:00" } }))),
    ]);
    assert_eq!(starts(&b, "2027-04-01T00:00", "2027-04-05T00:00"), ["04-01 10:00", "04-02 00:00"]);
    assert_eq!(starts(&b, "2027-01-01T00:00", "2027-02-01T00:00"), ["01-04 10:00", "01-11 10:00"]);
    assert_eq!(starts(&b, "2027-05-01T00:00", "2027-06-01T00:00"), [""; 0]);
}

/// What an event was before is forgotten, wherever it stood.
#[test]
fn an_event_that_changes_stands_in_one_place() {
    let long = |from: &str, to: &str| (ME, event("trip", from, to, json!({})));
    let mut b = book(&[long("2027-01-04", "2027-01-30")]);
    assert_eq!(starts(&b, "2027-01-18T00:00", "2027-01-19T00:00"), ["01-04 00:00"]);
    for (from, to, there) in [("2027-01-18", "2027-01-19", true), ("2027-01-20", "2027-01-21", false), ("2027-01-10", "2027-01-19", true), ("2027-01-10", "2027-01-18", false)] {
        b.take(News { change: 2, events: rows(&[long(from, to)]), ..News::default() }, accounts());
        assert_eq!(starts(&b, "2027-01-18T00:00", "2027-01-19T00:00").len(), usize::from(there), "{from} to {to}");
        assert_eq!(starts(&b, "2026-12-01T00:00", "2027-03-01T00:00").len(), 1, "{from} to {to}");
    }
    b.take(News { change: 3, events: rows(&[(ME, event("trip", "2027-01-18", "2027-01-19", json!({ "recurrence": ["RRULE:FREQ=DAILY;COUNT=2"] })))]), ..News::default() }, accounts());
    assert_eq!(starts(&b, "2026-12-01T00:00", "2027-03-01T00:00"), ["01-18 00:00", "01-19 00:00"]);
}

/// Someone moves the event that is open here. It is found again: itself, its
/// day of a series, or what is on that date when the whole series moved.
#[test]
fn an_event_that_someone_moved_is_found_again() {
    let weekly = |h: u32, more: Value| (ME, event("s", &format!("2027-01-04T{h:02}:00:00+01:00"), &format!("2027-01-04T{:02}:00:00+01:00", h + 1), {
        let mut v = json!({ "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=5"] });
        more.as_object().unwrap().iter().for_each(|(k, x)| v[k] = x.clone());
        v
    }));
    let day = |start: &str, end: &str, more: Value| {
        let mut e = event("s_11", start, end, json!({ "recurringEventId": "s", "originalStartTime": { "dateTime": "2027-01-11T09:00:00+01:00" } }));
        more.as_object().unwrap().iter().for_each(|(k, x)| e[k] = x.clone());
        (ME, e)
    };
    let one = |start: &str, end: &str| (ME, event("one", start, end, json!({})));
    let (morning, eleventh) = (one("2027-01-12T10:00:00+01:00", "2027-01-12T11:00:00+01:00"), "2027-01-11T00:00:00+01:00");
    let was = book(&[morning, weekly(9, json!({}))]);
    let open = |b: &Book, day: &str, title: &str| all(b, &format!("{day}T00:00"), &format!("{day}T23:00")).into_iter().find(|h| h.event.title == title).unwrap();
    let to = |b: &Book, h: &Happening| moved(b, &h.event, &h.start).map(|h| h.start.strftime("%m-%d %H:%M").to_string());
    let some = |s: &str| Some(s.to_owned());

    let (single, second) = (open(&was, "2027-01-12", "one"), open(&was, "2027-01-11", "s"));
    assert_eq!((to(&was, &single), to(&was, &second)), (some("01-12 10:00"), some("01-11 09:00")));
    // Itself, weeks away.
    let b = book(&[one("2027-03-02T15:00:00+01:00", "2027-03-02T16:00:00+01:00"), weekly(9, json!({}))]);
    assert_eq!(to(&b, &single), some("03-02 15:00"));
    // That day alone, to the day of the next.
    let b = book(&[weekly(9, json!({})), day("2027-01-18T12:00:00+01:00", "2027-01-18T13:00:00+01:00", json!({}))]);
    assert_eq!((to(&b, &second), to(&b, &single)), (some("01-18 12:00"), None));
    let changed = open(&b, "2027-01-18", "s_11");
    // That day was taken out.
    let b = book(&[weekly(9, json!({})), day(eleventh, eleventh, json!({ "status": "cancelled" }))]);
    assert_eq!(to(&b, &second), None);
    // The whole series, and with it a day that was somewhere else.
    let b = book(&[weekly(14, json!({}))]);
    assert_eq!((to(&b, &second), to(&b, &changed)), (some("01-11 14:00"), some("01-11 14:00")));
    // It isn't there on that date any more.
    let b = book(&[weekly(9, json!({ "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=1"] }))]);
    assert_eq!(to(&b, &second), None);
}

/// From one time of a repeating event to the next and back, past a day that
/// was cancelled or declined, and to one that was moved.
#[test]
fn from_one_day_of_a_series_to_the_next() {
    let day = |id: &str, was: &str, more: Value| {
        let mut e = event(id, "2027-01-20T09:00:00+01:00", "2027-01-20T10:00:00+01:00", json!({ "recurringEventId": "weekly", "originalStartTime": { "dateTime": was } }));
        for (k, v) in more.as_object().unwrap() {
            e[k] = v.clone();
        }
        e
    };
    let no = json!({ "attendees": [{ "email": ME, "self": true, "responseStatus": "declined" }] });
    let b = book(&[
        (ME, event("weekly", "2027-01-06T09:00:00+01:00", "2027-01-06T10:00:00+01:00", json!({ "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=6"] }))),
        (ME, day("weekly_2", "2027-01-13T09:00:00+01:00", json!({ "status": "cancelled" }))),
        // (Moved past the one after it.)
        (ME, day("weekly_3", "2027-01-20T09:00:00+01:00", json!({ "start": { "dateTime": "2027-01-28T15:00:00+01:00" }, "end": { "dateTime": "2027-01-28T16:00:00+01:00" } }))),
        (ME, day("weekly_5", "2027-02-03T09:00:00+01:00", json!({ "start": { "dateTime": "2027-02-03T09:00:00+01:00" }, "end": { "dateTime": "2027-02-03T10:00:00+01:00" }, "attendees": no["attendees"] }))),
        (ME, event("once", "2027-01-06T09:00:00+01:00", "2027-01-06T10:00:00+01:00", json!({}))),
        (ME, event("leap", "2024-02-29", "2024-03-01", json!({ "recurrence": ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29"] }))),
        // (Asked for two days of someone's series, not for all of it.)
        (WORK, event("theirs_1", "2027-01-05T09:00:00+01:00", "2027-01-05T10:00:00+01:00", json!({ "recurringEventId": "theirs", "originalStartTime": { "dateTime": "2027-01-05T09:00:00+01:00" } }))),
        (WORK, event("theirs_9", "2027-06-05T09:00:00+02:00", "2027-06-05T10:00:00+02:00", json!({ "recurringEventId": "theirs", "originalStartTime": { "dateTime": "2027-06-05T09:00:00+02:00" } }))),
    ]);
    let on = |from: &str, id: &str| {
        let day = at(&format!("{from}T00:00"));
        let to = day.checked_add(jiff::ToSpan::days(1)).unwrap();
        between(&b, &day, &to, &Pick { calendar: &|_| true, declined: true }).into_iter().find(|h| h.event.id.starts_with(id)).unwrap()
    };
    let walk = |from: &str, id: &str, after: bool, declined: bool| {
        let mut out = Vec::new();
        let mut h = on(from, id);
        while let Some(next) = neighbour(&b, &h, after, declined) {
            out.push(next.start.strftime("%y-%m-%d %H").to_string());
            h = next;
            if out.len() == 9 {
                break;
            }
        }
        out
    };
    assert_eq!(walk("2027-01-06", "weekly", true, false), ["27-01-27 09", "27-01-28 15", "27-02-10 09"]);
    assert_eq!(walk("2027-01-06", "weekly", true, true), ["27-01-27 09", "27-01-28 15", "27-02-03 09", "27-02-10 09"]);
    assert_eq!(walk("2027-02-10", "weekly", false, false), ["27-01-28 15", "27-01-27 09", "27-01-06 09"]);
    assert_eq!(walk("2027-01-06", "once", true, true), [""; 0]);
    assert_eq!(walk("2024-02-29", "leap", true, true)[..2], ["28-02-29 00", "32-02-29 00"]);
    assert_eq!(walk("2027-01-05", "theirs", true, true), ["27-06-05 09"]);
}
