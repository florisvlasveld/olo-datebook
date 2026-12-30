//! Tries with a real account what a meeting room does: whether it answers
//! when nobody gets mail, whether Google writes its name in the place, and
//! whether one sees when it is taken. It says where Google does something
//! else than Datebook expects.
//!
//!     first_room FOLDER [--clean]
//!
//! It only runs in a build for that calendar and that one room
//! (`DATEBOOK_ONLY_BETWEEN=ACCOUNT,ROOM`: an account's own calendar, and the
//! room's address), and nobody and no other room is ever asked. It has one
//! event, private, with an ID it chose and a mark, early on a Saturday some
//! weeks ahead on which the room is free. It is deleted at the end, also when
//! something fails, and that frees the room. No name is printed. FOLDER is
//! empty and private; tools/first-room makes it.

use std::{
    cell::RefCell,
    panic::AssertUnwindSafe,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId, Event,
    account::{self, Keeper, keeper},
    change::{self, Act, Do, Draft, Mail, Parts, Spot, Which},
    clock::{now, seconds},
    days::Happening,
    model::{Reply, text},
    net::{Api, Fault, Mode, To, Write, escape},
    people::Span,
    rooms::{self, Free, Question},
    store::Store,
    sync,
};
use jiff::{ToSpan as _, civil::Weekday};
use olo_calendar::event::When;
use serde_json::{Value, json};

const TITLE: &str = "Datebook trial";
const MARK: &str = "datebookTrial=1";
const PLACE: &str = "Kade 12, Haarlem";

struct Trial {
    store: Store,
    api: Api,
    calendar: CalId,
    room: String,
    id: RefCell<String>,
    wrong: RefCell<usize>,
}

fn is_ours(e: &Value) -> bool {
    e.pointer("/extendedProperties/private/datebookTrial").and_then(Value::as_str) == Some("1") && text(e, "summary") == TITLE
}

fn one(name: &str, value: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), value)])
}

fn span(from: &When, to: &When) -> Span {
    let at = |w: &When| w.moment(now().time_zone()).timestamp().as_second();
    (at(from), at(to))
}

impl Trial {
    fn say(&self, what: &str, fine: bool, more: &str) {
        if !fine {
            *self.wrong.borrow_mut() += 1;
        }
        println!("{} {what}{}{more}", if fine { "ok   " } else { "WRONG" }, if more.is_empty() { "" } else { ": " });
    }

    /// The last guard: this one event, and this one room.
    fn put(&self, act: Act) {
        for c in &act {
            assert!(c.calendar == self.calendar, "another calendar");
            let who: Vec<Value> = match &c.what {
                Do::Make { event } => {
                    assert!(is_ours(event), "an event without the mark");
                    self.id.replace(c.event.clone());
                    event["attendees"].as_array().cloned().unwrap_or_default()
                }
                Do::Edit { to, .. } => ["add", "remove"].iter().filter_map(|k| to.get("guests")?.get(k)?.as_array().cloned()).flatten().collect(),
                Do::Delete { .. } => Vec::new(),
                _ => panic!("a kind of change this trial doesn't make"),
            };
            assert!(who.iter().all(|g| text(g, "email") == self.room || text(g, "email") == &*self.calendar.id), "someone else, or another room");
            assert_eq!(c.event, *self.id.borrow(), "an event this trial didn't make");
        }
        self.store.put(&act).expect("put");
    }

    /// A round, later than any deletion waits. Whether it asked a room.
    fn go(&self, what: &str) -> bool {
        for _ in 0..3 {
            match sync::round(&self.store, &self.api, seconds() + 60, false, &|| false) {
                Ok(r) => {
                    for w in self.store.waiting().expect("waiting") {
                        self.say(what, false, &format!("held {:?}: {}", w.held, w.why));
                        self.store.discard(w.n).expect("discard");
                    }
                    return r.asked;
                }
                Err(e) => println!("      {what}: {e}, once more"),
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        self.say(what, false, "no round went well");
        false
    }

    /// The event as Datebook has it.
    fn here(&self) -> Option<Event> {
        Book::open(&self.store).expect("book").event(&self.calendar, &self.id.borrow()).map(|e| Event::clone(e))
    }

    fn spot(&self) -> Spot {
        Spot::of(&Happening::of(self.here().expect("the event"), [0; 3], now().time_zone()))
    }

    fn alter(&self, parts: Parts) {
        self.put(change::alter(&self.store, &self.spot(), parts, Which::This, None).expect("alter"));
    }

    fn reply(&self) -> Option<Reply> {
        rooms::of(&self.here()?).find(|g| g.address.eq_ignore_ascii_case(&self.room)).map(|g| g.reply)
    }

    /// What is in the place, with NAME for the room's.
    fn place(&self) -> String {
        let v: Value = self.api.get(&format!("calendars/{}/events/{}", escape(&self.calendar.id), escape(&self.id.borrow()))).unwrap_or_default();
        let name = v["attendees"].as_array().into_iter().flatten().map(|g| text(g, "displayName")).find(|n| !n.is_empty() && text(&v, "location").contains(n)).map(str::to_owned).or_else(|| Some(self.name()).filter(|n| !n.is_empty()));
        name.map_or_else(|| text(&v, "location").to_owned(), |n| text(&v, "location").replace(&n, "NAME"))
    }

    fn name(&self) -> String {
        let book = Book::open(&self.store).expect("book");
        rooms::known(&book, &self.calendar.account, &now()).into_iter().find(|r| r.address.eq_ignore_ascii_case(&self.room)).map(|r| r.name).unwrap_or_default()
    }

    /// Rounds until the room has answered.
    fn answers(&self, what: &str) -> bool {
        let began = Instant::now();
        println!("      {what}: at first Google has it as {:?}", self.reply());
        loop {
            let said = self.reply();
            if said != Some(Reply::Waiting) || began.elapsed() > Duration::from_secs(60) {
                self.say(what, said == Some(Reply::Yes), &format!("{said:?} after {} s", began.elapsed().as_secs()));
                return said == Some(Reply::Yes);
            }
            std::thread::sleep(Duration::from_secs(1));
            self.go(what);
        }
    }

    fn busy(&self, time: Span, own: Option<Span>) -> Option<Vec<Span>> {
        let q = Question { who: vec![self.room.clone()], times: vec![time], own: own.into_iter().collect(), with: vec![self.room.clone()] };
        rooms::ask(&self.api, &q).map_err(|e| self.say("when the room is taken", false, &e.to_string())).ok()?.remove(0)
    }

    /// An early Saturday morning on which the room is free, as far as can be
    /// seen: 7 to 7:30, and 8 to 8:30 for the other time.
    fn times(&self) -> Option<[(When, When); 2]> {
        let now = now();
        let days = (35..120).filter_map(|n| now.date().checked_add(n.days()).ok()).filter(|d| d.weekday() == Weekday::Saturday);
        for d in days {
            let at = |h: i8, m: i8| When::Zoned(d.at(h, m, 0, 0).to_zoned(now.time_zone().clone()).unwrap());
            let all = [(at(7, 0), at(7, 30)), (at(8, 0), at(8, 30))];
            match self.busy(span(&at(6, 0), &at(10, 0)), None) {
                Some(b) if !b.is_empty() => continue,
                said => {
                    self.say("one sees when the room is taken", said.is_some(), "");
                    return Some(all);
                }
            }
        }
        None
    }

    fn a_room(&self) {
        let name = self.name();
        let (_, seats, has) = rooms::parts(&name);
        self.say("the room is known from the calendars", !name.is_empty(), &format!("a number of people: {}, what it has: {}", seats.is_some(), !has.is_empty()));
        let Some([first, second]) = self.times() else { return self.say("a time", false, "the room is taken on every Saturday") };

        // A new event with its address alone, as someone pastes it.
        let d = Draft { title: TITLE.into(), reminders: Some(Vec::new()), guests: vec![(self.room.clone(), String::new())], ..Draft::new(self.calendar.clone(), first.0.clone(), first.1.clone()) };
        let mut e = d.event();
        e["visibility"] = json!("private");
        e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
        self.put(change::make(&self.calendar, e, None));
        let asked = self.go("a new event");
        self.say("the round tells that it asked a room", asked, "");
        println!("      Google's first answer has the place “{}”", self.place());
        if !self.answers("the room answers, and nobody got mail") {
            return;
        }
        let e = self.here().expect("the event");
        let g = rooms::of(&e).next().expect("the room");
        self.say("the room's name comes from Google", g.name == name, if g.name.is_empty() { "none" } else { "" });
        self.say("the person has it too", e.guests.iter().any(|g| g.me && g.organiser && g.reply == Reply::Yes), &format!("{} on the list", e.guests.len()));
        self.say("Google writes the name in the place", self.place() == "NAME", &format!("“{}”", self.place()));

        // Taken, but not by itself.
        let time = span(&first.0, &first.1);
        let mut seen = self.busy(time, None);
        for _ in 0..10 {
            if seen.as_ref().is_none_or(|s| !s.is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
            seen = self.busy(time, None);
        }
        self.say("the room is taken then", seen.as_ref().is_some_and(|b| rooms::free(b, &[time]) == Free::Until(time.1)), &format!("{:?}", seen.as_ref().map(Vec::len)));
        self.say("and not by the event itself", self.busy(time, Some(time)).is_some_and(|b| b.is_empty()), "");

        self.alter(one("when", change::span(&second.0, &second.1)));
        let asked = self.go("another time");
        self.say("the round tells that it asked again", asked, "");
        self.answers("the room answers for another time");
        self.say("the place then", self.place() == "NAME", &format!("“{}”", self.place()));

        self.alter(one("location", json!(PLACE)));
        self.go("a place");
        println!("      a place that is typed, at once: “{}”", self.place());
        std::thread::sleep(Duration::from_secs(5));
        self.go("a place");
        self.say("a place that is typed stays beside the name", self.place() == format!("NAME, {PLACE}"), &format!("“{}”", self.place()));
        println!("      the room has said {:?}", self.reply());

        let of = |k: &str| {
            let mut v = json!({ "add": [], "remove": [] });
            v[k] = json!([change::guest(&self.room, &name)]);
            one("guests", v)
        };
        self.alter(of("remove"));
        self.go("the room goes");
        println!("      without the room, at once: “{}”", self.place());
        std::thread::sleep(Duration::from_secs(5));
        self.go("the room goes");
        self.say("the name goes with the room", self.reply().is_none() && self.place() == PLACE, &format!("“{}”", self.place()));

        self.alter(of("add"));
        self.go("the room comes back");
        self.answers("the room answers an event that was there already");
        self.say("its name is in the place again", self.place() == format!("{PLACE}, NAME"), &format!("“{}”", self.place()));

        self.put(change::delete(&self.store, &self.spot(), Which::This, None, seconds()).expect("delete"));
        self.go("the event goes");
        let time = span(&second.0, &second.1);
        let began = Instant::now();
        while self.busy(time, None).is_some_and(|b| !b.is_empty()) && began.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_secs(2));
        }
        self.say("the room is free again", self.busy(time, None).is_none_or(|b| b.is_empty()), &format!("{} s", began.elapsed().as_secs()));
    }

    fn google(&self) -> Vec<Value> {
        let v = self.api.get(&format!("calendars/{}/events?privateExtendedProperty={}&maxResults=2500", escape(&self.calendar.id), escape(MARK))).expect("the trial's events");
        v["items"].as_array().into_iter().flatten().filter(|e| text(e, "status") != "cancelled" && is_ours(e)).cloned().collect()
    }

    /// Deletes every event with the mark, by its ID and nothing else.
    fn clean(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        for _ in 0..6 {
            for e in self.google() {
                let w = Write { to: To::Delete { calendar: &self.calendar.id, event: text(&e, "id") }, mail: Mail::Nobody, etag: None, body: None, on: None };
                match self.api.write(&mode, &w) {
                    Ok(_) | Err(Fault::Expired | Fault::Unknown) => {}
                    Err(e) => println!("      cleaning: {e}"),
                }
            }
            if self.google().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        let left = self.google().len();
        self.say("everything of the trial is deleted", left == 0, &format!("{left} left"));
    }
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let (folder, step) = (args.next(), args.next());
    let Some(folder) = folder else {
        eprintln!("usage: first_room FOLDER [--clean]");
        return 2.into();
    };
    let named = option_env!("DATEBOOK_ONLY_BETWEEN").unwrap_or("");
    let Some((own, room)) = named.split_once(',').filter(|(a, r)| !rooms::is_room(a) && rooms::is_room(r) && !r.contains(',')) else {
        eprintln!("first_room: only in a build with DATEBOOK_ONLY_BETWEEN=ACCOUNT,ROOM");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_room: {e}");
        return 2.into();
    }
    let store = Store::open(folder.as_ref()).expect("the folder can be used");
    assert_eq!(Mode::of(&store).expect("mode"), Mode::Between(vec![own.to_owned(), room.to_owned()]));
    let Some(a) = account::all().into_iter().find(|a| a.address == own && a.allowed && keeper(&a.address) == Keeper::Google) else {
        eprintln!("first_room: this isn't the own calendar of an account");
        return 2.into();
    };
    let t = Trial { store, api: Api::new(&a.address), calendar: CalId::new(&a.address, own), room: room.to_owned(), id: RefCell::default(), wrong: RefCell::default() };
    if step.as_deref() != Some("--clean") {
        assert!(t.google().is_empty(), "events of an earlier trial are still there: --clean first");
        let began = Instant::now();
        t.go("the first round");
        println!("the account read in {} s", began.elapsed().as_secs());
        if std::panic::catch_unwind(AssertUnwindSafe(|| t.a_room())).is_err() {
            t.say("a room", false, "stopped halfway");
        }
    }
    t.clean();
    let wrong = *t.wrong.borrow();
    println!("{wrong} wrong");
    if wrong == 0 { 0.into() } else { 1.into() }
}
