//! What is read first: from its day on it is the same as everything, for
//! any calendar.

use datebook_core::{
    Book, CalId, Store,
    account::Account,
    change::{self, Mail, Spot, Which},
    days::{Pick, between, midnight, unanswered},
    model::Status,
    store::Page,
};
use jiff::{ToSpan as _, Zoned, civil::Date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

const ME: &str = "sam@example.com";
const TEAM: &str = "team@group.calendar.google.com";

/// Numbers that look like chance and are the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: i64) -> i64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % sides as u64) as i64
    }
}

fn day(s: &str) -> Date {
    s.parse().unwrap()
}

fn zone() -> TimeZone {
    TimeZone::get("Europe/Amsterdam").unwrap()
}

fn account() -> Vec<Account> {
    vec![Account { address: ME.into(), allowed: true, ticked: false }]
}

/// A moment as Google writes it: with an offset, in UTC, or a day alone.
fn moment(d: Date, minutes: i64, form: i64) -> Value {
    let zone = if form == 1 { "Pacific/Auckland" } else { "Europe/Amsterdam" };
    let z = d.to_zoned(TimeZone::get(zone).unwrap()).unwrap().checked_add(minutes.minutes()).unwrap();
    match form {
        0 | 1 => json!({ "dateTime": z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(), "timeZone": zone }),
        2 => json!({ "dateTime": z.timestamp().to_string(), "timeZone": zone }),
        _ => json!({ "date": z.date().to_string() }),
    }
}

/// An event somewhere in three years, and days of it that were changed or
/// cancelled by themselves when it repeats.
fn events(n: usize, dice: &mut Dice) -> Vec<Value> {
    let from = day("2025-06-01").checked_add(dice.roll(900).days()).unwrap();
    let form = dice.roll(4);
    let begins = if form == 3 { 0 } else { dice.roll(24 * 4) * 15 };
    let long = match (form, dice.roll(12)) {
        (3, 0) => 24 * 60 * (2 + dice.roll(40)),
        (3, _) => 24 * 60,
        (_, 0) => 60 * (20 + dice.roll(200)),
        _ => 30 + dice.roll(8) * 15,
    };
    let id = format!("e{n}");
    let mut e = json!({ "id": id, "iCalUID": format!("{id}@google.com"), "status": "confirmed", "summary": format!("Event {n}"), "start": moment(from, begins, form), "end": moment(from, begins + long, form) });
    if dice.roll(6) == 0 {
        e["organizer"] = json!({ "email": "kim@harbour.example" });
        e["attendees"] = json!([{ "email": "kim@harbour.example", "responseStatus": "accepted", "organizer": true }, { "email": ME, "self": true, "responseStatus": "needsAction" }]);
    }
    let step = [1, 7, 14][dice.roll(3) as usize];
    let freq = ["FREQ=DAILY", "FREQ=WEEKLY", "FREQ=WEEKLY;INTERVAL=2"][[1, 7, 14].iter().position(|s| *s == step).unwrap()];
    let last = from.checked_add((step * dice.roll(40)).days()).unwrap();
    let until = if form == 3 { last.strftime("%Y%m%d").to_string() } else { format!("{}T225959Z", last.strftime("%Y%m%d")) };
    let rule = match dice.roll(12) {
        0 => vec![format!("RRULE:{freq}")],
        1 => vec![format!("RRULE:{freq};COUNT={}", 1 + dice.roll(60))],
        2..=4 => vec![format!("RRULE:{freq};UNTIL={until}")],
        5 => vec![format!("RRULE:UNTIL={until};{freq}"), format!("EXDATE;VALUE=DATE:{}", last.strftime("%Y%m%d"))],
        _ => return vec![e],
    };
    e["recurrence"] = json!(rule);
    let mut all = Vec::new();
    for k in 0..dice.roll(5) {
        let original = from.checked_add((step * dice.roll(30)).days()).unwrap();
        let mut d = json!({ "id": format!("{id}_{k}"), "iCalUID": e["iCalUID"], "recurringEventId": id, "originalStartTime": moment(original, begins, form), "status": "confirmed" });
        if dice.roll(3) == 0 {
            // (All that Google says of a cancelled one.)
            d["status"] = json!("cancelled");
        } else {
            let to = original.checked_add((dice.roll(400) - 200).days()).unwrap();
            d["summary"] = json!(format!("Event {n}, moved"));
            d["start"] = moment(to, begins, form);
            d["end"] = moment(to, begins + long, form);
        }
        all.push(d);
    }
    all.push(e);
    all
}

struct Copy {
    folder: tempfile::TempDir,
    store: Store,
}

fn copy(seed: u64, many: usize) -> Copy {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(folder.path()).unwrap();
    fill(&store, seed, many);
    Copy { folder, store }
}

fn fill(store: &Store, seed: u64, many: usize) {
    let mut dice = Dice(seed);
    let list = [(ME, true), (TEAM, false)].map(|(id, primary)| json!({ "id": id, "summary": id, "primary": primary, "selected": true, "accessRole": "owner", "timeZone": "Europe/Amsterdam" }));
    store.keep_calendars(ME, &list, Some("token"), true).unwrap();
    for (c, id) in [ME, TEAM].iter().enumerate() {
        let all: Vec<Value> = (0..many).flat_map(|n| events(n + c * many, &mut dice)).collect();
        store.keep_page(&CalId::new(ME, id), &Page { events: &all, full: None, token: Some("token") }).unwrap();
        // Some series are deleted later. Google says nothing of their days.
        let gone: Vec<Value> = all.iter().filter(|e| e["recurrence"].is_array() && dice.roll(8) == 0).map(|e| json!({ "id": e["id"], "status": "cancelled" })).collect();
        assert!(!gone.is_empty());
        store.keep_page(&CalId::new(ME, id), &Page { events: &gone, full: None, token: Some("token") }).unwrap();
    }
}

fn whole(store: &Store) -> Book {
    let mut b = Book::default();
    b.refresh(store, account()).unwrap();
    b
}

fn shown(b: &Book, from: Date, days: i64) -> Vec<String> {
    let at = |d: Date| midnight(d, &zone());
    let of = between(b, &at(from), &at(from.checked_add(days.days()).unwrap()), &Pick { calendar: &|_| true, declined: true });
    let mut all: Vec<String> = of.iter().map(|h| format!("{} {} {} {} {}", h.start, h.end, h.key(), h.event.title, h.also.len())).collect();
    // (Two that begin and end together have no order.)
    all.sort();
    all
}

/// Kept from this day on, and read back.
fn kept(store: &Store, from: Date) -> Book {
    store.keep_near(&whole(store), from).unwrap();
    near(store)
}

fn near(store: &Store) -> Book {
    Book::near(store, account()).unwrap().expect("something was kept")
}

fn same(store: &Store, near: &Book, from: Date) -> usize {
    let all = whole(store);
    assert_eq!((near.since(), all.since()), (Some(from), None));
    let mut seen = 0;
    for n in (0..500).step_by(7) {
        let d = from.checked_add(n.days()).unwrap();
        let (a, b) = (shown(&all, d, 7), shown(near, d, 7));
        assert_eq!(a, b, "the week from {d}, read from {from}");
        seen += a.len();
    }
    // One day alone, the first: nothing before it is needed.
    assert_eq!(shown(&all, from, 1), shown(near, from, 1));
    let asks = |b: &Book| unanswered(b, &midnight(from, &zone())).iter().map(|h| h.key()).collect::<Vec<_>>();
    assert_eq!(asks(&all), asks(near));
    seen
}

#[test]
fn what_is_near_is_the_same_as_in_everything() {
    for seed in 1..=6 {
        for from in ["2026-03-29", "2026-11-09", "2027-02-01"] {
            let c = copy(seed, 500);
            assert!(same(&c.store, &kept(&c.store, day(from)), day(from)) > 300);
        }
    }
}

/// It is a small part, or it wouldn't be there sooner.
#[test]
fn little_of_a_long_past_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(folder.path()).unwrap();
    store.keep_calendars(ME, &[json!({ "id": ME, "summary": ME, "primary": true, "selected": true, "accessRole": "owner", "timeZone": "Europe/Amsterdam" })], Some("token"), true).unwrap();
    let old: Vec<Value> = (0..3000)
        .map(|n| {
            let d = day("2015-01-01").checked_add(n.days()).unwrap();
            let mut e = json!({ "id": format!("old{n}"), "summary": "Old", "start": moment(d, 600, n % 4), "end": moment(d, 660 + if n % 4 == 3 { 1440 } else { 0 }, n % 4) });
            if n % 3 == 0 {
                e["recurrence"] = json!([format!("RRULE:FREQ=WEEKLY;UNTIL={}T220000Z", d.checked_add(60.days()).unwrap().strftime("%Y%m%d"))]);
            }
            e
        })
        .collect();
    store.keep_page(&CalId::new(ME, ME), &Page { events: &old, full: None, token: Some("token") }).unwrap();
    store.keep_near(&whole(&store), day("2026-12-01")).unwrap();
    assert_eq!(store.near().unwrap().unwrap().events.len(), 0);
    assert_eq!(store.news(0).unwrap().events.len(), 3000);
}

/// What the person changed and Google doesn't have yet is there as well,
/// wherever it was before.
#[test]
fn changes_that_wait_are_near_too() {
    let c = copy(9, 400);
    let from = day("2026-11-09");
    // (Kept before any of it.)
    kept(&c.store, from);
    let all = whole(&c.store);
    let at = |d: &str| midnight(day(d), &zone());
    let old = between(&all, &at("2026-02-01"), &at("2026-05-01"), &Pick { calendar: &|_| true, declined: true });
    let to = |z: &Zoned| change::Parts::from_iter([("when".to_owned(), change::span(&When::Zoned(z.clone()), &When::Zoned(z.checked_add(1.hour()).unwrap())))]);
    let mut n = 0;
    let mut change = |act: Result<change::Act, change::No>| {
        // (Someone else's can't be moved.)
        if let Ok(act) = act {
            c.store.put(&act).unwrap();
            n += 1;
        }
    };
    let own = |h: &&datebook_core::days::Happening| h.event.reply.is_none() && h.event.status != Status::Cancelled && !h.all_day;
    for (i, h) in old.iter().filter(own).filter(|h| h.event.series.is_none() && h.event.repeat.is_empty()).take(8).enumerate() {
        change(change::alter(&c.store, &Spot::of(h), to(&at("2026-11-20").checked_add((i as i64 * 9).hours()).unwrap()), Which::This, Some(Mail::Nobody)));
    }
    // Days of series that are over, moved to one that is near.
    for (i, h) in old.iter().filter(own).filter(|h| !h.event.repeat.is_empty()).step_by(5).take(8).enumerate() {
        change(change::alter(&c.store, &Spot::of(h), to(&at("2026-12-02").checked_add((i as i64 * 7).hours()).unwrap()), Which::This, Some(Mail::Nobody)));
    }
    let soon = between(&all, &at("2026-11-10"), &at("2026-12-20"), &Pick { calendar: &|_| true, declined: true });
    for (h, which) in soon.iter().filter(own).step_by(9).take(9).zip([Which::This, Which::Following, Which::All].into_iter().cycle()) {
        change(change::delete(&c.store, &Spot::of(h), which, Some(Mail::Nobody), 0));
    }
    assert!(n > 15, "{n} changes");
    same(&c.store, &near(&c.store), from);
    // And kept while they wait, and taken back after that.
    rusqlite::Connection::open(c.folder.path().join("copy.db")).unwrap().execute("DELETE FROM near", []).unwrap();
    same(&c.store, &kept(&c.store, from), from);
    for w in c.store.waiting().unwrap() {
        c.store.discard(w.n).unwrap();
    }
    assert!(c.store.waiting().unwrap().is_empty());
    same(&c.store, &near(&c.store), from);
}

/// What Google says later counts, also of what wasn't near before.
#[test]
fn what_changed_since_is_near_too() {
    for seed in 11..=14 {
        let c = copy(seed, 400);
        let from = day("2026-11-09");
        kept(&c.store, from);
        let (team, mut dice) = (CalId::new(ME, TEAM), Dice(seed));
        let old = c.store.news(0).unwrap().events;
        let keep = |v: &[Value]| c.store.keep_page(&team, &Page { events: v, full: None, token: Some("token") }).unwrap();
        let mut n = 0;
        for e in old.iter().filter(|e| e.calendar == team).filter_map(|e| e.event.as_ref()) {
            let Some(mut v) = c.store.event(&team, &e.id).unwrap().filter(|_| dice.roll(4) == 0) else { continue };
            let to = from.checked_add((dice.roll(300) - 100).days()).unwrap();
            match dice.roll(4) {
                // It moves, away from or into what is near.
                0 | 1 if v["start"].is_object() => (v["start"], v["end"]) = (moment(to, 600, 0), moment(to, 660, 0)),
                2 => v = json!({ "id": v["id"], "status": "cancelled" }),
                // A series goes on for longer, or stops sooner.
                _ if v["recurrence"].is_array() => v["recurrence"] = json!([format!("RRULE:FREQ=WEEKLY;UNTIL={}T225959Z", to.strftime("%Y%m%d"))]),
                _ => continue,
            }
            keep(&[v]);
            n += 1;
        }
        assert!(n > 40, "{n} changes");
        same(&c.store, &near(&c.store), from);
        // So much changed that it is kept anew only once more did.
        let since = |s: &Store| s.near().unwrap().unwrap().events.len();
        let was = since(&c.store);
        c.store.keep_near(&whole(&c.store), from.checked_add(20.days()).unwrap()).unwrap();
        assert_eq!(since(&c.store), was, "what was kept still does");
        c.store.keep_near(&whole(&c.store), from.checked_add(31.days()).unwrap()).unwrap();
        assert!(since(&c.store) < was);
        c.store.keep_near(&whole(&c.store), from).unwrap();
        same(&c.store, &near(&c.store), from);
    }
}

/// A copy that an older version made is read as a whole, until something
/// is kept. The older version may go on writing to it.
#[test]
fn an_older_copy_has_nothing_kept() {
    let c = copy(3, 200);
    let raw = rusqlite::Connection::open(c.folder.path().join("copy.db")).unwrap();
    let from = day("2026-11-09");
    assert!(Book::near(&c.store, account()).unwrap().is_none());
    same(&c.store, &kept(&c.store, from), from);
    // Written without knowing of it, as the older version does.
    let new = json!({ "id": "later", "summary": "Later", "start": moment(day("2026-11-20"), 600, 0), "end": moment(day("2026-11-20"), 660, 0) });
    raw.execute("INSERT INTO events(account, calendar, id, json, standing, change) VALUES(?1, ?1, 'later', ?2, 0, 999)", [ME, &new.to_string()]).unwrap();
    raw.execute("UPDATE meta SET value='999' WHERE key='change'", []).unwrap();
    same(&c.store, &near(&c.store), from);
    assert!(shown(&near(&c.store), day("2026-11-20"), 1).iter().any(|h| h.contains("Later")));
    // What can't be read is as good as nothing.
    raw.execute("UPDATE near SET events=x'0102030405'", []).unwrap();
    assert!(Book::near(&c.store, account()).unwrap().is_none());
}

/// Reading on after it gives everything.
#[test]
fn the_rest_follows() {
    let c = copy(4, 200);
    let mut b = kept(&c.store, day("2026-11-09"));
    let all = whole(&c.store);
    let past = day("2025-08-01");
    assert_ne!(shown(&b, past, 60), shown(&all, past, 60));
    b.refresh(&c.store, account()).unwrap();
    assert_eq!((b.since(), b.read_to()), (None, all.read_to()));
    assert_eq!(shown(&b, past, 60), shown(&all, past, 60));
}

/// The first start keeps an empty copy, and the first round fills it.
#[test]
fn what_was_kept_before_the_first_round_is_not_used_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(folder.path()).unwrap();
    let from = day("2026-11-09");
    kept(&store, from);
    fill(&store, 21, 1500);
    assert!(Book::near(&store, account()).unwrap().is_none(), "each event would be looked for by itself");
    same(&store, &kept(&store, from), from);
}
