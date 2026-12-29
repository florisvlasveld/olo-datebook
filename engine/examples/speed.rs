//! How fast the engine is with as many events as an old account has.
//!
//!     speed FOLDER [EVENTS]
//!
//! FOLDER is empty. It is filled with made-up events, about as large as
//! Google's, and read back.

use std::time::Instant;

use datebook_core::{
    Book, CalId,
    account::Account,
    clock::now,
    days::{Pick, between, midnight, unanswered},
    files, find,
    store::{Page, Store},
    whole,
};
use jiff::ToSpan as _;
use serde_json::{Value, json};

const ME: &str = "sam@example.com";
const WORK: &str = "sam@harbour.example";
const CALENDARS: usize = 20;

fn event(n: usize, first: &jiff::Zoned) -> Value {
    let at = |minutes: i64| {
        let t = first.checked_add((((n * 7919) % 3650) as i64).days()).unwrap().checked_add(((n % 9) as i64 * 60 + minutes).minutes()).unwrap();
        json!({ "dateTime": t.timestamp().to_string(), "timeZone": "Europe/Amsterdam" })
    };
    let guests: Vec<Value> = (0..n % 8).map(|g| json!({ "email": format!("person{g}@harbour.example"), "displayName": format!("Person {g}"), "responseStatus": "accepted" })).collect();
    let mut e = json!({
        "kind": "calendar#event", "etag": "\"3500000000000000\"", "id": format!("made{n}"), "iCalUID": format!("made{n}@google.com"), "status": "confirmed", "summary": format!("Meeting {n}"),
        "htmlLink": format!("https://calendar.google.com/calendar/event?eid={n:080}"), "created": "2024-01-01T09:00:00.000Z", "updated": "2024-01-01T09:00:00.000Z", "start": at(0), "end": at(60),
        "creator": { "email": ME, "self": true }, "organizer": { "email": ME, "self": true }, "attendees": guests, "reminders": { "useDefault": true }, "eventType": "default",
        "description": "What we talk about, and what was said about it before. ".repeat(n % 12), "location": "Room 2",
    });
    match n % 40 {
        // (Most series end some day.)
        0 if n % 320 == 0 => e["recurrence"] = json!(["RRULE:FREQ=WEEKLY"]),
        0 => {
            let last = first.checked_add((((n * 7919) % 3650) as i64 + 200).days()).unwrap();
            e["recurrence"] = json!([format!("RRULE:FREQ=WEEKLY;UNTIL={}T220000Z", last.strftime("%Y%m%d"))]);
        }
        1 => e["recurrence"] = json!(["RRULE:FREQ=WEEKLY;COUNT=30"]),
        2 => e["recurrence"] = json!(["RRULE:FREQ=DAILY;UNTIL=20240301T000000Z"]),
        // (Days of the first of these that were changed by themselves.)
        3..=12 => {
            e["recurringEventId"] = json!(format!("made{}", n - n % 40));
            e["originalStartTime"] = e["start"].clone();
        }
        _ => {}
    }
    e
}

fn memory(what: &str) {
    let all = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let of = |k: &str| all.lines().find_map(|l| l.strip_prefix(k)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) / 1024;
    println!("  memory {what}: {} MB, {} MB at most", of("VmRSS:"), of("VmHWM:"));
}

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("a folder");
    let many: usize = args.next().map_or(120_000, |n| n.parse().expect("a number"));
    let store = Store::open(folder.as_ref()).expect("the folder can be used");
    let z = now();
    let account = || [ME, WORK].map(|a| Account { address: a.into(), allowed: true, ticked: false }).to_vec();
    if store.news(0).expect("it can be read").calendars.is_empty() {
        let t = Instant::now();
        let ids: Vec<String> = (0..CALENDARS).map(|c| if c == 0 { ME.to_owned() } else { format!("made{c}@group.calendar.google.com") }).collect();
        let list: Vec<Value> = ids.iter().map(|id| json!({ "id": id, "summary": id, "primary": id == ME, "selected": true, "accessRole": "owner", "timeZone": "Europe/Amsterdam" })).collect();
        store.keep_calendars(ME, &list, Some("token"), true).expect("room on the disk");
        // (Nine years of what was, and one of what is to come.)
        let first = z.checked_sub(3300.days()).expect("a date");
        for (c, id) in ids.iter().enumerate() {
            let events: Vec<Value> = (0..many / CALENDARS).map(|n| event(c * (many / CALENDARS) + n, &first)).collect();
            store.keep_page(&CalId::new(ME, id), &Page { events: &events, full: None, token: Some("token") }).expect("room on the disk");
        }
        let work = json!({ "id": WORK, "summary": WORK, "primary": true, "selected": true, "accessRole": "owner", "timeZone": "Europe/Amsterdam" });
        store.keep_calendars(WORK, &[work], Some("token"), true).expect("room on the disk");
        store.keep_page(&CalId::new(WORK, WORK), &Page { events: &[], full: None, token: Some("token") }).expect("room on the disk");
        println!("{many} events written in {} ms; run it again to measure", t.elapsed().as_millis());
        return;
    }
    let t = Instant::now();
    let mut book = Book::default();
    book.refresh(&store, account()).expect("it can be read");
    println!("{} events read in {} ms", many, t.elapsed().as_millis());
    memory("with all of them");
    // What a window reads first.
    let t = Instant::now();
    store.keep_near(&book, z.date().checked_sub(45.days()).expect("a date")).expect("room on the disk");
    println!("  what is near kept together in {} ms", t.elapsed().as_millis());
    let t = Instant::now();
    let near = Book::near(&store, account()).expect("it can be read").expect("it was kept");
    let n: usize = near.calendars().filter_map(|c| near.events(&c.id)).map(|e| e.all.len()).sum();
    println!("  of these the {n} from six weeks ago on: {} ms", t.elapsed().as_millis());
    drop(near);
    let day = |by: i64| midnight(z.date().checked_add(by.days()).unwrap_or(z.date()), z.time_zone());
    let all = Pick { calendar: &|_| true, declined: true };
    for (what, from, to) in [("a week", -3, 4), ("a week", -3, 4), ("six weeks", -21, 21), ("a year", -180, 185)] {
        let t = Instant::now();
        let n = between(&book, &day(from), &day(to), &all).len();
        println!("  {what}: {n} events, {} µs", t.elapsed().as_micros());
    }
    let t = Instant::now();
    let n = unanswered(&book, &z).len();
    println!("  what waits for an answer: {n}, {} µs", t.elapsed().as_micros());
    for words in ["e", "person 7", "meeting 119"] {
        let t = Instant::now();
        let n = find::find(&book, words, &z, 200).to_come.len();
        println!("  a search for “{words}”: {n} to come, {} ms", t.elapsed().as_millis());
    }
    // A calendar file is opened: is any of this here already?
    let file: String = [77, 40_077, 80_000].iter().map(|n| format!("BEGIN:VEVENT\nUID:made{n}@google.com\nDTSTART:20270119T090000Z\nEND:VEVENT\n")).collect();
    let events = files::read(&[format!("BEGIN:VCALENDAR\nVERSION:2.0\n{file}END:VCALENDAR")], z.time_zone()).expect("a file with events");
    let t = Instant::now();
    let n = files::known(&store, &account(), &events, &z).expect("it can be read").iter().flatten().count();
    println!("  {n} of the {} events in a file found: {} ms", events.len(), t.elapsed().as_millis());
    // One of the calendars shows as busy in the other account.
    for hours in [true, false] {
        let t = Instant::now();
        let n = whole::count(&book, &CalId::new(ME, ME), &CalId::new(WORK, WORK), hours, &z);
        println!("  {n} events would show as busy{}: {} ms", if hours { " in the working hours" } else { "" }, t.elapsed().as_millis());
    }
    // One change, while a window holds the same copy.
    let window = book.clone();
    let mut e = event(5, &z);
    e["summary"] = json!("Another title");
    store.keep_page(&CalId::new(ME, ME), &Page { events: &[e], full: None, token: None }).expect("room on the disk");
    let t = Instant::now();
    book.refresh(&store, account()).expect("it can be read");
    println!("  one change: {} µs", t.elapsed().as_micros());
    drop(window);
}
