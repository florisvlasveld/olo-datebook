//! Meeting rooms, at the stand-in Google: which there are, when they are
//! free, and what becomes of an event that has one.

use datebook_core::{
    Book, CalId, clock,
    change::{self, Act, Draft, Mail, No, Parts, Spot, Which},
    days::{self, Happening, Pick, midnight},
    model::{Reply, text},
    net::Api,
    queue::Held,
    rooms::{self, Free, Question},
    standin::accounts::{BOX, CANTEEN, LOFT, PIER, PRIVATE, QUAY, SHARED, STUDIO, STUDIO_1},
};
use jiff::ToSpan as _;
use olo_calendar::event::When;
use serde_json::{Value, json};

mod desk;
use desk::{Desk, desk};

const QUAY_NAME: &str = "HAR-1-Quay Room (8) [Screen]";
const PIER_NAME: &str = "HAR-3-Pier, North (10) [Screen, Phone]";

fn main() -> CalId {
    CalId::new(STUDIO, STUDIO)
}

fn hour(day: i64, h: i8) -> When {
    let now = clock::now();
    let monday = now.date().saturating_sub(i64::from(now.date().weekday().to_monday_zero_offset()).days());
    When::Zoned(monday.saturating_add(day.days()).at(h, 0, 0, 0).to_zoned(now.time_zone().clone()).unwrap())
}

fn seconds(w: &When) -> i64 {
    w.local().to_zoned(clock::now().time_zone().clone()).unwrap().timestamp().as_second()
}

fn list(add: &[&str], remove: &[&str]) -> Parts {
    let of = |a: &[&str]| a.iter().map(|a| change::guest(a, "")).collect::<Vec<_>>();
    Parts::from_iter([("guests".to_owned(), json!({ "add": of(add), "remove": of(remove) }))])
}

fn one(name: &str, v: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), v)])
}

impl Desk {
    /// Rooms answer when they are told to.
    fn studio() -> Desk {
        let d = desk("rooms");
        d.google.tell(&json!({ "rooms": { "wait": 3600 } }));
        for a in d.google.addresses() {
            d.round(&a).unwrap();
        }
        d.google.forget_asked();
        d
    }

    fn all(&self, book: &Book, title: &str) -> Vec<Happening> {
        let now = clock::now();
        let at = |n: i64| midnight(now.date().saturating_add(n.days()), now.time_zone());
        days::between(book, &at(-14), &at(90), &Pick { calendar: &|c| *c.id.account == *STUDIO, declined: true }).into_iter().filter(|h| h.event.title == title).collect()
    }

    fn find(&self, title: &str) -> Happening {
        self.all(&self.book(), title).into_iter().next().unwrap_or_else(|| panic!("no {title}"))
    }

    fn put(&self, act: Result<Act, No>) {
        self.store.put(&act.unwrap()).unwrap();
    }

    fn alter(&self, title: &str, parts: Parts, mail: Option<Mail>) {
        self.put(change::alter(&self.store, &Spot::of(&self.find(title)), parts, Which::This, mail));
    }

    /// Whether a round asked a room.
    fn go(&self) -> bool {
        self.at(STUDIO, clock::seconds() + 60).unwrap().asked
    }

    fn answered(&self) {
        self.google.tell(&json!({ "rooms": { "now": true } }));
        self.go();
    }

    /// The rooms of an event with what they said, and its place.
    fn rooms(&self, title: &str) -> (Vec<(String, Reply)>, String) {
        let e = self.find(title).event;
        (rooms::of(&e).map(|g| (g.address.clone(), g.reply)).collect(), e.place.clone())
    }

    fn make(&self, title: &str, day: i64, h: i8, who: &[&str], repeat: Option<&str>) {
        let guests = who.iter().map(|a| ((*a).to_owned(), String::new())).collect();
        let act = Draft { title: title.into(), guests, repeat: repeat.map(str::to_owned), ..Draft::new(main(), hour(day, h), hour(day, h + 1)) }.act(None);
        self.store.put(&act).unwrap();
    }

    fn work(&self) -> Api {
        self.api(STUDIO)
    }
}

fn is(rooms: &[(&str, Reply)]) -> Vec<(String, Reply)> {
    rooms.iter().map(|(a, r)| ((*a).to_owned(), *r)).collect()
}

#[test]
fn the_rooms_of_an_account() {
    let d = Desk::studio();
    let (b, now) = (d.book(), clock::now());
    let all = rooms::known(&b, STUDIO, &now);
    assert_eq!(all.iter().map(|r| (r.address.as_str(), r.called(), r.times)).collect::<Vec<_>>(), [
        (QUAY, "HAR-1-Quay Room", 4),
        (LOFT, "HAR-2-Loft", 2),
        (CANTEEN, "HAR-0-Canteen", 1),
        (BOX, "HAR-1-Box", 1),
        (STUDIO_1, "HAR-2-Studio 1", 1),
    ]);
    assert_eq!(rooms::parts(&all[0].name), ("HAR-1-Quay Room", Some(8), "Screen"));
    assert!(rooms::known(&b, PRIVATE, &now).is_empty(), "each account has its own");
    // A year later none of them was used, but the review goes on, and one is
    // in the list of calendars.
    let later = now.checked_add(400.days()).unwrap();
    assert_eq!(rooms::known(&b, STUDIO, &later).iter().map(|r| (r.address.as_str(), r.called(), r.times)).collect::<Vec<_>>(), [(QUAY, "HAR-1-Quay Room", 1), (LOFT, "HAR-2-Loft", 0)]);
}

#[test]
fn when_rooms_are_free() {
    let d = Desk::studio();
    let who: Vec<String> = [QUAY, STUDIO_1, CANTEEN, LOFT].map(str::to_owned).into();
    let time = (seconds(&hour(3, 14)), seconds(&hour(3, 15)));
    let q = Question { who: who.clone(), times: vec![time], ..Question::default() };
    let said = rooms::ask(&d.work(), &q).unwrap();
    let frees = said.iter().map(|b| b.as_ref().map(|b| rooms::free(b, &q.times))).collect::<Vec<_>>();
    assert_eq!(frees, [Some(Free::Yes), Some(Free::Until(time.0 + 1800)), None, Some(Free::Yes)]);
    // Only that is asked: nobody looks at what is in a room.
    let asked = d.google.asked();
    assert!(asked.len() == 1 && asked[0].path.contains("freeBusy"), "{asked:?}");
    // The weeks of a series, in as few questions as fit.
    d.make("Course", 3, 14, &[], Some("FREQ=WEEKLY;INTERVAL=3"));
    let h = d.find("Course");
    let times = rooms::times(&h, &h.event.repeat);
    assert_eq!(times.len(), 8);
    d.google.forget_asked();
    let q = Question { who, times, ..Question::default() };
    let said = rooms::ask(&d.work(), &q).unwrap();
    assert_eq!(said[1].as_ref().map(|b| rooms::free(b, &q.times)), Some(Free::Some(1, 8)));
    assert_eq!((said[2].is_none(), d.google.asked().len()), (true, 3));
}

#[test]
fn a_room_answers_and_nobody_is_mailed() {
    let d = Desk::studio();
    d.alter("Print proofs", list(&[QUAY], &[]), None);
    assert_eq!(d.rooms("Print proofs"), (is(&[(QUAY, Reply::Waiting)]), String::new()), "it shows at once");
    assert!(d.go(), "a room was asked");
    assert!(d.store.waiting().unwrap().is_empty(), "with nobody but a room there is nothing to ask the person");
    let sent = d.google.asked().into_iter().find(|a| a.method == "PATCH").unwrap();
    assert!(sent.path.contains("sendUpdates=none"), "{}", sent.path);
    assert_eq!(sent.body["attendees"].as_array().unwrap().iter().map(|g| (text(g, "email"), &g["resource"])).collect::<Vec<_>>(), [(QUAY, &json!(true))]);
    d.answered();
    assert_eq!(d.rooms("Print proofs"), (is(&[(QUAY, Reply::Yes)]), QUAY_NAME.to_owned()));
    assert!(!d.go(), "that was all");
    // Its own time isn't in its way, and it is in anyone else's.
    let time = (seconds(&hour(3, 10)), seconds(&hour(3, 11)));
    let mut q = Question { who: vec![QUAY.to_owned()], times: vec![time], own: vec![time], with: vec![QUAY.to_owned()] };
    assert_eq!(rooms::ask(&d.work(), &q).unwrap(), [Some(Vec::new())]);
    q.with.clear();
    assert_eq!(rooms::ask(&d.work(), &q).unwrap(), [Some(vec![time])]);
    // At another time it is asked again.
    d.alter("Print proofs", one("when", change::span(&hour(3, 12), &hour(3, 13))), None);
    assert!(d.go());
    assert_eq!(d.rooms("Print proofs").0, is(&[(QUAY, Reply::Waiting)]));
    d.answered();
    // One in the place of the other, in one step.
    d.alter("Print proofs", list(&[LOFT], &[QUAY]), None);
    assert_eq!(d.rooms("Print proofs"), (is(&[(LOFT, Reply::Waiting)]), String::new()), "the name goes with the room");
    d.go();
    d.answered();
    assert_eq!(d.rooms("Print proofs"), (is(&[(LOFT, Reply::Yes)]), "HAR-2-Loft (14) [Screen]".to_owned()));
    assert_eq!(d.google.mail(), []);
}

#[test]
fn a_new_event_with_a_room() {
    let d = Desk::studio();
    d.make("Lunch talk", 3, 12, &[QUAY], None);
    assert!(d.go() && d.store.waiting().unwrap().is_empty());
    d.answered();
    let e = d.find("Lunch talk").event;
    assert_eq!(d.rooms("Lunch talk").0, is(&[(QUAY, Reply::Yes)]));
    assert_eq!(e.guests.iter().find(|g| g.me).map(|g| (g.reply, g.organiser)), Some((Reply::Yes, true)), "the person has it too, as Google has it");
    assert_eq!(e.others().count(), 0);
    // With a guest it is as any invitation: nobody hears of it unasked.
    d.make("Budget talk", 3, 13, &["mona@harbour.example", LOFT], None);
    assert!(!d.go());
    assert_eq!(d.store.waiting().unwrap()[0].held, Held::Asks);
    d.store.retry(d.store.waiting().unwrap()[0].n, Some(Mail::All)).unwrap();
    assert!(d.go());
    assert_eq!(d.google.mail().iter().map(|m| m.to.clone()).collect::<Vec<_>>(), ["mona@harbour.example"], "a room gets no mail");
}

#[test]
fn a_room_that_says_no() {
    let d = Desk::studio();
    let now = clock::now().with().date(hour(0, 9).local().date()).build().unwrap();
    d.make("Cover meeting", 3, 14, &[STUDIO_1], None);
    d.go();
    assert!(rooms::refused(&d.book(), STUDIO, &now).is_empty(), "it hasn't answered");
    d.answered();
    assert_eq!(d.rooms("Cover meeting"), (is(&[(STUDIO_1, Reply::No)]), String::new()));
    let no = rooms::refused(&d.book(), STUDIO, &now);
    assert_eq!(no.iter().map(|r| (r.of.event.title.as_str(), r.room.address.as_str(), r.more)).collect::<Vec<_>>(), [("Cover meeting", STUDIO_1, 0)]);
    assert!(no[0].key.ends_with(STUDIO_1));
    assert!(rooms::refused(&d.book(), STUDIO, &now.checked_add(14.days()).unwrap()).is_empty(), "it is over");
    // Another one is asked: nothing is known until that has answered.
    d.alter("Cover meeting", list(&[QUAY], &[]), None);
    assert!(rooms::refused(&d.book(), STUDIO, &now).is_empty());
    d.go();
    assert!(rooms::refused(&d.book(), STUDIO, &now).is_empty());
    d.answered();
    assert!(rooms::refused(&d.book(), STUDIO, &now).is_empty(), "it has a room");
    // Google can put another in the place of one that is taken, whose name has
    // a comma.
    d.make("Drawing class", 3, 16, &[PIER], None);
    d.go();
    let e = d.find("Drawing class").event;
    assert_eq!(rooms::names(&e), [PIER_NAME]);
    d.answered();
    assert_eq!(d.rooms("Drawing class"), (is(&[(QUAY, Reply::Yes)]), QUAY_NAME.to_owned()));
}

#[test]
fn a_series_with_a_room() {
    let d = Desk::studio();
    let now = clock::now().with().date(hour(0, 9).local().date()).build().unwrap();
    // Taken on one of its days: the others have it.
    d.make("Course", 3, 14, &[STUDIO_1], Some("FREQ=WEEKLY;COUNT=5"));
    d.go();
    d.answered();
    let days = d.all(&d.book(), "Course");
    let said = |h: &Happening| rooms::of(&h.event).map(|g| g.reply).collect::<Vec<_>>();
    assert_eq!(days.iter().map(said).collect::<Vec<_>>(), [vec![Reply::No], vec![Reply::Yes], vec![Reply::Yes], vec![Reply::Yes], vec![Reply::Yes]]);
    assert_eq!(rooms::refused(&d.book(), STUDIO, &now).len(), 1);
    // More than half of them: none has it, and that is told once.
    d.make("Two days", 3, 14, &[STUDIO_1], Some("FREQ=DAILY;COUNT=1"));
    d.make("Never", 1, 9, &[BOX], Some("FREQ=WEEKLY;COUNT=3"));
    d.go();
    d.answered();
    assert!(d.all(&d.book(), "Never").iter().all(|h| said(h) == [Reply::No]));
    let no = rooms::refused(&d.book(), STUDIO, &now);
    assert_eq!(no.iter().filter(|r| r.of.event.title == "Never").count(), 1);
}

#[test]
fn a_place_beside_a_room() {
    let d = Desk::studio();
    d.alter("Supplier visit", list(&[QUAY], &[]), None);
    d.go();
    // The person types while the room is answering: both stay.
    d.alter("Supplier visit", one("location", json!("Kade 12, Haarlem")), None);
    d.google.tell(&json!({ "rooms": { "now": true } }));
    d.go();
    assert!(d.store.waiting().unwrap().is_empty(), "{:?}", d.store.waiting().unwrap());
    assert_eq!(d.rooms("Supplier visit"), (is(&[(QUAY, Reply::Yes)]), format!("{QUAY_NAME}, Kade 12, Haarlem")));
    let e = d.find("Supplier visit").event;
    assert_eq!(rooms::without(&e.place, &rooms::names(&e)), "Kade 12, Haarlem");
    // A place that someone else changed still is a clash.
    d.alter("Supplier visit", one("location", json!("Kade 14")), None);
    d.google.tell(&json!({ "put": { "account": STUDIO, "calendar": STUDIO, "event": { "id": &*e.id, "location": format!("{QUAY_NAME}, Kade 16") } } }));
    d.go();
    assert_eq!(d.store.waiting().unwrap()[0].held, Held::Clash);
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    // The room goes, and the address stays.
    d.alter("Supplier visit", list(&[], &[QUAY]), None);
    assert_eq!(d.rooms("Supplier visit"), (Vec::new(), "Kade 16".to_owned()));
    d.go();
    assert_eq!(d.rooms("Supplier visit"), (Vec::new(), "Kade 16".to_owned()));
}

#[test]
fn a_copy_has_no_room() {
    let d = Desk::studio();
    let spot = Spot::of(&d.all(&d.book(), "Paper samples")[0]);
    let other = CalId::new(PRIVATE, PRIVATE);
    assert!(matches!(change::transfer(&d.store, &spot, &other, None), Err(No::Room)));
    let place = |act: Result<Act, No>| match &act.unwrap()[0].what {
        change::Do::Make { event } => (text(event, "location").to_owned(), change::has_rooms(event)),
        w => panic!("{w:?}"),
    };
    let when = change::span(&hour(1, 9), &hour(1, 10));
    assert_eq!(place(change::copy(&d.store, &spot, &one("when", when), &spot.calendar)), (String::new(), false));
    assert_eq!(place(change::copy(&d.store, &spot, &Parts::new(), &other)), (QUAY_NAME.to_owned(), false), "there it still is where it is");
    assert_eq!(CalId::new(STUDIO, SHARED).account, main().account);
}
