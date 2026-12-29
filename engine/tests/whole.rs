//! A whole calendar shown as busy in another, all the way to the stand-ins:
//! the blocks are those that should be there and no others, whoever changes
//! what, and nothing else is ever touched.

use std::{collections::BTreeSet, sync::Arc};

use datebook_core::{
    Book, CalId, Store,
    account::Account,
    busy,
    change::{self, Draft, Parts, Spot, Which},
    clock,
    dav::{Dav, Login, Password},
    days::{self, Happening, Pick, midnight},
    model::{Reply, Status, text},
    net::{Api, READ_ONLY, Token},
    queue::Held,
    standin::{
        self, Standin,
        accounts::{PRIVATE, STUDIO},
        dav::{CLOUD, CLOUD_KEY, FASTMAIL, FASTMAIL_KEY, GARDEN, PERSONAL},
    },
    sync::{self, Failure},
    whole::{self, Turn},
};
use jiff::{ToSpan as _, Zoned, civil::Weekday};
use olo_calendar::event::When;
use serde_json::{Value, json};

const FAMILY: &str = "family@group.calendar.google.com";

fn private() -> CalId {
    CalId::new(PRIVATE, PRIVATE)
}

fn family() -> CalId {
    CalId::new(PRIVATE, FAMILY)
}

fn studio() -> CalId {
    CalId::new(STUDIO, STUDIO)
}

fn personal() -> CalId {
    CalId::new(FASTMAIL_KEY, PERSONAL)
}

fn garden() -> CalId {
    CalId::new(CLOUD_KEY, GARDEN)
}

/// Google and the other servers, which several computers can use.
struct World {
    google: Arc<Standin>,
    dav: Arc<standin::dav::Dav>,
}

struct Computer {
    google: Arc<Standin>,
    dav: Arc<standin::dav::Dav>,
    accounts: Vec<&'static str>,
    store: Store,
    _folder: tempfile::TempDir,
}

impl World {
    /// With empty calendars of whom they belong to: what the stand-ins have
    /// of their own is somebody else's test.
    fn new() -> World {
        let w = World { google: Arc::new(Standin::start("ordinary")), dav: Arc::new(standin::dav::Dav::start("both")) };
        for c in [private(), family(), studio()] {
            for e in w.google.events(&c.account, &c.id) {
                w.google.tell(&json!({ "vanish": { "account": &*c.account, "calendar": &*c.id, "id": e["id"] } }));
            }
        }
        for c in [personal(), garden()] {
            for f in w.dav.files(who(&c.account), &c.id) {
                w.dav.tell(&json!({ "vanish": { "account": who(&c.account), "calendar": &*c.id, "file": f } }));
            }
        }
        w
    }

    fn computer(&self, accounts: &[&'static str]) -> Computer {
        let folder = tempfile::tempdir_in("/var/tmp").unwrap();
        let c = Computer { google: self.google.clone(), dav: self.dav.clone(), accounts: accounts.to_vec(), store: Store::open(&folder.path().join("datebook")).unwrap(), _folder: folder };
        c.rounds();
        c
    }

    /// Something in a calendar at Google, as another program would do it.
    fn put(&self, c: &CalId, event: Value) {
        self.google.tell(&json!({ "put": { "account": &*c.account, "calendar": &*c.id, "event": event } }));
    }

    fn cancel(&self, c: &CalId, id: &str) {
        self.google.tell(&json!({ "cancel": { "account": &*c.account, "calendar": &*c.id, "id": id } }));
    }

    /// The blocks at Google that aren't deleted, days of a series with them.
    fn live(&self, c: &CalId) -> Vec<Value> {
        self.google.events(&c.account, &c.id).into_iter().filter(|e| text(e, "status") != "cancelled").collect()
    }
}

/// The stand-in's own name of an account.
fn who(key: &str) -> &'static str {
    if key == FASTMAIL_KEY { FASTMAIL } else { CLOUD }
}

impl Computer {
    fn try_round(&self, account: &str) -> Result<usize, Failure> {
        // (Later than any deletion waits.)
        let now = clock::seconds() + 60;
        let done = |r: sync::Report| r.sent;
        if [FASTMAIL_KEY, CLOUD_KEY].contains(&account) {
            let server = Dav::new(Login {
                key: account.to_owned(),
                name: datebook_core::account::keeper_name(account).to_owned(),
                start: self.dav.url(),
                user: datebook_core::account::login(account).to_owned(),
                password: Box::new(|| Some(Password::new(standin::dav::PASSWORD))),
                mark: Box::new(|| "1".into()),
            });
            return sync::round(&self.store, &server, now, false, &|| false).map(done);
        }
        let (google, who) = (self.google.clone(), account.to_owned());
        let api = Api::at(&self.google.url(), account, Box::new(move |_| Ok(Token::new(&google.token(&who)))));
        sync::round(&self.store, &api, now, false, &|| false).map(done)
    }

    /// How many changes went.
    fn rounds(&self) -> usize {
        self.accounts.iter().map(|a| self.try_round(a).unwrap()).sum()
    }

    fn book(&self) -> Book {
        let mut b = Book::default();
        b.refresh(&self.store, self.accounts.iter().map(|a| Account { address: (*a).into(), allowed: true, ticked: true }).collect()).unwrap();
        b
    }

    /// Looks once, as the window does after a round.
    fn look(&self) -> whole::Ran {
        whole::run(&self.store, &self.book(), "Busy", &clock::now()).unwrap()
    }

    /// Rounds and looks until nothing changes any more. How often it did.
    fn settle(&self) -> usize {
        for n in 0..40 {
            let mut did = self.rounds() > 0;
            loop {
                let ran = self.look();
                did |= ran.did;
                if !ran.more {
                    break;
                }
            }
            // (What waits for a change that was refused waits for the person.)
            if !did {
                return n;
            }
        }
        panic!("it never ends: {:?}", self.store.waiting().unwrap());
    }

    fn on(&self, from: &CalId, into: &CalId, hours: bool) -> Turn {
        let t = Turn { from: from.clone(), into: into.clone(), hours, on: true, keep: false, anew: true };
        whole::turn(&self.store, &t).unwrap();
        t
    }

    fn make(&self, c: &CalId, title: &str, start: &When, end: &When, repeat: Option<&str>) {
        self.store.put(&change::make(c, Draft { title: title.into(), repeat: repeat.map(str::to_owned), ..Draft::new(c.clone(), start.clone(), end.clone()) }.event(), None)).unwrap();
    }

    fn find(&self, title: &str) -> Vec<Happening> {
        let mut all: Vec<Happening> = between(&self.book(), 0, 90).into_iter().filter(|h| h.event.title == title).collect();
        all.sort_by_key(|h| h.start.timestamp());
        all
    }

    fn alter(&self, title: &str, n: usize, parts: Parts, which: Which) {
        let spot = Spot::of(&self.find(title)[n]);
        self.store.put(&change::alter(&self.store, &spot, parts, which, None).unwrap()).unwrap();
    }

    fn delete(&self, title: &str, n: usize, which: Which) {
        let spot = Spot::of(&self.find(title)[n]);
        self.store.put(&change::delete(&self.store, &spot, which, None, clock::seconds()).unwrap()).unwrap();
    }

    /// When the blocks in a calendar are, for the coming weeks.
    fn blocks(&self, c: &CalId) -> Vec<(String, String)> {
        times(&self.book(), c, &|h| h.event.block.is_some())
    }

    fn held(&self) -> Vec<Held> {
        self.store.waiting().unwrap().into_iter().map(|w| w.held).filter(|h| *h != Held::Waits).collect()
    }
}

fn between(book: &Book, from: i64, to: i64) -> Vec<Happening> {
    let zone = clock::now().time_zone().clone();
    let day = |n: i64| midnight(clock::now().date().saturating_add(n.days()), &zone);
    days::between(book, &day(from), &day(to), &Pick { calendar: &|_| true, declined: true })
}

/// When things in a calendar are, that aren't over.
fn times(book: &Book, c: &CalId, pick: &dyn Fn(&Happening) -> bool) -> Vec<(String, String)> {
    let mut all: Vec<_> = everything(book, c).into_iter().filter(|h| pick(h) && h.end > clock::now()).map(|h| pair(&h.start, &h.end, h.all_day)).collect();
    all.sort();
    all
}

fn pair(start: &Zoned, end: &Zoned, all_day: bool) -> (String, String) {
    let say = |z: &Zoned| if all_day { z.date().to_string() } else { z.timestamp().to_string() };
    (say(start), say(end))
}

/// All that is in a calendar in the coming weeks, blocks of others too.
fn everything(book: &Book, c: &CalId) -> Vec<Happening> {
    let zone = clock::now().time_zone().clone();
    let day = |n: i64| midnight(clock::now().date().saturating_add(n.days()), &zone);
    let mut found = Vec::new();
    days::of_calendar(book.events(c).unwrap(), [0; 3], &day(0), &day(60), &|e| e.status != Status::Cancelled, &mut found);
    found
}

/// An hour on a day of next week, from its Monday on.
fn hour(day: i64, h: i8) -> When {
    When::Zoned(monday().saturating_add(day.days()).at(h, 0, 0, 0).to_zoned(clock::now().time_zone().clone()).unwrap())
}

fn monday() -> jiff::civil::Date {
    let today = clock::now().date();
    today.saturating_add((7 - i64::from(today.weekday().to_monday_zero_offset())).days())
}

fn at(day: i64, from: i8, to: i8) -> (String, String) {
    let zone = clock::now().time_zone().clone();
    pair(&hour(day, from).moment(&zone), &hour(day, to).moment(&zone), false)
}

fn to(name: &str, value: impl Into<Value>) -> Parts {
    Parts::from_iter([(name.to_owned(), value.into())])
}

fn when(day: i64, from: i8, till: i8) -> Parts {
    to("when", change::span(&hour(day, from), &hour(day, till)))
}

const BOTH: &[&str] = &[PRIVATE, STUDIO];

/// Each kind of change of an event, and what becomes of its block.
#[test]
fn a_block_goes_along_with_its_event() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.on(&private(), &studio(), false);
    d.settle();
    let all = w.live(&studio());
    assert_eq!((all.len(), d.blocks(&studio())), (1, vec![at(0, 10, 11)]));
    let b = &all[0];
    assert_eq!((text(b, "summary"), text(b, "visibility"), b.get("attendees"), &b["reminders"]), ("Busy", "private", None, &json!({ "useDefault": false })));
    assert!(b["extendedProperties"]["private"]["datebookBusy"].is_string() && b["extendedProperties"]["private"]["datebookWhole"].is_string(), "{b}");
    assert!(!b.to_string().contains("Dentist"));
    let id = text(b, "id").to_owned();

    // In place.
    d.alter("Dentist", 0, when(1, 14, 16), Which::This);
    d.settle();
    assert_eq!((d.blocks(&studio()), text(&w.live(&studio())[0], "id")), (vec![at(1, 14, 16)], id.as_str()));
    // Another program changes it.
    let v = w.live(&private()).remove(0);
    w.put(&private(), json!({ "id": v["id"], "start": change::written(&hour(2, 9)), "end": change::written(&hour(2, 10)) }));
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(2, 9, 10)]);
    // Something else about it.
    w.google.forget_asked();
    d.alter("Dentist", 0, to("location", "Kade 12"), Which::This);
    d.settle();
    assert!(!w.google.asked().iter().any(|a| a.method != "GET" && a.account == STUDIO), "that is no business of the block");
    // It takes no time, and then it does again.
    d.alter("Dentist", 0, to("transparency", "transparent"), Which::This);
    d.settle();
    assert!(w.live(&studio()).is_empty());
    d.alter("Dentist", 0, to("transparency", "opaque"), Which::This);
    d.settle();
    assert_eq!((d.blocks(&studio()), text(&w.live(&studio())[0], "id")), (vec![at(2, 9, 10)], id.as_str()));
    // Deleted.
    d.delete("Dentist", 0, Which::This);
    d.settle();
    assert!(w.live(&studio()).is_empty());
    assert!(d.held().is_empty() && w.google.mail().is_empty());
    assert!(w.google.asked().iter().filter(|a| a.method != "GET").all(|a| a.path.contains("sendUpdates=none")));
}

/// A series keeps its block. Of its days those that differ do so there too.
#[test]
fn days_of_a_series_go_along_by_themselves() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Swimming", &hour(0, 10), &hour(0, 11), Some("FREQ=DAILY;COUNT=5"));
    d.on(&private(), &studio(), false);
    d.settle();
    let plain: Vec<_> = (0..5).map(|n| at(n, 10, 11)).collect();
    assert_eq!((d.blocks(&studio()), w.live(&studio()).len()), (plain, 1));
    let id = text(&w.live(&studio())[0], "id").to_owned();
    d.alter("Swimming", 1, when(1, 15, 16), Which::This);
    d.delete("Swimming", 2, Which::This);
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11), at(1, 15, 16), at(3, 10, 11), at(4, 10, 11)]);
    // The day comes back to where it was, and another is free.
    d.alter("Swimming", 1, when(1, 10, 11), Which::This);
    d.alter("Swimming", 2, to("transparency", "transparent"), Which::This);
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11), at(1, 10, 11), at(4, 10, 11)]);
    // All of them at another time: the block stays the same event.
    let start = d.find("Swimming")[0].start.clone();
    assert_eq!(start.timestamp(), hour(0, 10).moment(start.time_zone()).timestamp());
    d.alter("Swimming", 0, when(0, 12, 13), Which::All);
    d.settle();
    assert_eq!(d.blocks(&studio()), times(&d.book(), &private(), &|h| h.event.title == "Swimming" && !h.event.free));
    assert!(w.live(&studio()).iter().any(|e| text(e, "id") == id));
    // Cut in two: each has one.
    d.alter("Swimming", 1, to("summary", "Diving"), Which::Following);
    d.settle();
    let both = times(&d.book(), &private(), &|h| !h.event.free);
    assert_eq!(d.blocks(&studio()), both);
    assert!(w.google.mail().is_empty());
}

/// A series that began long ago has a block from its next day on.
#[test]
fn nothing_that_is_over_gets_a_block() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Swimming", &hour(-7 * 20, 10), &hour(-7 * 20, 11), Some("FREQ=WEEKLY"));
    d.make(&private(), "Museum", &hour(-14, 10), &hour(-14, 11), None);
    d.on(&private(), &studio(), false);
    d.settle();
    let all = w.live(&studio());
    assert_eq!(all.len(), 1);
    let start: jiff::Timestamp = text(&all[0]["start"], "dateTime").parse().unwrap();
    assert!(start.as_second() + 3600 > clock::seconds(), "{start}");
    assert_eq!(d.blocks(&studio()), times(&d.book(), &private(), &|_| true));
    // It ends: what was there stays, and what is to come goes.
    d.delete("Swimming", 0, Which::All);
    d.settle();
    assert_eq!(d.blocks(&studio()), [], "{:?}", w.live(&studio()));
}

/// Only what is in the working hours for a part.
#[test]
fn only_in_the_working_hours() {
    let w = World::new();
    let d = w.computer(BOTH);
    for (title, day, from, to, repeat) in [
        ("Lunch", 0, 12, 13, None),
        ("Film", 1, 20, 22, None),
        ("Party", 5, 15, 17, None),
        ("Late", 2, 17, 19, None),
        ("Bread", 0, 10, 11, Some("FREQ=DAILY;COUNT=10")),
        ("Choir", 0, 20, 22, Some("FREQ=WEEKLY")),
    ] {
        d.make(&private(), title, &hour(day, from), &hour(day, to), repeat);
    }
    let now = clock::now();
    let counted = |d: &Computer, hours: bool| {
        d.rounds();
        whole::count(&d.book(), &private(), &studio(), hours, &now)
    };
    assert_eq!((counted(&d, true), counted(&d, false)), (3, 6));
    d.on(&private(), &studio(), true);
    d.settle();
    let mut should: Vec<_> = [0, 1, 2, 3, 4, 7, 8, 9].map(|n| at(n, 10, 11)).into_iter().chain([at(0, 12, 13), at(2, 17, 19)]).collect();
    should.sort();
    assert_eq!(d.blocks(&studio()), should);
    // One evening of the choir is in the afternoon.
    d.alter("Choir", 1, when(7, 14, 15), Which::This);
    d.settle();
    should.push(at(7, 14, 15));
    should.sort();
    assert_eq!(d.blocks(&studio()), should);
    // And it is in the evening again.
    d.alter("Choir", 1, when(7, 20, 21), Which::This);
    d.settle();
    should.retain(|t| *t != at(7, 14, 15));
    assert_eq!(d.blocks(&studio()), should);
}

/// By the month all of its days count as soon as one does. An hour is looked
/// up on the person's own clock.
#[test]
fn hours_of_other_series() {
    let w = World::new();
    let d = w.computer(BOTH);
    let there = |day: i64, h: i8| {
        let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
        When::Zoned(monday().saturating_add(day.days()).at(h, 0, 0, 0).to_zoned(zone).unwrap())
    };
    // (In New York it is six hours earlier.)
    d.make(&private(), "Early there", &there(0, 9), &there(0, 10), Some("FREQ=DAILY;COUNT=7"));
    d.make(&private(), "Late there", &there(0, 15), &there(0, 16), Some("FREQ=WEEKLY"));
    d.make(&private(), "By the month", &hour(0, 10), &hour(0, 11), Some("FREQ=MONTHLY"));
    d.make(&private(), "In the evening", &hour(0, 20), &hour(0, 21), Some("FREQ=MONTHLY"));
    d.make(&private(), "Ends late", &hour(1, 16), &hour(1, 23), Some("FREQ=WEEKLY;COUNT=2"));
    // (Friday to Tuesday, and a weekend.)
    d.make(&private(), "Away", &hour(11, 18), &hour(15, 8), None);
    d.make(&private(), "Weekend", &hour(18, 18), &hour(20, 20), None);
    let day = |n: i64| When::Date(monday().saturating_add(n.days()));
    d.make(&private(), "Whole day", &day(2), &day(3), None);
    d.make(&private(), "Whole Sunday", &day(6), &day(7), None);
    d.make(&private(), "Free day", &day(3), &day(4), None);
    for t in ["Whole day", "Whole Sunday"] {
        d.alter(t, 0, to("transparency", "opaque"), Which::This);
    }
    d.on(&private(), &studio(), true);
    d.settle();
    let book = d.book();
    let titles = ["Early there", "By the month", "Ends late", "Away", "Whole day"];
    let weekend = |h: &Happening| h.event.title == "Early there" && matches!(h.start.weekday(), Weekday::Saturday | Weekday::Sunday);
    assert_eq!(d.blocks(&studio()), times(&book, &private(), &|h| titles.contains(&h.event.title.as_str()) && !weekend(h)));
}

/// An event that goes to another calendar keeps its block when that one shows
/// as busy there too, and loses it otherwise.
#[test]
fn an_event_goes_to_another_calendar() {
    let w = World::new();
    let d = w.computer(BOTH);
    let moves = |title: &str, to: &CalId| {
        let spot = Spot::of(&d.find(title)[0]);
        d.store.put(&change::transfer(&d.store, &spot, to, None).unwrap()).unwrap();
        d.settle();
    };
    for (n, title) in ["Dentist", "Garage"].iter().enumerate() {
        d.make(&private(), title, &hour(n as i64, 10), &hour(n as i64, 11), None);
    }
    d.on(&private(), &studio(), false);
    d.on(&family(), &studio(), false);
    d.settle();
    // One of them is left out, and stays so.
    let garage = w.live(&studio()).into_iter().find(|e| e["start"] == change::written(&hour(1, 10))).unwrap();
    w.cancel(&studio(), text(&garage, "id"));
    d.settle();
    moves("Dentist", &family());
    moves("Garage", &family());
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11)]);
    let off = |from: &CalId| {
        whole::turn(&d.store, &Turn { from: from.clone(), into: studio(), hours: false, on: false, keep: false, anew: false }).unwrap();
        d.settle();
    };
    off(&private());
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11)], "it is one of the other calendar's now");
    moves("Dentist", &private());
    assert_eq!(d.blocks(&studio()), []);
    moves("Dentist", &family());
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11)]);
    off(&family());
    assert_eq!(d.blocks(&studio()), []);
}

/// An event that isn't here any more, without a server saying why, keeps its
/// block.
#[test]
fn what_no_server_says_is_no_reason() {
    let w = World::new();
    let d = w.computer(BOTH);
    for (c, title) in [(private(), "Dentist"), (family(), "School")] {
        d.make(&c, title, &hour(0, 10), &hour(0, 11), None);
    }
    d.make(&family(), "Judo", &hour(1, 10), &hour(1, 11), None);
    d.on(&private(), &studio(), false);
    d.on(&family(), &studio(), false);
    d.settle();
    let all = d.blocks(&studio());
    // (Dentist and School are at the same time, and two events are two.)
    assert_eq!(all.len(), 3);
    // It is gone from the server's list, which says nothing of it.
    let id = |c: &CalId, title: &str| text(w.live(c).iter().find(|e| text(e, "summary") == title).unwrap(), "id").to_owned();
    w.google.tell(&json!({ "vanish": { "account": PRIVATE, "calendar": PRIVATE, "id": id(&private(), "Dentist") } }));
    w.google.tell(&json!({ "forget": { "account": PRIVATE, "calendar": PRIVATE } }));
    d.settle();
    assert_eq!(d.blocks(&studio()), all);
    // An account that isn't connected now.
    let left = Computer { accounts: vec![STUDIO], ..d };
    left.settle();
    assert_eq!(left.blocks(&studio()), all);
    let d = Computer { accounts: BOTH.to_vec(), ..left };
    // The server says it, and then it goes.
    w.cancel(&family(), &id(&family(), "Judo"));
    d.settle();
    assert_eq!(d.blocks(&studio()).len(), 2);
}

/// A block that somebody took away is left out, until the person asks for it.
#[test]
fn not_this_one() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.on(&private(), &studio(), false);
    d.settle();
    w.cancel(&studio(), text(&w.live(&studio())[0], "id"));
    d.settle();
    assert!(w.live(&studio()).is_empty());
    d.alter("Dentist", 0, when(1, 10, 11), Which::This);
    d.settle();
    assert!(w.live(&studio()).is_empty(), "also at another time");
    let h = d.find("Dentist").remove(0);
    let act = whole::again(&d.book(), &h.event, &studio(), "Busy", &clock::now()).expect("it is one of those");
    d.store.put(&act).unwrap();
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(1, 10, 11)]);
    // And from now on it goes along again.
    d.alter("Dentist", 0, when(2, 10, 11), Which::This);
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(2, 10, 11)]);
    // Somebody moves the block alone: that is theirs, until the event moves.
    let b = w.live(&studio()).remove(0);
    w.put(&studio(), json!({ "id": b["id"], "start": change::written(&hour(3, 9)), "end": change::written(&hour(3, 10)) }));
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(3, 9, 10)]);
    d.alter("Dentist", 0, when(2, 12, 13), Which::This);
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(2, 12, 13)]);
}

/// Two computers with the same choice make one block between them, and one
/// that lost what it wrote down makes nothing twice.
#[test]
fn two_computers_make_one_block() {
    let w = World::new();
    let (a, b) = (w.computer(BOTH), w.computer(BOTH));
    a.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    a.make(&private(), "Swimming", &hour(1, 10), &hour(1, 11), Some("FREQ=WEEKLY"));
    a.rounds();
    b.rounds();
    for d in [&a, &b] {
        d.on(&private(), &studio(), false);
        assert!(d.look().did);
    }
    a.settle();
    b.settle();
    a.settle();
    assert_eq!(w.live(&studio()).len(), 2);
    assert!(a.held().is_empty() && b.held().is_empty());
    // One of them moves the event, and both see to its block.
    a.alter("Dentist", 0, when(2, 10, 11), Which::This);
    for _ in 0..2 {
        a.settle();
        b.settle();
    }
    assert_eq!((a.blocks(&studio()), w.live(&studio()).len()), (b.blocks(&studio()), 2));
    assert!(a.blocks(&studio()).contains(&at(2, 10, 11)));
    // A computer that knows of nothing.
    let c = w.computer(BOTH);
    c.on(&private(), &studio(), false);
    c.settle();
    assert_eq!(w.live(&studio()).len(), 2);
    // A second block, because a server took the ID twice.
    let mut double = w.live(&studio()).into_iter().find(|e| e.get("recurrence").is_none()).unwrap();
    let first = text(&double, "id").to_owned();
    double["id"] = json!("double00000");
    double["iCalUID"] = json!("double00000@google.com");
    w.put(&studio(), double);
    a.settle();
    let left: Vec<_> = w.live(&studio()).iter().filter(|e| e.get("recurrence").is_none()).map(|e| text(e, "id").to_owned()).collect();
    assert_eq!(left, [first]);
}

/// An answer that is lost, and a server that refuses.
#[test]
fn a_lost_answer_and_a_refusal() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.on(&private(), &studio(), false);
    d.rounds();
    d.look();
    w.google.tell(&json!({ "fault": { "account": STUDIO, "path": "/events?", "kind": "cut" } }));
    _ = d.try_round(STUDIO);
    w.google.clear_faults();
    d.settle();
    assert_eq!(w.live(&studio()).len(), 1);
    // Refused: it stays so until the event changes.
    w.google.tell(&json!({ "fault": { "account": STUDIO, "path": "/events/", "kind": "status", "status": 400, "reason": "invalid", "always": true } }));
    d.alter("Dentist", 0, when(1, 10, 11), Which::This);
    d.settle();
    assert_eq!((d.held(), whole::refused(&d.book()).len()), (vec![Held::Refused], 1));
    w.google.clear_faults();
    w.google.forget_asked();
    d.settle();
    assert!(!w.google.asked().iter().any(|a| a.method != "GET"), "not by itself");
    d.alter("Dentist", 0, when(2, 10, 11), Which::This);
    d.settle();
    assert_eq!((d.held(), d.blocks(&studio())), (vec![], vec![at(2, 10, 11)]));
    // One that takes nothing isn't given everything.
    for n in 0..30 {
        d.make(&private(), &format!("Many {n}"), &hour(n % 5, 12), &hour(n % 5, 13), None);
    }
    w.google.tell(&json!({ "fault": { "account": STUDIO, "path": "/events?", "kind": "status", "status": 400, "reason": "invalid", "always": true } }));
    // (Reading has a question mark too, so only what is made is refused.)
    _ = d.try_round(PRIVATE);
    d.look();
    _ = d.try_round(STUDIO);
    w.google.clear_faults();
    for _ in 0..6 {
        d.rounds();
        d.look();
    }
    assert!(d.held().len() <= 20, "{}", d.held().len());
}

/// Another program copies every block back. The circle ends.
#[test]
fn a_program_that_copies_blocks_back_makes_no_circle() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.make(&private(), "Swimming", &hour(1, 10), &hour(1, 11), Some("FREQ=WEEKLY;COUNT=3"));
    d.make(&studio(), "Budget", &hour(2, 10), &hour(2, 11), None);
    d.on(&private(), &studio(), false);
    d.on(&studio(), &private(), false);
    let mut seen = BTreeSet::new();
    let mirror = |seen: &mut BTreeSet<String>| {
        let mut n = 0;
        for (from, into) in [(private(), studio()), (studio(), private())] {
            for e in w.live(&from) {
                let id = format!("{}m", text(&e, "id").chars().take(30).collect::<String>());
                if !text(&e, "id").ends_with('m') && seen.insert(format!("{id}{}", into.id)) {
                    w.put(&into, json!({ "id": id, "summary": "Blocked", "start": e["start"], "end": e["end"], "recurrence": e["recurrence"], "organizer": { "email": &*into.id, "self": true } }));
                    n += 1;
                }
            }
        }
        n
    };
    let mut rounds = 0;
    loop {
        d.settle();
        rounds += 1;
        if mirror(&mut seen) == 0 {
            break;
        }
        assert!(rounds < 5, "{:?}", w.live(&studio()));
    }
    let blocks = |c: &CalId| w.live(c).iter().filter(|e| e["extendedProperties"]["private"]["datebookBusy"].is_string()).count();
    assert_eq!((blocks(&studio()), blocks(&private())), (2, 1));
}

/// More than fifty in a day wait for the person.
#[test]
fn too_many_wait_for_the_person() {
    let w = World::new();
    let d = w.computer(BOTH);
    for n in 0..60 {
        w.put(&private(), json!({ "id": format!("many{n}"), "summary": format!("Many {n}"), "start": change::written(&hour(n / 9, 9 + (n % 9) as i8)), "end": change::written(&hour(n / 9, 10 + (n % 9) as i8)) }));
    }
    d.rounds();
    assert_eq!(whole::count(&d.book(), &private(), &studio(), false, &clock::now()), 60);
    d.on(&private(), &studio(), false);
    d.look();
    assert_eq!(d.store.waiting().unwrap().len(), 20, "a few at a time");
    d.settle();
    // The person saw that number.
    assert_eq!((w.live(&studio()).len(), whole::choices(&d.book())[0].asks, whole::choices(&d.book())[0].begins), (60, 0, false));
    let all = d.blocks(&studio());
    // Something moves them all.
    for n in 0..60 {
        w.put(&private(), json!({ "id": format!("many{n}"), "start": change::written(&hour(14 + n / 9, 9 + (n % 9) as i8)), "end": change::written(&hour(14 + n / 9, 10 + (n % 9) as i8)) }));
    }
    d.settle();
    assert_eq!((d.blocks(&studio()), whole::choices(&d.book())[0].asks), (all, 60));
    whole::go_on(&d.store, &private(), &studio()).unwrap();
    d.settle();
    assert_eq!((d.blocks(&studio()), whole::choices(&d.book())[0].asks), (times(&d.book(), &private(), &|_| true), 0));
}

/// Stopped: they go, or stay, and undo makes either whole again.
#[test]
fn it_stops() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.make(&private(), "Swimming", &hour(-14, 10), &hour(-14, 11), Some("FREQ=WEEKLY"));
    let before = w.live(&studio()).len();
    let turn = d.on(&private(), &studio(), false);
    let done = whole::turn(&d.store, &turn).unwrap();
    // Undone before anything went: no trace of it.
    d.rounds();
    d.look();
    let again = d.store.take_back(&done).unwrap();
    d.look();
    w.google.forget_asked();
    d.settle();
    assert_eq!((w.live(&studio()).len(), whole::choices(&d.book()).len()), (before, 0));
    assert!(!w.google.asked().iter().any(|a| a.method != "GET" && a.account == STUDIO));
    assert_eq!(again.turn.as_ref(), Some(&turn));
    whole::turn(&d.store, &turn).unwrap();
    d.settle();
    let all = d.blocks(&studio());
    assert_eq!(all, times(&d.book(), &private(), &|_| true));
    // One made by hand isn't one of them.
    d.make(&family(), "School", &hour(3, 10), &hour(3, 11), None);
    let spot = Spot::of(&d.find("School")[0]);
    d.store.put(&datebook_core::busy::make(&d.store, &spot, &studio(), "Busy", clock::seconds()).unwrap()).unwrap();
    d.settle();
    // They stay.
    let off = Turn { on: false, keep: true, anew: false, ..turn.clone() };
    let stopped = whole::turn(&d.store, &off).unwrap();
    d.settle();
    d.alter("Dentist", 0, when(1, 12, 13), Which::This);
    d.settle();
    assert_eq!(d.blocks(&studio()).len(), all.len() + 1);
    assert!(d.blocks(&studio()).contains(&at(0, 10, 11)), "nobody sees to it any more");
    // On again: the same ones, put right.
    d.store.take_back(&stopped).unwrap();
    d.settle();
    assert_eq!(d.blocks(&studio()), times(&d.book(), &private(), &|_| true).into_iter().chain([at(3, 10, 11)]).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
    // They go, but for the one made by hand.
    whole::turn(&d.store, &Turn { on: false, keep: false, anew: false, ..turn }).unwrap();
    d.settle();
    assert_eq!((d.blocks(&studio()), whole::choices(&d.book()).len()), (vec![at(3, 10, 11)], 0));
    assert!(d.held().is_empty());
}

/// Nothing is written while changes are off, and nothing on what was read
/// long ago.
#[test]
fn it_does_nothing_when_it_shouldnt() {
    let w = World::new();
    let d = w.computer(BOTH);
    d.make(&private(), "Dentist", &hour(0, 10), &hour(0, 11), None);
    d.on(&private(), &studio(), false);
    d.rounds();
    assert_eq!(whole::run(&d.store, &d.book(), "Busy", &clock::now().saturating_add(1.hour())).unwrap(), whole::Ran { later: true, ..whole::Ran::default() });
    d.store.set_meta(READ_ONLY, "yes").unwrap();
    assert_eq!(d.look(), whole::Ran::default());
    d.store.set_meta(READ_ONLY, "").unwrap();
    // An invitation that isn't answered, and then is.
    let me = |reply: &str| json!([{ "email": PRIVATE, "self": true, "responseStatus": reply }, { "email": "mona@harbour.example", "organizer": true, "responseStatus": "accepted" }]);
    w.put(&private(), json!({ "id": "tea", "summary": "Tea", "start": change::written(&hour(1, 10)), "end": change::written(&hour(1, 11)), "organizer": { "email": "mona@harbour.example" }, "attendees": me("needsAction") }));
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11)]);
    assert_eq!(d.find("Tea")[0].event.reply, Some(Reply::Waiting));
    for (reply, there) in [("accepted", true), ("declined", false), ("tentative", true)] {
        w.put(&private(), json!({ "id": "tea", "attendees": me(reply) }));
        d.settle();
        assert_eq!(d.blocks(&studio()).contains(&at(1, 10, 11)), there, "{reply}");
    }
    // The same meeting is in the other calendar already.
    w.put(&studio(), json!({ "id": "teatoo", "iCalUID": "tea@google.com", "summary": "Tea", "start": change::written(&hour(1, 10)), "end": change::written(&hour(1, 11)) }));
    d.settle();
    assert_eq!(d.blocks(&studio()), [at(0, 10, 11)]);
}

/// Between Google and the other servers, both ways.
#[test]
fn between_all_kinds_of_servers() {
    let w = World::new();
    let d = w.computer(&[PRIVATE, STUDIO, FASTMAIL_KEY, CLOUD_KEY]);
    for (n, (from, into)) in [(private(), garden()), (garden(), private()), (personal(), studio()), (personal(), garden())].into_iter().enumerate() {
        let title = format!("Swimming {n}");
        let day = n as i64;
        d.make(&from, &title, &hour(day, 10), &hour(day, 11), Some("FREQ=DAILY;COUNT=5"));
        d.make(&from, &format!("Tea {n}"), &hour(day, 15), &hour(day, 16), None);
        let turn = d.on(&from, &into, false);
        d.settle();
        let same = |d: &Computer| assert_eq!(d.blocks(&into), times(&d.book(), &from, &|h| h.event.block.is_none()), "{title}");
        same(&d);
        d.alter(&title, 1, when(day + 1, 13, 14), Which::This);
        d.delete(&title, 2, Which::This);
        d.alter(&format!("Tea {n}"), 0, when(day + 1, 15, 17), Which::This);
        d.settle();
        same(&d);
        d.alter(&title, 0, when(day, 8, 9), Which::All);
        d.settle();
        same(&d);
        d.delete(&title, 0, Which::All);
        d.settle();
        same(&d);
        d.make(&from, &title, &hour(day, 10), &hour(day, 11), None);
        d.settle();
        same(&d);
        whole::turn(&d.store, &Turn { on: false, anew: false, ..turn }).unwrap();
        d.settle();
        assert!(d.blocks(&into).is_empty() && whole::choices(&d.book()).is_empty(), "{title}");
    }
    assert!(w.google.mail().is_empty() && w.dav.mail().is_empty());
}

struct Dice(u64);

impl Dice {
    fn throw(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % sides
    }
}

/// In a window an event and its block are one step. What goes another way in
/// the meantime counts too.
#[test]
fn a_window_and_another_way_at_once() {
    let w = World::new();
    let (a, b) = (w.computer(BOTH), w.computer(BOTH));
    let window = |title: &str, n: usize, parts: Parts| {
        let (h, book) = (&a.find(title)[n], a.book());
        let (spot, blocks) = (Spot::of(h), busy::blocks(&book, &h.event));
        assert_eq!(blocks.len(), 1);
        let act = change::alter(&a.store, &spot, parts.clone(), Which::This, None).unwrap();
        a.store.put(&busy::follow(&a.store, act, &spot, &blocks, &parts, Which::This).unwrap()).unwrap();
    };
    a.make(&private(), "Dentist", &hour(0, 14), &hour(0, 15), None);
    a.make(&private(), "Course", &hour(1, 10), &hour(1, 11), Some("FREQ=DAILY;COUNT=3"));
    for d in [&a, &b] {
        d.on(&private(), &studio(), true);
        d.settle();
    }
    // There with its block, and back alone before anyone looked.
    window("Dentist", 0, when(0, 15, 16));
    a.rounds();
    a.alter("Dentist", 0, when(0, 14, 15), Which::This);
    a.settle();
    let course = [at(2, 10, 11), at(3, 10, 11)];
    assert_eq!(a.blocks(&studio()), [vec![at(0, 14, 15), at(1, 10, 11)], course.to_vec()].concat());
    // A day goes out of the hours. The other computer sees that first, and
    // lets the block begin a day later. Then the day of the block arrives.
    window("Course", 0, when(1, 6, 7));
    a.try_round(PRIVATE).unwrap();
    b.settle();
    assert_eq!(b.blocks(&studio()), [vec![at(0, 14, 15)], course.to_vec()].concat());
    a.try_round(STUDIO).unwrap();
    for d in [&a, &b, &a] {
        d.settle();
        assert_eq!(d.blocks(&studio()), [vec![at(0, 14, 15)], course.to_vec()].concat());
        // (Google doesn't have that day any more. That is no fault to show.)
        let left: Vec<_> = d.store.waiting().unwrap().into_iter().map(|w| (w.held, w.why)).collect();
        assert_eq!(left, []);
    }
}

/// A thousand random changes in both calendars, by the person and by others,
/// on two computers. After each few the blocks are exactly right, and nothing
/// else was touched.
#[test]
fn a_thousand_random_changes() {
    let run = |seed: u64| {
        let w = World::new();
        let (from, into) = [(private(), studio()), (private(), garden()), (personal(), studio()), (garden(), personal())][(seed % 4) as usize].clone();
        let of: Vec<&'static str> = [PRIVATE, STUDIO, FASTMAIL_KEY, CLOUD_KEY].into_iter().filter(|a| **a == *from.account || **a == *into.account).collect();
        let (a, b) = (w.computer(&of), w.computer(&of));
        let hours = seed / 4 % 2 == 0;
        a.on(&from, &into, hours);
        if seed % 3 == 0 {
            b.on(&from, &into, hours);
        }
        let mut dice = Dice(seed);
        let (mut made, mut made_there) = (0, 0);
        let mut log = Vec::new();
        let mut theirs = std::collections::BTreeMap::new();
        for step in 0..24 {
            for _ in 0..1 + dice.throw(6) {
                let d = if dice.throw(3) == 0 { &b } else { &a };
                let (day, h) = (dice.throw(20) as i64, 7 + dice.throw(14) as i8);
                let mine: Vec<Happening> = between(&d.book(), 1, 40).into_iter().filter(|h| h.event.calendar == from && h.event.title.starts_with("Ours")).collect();
                let kind = if mine.is_empty() { 0 } else { dice.throw(9) };
                let which = |dice: &mut Dice| [Which::This, Which::Following, Which::All][dice.throw(3) as usize];
                match kind {
                    0 | 1 => {
                        made += 1;
                        let rule = [None, None, Some("FREQ=DAILY;COUNT=6"), Some("FREQ=WEEKLY"), Some("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH,SA"), Some("FREQ=WEEKLY;COUNT=3")][dice.throw(6) as usize];
                        d.make(&from, &format!("Ours {made}"), &hour(day, h), &hour(day, h + 1 + dice.throw(2) as i8), rule);
                        log.push(format!("{step}: make {made} {day} {h} {rule:?}"));
                    }
                    2 => {
                        made_there += 1;
                        // Theirs, never at the very time of one of ours.
                        made += 1;
                        let at = |h: i8| When::Zoned(hour(day, h).moment(clock::now().time_zone()).saturating_add(7.minutes()));
                        if into.account == studio().account {
                            w.put(&into, json!({ "id": format!("theirs{made}"), "summary": "Theirs", "start": change::written(&at(h)), "end": change::written(&at(h + 1)), "organizer": { "email": STUDIO, "self": true } }));
                        } else {
                            let utc = |w: &When| w.moment(clock::now().time_zone()).with_time_zone(jiff::tz::TimeZone::UTC).strftime("%Y%m%dT%H%M%SZ").to_string();
                            let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Someone//EN\r\nBEGIN:VEVENT\r\nUID:theirs{made}\r\nDTSTAMP:20270101T000000Z\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Theirs\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n", utc(&at(h)), utc(&at(h + 1)));
                            w.dav.tell(&json!({ "put": { "account": who(&into.account), "calendar": &*into.id, "file": format!("theirs{made}.ics"), "text": text } }));
                            theirs.insert(format!("theirs{made}.ics"), text);
                        }
                    }
                    k => {
                        let x = &mine[dice.throw(mine.len() as u64) as usize];
                        let (spot, which) = (Spot::of(x), if x.event.series.is_some() || x.event.repeats() { which(&mut dice) } else { Which::This });
                        let parts = match k {
                            3 | 4 => {
                                let by = (dice.throw(9) as i64 - 4).hours();
                                Some(to("when", change::span(&When::Zoned(x.start.saturating_add(by)), &When::Zoned(x.end.saturating_add(by)))))
                            }
                            5 => Some(to("transparency", if x.event.free { "opaque" } else { "transparent" })),
                            6 => Some(to("location", format!("Room {made}"))),
                            7 => None,
                            _ => Some(to("summary", format!("Ours again {made}"))),
                        };
                        // In a window the block goes along in the same step. From
                        // elsewhere the event changes alone.
                        let blocks = if dice.throw(2) == 0 { busy::blocks(&d.book(), &x.event) } else { Vec::new() };
                        let act = match &parts {
                            Some(p) => change::alter(&d.store, &spot, p.clone(), which, None).and_then(|a| busy::follow(&d.store, a, &spot, &blocks, p, which)),
                            None => change::delete(&d.store, &spot, which, None, clock::seconds()).and_then(|a| busy::away(&d.store, a, &spot, &blocks, which, clock::seconds())),
                        };
                        log.push(format!("{step}: {k} {which:?} {} {} {} with {}", x.event.title, x.start, x.event.free, blocks.len()));
                        if let Ok(act) = act {
                            d.store.put(&act).unwrap();
                        }
                    }
                }
                if dice.throw(2) == 0 {
                    d.rounds();
                    if dice.throw(2) == 0 {
                        d.look();
                    }
                }
            }
            // (What both changed is somebody's to settle: here it goes.)
            for n in 0.. {
                let mut held = 0;
                for d in [&a, &b, &a] {
                    d.settle();
                    for c in whole::choices(&d.book()).iter().filter(|c| c.asks > 0) {
                        whole::go_on(&d.store, &c.from, &c.into).unwrap();
                        held += 1;
                    }
                    for x in d.store.waiting().unwrap() {
                        d.store.discard(x.n).unwrap();
                        held += 1;
                    }
                }
                if held == 0 && n > 0 {
                    break;
                }
                assert!(n < 9, "seed {seed}, step {step}: they never agree");
            }
            let book = a.book();
            let hours_of = book.hours();
            let inside = |h: &Happening| {
                let day = h.start.date();
                !hours || !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday) && {
                    let at = |t: i8| day.at(t, 0, 0, 0).to_zoned(h.start.time_zone().clone()).unwrap();
                    let _ = &hours_of;
                    h.start < at(18) && h.end > at(9)
                }
            };
            let should = times(&book, &from, &|h| h.event.block.is_none() && !h.event.free && h.event.status != Status::Cancelled && inside(h));
            let (is, should) = (a.blocks(&into).into_iter().collect::<BTreeSet<_>>(), should.into_iter().collect::<BTreeSet<_>>());
            if is != should {
                let odd: Vec<_> = is.symmetric_difference(&should).collect();
                let near = |h: &&Happening| odd.iter().any(|t| **t == pair(&h.start, &h.end, h.all_day));
                let of = |c: &CalId| everything(&book, c).iter().filter(near).map(|h| h.event.series.clone().unwrap_or(h.event.id.clone())).collect::<BTreeSet<_>>();
                let mut said = format!("seed {seed}, step {step}\nmore {:?}\nless {:?}\n", is.difference(&should).collect::<Vec<_>>(), should.difference(&is).collect::<Vec<_>>());
                for c in [from, into] {
                    for id in of(&c) {
                        said += &format!("-- {id} {:?}\n", book.events(&c).unwrap().all.get(&id).map(|e| (&e.title, e.block, e.status, e.free, &e.repeat, &e.start)));
                        for v in w.google.events(&c.account, &c.id).iter().filter(|v| c.account.contains('.') && text(v, "id").starts_with(&*id)) {
                            said += &format!("   {} {} {} {} {} {} {}\n", text(v, "id"), text(v, "status"), text(v, "summary"), v["start"], v["end"], v["recurrence"], v["transparency"]);
                        }
                    }
                }
                for q in w.google.asked().iter().filter(|q| q.method != "GET").rev().take(14).collect::<Vec<_>>().iter().rev() {
                    said += &format!("   {} {} {}\n", q.method, q.path, q.body);
                }
                panic!("{said}{}", log[log.len().saturating_sub(40)..].join("\n"));
            }
            // One block for each, and none in the calendar itself.
            let mut each: Vec<_> = everything(&book, &into).into_iter().filter_map(|h| Some((h.event.block?, h.start.timestamp()))).collect();
            let all = each.len();
            each.sort();
            each.dedup();
            assert_eq!(all, each.len(), "seed {seed}, step {step}: two for one\n{}", log.join("\n"));
            assert!(book.events(&from).unwrap().all.values().all(|e| e.block.is_none()), "seed {seed}, step {step}");
            // What others have there is as they left it.
            assert!(theirs.iter().all(|(f, t)| w.dav.text(who(&into.account), &into.id, f).as_ref() == Some(t)));
        }
        assert!(w.google.mail().is_empty() && w.dav.mail().is_empty());
        // Stopped, and nothing of it is left.
        for d in [&a, &b] {
            whole::turn(&d.store, &Turn { from: from.clone(), into: into.clone(), hours, on: false, keep: false, anew: false }).unwrap();
        }
        for d in [&a, &b, &a] {
            d.settle();
        }
        assert!(a.blocks(&into).is_empty() && whole::choices(&a.book()).is_empty(), "seed {seed}");
        assert_eq!(times(&a.book(), &into, &|h| h.event.title == "Theirs").len(), made_there, "seed {seed}");
    };
    std::thread::scope(|s| {
        for t in 0..6 {
            s.spawn(move || (0..2).for_each(|n| run(1 + t + n * 6 + seeds())));
        }
    });
}

/// Others than the usual ones: `DATEBOOK_SEEDS=100`.
fn seeds() -> u64 {
    std::env::var("DATEBOOK_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(0)
}
