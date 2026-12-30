//! What a person changes, all the way to the stand-in Google: also when
//! an answer is lost, someone else is at the same event, or they think
//! better of it.

use datebook_core::{
    Book, CalId, Store,
    account::Account,
    busy,
    change::{self, Act, Draft, Mail, No, Parts, Spot, Which},
    clock,
    days::{self, Happening, Pick, midnight},
    files,
    invited::{self, Found, Miss},
    model::{Decline, Guard, Kind, Reply, Work, text},
    net::READ_ONLY,
    queue::{Done, Held},
    standin::{
        Fault,
        accounts::{PRIVATE, SHARED, STUDIO},
    },
    status, video,
};
use jiff::{ToSpan as _, Zoned, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

mod desk;
use desk::{Desk, desk};

fn main_of(account: &str) -> CalId {
    CalId::new(account, account)
}

fn shared() -> CalId {
    CalId::new(STUDIO, SHARED)
}

/// Everything with this title from two weeks back to eight ahead.
fn all(book: &Book, title: &str) -> Vec<Happening> {
    let now = clock::now();
    let zone = now.time_zone().clone();
    let (from, to) = (midnight(now.date().saturating_sub(14.days()), &zone), midnight(now.date().saturating_add(56.days()), &zone));
    days::between(book, &from, &to, &Pick { calendar: &|_| true, declined: true }).into_iter().filter(|h| h.event.title == title).collect()
}

fn hour(day: i64, h: i8) -> When {
    let now = clock::now();
    let monday = now.date().saturating_sub(i64::from(now.date().weekday().to_monday_zero_offset()).days());
    When::Zoned(monday.saturating_add(day.days()).at(h, 0, 0, 0).to_zoned(now.time_zone().clone()).unwrap())
}

fn later(w: &Zoned, hours: i64) -> When {
    When::Zoned(w.saturating_add(hours.hours()))
}

fn to(name: &str, value: impl Into<Value>) -> Parts {
    Parts::from_iter([(name.to_owned(), value.into())])
}

impl Desk {
    fn synced(accounts: &str) -> Desk {
        let d = desk(accounts);
        for a in d.google.addresses() {
            d.round(&a).unwrap();
        }
        d.google.forget_asked();
        d
    }

    fn find(&self, title: &str) -> Vec<Happening> {
        all(&self.book(), title)
    }

    fn spot(&self, title: &str) -> Spot {
        Spot::of(self.find(title).first().unwrap_or_else(|| panic!("no {title}")))
    }

    fn put(&self, act: Result<Act, No>) -> Done {
        self.store.put(&act.unwrap()).unwrap()
    }

    /// A change of one event that has no guests.
    fn alter(&self, title: &str, parts: Parts) -> Done {
        self.put(change::alter(&self.store, &self.spot(title), parts, Which::This, None))
    }

    /// A round later than any deletion waits.
    fn go(&self, account: &str) -> usize {
        self.at(account, clock::seconds() + 60).unwrap().sent
    }

    fn server(&self, c: &CalId, id: &str) -> Value {
        self.google.event(&c.account, &c.id, id).unwrap_or_default()
    }

    /// What the server was asked to change.
    fn writes(&self) -> Vec<String> {
        self.google.asked().into_iter().filter(|a| a.method != "GET").map(|a| format!("{} {}", a.method, a.path)).collect()
    }

    fn held(&self) -> Vec<(Held, String)> {
        self.store.waiting().unwrap().into_iter().map(|w| (w.held, w.why)).collect()
    }
}

#[test]
fn an_edit_shows_at_once_and_outlives_the_program() {
    let d = Desk::synced("one");
    let spot = d.spot("Dentist");
    let start = d.find("Dentist")[0].start.clone();
    d.alter("Dentist", to("when", change::span(&later(&start, 1), &later(&start, 2))));
    assert_eq!(d.find("Dentist")[0].start, start.saturating_add(1.hour()));
    // The program ends before anything was sent.
    let again = Store::open(&d.folder.path().join("datebook")).unwrap();
    assert_eq!(again.waiting().unwrap().len(), 1);
    drop(again);
    assert_eq!(d.server(&spot.calendar, &spot.id)["start"], change::written(&When::Zoned(start.clone())), "nothing went yet");
    assert_eq!(d.go(PRIVATE), 1);
    let there = d.server(&spot.calendar, &spot.id);
    assert_eq!(there["start"], change::written(&later(&start, 1)));
    assert_eq!((text(&there, "summary"), text(&there, "location")), ("Dentist", "Kade 12"), "the rest is as it was");
    assert!(d.store.waiting().unwrap().is_empty());
    assert_eq!(d.find("Dentist")[0].start, start.saturating_add(1.hour()));
    // Every change says who gets mail.
    assert!(d.writes().iter().all(|w| w.contains("sendUpdates=none")), "{:?}", d.writes());
}

/// Google leaves an empty list of reminders out of its answer, which is no
/// change by anyone else.
#[test]
fn no_reminders_is_no_clash() {
    let d = Desk::synced("one");
    let none = change::reminders(Some(&[]));
    d.alter("Dentist", to("reminders", none.clone()));
    assert_eq!(d.go(PRIVATE), 1);
    assert_eq!(d.alter("Dentist", to("reminders", none)).act.len(), 0, "it has none already");
    d.alter("Dentist", to("reminders", change::reminders(Some(&[30, 5]))));
    // Undone and done again before anything is sent.
    let done = d.alter("Dentist", to("reminders", change::reminders(Some(&[5]))));
    d.store.take_back(&done).unwrap();
    d.go(PRIVATE);
    assert_eq!(d.held(), []);
    let spot = d.spot("Dentist");
    assert_eq!(d.server(&spot.calendar, &spot.id)["reminders"]["overrides"].as_array().map(Vec::len), Some(2));
}

#[test]
fn a_new_event_whose_answer_is_lost_is_made_once() {
    let d = Desk::synced("one");
    let act = Draft { title: "Buy a bike".into(), ..Draft::new(main_of(PRIVATE), hour(1, 9), hour(1, 10)) }.act(None);
    d.store.put(&act).unwrap();
    assert_eq!(d.find("Buy a bike").len(), 1);
    d.google.fault(Fault::Cut);
    assert!(d.at(PRIVATE, clock::seconds()).is_err());
    assert_eq!(d.store.waiting().unwrap()[0].tries, 1);
    // An edit made meanwhile goes after it.
    d.alter("Buy a bike", to("location", "Kade 3"));
    assert_eq!(d.go(PRIVATE), 2);
    let made: Vec<Value> = d.google.events(PRIVATE, PRIVATE).into_iter().filter(|e| text(e, "summary") == "Buy a bike").collect();
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(text(&made[0], "location"), "Kade 3");
    assert_eq!(d.writes().iter().filter(|w| w.starts_with("POST")).count(), 1);
    assert_eq!(d.find("Buy a bike").len(), 1);
}

#[test]
fn two_people_at_one_event() {
    let d = Desk::synced("one");
    let spot = d.spot("Dentist");
    let elsewhere = |event: Value| {
        let mut event = event;
        event["id"] = json!(&*spot.id);
        d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": event } }));
    };
    // Different parts: both stay.
    d.alter("Dentist", to("description", "Ask about the crown"));
    elsewhere(json!({ "location": "Kade 14" }));
    assert_eq!(d.go(PRIVATE), 1);
    let there = d.server(&spot.calendar, &spot.id);
    assert_eq!((text(&there, "description"), text(&there, "location")), ("Ask about the crown", "Kade 14"));
    // The same part: the person chooses, and until then sees their own.
    d.alter("Dentist", to("location", "Kade 16"));
    elsewhere(json!({ "location": "Kade 18" }));
    assert_eq!(d.go(PRIVATE), 0);
    assert_eq!(d.held(), [(Held::Clash, r#"{"location":"Kade 18"}"#.to_owned())]);
    assert_eq!(d.find("Dentist")[0].event.place, "Kade 16");
    assert_eq!(text(&d.store.said(&spot.calendar, &spot.id).unwrap().unwrap(), "location"), "Kade 18");
    let n = d.store.waiting().unwrap()[0].n;
    d.store.retry(n, None).unwrap();
    assert_eq!(d.go(PRIVATE), 1);
    assert_eq!(text(&d.server(&spot.calendar, &spot.id), "location"), "Kade 16");
    // And the other way round.
    d.alter("Dentist", to("location", "Kade 20"));
    elsewhere(json!({ "location": "Kade 22" }));
    d.go(PRIVATE);
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    assert_eq!(d.find("Dentist")[0].event.place, "Kade 22");
    assert_eq!(d.go(PRIVATE), 0);
}

#[test]
fn a_deletion_waits_and_a_sync_does_not_bring_it_back() {
    let d = Desk::synced("one");
    let spot = d.spot("Dentist");
    let now = clock::seconds();
    let gone = d.put(change::delete(&d.store, &spot, Which::This, None, now));
    assert!(d.find("Dentist").is_empty());
    d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": { "id": &*spot.id, "location": "Kade 14" } } }));
    assert_eq!(d.at(PRIVATE, now + 5).unwrap().sent, 0);
    assert!(d.find("Dentist").is_empty(), "news from Google doesn't undo it");
    // Taken back in time: Google never hears of it.
    d.store.take_back(&gone).unwrap();
    assert_eq!(d.find("Dentist")[0].event.place, "Kade 14");
    d.go(PRIVATE);
    assert_eq!(d.writes(), Vec::<String>::new());
    // Taken back after it went.
    let gone = d.put(change::delete(&d.store, &spot, Which::This, None, now));
    assert_eq!(d.go(PRIVATE), 1);
    assert_eq!(text(&d.server(&spot.calendar, &spot.id), "status"), "cancelled");
    let again = d.store.take_back(&gone).unwrap();
    assert_eq!(d.find("Dentist").len(), 1);
    assert_eq!(d.go(PRIVATE), 1);
    assert_eq!(text(&d.server(&spot.calendar, &spot.id), "status"), "confirmed");
    assert_eq!(d.find("Dentist")[0].event.place, "Kade 14");
    // And done after all.
    d.store.put(&again.act).unwrap();
    d.go(PRIVATE);
    assert!(d.find("Dentist").is_empty());
    // Google forgot it: made anew from the copy here.
    d.google.tell(&json!({ "vanish": { "account": PRIVATE, "calendar": PRIVATE, "id": &*spot.id } }));
    d.store.put(&vec![again.act[0].inverse()]).unwrap();
    assert_eq!(d.go(PRIVATE), 1);
    assert_eq!(d.find("Dentist").len(), 1);
}

#[test]
fn undo_of_every_kind_of_change() {
    let d = Desk::synced("ordinary");
    let back = |done: &Done, account: &str| {
        let again = d.store.take_back(done).unwrap();
        d.go(account);
        assert_eq!(d.held(), []);
        again
    };
    // Changed, sent, undone, done again.
    let done = d.alter("Dentist", to("summary", "Dentist, Eva’s"));
    d.go(PRIVATE);
    let again = back(&done, PRIVATE);
    assert_eq!((d.find("Dentist").len(), d.find("Dentist, Eva’s").len()), (1, 0));
    d.store.put(&again.act).unwrap();
    d.go(PRIVATE);
    assert_eq!(d.find("Dentist, Eva’s").len(), 1);
    // Made.
    let done = d.store.put(&Draft { title: "Swim".into(), ..Draft::new(main_of(PRIVATE), hour(2, 9), hour(2, 10)) }.act(None)).unwrap();
    d.go(PRIVATE);
    back(&done, PRIVATE);
    assert!(d.find("Swim").is_empty());
    // Moved to another calendar.
    let family = CalId::new(PRIVATE, "family@group.calendar.google.com");
    let done = d.put(change::transfer(&d.store, &d.spot("Call Dad"), &family, None));
    assert_eq!(d.find("Call Dad")[0].event.calendar, family);
    d.go(PRIVATE);
    assert_eq!(d.find("Call Dad")[0].event.calendar, family);
    back(&done, PRIVATE);
    assert_eq!(d.find("Call Dad")[0].event.calendar, main_of(PRIVATE));
    // To another account: made there before it goes here.
    let done = d.put(change::transfer(&d.store, &d.spot("Call Dad"), &main_of(STUDIO), None));
    assert_eq!(d.find("Call Dad").len(), 1);
    assert_eq!(d.go(PRIVATE), 0, "it waits until it is there");
    assert_eq!((d.go(STUDIO), d.go(PRIVATE)), (1, 1));
    assert_eq!(d.find("Call Dad")[0].event.calendar, main_of(STUDIO));
    d.store.take_back(&done).unwrap();
    d.go(PRIVATE);
    d.go(STUDIO);
    assert_eq!(d.find("Call Dad")[0].event.calendar, main_of(PRIVATE));
    // A calendar's own colour.
    let rowing = CalId::new(PRIVATE, "rowing@group.calendar.google.com");
    let colour = |d: &Desk| d.book().calendar(&rowing).unwrap().colour;
    let was = colour(&d);
    let done = d.put(change::list_entry(&d.store, &rowing, to("backgroundColor", "#112233")));
    assert_eq!(colour(&d), [0x11, 0x22, 0x33]);
    d.go(PRIVATE);
    assert_eq!(colour(&d), [0x11, 0x22, 0x33]);
    back(&done, PRIVATE);
    assert_eq!(colour(&d), was);
}

#[test]
fn one_day_of_a_series() {
    let d = Desk::synced("ordinary");
    let days = d.find("Stand-up");
    let day = &days[3];
    let spot = Spot::of(day);
    let calendar = shared();
    d.put(change::alter(&d.store, &spot, to("when", change::span(&later(&day.start, 2), &later(&day.end, 2))), Which::This, None));
    let after = d.find("Stand-up");
    assert_eq!(after.len(), days.len());
    assert!(after.iter().any(|h| h.start == day.start.saturating_add(2.hours())) && !after.iter().any(|h| h.start == day.start));
    // A second change of it goes along with the first.
    let moved = after.iter().find(|h| h.start == day.start.saturating_add(2.hours())).unwrap();
    d.put(change::alter(&d.store, &Spot::of(moved), to("summary", "Late stand-up"), Which::This, None));
    assert_eq!(d.go(STUDIO), 2);
    assert_eq!(d.writes().len(), 1);
    assert_eq!((d.find("Stand-up").len(), d.find("Late stand-up").len()), (days.len() - 1, 1));
    assert_eq!(text(&d.server(&calendar, &spot.id), "recurringEventId"), &*days[0].event.id);
    // And another day goes.
    let done = d.put(change::delete(&d.store, &Spot::of(&days[5]), Which::This, None, clock::seconds()));
    assert_eq!(d.find("Stand-up").len(), days.len() - 2);
    d.go(STUDIO);
    assert_eq!(d.find("Stand-up").len(), days.len() - 2);
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!(d.find("Stand-up").len(), days.len() - 1);
    // The whole series goes, and its changed day with it.
    let done = d.put(change::delete(&d.store, &Spot::of(&days[0]), Which::All, None, clock::seconds()));
    assert_eq!((d.find("Stand-up").len(), d.find("Late stand-up").len()), (0, 0));
    d.go(STUDIO);
    assert_eq!((d.find("Stand-up").len(), d.find("Late stand-up").len()), (0, 0));
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!((d.find("Stand-up").len(), d.find("Late stand-up").len()), (days.len() - 1, 1));
}

#[test]
fn from_one_day_on() {
    let d = Desk::synced("ordinary");
    let days = d.find("Stand-up");
    let (n, day) = (days.len(), &days[7]);
    // A day after it was changed by itself: the new series has none of
    // that, as Google does it.
    d.put(change::alter(&d.store, &Spot::of(&days[9]), to("location", "Roof"), Which::This, None));
    d.go(STUDIO);
    d.google.forget_asked();
    let done = d.put(change::alter(&d.store, &Spot::of(day), to("when", change::span(&later(&day.start, 1), &later(&day.end, 1))), Which::Following, None));
    let check = |d: &Desk| {
        let after = d.find("Stand-up");
        assert_eq!(after.len(), n);
        for (a, b) in after.iter().zip(&days) {
            assert_eq!(a.start, if b.start < day.start { b.start.clone() } else { b.start.saturating_add(1.hour()) });
        }
        assert!(after.iter().all(|h| h.event.place.is_empty()));
    };
    check(&d);
    assert_eq!(d.go(STUDIO), 2);
    check(&d);
    // First the new one, then the end of the old one.
    let writes = d.writes();
    assert!(writes[0].starts_with("POST") && writes[1].starts_with("PATCH") && writes.len() == 2, "{writes:?}");
    let old = d.server(&shared(), &days[0].event.id);
    assert!(old["recurrence"][0].as_str().unwrap().contains(";UNTIL="), "{old}");
    // Undone: one series again.
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    let back = d.find("Stand-up");
    assert_eq!(back.iter().map(|h| &h.start).collect::<Vec<_>>(), days.iter().map(|h| &h.start).collect::<Vec<_>>());
    assert!(!d.server(&shared(), &days[0].event.id)["recurrence"][0].as_str().unwrap().contains("UNTIL"));
    assert_eq!(back.iter().filter(|h| h.event.place == "Roof").count(), 1, "with the day that was changed by itself");
    // Gone from a day on.
    d.put(change::delete(&d.store, &Spot::of(day), Which::Following, None, clock::seconds()));
    assert_eq!(d.find("Stand-up").len(), 7);
    d.go(STUDIO);
    assert_eq!(d.find("Stand-up").len(), 7);
}

/// Google drops what was changed about one day when its series leaves that
/// time, and puts a day that was taken out back (seen on 2026-12-25).
#[test]
fn what_was_changed_about_one_day_is_not_lost() {
    let d = Desk::synced("one");
    let draft = Draft { title: "Choir".into(), repeat: Some("FREQ=WEEKLY;COUNT=6".into()), ..Draft::new(main_of(PRIVATE), hour(1, 19), hour(1, 21)) };
    d.store.put(&draft.act(None)).unwrap();
    d.go(PRIVATE);
    let days = d.find("Choir");
    d.put(change::alter(&d.store, &Spot::of(&days[1]), to("location", "Church"), Which::This, None));
    d.put(change::alter(&d.store, &Spot::of(&days[2]), to("when", change::span(&later(&days[2].start, -5), &later(&days[2].end, -5))), Which::This, None));
    d.put(change::delete(&d.store, &Spot::of(&days[3]), Which::This, None, 0));
    d.go(PRIVATE);
    let look = |d: &Desk| d.find("Choir").iter().map(|h| format!("{} {}", h.start.strftime("%m-%d %H"), h.event.place)).collect::<Vec<_>>();
    let own = look(&d);
    assert_eq!(own.len(), 5);
    // What the days are after a step, at once and when Google has it, and
    // that undo and redo know the way.
    let both = |act: Result<Act, No>, after: &[String]| {
        let mut done = d.put(act);
        for turn in 0..2 {
            assert_eq!(look(&d), after, "at once, {turn}");
            d.go(PRIVATE);
            assert_eq!((look(&d).as_slice(), d.held()), (after, vec![]), "at Google, {turn}");
            done = d.store.take_back(&done).unwrap();
            assert_eq!(look(&d), own, "undone, {turn}");
            d.go(PRIVATE);
            assert_eq!((look(&d), d.held()), (own.clone(), vec![]), "undone at Google, {turn}");
            done = d.store.put(&done.act).unwrap();
        }
        // (Never sent this time.)
        d.store.take_back(&done).unwrap();
        d.go(PRIVATE);
        assert_eq!((look(&d), d.held()), (own.clone(), vec![]));
    };
    let plain = |from: usize, by: i64| -> Vec<String> {
        let moved = days.iter().enumerate().filter(|(i, _)| *i >= from && *i != 3).map(|(_, h)| format!("{} ", h.start.saturating_add(by.hours()).strftime("%m-%d %H")));
        own.iter().take(from).cloned().chain(moved).collect()
    };
    let start = |n: usize, by: i64| to("when", change::span(&later(&days[n].start, by), &later(&days[n].end, by)));
    both(change::alter(&d.store, &Spot::of(&days[0]), start(0, 1), Which::All, None), &plain(0, 1));
    both(change::alter(&d.store, &Spot::of(&days[4]), start(4, 24), Which::All, None), &plain(0, 24));
    both(change::alter(&d.store, &Spot::of(&days[1]), start(1, 1), Which::Following, None), &plain(1, 1));
    both(change::delete(&d.store, &Spot::of(&days[1]), Which::Following, None, 0), &own[..1]);
    both(change::delete(&d.store, &Spot::of(&days[0]), Which::All, None, 0), &[]);
    // A longer evening leaves them as they are.
    d.put(change::alter(&d.store, &Spot::of(&days[0]), to("when", change::span(&later(&days[0].start, 0), &later(&days[0].end, 1))), Which::All, None));
    assert_eq!(look(&d), own);
    d.go(PRIVATE);
    assert_eq!(look(&d), own);
}

#[test]
fn a_series_that_counts_keeps_its_number() {
    let d = Desk::synced("one");
    let draft = Draft { title: "Course".into(), repeat: Some("FREQ=WEEKLY;COUNT=5".into()), ..Draft::new(main_of(PRIVATE), hour(1, 19), hour(1, 21)) };
    d.store.put(&draft.act(None)).unwrap();
    let days = d.find("Course");
    assert_eq!(days.len(), 5);
    d.put(change::alter(&d.store, &Spot::of(&days[2]), to("summary", "Course in town"), Which::Following, None));
    assert_eq!((d.find("Course").len(), d.find("Course in town").len()), (2, 3));
    d.go(PRIVATE);
    assert_eq!((d.find("Course").len(), d.find("Course in town").len()), (2, 3));
    // All of them to another evening.
    let town = d.find("Course in town");
    let to_when = change::span(&later(&town[1].start, 24), &later(&town[1].end, 24));
    d.put(change::alter(&d.store, &Spot::of(&town[1]), to("when", to_when), Which::All, None));
    let moved = d.find("Course in town");
    assert_eq!(moved.iter().map(|h| h.start.weekday()).collect::<Vec<_>>(), [jiff::civil::Weekday::Wednesday; 3]);
    d.go(PRIVATE);
    assert_eq!(d.find("Course in town").len(), 3);
}

#[test]
fn a_day_that_its_series_lost() {
    let d = Desk::synced("one");
    let calendar = main_of(PRIVATE);
    let draft = Draft { title: "Course".into(), repeat: Some("FREQ=WEEKLY;COUNT=5".into()), ..Draft::new(calendar.clone(), hour(1, 19), hour(1, 21)) };
    d.store.put(&draft.act(None)).unwrap();
    d.go(PRIVATE);
    let days = d.find("Course");
    let last = Spot::of(&days[4]);
    let series = last.day.as_ref().expect("a day of a series").0.clone();
    let last_id = format!("{series}_{}", days[4].start.timestamp().strftime("%Y%m%dT%H%M%SZ"));
    assert!(d.google.event(PRIVATE, PRIVATE, &last_id).is_some());
    // Another program makes it a series of three.
    let mut shorter = d.server(&calendar, &series);
    shorter["recurrence"] = json!(["RRULE:FREQ=WEEKLY;COUNT=3"]);
    d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": shorter } }));
    assert!(d.google.event(PRIVATE, PRIVATE, &last_id).is_none(), "Google doesn't know a day that isn't there");
    // What was changed here meanwhile stays, with the reason.
    d.put(change::alter(&d.store, &last, to("summary", "The last evening"), Which::This, None));
    d.go(PRIVATE);
    assert_eq!(d.held(), [(Held::Refused, "Google doesn’t have this event any more.".to_owned())]);
}

#[test]
fn nobody_gets_mail_by_accident() {
    let d = Desk::synced("ordinary");
    let guest = |a: &str| json!({ "add": [change::guest(a, "")] });
    // Without a word on who may hear of it, nothing leaves.
    d.alter("Budget with Mona", to("location", "Room 2"));
    assert_eq!(d.go(STUDIO), 0);
    assert_eq!(d.held(), [(Held::Asks, String::new())]);
    assert_eq!((d.writes().len(), d.google.mail().len()), (0, 0));
    d.store.retry(d.store.waiting().unwrap()[0].n, Some(Mail::Nobody)).unwrap();
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (1, 0));
    // An event without guests that gets one.
    d.alter("Interview", to("guests", guest("eva@harbour.example")));
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (0, 0));
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    // Deleting, moving, and one's own colour.
    let spot = d.spot("Budget with Mona");
    d.put(change::delete(&d.store, &spot, Which::This, None, 0));
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (0, 0));
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    d.put(change::transfer(&d.store, &spot, &shared(), None));
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (0, 0));
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    d.alter("Budget with Mona", to("colorId", "7"));
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (1, 0));
    assert_eq!(d.put(change::copy(&d.store, &spot, &Parts::new(), &main_of(STUDIO))).act.len(), 1);
    assert_eq!((d.go(STUDIO), d.google.mail().len()), (1, 0), "a copy has no guests");
    // Said, and then they do.
    d.put(change::alter(&d.store, &spot, to("location", "Room 3"), Which::This, Some(Mail::All)));
    d.go(STUDIO);
    let mail = d.google.mail();
    assert_eq!((mail.len(), &*mail[0].to, &*mail[0].kind), (1, "mona@harbour.example", "change"));
    assert!(mail.iter().all(|m| !m.unasked));
    // Every request that ever left said so itself.
    assert!(d.writes().iter().all(|w| w.contains("sendUpdates=all") || w.contains("sendUpdates=none")), "{:?}", d.writes());
}

#[test]
fn an_answer_goes_to_who_invited() {
    let d = Desk::synced("ordinary");
    let spot = d.spot("Walk with Joost");
    d.put(change::reply(&d.store, &spot, Reply::Yes, "I’ll bring coffee", Which::This));
    assert_eq!(d.find("Walk with Joost")[0].event.reply, Some(Reply::Yes));
    assert_eq!(d.go(STUDIO), 1);
    let there = d.server(&spot.calendar, &spot.id);
    let mine = there["attendees"].as_array().unwrap().iter().find(|g| g["self"] == true).unwrap();
    assert_eq!((text(mine, "responseStatus"), text(mine, "comment")), ("accepted", "I’ll bring coffee"));
    assert_eq!(there["attendees"][1]["responseStatus"], "accepted", "Joost’s own answer stays");
    let mail = d.google.mail();
    assert_eq!((mail.len(), &*mail[0].to, &*mail[0].kind), (1, "joost@harbour.example", "answer"));
    // Someone else's event can't be changed, and Google's words stay with
    // the change.
    d.put(change::alter(&d.store, &spot, to("summary", "Run with Joost"), Which::This, Some(Mail::Nobody)));
    assert_eq!(d.go(STUDIO), 0);
    assert_eq!(d.held()[0].0, Held::Refused);
    // What comes after it on the same event waits, and other events go on.
    d.put(change::reply(&d.store, &spot, Reply::Maybe, "", Which::This));
    d.alter("Interview", to("location", "Room 5"));
    assert_eq!(d.go(STUDIO), 1);
    assert_eq!(d.store.waiting().unwrap().len(), 2);
    d.store.discard(d.store.waiting().unwrap()[0].n).unwrap();
    assert_eq!(d.go(STUDIO), 1);
    assert_eq!(d.find("Walk with Joost")[0].event.reply, Some(Reply::Maybe));
}

#[test]
fn an_invitation_comes_to_the_other_account() {
    let d = Desk::synced("ordinary");
    let draft = Draft { title: "Both of us".into(), guests: vec![(STUDIO.into(), String::new())], meet: true, ..Draft::new(main_of(PRIVATE), hour(3, 9), hour(3, 10)) };
    d.store.put(&draft.act(Some(Mail::All))).unwrap();
    d.go(PRIVATE);
    d.go(STUDIO);
    let h = &d.find("Both of us")[0];
    assert_eq!((h.also.len(), h.event.video.is_some()), (1, true), "one event, in two calendars");
    let theirs = h.copies().find(|e| *e.calendar.account == *STUDIO).unwrap();
    assert_eq!(theirs.reply, Some(Reply::Waiting));
    let spot = Spot { calendar: theirs.calendar.clone(), id: theirs.id.clone(), day: None };
    d.put(change::reply(&d.store, &spot, Reply::No, "", Which::This));
    d.go(STUDIO);
    d.go(PRIVATE);
    let mine = d.server(&main_of(PRIVATE), &theirs.id);
    assert!(mine["attendees"].as_array().unwrap().iter().any(|g| g["email"] == STUDIO && g["responseStatus"] == "declined"), "{mine}");
}

/// The private account invites the studio's, which sees it.
fn invited(d: &Desk, title: &str, repeat: Option<&str>) {
    let draft = Draft { title: title.into(), guests: vec![(STUDIO.into(), String::new())], repeat: repeat.map(str::to_owned), ..Draft::new(main_of(PRIVATE), hour(8, 9), hour(8, 10)) };
    d.store.put(&draft.act(Some(Mail::Nobody))).unwrap();
    d.go(PRIVATE);
    d.go(STUDIO);
}

/// The studio's answers to an event, as one of the two has them.
fn answers(d: &Desk, account: &str, title: &str) -> Vec<(Reply, String)> {
    let one = |h: &Happening| h.copies().find(|e| *e.calendar.account == *account).and_then(|e| e.guests.iter().find(|g| g.address == STUDIO)).map(|g| (g.reply, g.note.clone()));
    d.find(title).iter().filter_map(one).collect()
}

/// A day of the studio's copy.
fn copy_of(d: &Desk, title: &str, n: usize) -> Spot {
    let h = d.find(title).into_iter().filter(|h| h.copies().any(|e| *e.calendar.account == *STUDIO)).nth(n).unwrap();
    Spot::of(&Happening { event: h.copies().find(|e| *e.calendar.account == *STUDIO).unwrap().clone(), also: Vec::new(), ..h.clone() })
}

/// Google brings what a guest removed back by an answer, and by nothing
/// else (2026-12-25).
#[test]
fn a_guest_gets_back_what_they_removed() {
    let d = Desk::synced("ordinary");
    invited(&d, "Tasting", None);
    let before = [(Reply::Waiting, ""), (Reply::Yes, "I’ll bring bread"), (Reply::Maybe, ""), (Reply::No, "In Paris")];
    for (n, (reply, note)) in before.into_iter().enumerate() {
        if n > 0 {
            d.put(change::reply(&d.store, &copy_of(&d, "Tasting", 0), reply, note, Which::This));
            d.go(STUDIO);
        }
        let done = d.put(change::delete(&d.store, &copy_of(&d, "Tasting", 0), Which::This, Some(Mail::All), clock::seconds()));
        d.go(STUDIO);
        d.go(PRIVATE);
        assert_eq!((answers(&d, STUDIO, "Tasting"), answers(&d, PRIVATE, "Tasting")), (vec![], vec![(Reply::No, String::new())]), "the host hears that");
        d.google.forget_asked();
        let mail = d.google.mail().len();
        let again = d.store.take_back(&done).unwrap();
        d.go(STUDIO);
        d.go(PRIVATE);
        assert_eq!(d.held(), []);
        let was = vec![(reply, note.to_owned())];
        assert_eq!((answers(&d, STUDIO, "Tasting"), answers(&d, PRIVATE, "Tasting")), (was.clone(), was), "back after {reply:?}");
        assert_eq!(d.google.mail().len() - mail, 1, "and one mail says so");
        // Once more, and back again.
        let twice = d.store.put(&again.act).unwrap();
        d.go(STUDIO);
        d.go(PRIVATE);
        assert_eq!((answers(&d, STUDIO, "Tasting"), answers(&d, PRIVATE, "Tasting")), (vec![], vec![(Reply::No, String::new())]));
        d.store.take_back(&twice).unwrap();
        d.go(STUDIO);
        assert_eq!(answers(&d, STUDIO, "Tasting"), [(reply, note.to_owned())]);
    }
}

#[test]
fn a_guest_removes_a_day_or_a_series() {
    let d = Desk::synced("ordinary");
    invited(&d, "Choir", Some("FREQ=WEEKLY;COUNT=4"));
    let (yes, no, waiting) = ((Reply::Yes, String::new()), (Reply::No, "In Paris".to_owned()), (Reply::Waiting, String::new()));
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 2), Reply::No, "In Paris", Which::This));
    d.go(STUDIO);
    let all = vec![waiting.clone(), waiting.clone(), no.clone(), waiting.clone()];
    assert_eq!(answers(&d, STUDIO, "Choir"), all);
    for which in [Which::This, Which::All] {
        let done = d.put(change::delete(&d.store, &copy_of(&d, "Choir", 1), which, Some(Mail::All), clock::seconds()));
        d.go(STUDIO);
        d.go(PRIVATE);
        assert_eq!(answers(&d, STUDIO, "Choir").len(), if which == Which::This { 3 } else { 0 });
        d.store.take_back(&done).unwrap();
        d.go(STUDIO);
        d.go(PRIVATE);
        assert_eq!(d.held(), []);
        assert_eq!((answers(&d, STUDIO, "Choir"), answers(&d, PRIVATE, "Choir")), (all.clone(), all.clone()), "{which:?}");
    }
    // Only its own host can end it or split it.
    let spot = copy_of(&d, "Choir", 1);
    assert_eq!(change::delete(&d.store, &spot, Which::Following, Some(Mail::All), 0).unwrap_err(), No::Rule);
    assert_eq!(change::alter(&d.store, &spot, to("colorId", "5"), Which::Following, None).unwrap_err(), No::Rule);
    d.put(change::reply(&d.store, &spot, Reply::Yes, "", Which::Following));
    assert_eq!(answers(&d, STUDIO, "Choir"), vec![yes; 4], "an answer is for all");
}

/// An answer for a whole series replaces those of its days, at Google and
/// here at once. Undo has them.
#[test]
fn an_answer_for_all_is_for_every_day() {
    let d = Desk::synced("ordinary");
    invited(&d, "Choir", Some("FREQ=WEEKLY;COUNT=4"));
    let of = |r: Reply, note: &str| (r, note.to_owned());
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 1), Reply::No, "In Paris", Which::This));
    d.go(STUDIO);
    let before = answers(&d, STUDIO, "Choir");
    assert_eq!(before, [of(Reply::Waiting, ""), of(Reply::No, "In Paris"), of(Reply::Waiting, ""), of(Reply::Waiting, "")]);
    d.google.forget_asked();
    let done = d.put(change::reply(&d.store, &copy_of(&d, "Choir", 0), Reply::Yes, "", Which::All));
    let after = vec![of(Reply::Yes, ""); 4];
    assert_eq!(answers(&d, STUDIO, "Choir"), after, "before it goes");
    d.go(STUDIO);
    d.go(PRIVATE);
    assert_eq!((answers(&d, STUDIO, "Choir"), answers(&d, PRIVATE, "Choir"), d.writes().len()), (after.clone(), after.clone(), 1), "Google does the day itself");
    let again = d.store.take_back(&done).unwrap();
    assert_eq!(answers(&d, STUDIO, "Choir"), before);
    d.go(STUDIO);
    d.go(PRIVATE);
    assert_eq!((answers(&d, STUDIO, "Choir"), answers(&d, PRIVATE, "Choir")), (before.clone(), before));
    let done = d.store.put(&again.act).unwrap();
    d.go(STUDIO);
    assert_eq!(answers(&d, STUDIO, "Choir"), after);
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!(answers(&d, STUDIO, "Choir")[1], of(Reply::No, "In Paris"));
    // The series says Yes and one day No: Yes for all is for that day.
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 0), Reply::Yes, "", Which::All));
    d.go(STUDIO);
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 3), Reply::No, "", Which::This));
    d.go(STUDIO);
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 3), Reply::Yes, "", Which::All));
    d.go(STUDIO);
    assert_eq!((answers(&d, STUDIO, "Choir"), d.held()), (after, vec![]));
}

/// An answer that another program mailed: the calendar says it too, and
/// Google mails nobody.
#[test]
fn an_answer_that_was_mailed_is_kept_without_mail() {
    let d = Desk::synced("ordinary");
    let zone = clock::now().time_zone().clone();
    let of = |r: Reply, note: &str| (r, note.to_owned());
    let uid = |title: &str| d.find(title)[0].event.uid.to_string();
    let find = |uid: &str, who: Option<&str>, at: Option<&When>| invited::find(&d.book(), uid, who, at, &zone);
    let give = |f: &Found, r: Reply, note: Option<&str>| change::reply_as(&d.store, &f.spot, r, note, f.which, Mail::Nobody);
    let quiet = || d.writes().iter().all(|w| w.contains("sendUpdates=none")) && !d.writes().is_empty();

    // An event that happens once. The host isn't asked, and nobody else has it.
    invited(&d, "Tasting", None);
    let tasting = uid("Tasting");
    assert_eq!(find("someone@elsewhere", None, None).unwrap_err(), Miss::Nowhere);
    assert_eq!(find(&tasting, Some(PRIVATE), None).unwrap_err(), Miss::Uninvited);
    assert_eq!(find(&tasting, Some("else@example.com"), None).unwrap_err(), Miss::Nowhere);
    assert_eq!(find(&tasting, None, None).unwrap().spot.calendar, main_of(STUDIO));
    let f = find(&tasting, Some(&STUDIO.to_uppercase()), None).unwrap();
    d.google.forget_asked();
    d.put(give(&f, Reply::Maybe, Some("In at ten")));
    d.go(STUDIO);
    d.go(PRIVATE);
    assert_eq!((answers(&d, STUDIO, "Tasting"), answers(&d, PRIVATE, "Tasting")), (vec![of(Reply::Maybe, "In at ten")], vec![of(Reply::Maybe, "In at ten")]));
    assert!(quiet(), "{:?}", d.writes());
    // The note stays until there is another. The same answer again is none.
    d.put(give(&f, Reply::Yes, None));
    d.go(STUDIO);
    assert_eq!(answers(&d, STUDIO, "Tasting"), [of(Reply::Yes, "In at ten")]);
    assert_eq!(give(&f, Reply::Yes, None), Ok(Vec::new()));
    assert_eq!(give(&f, Reply::Yes, Some("In at ten")), Ok(Vec::new()));
    // At its own start it is found too, and at no other.
    let at = d.find("Tasting")[0].start.clone();
    assert!(find(&tasting, Some(STUDIO), Some(&When::Zoned(at.with_time_zone(TimeZone::UTC)))).is_ok());
    assert_eq!(find(&tasting, Some(STUDIO), Some(&later(&at, 1))).unwrap_err(), Miss::Nowhere);

    // One day of a series, asked in another zone, wherever it went since.
    invited(&d, "Choir", Some("FREQ=WEEKLY;COUNT=4"));
    let choir = uid("Choir");
    let days: Vec<Zoned> = d.find("Choir").iter().map(|h| h.start.clone()).collect();
    let utc = |n: usize| When::Zoned(days[n].with_time_zone(TimeZone::UTC));
    let host = Spot::of(&d.find("Choir").into_iter().map(|h| Happening { event: h.copies().find(|e| *e.calendar.account == *PRIVATE).unwrap().clone(), also: Vec::new(), ..h.clone() }).nth(2).unwrap());
    d.put(change::alter(&d.store, &host, to("when", change::span(&later(&days[2], 3), &later(&days[2], 4))), Which::This, Some(Mail::Nobody)));
    d.go(PRIVATE);
    d.go(STUDIO);
    d.google.forget_asked();
    d.put(give(&find(&choir, Some(STUDIO), Some(&utc(1))).unwrap(), Reply::No, Some("In Paris")));
    d.put(give(&find(&choir, Some(STUDIO), Some(&utc(2))).unwrap(), Reply::Maybe, None));
    d.go(STUDIO);
    assert_eq!(answers(&d, STUDIO, "Choir"), [of(Reply::Waiting, ""), of(Reply::No, "In Paris"), of(Reply::Maybe, ""), of(Reply::Waiting, "")]);
    assert!(quiet(), "{:?}", d.writes());
    // Not when it is now, on no other day, and on no day after the last.
    for wrong in [later(&days[2], 3), later(&days[1], 24), later(&days[3], 7 * 24), When::Date(days[1].date())] {
        assert_eq!(find(&choir, Some(STUDIO), Some(&wrong)).unwrap_err(), Miss::Nowhere, "{wrong:?}");
    }

    // All of it: also the days with an answer of their own, whose notes
    // stay, and also when the first day says so already.
    d.put(give(&find(&choir, Some(STUDIO), Some(&utc(0))).unwrap(), Reply::Yes, None));
    d.go(STUDIO);
    let all = find(&choir, Some(STUDIO), None).unwrap();
    assert_eq!(all.which, Which::All);
    d.put(give(&all, Reply::Yes, None));
    let after = [of(Reply::Yes, ""), of(Reply::Yes, "In Paris"), of(Reply::Yes, ""), of(Reply::Yes, "")];
    assert_eq!(answers(&d, STUDIO, "Choir"), after, "before it goes");
    d.go(STUDIO);
    d.go(PRIVATE);
    assert_eq!((answers(&d, STUDIO, "Choir"), answers(&d, PRIVATE, "Choir"), d.held()), (after.to_vec(), after.to_vec(), vec![]));
    assert!(quiet(), "{:?}", d.writes());
    assert_eq!(give(&all, Reply::Yes, None), Ok(Vec::new()));

    // A day that the host took out has nothing to answer.
    d.put(change::delete(&d.store, &host, Which::This, Some(Mail::Nobody), 0));
    d.go(PRIVATE);
    d.go(STUDIO);
    assert_eq!((find(&choir, Some(STUDIO), Some(&utc(2))).unwrap_err(), d.find("Choir").len()), (Miss::Nowhere, 3));
    assert!(d.google.mail().is_empty(), "nobody was mailed");
}

/// The mail came to another address of the account. Google marks that one
/// as the person's own.
#[test]
fn an_answer_for_another_address_of_the_account() {
    let d = Desk::synced("ordinary");
    let host = json!({ "email": "eva@elsewhere.example", "displayName": "Eva" });
    let event = json!({ "id": "tasting", "iCalUID": "one@elsewhere.example", "summary": "Tasting", "start": change::written(&hour(8, 9)), "end": change::written(&hour(8, 10)), "organizer": host,
        "attendees": [host, { "email": "info@harbour.example", "self": true, "responseStatus": "needsAction" }] });
    d.google.tell(&json!({ "put": { "account": STUDIO, "calendar": STUDIO, "event": event } }));
    d.go(STUDIO);
    let zone = clock::now().time_zone().clone();
    let find = |who: &str| invited::find(&d.book(), "one@elsewhere.example", Some(who), None, &zone);
    let f = find("Info@harbour.example").unwrap();
    assert_eq!((f.spot.calendar.clone(), find(STUDIO).unwrap().spot), (main_of(STUDIO), f.spot.clone()));
    // (Eva is a guest of it too, and no address of this person.)
    for other in ["eva@elsewhere.example", "mona@harbour.example", PRIVATE] {
        assert_eq!(find(other).unwrap_err(), Miss::Nowhere, "{other}");
    }
    d.put(change::reply_as(&d.store, &f.spot, Reply::Yes, None, f.which, Mail::Nobody));
    d.go(STUDIO);
    let there = d.server(&main_of(STUDIO), "tasting");
    let said: Vec<&str> = there["attendees"].as_array().unwrap().iter().filter(|g| text(g, "email") == "info@harbour.example").map(|g| text(g, "responseStatus")).collect();
    assert_eq!((said, d.held(), d.google.mail().len()), (vec!["accepted"], vec![], 0));
}

/// An answer for all, given on a day that has that very answer by itself,
/// is for the others all the same.
#[test]
fn an_answer_for_all_from_a_day_that_has_it_already() {
    let d = Desk::synced("ordinary");
    invited(&d, "Choir", Some("FREQ=WEEKLY;COUNT=4"));
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 1), Reply::Yes, "", Which::This));
    d.go(STUDIO);
    d.put(change::reply(&d.store, &copy_of(&d, "Choir", 1), Reply::Yes, "", Which::All));
    assert_eq!(answers(&d, STUDIO, "Choir"), vec![(Reply::Yes, String::new()); 4]);
}

#[test]
fn read_only_sends_no_change() {
    let d = Desk::synced("one");
    d.store.set_meta(READ_ONLY, "yes").unwrap();
    d.alter("Dentist", to("location", "Kade 16"));
    assert_eq!(d.go(PRIVATE), 0);
    assert_eq!((d.writes().len(), d.held()), (0, vec![(Held::Waits, String::new())]));
    d.store.set_meta(READ_ONLY, "no").unwrap();
    assert_eq!(d.go(PRIVATE), 1);
}

#[test]
fn without_a_connection_everything_waits_in_order() {
    let d = Desk::synced("one");
    d.google.always(PRIVATE, "/events", Fault::Status(503, String::new()));
    d.alter("Dentist", to("location", "Kade 16"));
    d.store.put(&Draft { title: "Swim".into(), ..Draft::new(main_of(PRIVATE), hour(2, 9), hour(2, 10)) }.act(None)).unwrap();
    d.alter("Swim", to("location", "Zuiderbad"));
    assert!(d.at(PRIVATE, clock::seconds()).is_err());
    assert_eq!(d.store.waiting().unwrap().iter().map(|w| w.tries).collect::<Vec<_>>(), [1, 0, 0]);
    d.google.clear_faults();
    assert_eq!(d.go(PRIVATE), 3);
    // A new event and its edits go as one.
    assert_eq!(d.writes().iter().filter(|w| w.starts_with("PATCH")).count(), 1);
    assert_eq!(d.find("Swim")[0].event.place, "Zuiderbad");
}

#[test]
fn no_token_is_written_anywhere() {
    let d = Desk::synced("ordinary");
    d.alter("Dentist", to("location", "Kade 16"));
    d.go(PRIVATE);
    assert!(d.google.asked().iter().all(|a| a.clean), "a token stands in its header alone");
    for f in std::fs::read_dir(d.folder.path().join("datebook")).unwrap() {
        let read = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!read.windows(14).any(|w| w == b"standin-access" || w == b"standin-refres"));
    }
}

#[test]
fn a_new_event_of_whole_days_takes_no_time() {
    let d = Desk::synced("one");
    let today = clock::now().date();
    d.store.put(&Draft { title: "Holiday".into(), ..Draft::new(main_of(PRIVATE), When::Date(today), When::Date(today.saturating_add(1.days()))) }.act(None)).unwrap();
    d.store.put(&Draft { title: "Swim".into(), ..Draft::new(main_of(PRIVATE), hour(2, 9), hour(2, 10)) }.act(None)).unwrap();
    d.go(PRIVATE);
    assert!(d.find("Holiday")[0].event.free);
    assert!(!d.find("Swim")[0].event.free);
}

/// Focus time, an absence and a place to work are made as Google wants
/// them, change and come back.
#[test]
fn focus_time_and_the_like() {
    let d = Desk::synced("ordinary");
    let zone = clock::now().time_zone().clone();
    let make = |title: &str, a: When, b: When, kind: Kind, g: &Guard, w: &Work| {
        let mut e = Draft { title: title.into(), ..Draft::new(main_of(STUDIO), a, b) }.event();
        status::shape(&mut e, kind, g, w, &zone);
        d.put(Ok(change::make(&main_of(STUDIO), e, None)));
    };
    let When::Zoned(day) = hour(9, 9) else { panic!() };
    let (on, next) = (day.date(), day.date().saturating_add(2.days()));
    let guard = Guard { decline: Decline::New, words: "Back on Friday.".into(), quiet: true };
    make("Deep work", hour(9, 9), hour(9, 11), Kind::Focus, &guard, &Work::Home);
    make("Away", When::Date(on), When::Date(next), Kind::OutOfOffice, &guard, &Work::Home);
    make("Office", When::Date(on), When::Date(next), Kind::Place, &guard, &Work::Office(String::new()));
    d.go(STUDIO);
    assert_eq!(d.held(), []);
    let by = |calendar: &str, title: &str| d.google.events(STUDIO, calendar).into_iter().find(|e| text(e, "summary") == title).unwrap_or_else(|| panic!("no {title}"));
    let at = |title: &str| by(STUDIO, title);
    assert_eq!(at("Deep work")["focusTimeProperties"], json!({ "autoDeclineMode": "declineOnlyNewConflictingInvitations", "declineMessage": "Back on Friday.", "chatStatus": "doNotDisturb" }));
    let away = d.find("Away");
    assert_eq!((away.len(), away[0].all_day, away[0].first_day(), away[0].last_day(), away[0].event.free), (1, true, on, on.tomorrow().unwrap(), false));
    let office = d.find("Office");
    assert_eq!((office.len(), office[0].in_hours(), office[0].event.work.clone()), (2, false, Some(Work::Office(String::new()))));

    // Another place for one of the days, and back.
    let spot = Spot::of(&office[1]);
    let done = d.put(change::alter(&d.store, &spot, Parts::from_iter([("workingLocationProperties".to_owned(), status::work(&Work::Elsewhere("De Kas".into()))), ("summary".to_owned(), json!("De Kas"))]), Which::This, None));
    d.go(STUDIO);
    assert_eq!(at("De Kas")["workingLocationProperties"], json!({ "type": "customLocation", "customLocation": { "label": "De Kas" } }));
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!((d.find("De Kas").len(), d.find("Office").len()), (0, 2));

    // What Google changes in no way becomes another event: a day of a row
    // that goes to another date, whole days that become hours, more days.
    let mut e = Draft { title: "Home".into(), repeat: Some("FREQ=WEEKLY;COUNT=3".into()), ..Draft::new(main_of(STUDIO), When::Date(on), When::Date(on.tomorrow().unwrap())) }.event();
    status::shape(&mut e, Kind::Place, &guard, &Work::Home, &zone);
    d.put(Ok(change::make(&main_of(STUDIO), e, None)));
    d.go(STUDIO);
    let days = |d: &Desk| d.find("Home").iter().map(|h| (h.first_day().since(on).unwrap().get_days(), h.all_day)).collect::<Vec<_>>();
    assert_eq!(days(&d), [(0, true), (7, true), (14, true)]);
    let when = |a: When, b: When| Parts::from_iter([("when".to_owned(), change::span(&a, &b))]);
    let date = |n: i64| When::Date(on.saturating_add(n.days()));
    let home = d.find("Home");
    let done = d.put(change::alter(&d.store, &Spot::of(&home[1]), when(date(8), date(9)), Which::This, None));
    d.go(STUDIO);
    assert_eq!((d.held(), days(&d)), (vec![], vec![(0, true), (8, true), (14, true)]));
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!(days(&d), [(0, true), (7, true), (14, true)]);
    // One day elsewhere, and one that goes.
    let done = d.put(change::alter(&d.store, &Spot::of(&d.find("Home")[2]), Parts::from_iter([("workingLocationProperties".to_owned(), status::work(&Work::Elsewhere("Library".into()))), ("summary".to_owned(), json!("Library"))]), Which::This, None));
    let gone = d.put(change::delete(&d.store, &Spot::of(&d.find("Home")[0]), Which::This, None, 0));
    _ = d.at(STUDIO, clock::seconds() + 60);
    assert_eq!((d.held(), days(&d), d.find("Library").len()), (vec![], vec![(7, true)], 1));
    d.store.take_back(&gone).unwrap();
    d.store.take_back(&done).unwrap();
    d.go(STUDIO);
    assert_eq!((d.held(), days(&d), d.find("Library").len()), (vec![], vec![(0, true), (7, true), (14, true)], 0));
    d.put(change::alter(&d.store, &Spot::of(&d.find("Home")[0]), when(hour(9, 9), hour(9, 12)), Which::All, None));
    d.go(STUDIO);
    assert_eq!((d.held(), days(&d)), (vec![], vec![(0, false), (7, false), (14, false)]));
    d.put(change::alter(&d.store, &Spot::of(d.find("De Kas").first().unwrap_or(&d.find("Office")[0])), when(date(0), date(4)), Which::This, None));
    d.go(STUDIO);
    assert_eq!((d.held(), d.find("Office").len()), (vec![], 5));

    // Over a day, focus time can't be quiet.
    d.put(change::alter(&d.store, &d.spot("Deep work"), when(hour(9, 9), hour(11, 9)), Which::This, None));
    d.go(STUDIO);
    assert_eq!((d.held(), text(&at("Deep work")["focusTimeProperties"], "chatStatus").to_owned()), (vec![], "available".to_owned()));

    // A copy in another calendar is an ordinary event.
    let spot = d.spot("Deep work");
    d.put(change::copy(&d.store, &spot, &Parts::new(), &shared()));
    d.go(STUDIO);
    let copy = by(SHARED, "Deep work");
    assert_eq!((text(&copy, "eventType"), copy.get("focusTimeProperties")), ("default", None));
}

/// The blocks in the studio's calendar, with when they are.
fn blocks(d: &Desk) -> Vec<String> {
    all(&d.book(), "Busy").iter().map(|h| h.start.strftime("%a %H:%M").to_string()).collect()
}

#[test]
fn a_private_event_is_a_busy_block_at_work() {
    let d = Desk::synced("ordinary");
    let studio = main_of(STUDIO);
    let later_now = || clock::seconds() + 60;
    let both = |d: &Desk| {
        _ = d.at(PRIVATE, later_now()).unwrap();
        _ = d.at(STUDIO, later_now()).unwrap();
    };
    let h = d.find("Dentist")[0].clone();
    let spot = Spot::of(&h);
    assert!(busy::may(&h.event) && busy::blocks(&d.book(), &h.event).is_empty());
    let made = d.put(busy::make(&d.store, &spot, &studio, "Busy", clock::seconds()));
    // They are one event here, and the block isn't seen by itself.
    let h = d.find("Dentist")[0].clone();
    assert_eq!(h.also.iter().map(|e| (e.calendar.clone(), e.title.as_str())).collect::<Vec<_>>(), [(studio.clone(), "Busy")]);
    assert!(blocks(&d).is_empty());
    both(&d);
    let b = busy::blocks(&d.book(), &h.event);
    let there = d.server(&studio, &b[0].id);
    assert_eq!((text(&there, "summary"), text(&there, "visibility"), text(&there, "transparency")), ("Busy", "private", "opaque"));
    assert!(there.get("location").is_none() && there.get("description").is_none() && there.get("attendees").is_none());
    assert!(!there.to_string().contains(&*h.event.uid) && !there.to_string().contains("Dentist"), "it says nothing about the event: {there}");
    assert_eq!(there["reminders"]["useDefault"], false);
    assert_eq!(d.find("Dentist")[0].also.len(), 1, "it is known after the sync too");

    // It goes along, and comes back, in one step.
    let to_when = to("when", change::span(&later(&h.start, 24), &later(&h.end, 24)));
    let step = |d: &Desk, parts: &Parts| {
        let act = change::alter(&d.store, &spot, parts.clone(), Which::This, None).unwrap();
        busy::follow(&d.store, act, &spot, &b, parts, Which::This)
    };
    let moved = d.put(step(&d, &to_when));
    assert_eq!((d.find("Dentist")[0].also.len(), blocks(&d).len()), (1, 0));
    // The block waits for Google to have the event's own change.
    assert_eq!(d.at(STUDIO, later_now()).unwrap().sent, 0);
    both(&d);
    assert_eq!(d.server(&studio, &b[0].id)["start"], d.server(&spot.calendar, &spot.id)["start"]);
    d.store.take_back(&moved).unwrap();
    both(&d);
    assert_eq!(d.find("Dentist")[0].start, h.start);
    assert_eq!((d.find("Dentist")[0].also.len(), blocks(&d).len()), (1, 0));

    // Moved on the phone: the block is by itself, and can be put right.
    d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": { "id": &*spot.id, "start": to_when["when"]["start"], "end": to_when["when"]["end"] } } }));
    both(&d);
    let (book, h) = (d.book(), d.find("Dentist")[0].clone());
    assert_eq!(busy::astray(&book, &h), b);
    let lone = d.find("Busy")[0].clone();
    assert!(matches!(busy::stands(&book, &lone), busy::Stands::Astray(e) if e.title == "Dentist"));
    d.put(busy::correct(&d.store, &Spot::of(&h), &b[0], clock::seconds()));
    let (book, h) = (d.book(), d.find("Dentist")[0].clone());
    assert!(busy::astray(&book, &h).is_empty() && h.also.len() == 1 && blocks(&d).is_empty());

    // It goes with its event.
    let act = change::delete(&d.store, &spot, Which::This, None, clock::seconds()).unwrap();
    let gone = d.put(busy::away(&d.store, act, &spot, &b, Which::This, clock::seconds()));
    assert!(d.find("Dentist").is_empty() && blocks(&d).is_empty());
    d.store.take_back(&gone).unwrap();
    assert_eq!(d.find("Dentist")[0].also.len(), 1);
    // And by itself.
    d.put(busy::remove(&d.store, &b[0], clock::seconds()));
    both(&d);
    assert!(d.find("Dentist")[0].also.is_empty() && busy::blocks(&d.book(), &h.event).is_empty());
    drop(made);
}

#[test]
fn the_block_of_a_series_is_a_series() {
    let d = Desk::synced("ordinary");
    let studio = main_of(STUDIO);
    let today = clock::now().date();
    let sync = || {
        for a in [PRIVATE, STUDIO, PRIVATE, STUDIO] {
            _ = d.at(a, clock::seconds() + 60).unwrap();
        }
    };
    d.put(Ok(Draft { title: "Choir".into(), repeat: Some("FREQ=WEEKLY".into()), ..Draft::new(main_of(PRIVATE), hour(-7, 18), hour(-7, 19)) }.act(None)));
    sync();
    let series = d.find("Choir");
    let bare = |id: &str| id.split('_').next().unwrap_or_default().to_owned();
    let mut ids = vec![bare(&series[0].event.id)];
    let ahead: Vec<&Happening> = series.iter().filter(|h| h.start.date() > today).collect();
    // One day is at another hour, and one is taken out.
    let (changed, out) = (Spot::of(ahead[1]), Spot::of(ahead[2]));
    d.put(change::alter(&d.store, &changed, to("when", change::span(&later(&ahead[1].start, 2), &later(&ahead[1].end, 2))), Which::This, None));
    d.put(change::delete(&d.store, &out, Which::This, None, clock::seconds()));
    sync();
    let of = |d: &Desk, ids: &[String]| d.find("Choir").into_iter().filter(|h| ids.contains(&bare(&h.event.id)) && h.start.date() >= today).collect::<Vec<_>>();
    let n = of(&d, &ids).len();
    let spot = Spot::of(ahead[0]);
    d.put(busy::make(&d.store, &spot, &studio, "Busy", clock::seconds()));
    let whole = |d: &Desk, ids: &[String], said: &str| {
        let of = of(d, ids);
        assert!(of.iter().all(|h| h.also.len() == 1), "{said}: {:?}", of.iter().map(|h| (h.start.to_string(), h.also.len())).collect::<Vec<_>>());
        assert_eq!(blocks(d), [""; 0], "{said}");
    };
    whole(&d, &ids, "at once");
    sync();
    whole(&d, &ids, "at Google");
    assert!(d.held().is_empty(), "{:?}", d.held());

    // One day, all from a day on, and all.
    let b = |d: &Desk, h: &Happening| busy::blocks(&d.book(), &h.event);
    for (which, day, hours) in [(Which::This, 3, 1), (Which::Following, 4, -2), (Which::All, 0, 1)] {
        let h = of(&d, &ids)[day].clone();
        let (spot, blocks) = (Spot::of(&h), b(&d, &h));
        assert_eq!(blocks.len(), 1);
        let parts = to("when", change::span(&later(&h.start, hours), &later(&h.end, hours)));
        let act = change::alter(&d.store, &spot, parts.clone(), which, None).unwrap();
        // (“This and following” makes a series of its own.)
        ids.push(bare(&act[0].event));
        d.put(busy::follow(&d.store, act, &spot, &blocks, &parts, which));
        whole(&d, &ids, &format!("{which:?} at once"));
        sync();
        whole(&d, &ids, &format!("{which:?} at Google"));
        assert!(d.held().is_empty(), "{:?}", d.held());
    }
    assert_eq!(of(&d, &ids).len(), n);
    // The end of it.
    let h = of(&d, &ids)[2].clone();
    let (spot, bs) = (Spot::of(&h), b(&d, &h));
    let act = change::delete(&d.store, &spot, Which::Following, None, clock::seconds()).unwrap();
    d.put(busy::away(&d.store, act, &spot, &bs, Which::Following, clock::seconds()));
    sync();
    whole(&d, &ids, "the end");
}

#[test]
fn a_block_knows_its_event_in_another_calendar() {
    let d = Desk::synced("ordinary");
    let studio = main_of(STUDIO);
    let h = d.find("Dentist")[0].clone();
    let spot = Spot::of(&h);
    d.put(busy::make(&d.store, &spot, &studio, "Busy", clock::seconds()));
    let b = busy::blocks(&d.book(), &h.event);
    // In the calendar where the block is there is no need for it.
    let act = change::transfer(&d.store, &spot, &studio, None).unwrap();
    let step = d.put(busy::moved(&d.store, act, &b, &studio, clock::seconds()));
    assert_eq!((d.find("Dentist").len(), d.find("Dentist")[0].also.len(), blocks(&d).len()), (1, 0, 0));
    d.store.take_back(&step).unwrap();
    // In another account the event has another ID.
    let act = change::transfer(&d.store, &spot, &shared(), None).unwrap();
    d.put(busy::moved(&d.store, act, &b, &shared(), clock::seconds()));
    let h = d.find("Dentist")[0].clone();
    assert_eq!((h.event.calendar.clone(), h.also.len(), blocks(&d).len()), (shared(), 1, 0));
    // A copy of a block stands for nothing.
    d.put(change::copy(&d.store, &Spot { calendar: b[0].calendar.clone(), id: b[0].id.clone(), day: None }, &Parts::new(), &studio));
    assert_eq!(blocks(&d).len(), 1);
    assert!(d.find("Busy")[0].event.block.is_none());
}

/// A series with a day that is otherwise, as a mail program hands it over.
/// It names people, and none of them hears of it.
/// Google makes an event from an email, and lets hardly anything be changed
/// about it. A copy is an event as any other.
#[test]
fn an_event_from_an_email_is_copied_as_an_ordinary_one() {
    let d = Desk::synced("one");
    let event = json!({ "id": "flight1", "summary": "Flight to Oslo", "eventType": change::FROM_EMAIL, "start": change::written(&hour(3, 9)), "end": change::written(&hour(3, 11)) });
    d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": event } }));
    d.round(PRIVATE).unwrap();
    assert!(d.find("Flight to Oslo")[0].event.from_email);
    d.alter("Flight to Oslo", to("colorId", "3"));
    d.alter("Flight to Oslo", to("visibility", "private"));
    d.go(PRIVATE);
    assert_eq!(d.held(), []);
    let there = d.server(&main_of(PRIVATE), "flight1");
    assert_eq!((text(&there, "colorId"), text(&there, "visibility")), ("3", "private"));
    let done = d.put(change::copy(&d.store, &d.spot("Flight to Oslo"), &to("when", change::span(&hour(4, 9), &hour(4, 11))), &main_of(PRIVATE)));
    d.go(PRIVATE);
    assert_eq!(d.held(), []);
    let id = &done.act[0].event;
    assert_eq!(text(&d.server(&main_of(PRIVATE), id), "eventType"), "default");
    let copy = d.find("Flight to Oslo").into_iter().find(|h| *h.event.id == **id).unwrap();
    d.put(change::alter(&d.store, &Spot::of(&copy), to("summary", "Train to Oslo"), Which::This, None));
    d.go(PRIVATE);
    assert_eq!((d.held(), d.find("Train to Oslo").len()), (vec![], 1));
}

/// Datebook doesn't show them, so nobody means to give them up.
#[test]
fn a_reminder_by_mail_stays_when_another_changes() {
    let d = Desk::synced("one");
    let mail = json!({ "method": "email", "minutes": 120 });
    let event = json!({ "id": "poster1", "summary": "Poster", "start": change::written(&hour(3, 9)), "end": change::written(&hour(3, 11)), "reminders": { "useDefault": false, "overrides": [mail, { "method": "popup", "minutes": 10 }] } });
    d.google.tell(&json!({ "put": { "account": PRIVATE, "calendar": PRIVATE, "event": event } }));
    d.round(PRIVATE).unwrap();
    let there = |minutes: &[i64]| {
        d.alter("Poster", to("reminders", change::reminders(Some(minutes))));
        d.go(PRIVATE);
        let all = d.server(&main_of(PRIVATE), "poster1")["reminders"]["overrides"].as_array().cloned().unwrap_or_default();
        (all.len(), all.contains(&mail))
    };
    assert_eq!(there(&[30, 60]), (3, true));
    // (Google takes five in all.)
    assert_eq!(there(&[0, 5, 10, 30, 60]), (5, false));
    let d2 = d.find("Poster");
    assert_eq!(d2[0].event.reminders.as_deref(), Some(&[0, 5, 10, 30, 60][..]));
    assert_eq!(there(&[]), (0, false), "none at all is none");
}

#[test]
fn a_file_goes_to_google_as_the_persons_own() {
    let d = Desk::synced("ordinary");
    let of = |n: i64, h: i8| if let When::Zoned(z) = hour(n, h) { z.strftime("%Y%m%dT%H%M%S").to_string() } else { unreachable!() };
    let zone = "TZID=Europe/Amsterdam";
    let who = "ORGANIZER;CN=Eva Bos:mailto:eva@elsewhere.example\nATTENDEE:mailto:mona@harbour.example\nATTENDEE:mailto:sam@example.com";
    let text = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:choir@x\nSUMMARY:Choir\n{who}\nDTSTART;{zone}:{}\nDTEND;{zone}:{}\nRRULE:FREQ=WEEKLY;COUNT=5\nEND:VEVENT\nBEGIN:VEVENT\nUID:choir@x\nSUMMARY:Choir\\, in the church\n{who}\nRECURRENCE-ID;{zone}:{}\nDTSTART;{zone}:{}\nDTEND;{zone}:{}\nEND:VEVENT\nEND:VCALENDAR",
        of(7, 18), of(7, 19), of(14, 18), of(15, 20), of(15, 22)
    );
    let found = files::read(&[text], clock::now().time_zone()).unwrap();
    assert_eq!((found.len(), found[0].people.len(), found[0].from.as_deref()), (1, 3, Some("Eva Bos")));
    let accounts = [Account { address: PRIVATE.into(), allowed: true, ticked: false }];
    let there = || files::known(&d.store, &accounts, &found, &clock::now()).unwrap().remove(0).map(|t| t.same);
    assert_eq!(there(), None);
    let done = d.put(Ok(files::act([(&found[0].event, &*found[0].days)], &main_of(PRIVATE), None)));
    let seen = |d: &Desk| (d.find("Choir").len(), d.find("Choir, in the church").iter().map(|h| h.start.clone()).collect::<Vec<_>>());
    // (Eight in the evening there, whatever time that is here.)
    let When::Zoned(moved) = hour(15, 20) else { unreachable!() };
    let moved = moved.datetime().in_tz("Europe/Amsterdam").unwrap();
    assert_eq!((seen(&d), there()), ((4, vec![moved.clone()]), Some(true)));
    d.go(PRIVATE);
    d.round(PRIVATE).unwrap();
    assert!(d.held().is_empty(), "{:?}", d.held());
    assert_eq!((seen(&d), there()), ((4, vec![moved]), Some(true)));
    let series = d.server(&main_of(PRIVATE), &done.act[0].event);
    assert!(series.get("attendees").is_none() && series["organizer"]["self"] == true, "{series}");
    // Taken back at Google, all of it goes.
    let back = d.store.take_back(&done).unwrap();
    d.go(PRIVATE);
    d.round(PRIVATE).unwrap();
    assert!(d.held().is_empty(), "{:?}", d.held());
    assert_eq!((seen(&d), there()), ((0, vec![]), None));
    // And done again.
    d.store.put(&back.act).unwrap();
    d.go(PRIVATE);
    d.round(PRIVATE).unwrap();
    assert_eq!((seen(&d).0, seen(&d).1.len(), d.held()), (4, 1, vec![]));
    assert!(d.google.mail().is_empty(), "{:?}", d.google.mail());
}

#[test]
fn a_meeting_at_google_opens_as_who_was_asked() {
    let d = Desk::synced("ordinary");
    let joins = |title: &str| video::join(&d.book(), &d.find(title)[0]).unwrap();
    let as_one = |url: &str, a: &str| format!("{url}{}authuser={}", if url.contains('?') { "&" } else { "?" }, a.replace('@', "%40"));
    let bare = |title: &str| d.find(title)[0].event.video.clone().unwrap().url;
    // In one account's calendar it is that account.
    assert_eq!(joins("Brand book"), as_one(&bare("Brand book"), STUDIO));
    // Both were asked, and one of them said no.
    let both = |yes: &str| {
        let guests: Vec<Value> = [PRIVATE, STUDIO].iter().map(|a| json!({ "email": a, "responseStatus": if *a == yes { "accepted" } else { "declined" } })).collect();
        for a in [PRIVATE, STUDIO] {
            let mut own = guests.clone();
            own.iter_mut().find(|g| g["email"] == a).unwrap()["self"] = json!(true);
            d.google.tell(&json!({ "put": { "account": a, "calendar": a, "event": {
                "id": "bothofus1", "iCalUID": "bothofus1@google.com", "summary": "Both of us", "hangoutLink": "https://meet.google.com/bth-ofus-abc",
                "organizer": { "email": "mona@harbour.example" }, "attendees": own,
                "start": { "dateTime": hour(3, 9).local().to_string() + "Z" }, "end": { "dateTime": hour(3, 10).local().to_string() + "Z" },
            } } }));
            d.go(a);
        }
    };
    for a in [PRIVATE, STUDIO] {
        both(a);
        let h = d.find("Both of us").remove(0);
        assert_eq!((h.also.len(), joins("Both of us")), (1, as_one("https://meet.google.com/bth-ofus-abc", a)));
        // Its own page is that of the account whose copy it is.
        for e in h.copies().filter(|e| !e.link.is_empty()) {
            assert_eq!(video::page(e).unwrap(), as_one(&e.link, &e.calendar.account));
        }
    }
    // Zoom and the others know nothing of accounts at Google.
    let zoom = "https://harbour.zoom.us/j/9812345678?pwd=ab.c1";
    d.alter("Interview", to("location", zoom));
    assert_eq!(joins("Interview"), zoom);
}
