//! Tries with two real accounts of one person what needs somebody else:
//! an invitation, an answer, a change that is told, and when others are
//! busy. It says where Google does something else than Datebook expects.
//!
//!     first_guests FOLDER [--clean | STEP]
//!
//! It only runs in a build for those two calendars
//! (`DATEBOOK_ONLY_BETWEEN=HOST,GUEST`, each an account's own calendar), and
//! nobody but the two is ever invited. Nothing but its own events is
//! changed: each has an ID it chose and a mark. They are private, in 2028,
//! without reminders, and all of them are deleted at the end, also when
//! something fails. Google mails about them from one account to the other.
//!
//! With `DATEBOOK_COLLEAGUE` set to an address, the guest's account asks
//! when that person is busy, which changes nothing and tells them nothing.
//! What is printed is how many times there were. FOLDER is empty and
//! private; tools/first-guests makes it.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    panic::AssertUnwindSafe,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId,
    account::{self, Keeper, keeper},
    change::{self, Act, Do, Draft, Mail, Parts, Spot, Which},
    clock::{now, seconds},
    days::{self, Happening, Pick},
    model::{Reply, text},
    net::{Api, Fault, Mode, To, Write, escape},
    people::{self, Sees},
    queue::Done,
    store::Store,
    sync,
};
use jiff::{civil::date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

const TITLE: &str = "Datebook trial";
const MARK: &str = "datebookTrial=1";

type Step = fn(&Trial);

/// One of the two accounts.
struct Side {
    name: &'static str,
    api: Api,
    calendar: CalId,
}

struct Trial {
    store: Store,
    host: Side,
    guest: Side,
    ours: RefCell<BTreeSet<String>>,
    wrong: RefCell<usize>,
}

/// The mark is one that guests have too.
fn is_ours(e: &Value) -> bool {
    e.pointer("/extendedProperties/shared/datebookTrial").and_then(Value::as_str) == Some("1") && text(e, "summary").starts_with(TITLE)
}

/// The event an ID is about: a day's is that of its series and a time.
fn root(id: &str) -> &str {
    id.split('_').next().unwrap_or(id)
}

fn hour(d: i8, h: i8) -> When {
    When::Zoned(date(2028, 5, d).at(h, 0, 0, 0).to_zoned(TimeZone::get("Europe/Amsterdam").unwrap()).unwrap())
}

fn to(name: &str, value: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), value)])
}

impl Trial {
    fn say(&self, what: &str, fine: bool, more: &str) {
        if !fine {
            *self.wrong.borrow_mut() += 1;
        }
        println!("{} {what}{}{more}", if fine { "ok   " } else { "WRONG" }, if more.is_empty() { "" } else { ": " });
    }

    /// The last guard: only what this trial made, and only these two.
    fn put(&self, act: Act) -> Done {
        for c in &act {
            assert!(c.calendar == self.host.calendar || c.calendar == self.guest.calendar, "another calendar");
            if let Do::Make { event } = &c.what {
                let known = |g: &Value| [&self.host, &self.guest].iter().any(|s| text(g, "email") == &*s.calendar.id);
                assert!(c.calendar == self.host.calendar && is_ours(event) && event["attendees"].as_array().into_iter().flatten().all(known), "an event without the mark, or for someone else");
                self.ours.borrow_mut().insert(c.event.clone());
            }
            if let Do::Edit { to, .. } = &c.what {
                assert!(!to.contains_key("guests"), "other guests");
            }
            assert!(self.ours.borrow().contains(root(&c.event)), "an event this trial didn't make");
        }
        self.store.put(&act).expect("put")
    }

    /// The host invites the guest.
    fn invite(&self, more: &str, repeat: Option<&str>, start: When, end: When) -> String {
        let guests = vec![(self.guest.calendar.id.to_string(), String::new())];
        let d = Draft { title: format!("{TITLE} {more}"), reminders: Some(Vec::new()), repeat: repeat.map(str::to_owned), guests, ..Draft::new(self.host.calendar.clone(), start, end) };
        let mut e = d.event();
        e["visibility"] = json!("private");
        e["extendedProperties"] = json!({ "shared": { "datebookTrial": "1" } });
        let id = text(&e, "id").to_owned();
        self.put(change::make(&self.host.calendar, e, Some(Mail::All)));
        self.go(&self.host, more);
        id
    }

    /// A round of one account, later than any deletion waits.
    fn go(&self, side: &Side, what: &str) {
        for _ in 0..3 {
            match sync::round(&self.store, &side.api, seconds() + 60, false, &|| false) {
                Ok(_) => {
                    for w in self.store.waiting().expect("waiting").into_iter().filter(|w| w.change.calendar == side.calendar) {
                        self.say(what, false, &format!("held {:?}: {}", w.held, w.why));
                        self.store.discard(w.n).expect("discard");
                    }
                    return;
                }
                Err(e) => println!("      {what}, the {}: {e}, once more", side.name),
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        self.say(what, false, "no round went well");
    }

    /// Rounds of one account until something is so there. Google brings
    /// what one account did to the other a moment later.
    fn wait(&self, side: &Side, what: &str, so: impl Fn() -> bool) -> bool {
        let began = Instant::now();
        loop {
            self.go(side, what);
            let fine = so();
            if fine || began.elapsed() > Duration::from_secs(60) {
                self.say(what, fine, &format!("{} s", began.elapsed().as_secs()));
                return fine;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    }

    fn there(&self, side: &Side, id: &str) -> Value {
        assert!(self.ours.borrow().contains(root(id)));
        side.api.get(&format!("calendars/{}/events/{}", escape(&side.calendar.id), escape(id))).unwrap_or_default()
    }

    /// The trial's own events as Datebook has them, in one account or both.
    fn here(&self, side: Option<&Side>, title: &str) -> Vec<Happening> {
        let book = Book::open(&self.store).expect("book");
        let zone = TimeZone::get("Europe/Amsterdam").unwrap();
        let day = |y, m| date(y, m, 1).to_zoned(zone.clone()).unwrap();
        let of = |c: &CalId| side.map_or(*c == self.host.calendar || *c == self.guest.calendar, |s| *c == s.calendar);
        let pick = Pick { calendar: &|c| of(&c.id), declined: true };
        days::between(&book, &day(2028, 1), &day(2029, 1), &pick).into_iter().filter(|h| h.event.title.starts_with(TITLE) && h.event.title.contains(title)).collect()
    }

    fn spot(&self, side: &Side, title: &str, n: usize) -> Option<Spot> {
        let found = self.here(Some(side), title).get(n).map(Spot::of);
        if found.is_none() {
            self.say(title, false, &format!("the {} doesn't have it", side.name));
        }
        found
    }

    /// What the guest answered, as one of the two has it.
    fn answer(&self, side: &Side, title: &str, n: usize) -> Option<(Reply, String)> {
        let h = self.here(Some(side), title).get(n)?.clone();
        h.event.guests.iter().find(|g| g.address.eq_ignore_ascii_case(&self.guest.calendar.id)).map(|g| (g.reply, g.note.clone()))
    }

    fn google(&self, side: &Side) -> Vec<Value> {
        let v = side.api.get(&format!("calendars/{}/events?sharedExtendedProperty={}&maxResults=2500", escape(&side.calendar.id), escape(MARK))).expect("the trial's events");
        let all: Vec<Value> = v["items"].as_array().into_iter().flatten().filter(|e| text(e, "status") != "cancelled").cloned().collect();
        assert!(all.iter().all(is_ours), "Google sent events that aren't the trial's");
        all
    }

    fn busy(&self) {
        let t = seconds();
        let span = (t, t + 14 * 24 * 3600);
        if let Some(who) = std::env::var("DATEBOOK_COLLEAGUE").ok().filter(|w| !w.is_empty()) {
            match self.guest.api.free(span.0, span.1, &[&who]) {
                Ok(v) => {
                    let of = v["calendars"].as_object().into_iter().flatten().next().map(|x| x.1.clone()).unwrap_or_default();
                    let why: Vec<&str> = of["errors"].as_array().into_iter().flatten().map(|e| text(e, "reason")).collect();
                    self.say("when a colleague is busy", why.is_empty() && of["busy"].is_array(), &format!("{} times in two weeks, errors {why:?}", of["busy"].as_array().map_or(0, Vec::len)));
                }
                Err(e) => self.say("when a colleague is busy", false, &e.to_string()),
            }
        }
        for (asks, about) in [(&self.host, &self.guest), (&self.guest, &self.host)] {
            let said = people::ask(&[&asks.api], &[about.calendar.id.to_string()], span, None);
            match said.map(|mut p| p.remove(0)) {
                Ok(p) => println!("      the {} asks about the {}: {}, {} times, hours {}", asks.name, about.name, match p.sees { Sees::Nothing => "sees nothing", Sees::Busy => "sees busy times", Sees::Details => "sees what it is" }, p.busy.len(), p.hours.is_some()),
                Err(e) => self.say("when the other is busy", false, &e.1.to_string()),
            }
        }
        // (Of oneself everything is seen.)
        let own = people::ask(&[&self.guest.api], &[self.guest.calendar.id.to_string()], span, None).map(|mut p| p.remove(0));
        self.say("when the guest is busy, by itself", own.as_ref().is_ok_and(|p| p.sees != Sees::Nothing), &own.map_or_else(|e| e.1.to_string(), |p| format!("{} times, hours {}", p.busy.len(), p.hours.is_some())));
    }

    fn an_invitation(&self) {
        let id = self.invite("one", None, hour(8, 10), hour(8, 11));
        let v = self.there(&self.host, &id);
        let replies = |v: &Value| v["attendees"].as_array().into_iter().flatten().map(|g| format!("{}{}", if text(g, "email") == &*self.host.calendar.id { "host " } else { "guest " }, text(g, "responseStatus"))).collect::<Vec<_>>().join(", ");
        self.say("the host's own event", v["attendees"].as_array().map_or(0, Vec::len) == 2, &replies(&v));
        let waits = || {
            let book = Book::open(&self.store).expect("book");
            days::unanswered(&book, &now()).iter().any(|h| *h.event.id == *id && h.event.calendar == self.guest.calendar)
        };
        if !self.wait(&self.guest, "the guest has an invitation to answer", waits) {
            return;
        }
        let both = self.here(None, "one");
        self.say("in both calendars it is one event", both.len() == 1 && both[0].also.len() == 1, &format!("{} events", both.len()));
        let e = &self.here(Some(&self.guest), "one")[0].event;
        self.say("the guest sees who asks", e.organiser.as_ref().is_some_and(|o| o.address == *self.host.calendar.id && !o.me) && e.reply == Some(Reply::Waiting), "");

        let answer = |a: Reply, words: &str| {
            let Some(spot) = self.spot(&self.guest, "one", 0) else { return };
            self.put(change::reply(&self.store, &spot, a, words, Which::This).expect("reply"));
            self.go(&self.guest, "an answer");
            self.wait(&self.host, &format!("the host hears {a:?}"), || self.answer(&self.host, "one", 0) == Some((a, words.to_owned())));
        };
        answer(Reply::Maybe, "Perhaps later");
        answer(Reply::Yes, "");

        // Another time, told by mail. Google may ask the guest again.
        let shift = |h: i8, mail: Mail| {
            let Some(spot) = self.spot(&self.host, "one", 0) else { return };
            self.put(change::alter(&self.store, &spot, to("when", change::span(&hour(8, h), &hour(8, h + 1))), Which::This, Some(mail)).expect("alter"));
            println!("      before it goes, the host has the guest's answer as {:?}", self.answer(&self.host, "one", 0).map(|a| a.0));
            self.go(&self.host, "another time");
            let at = hour(8, h).moment(&TimeZone::UTC).timestamp();
            self.wait(&self.guest, "the guest has the new time", || self.here(Some(&self.guest), "one").first().is_some_and(|x| x.start.timestamp() == at));
            self.go(&self.host, "another time, once more");
            println!("      after it, with mail to {mail:?}: the host has {:?}, the guest {:?}", self.answer(&self.host, "one", 0).map(|a| a.0), self.answer(&self.guest, "one", 0).map(|a| a.0));
        };
        shift(14, Mail::All);
        shift(16, Mail::Nobody);

        // A part of the guest's own: the host doesn't have it.
        if let Some(spot) = self.spot(&self.guest, "one", 0) {
            self.put(change::alter(&self.store, &spot, to("colorId", json!("5")), Which::This, None).expect("alter"));
            self.go(&self.guest, "the guest's own colour");
            self.say("the guest's own colour", text(&self.there(&self.guest, &id), "colorId") == "5" && self.there(&self.host, &id).get("colorId").is_none(), "");
        }

        // The guest takes it out of their calendar, and back.
        if let Some(spot) = self.spot(&self.guest, "one", 0) {
            let done = self.put(change::delete(&self.store, &spot, Which::This, Some(Mail::All), seconds()).expect("delete"));
            self.go(&self.guest, "the guest removes it");
            println!("      at Google it is {:?} for the guest", text(&self.there(&self.guest, &id), "status"));
            self.wait(&self.host, "the host hears that the guest isn't coming", || self.answer(&self.host, "one", 0).is_some_and(|a| a.0 == Reply::No));
            self.store.take_back(&done).expect("take back");
            self.go(&self.guest, "undo of that");
            self.wait(&self.guest, "the guest has it back", || !self.here(Some(&self.guest), "one").is_empty());
            self.go(&self.host, "undo of that, the host");
            println!("      after undo: {:?} for the guest, the host has {:?}", self.answer(&self.guest, "one", 0).map(|a| a.0), self.answer(&self.host, "one", 0).map(|a| a.0));
        }

        if let Some(spot) = self.spot(&self.host, "one", 0) {
            self.put(change::delete(&self.store, &spot, Which::This, Some(Mail::All), seconds()).expect("delete"));
            self.go(&self.host, "the host cancels");
            self.wait(&self.guest, "it goes from the guest's calendar", || self.here(Some(&self.guest), "one").is_empty());
        }
    }

    /// One answer for one day, and another for the rest.
    fn a_series(&self) {
        self.invite("row", Some("FREQ=WEEKLY;COUNT=4"), hour(9, 10), hour(9, 11));
        if !self.wait(&self.guest, "the guest has the series", || self.here(Some(&self.guest), "row").len() == 4) {
            return;
        }
        let answers = |side: &Side| (0..4).map(|n| self.answer(side, "row", n).map_or("none".into(), |a| format!("{:?}", a.0))).collect::<Vec<_>>().join(" ");
        let hears = |what: &str, all: &str| {
            self.say(&format!("{what}, before it goes"), answers(&self.guest) == all, &answers(&self.guest));
            self.go(&self.guest, what);
            self.wait(&self.host, &format!("the host hears of {what}"), || answers(&self.host) == all);
            self.say(&format!("{what}, afterwards"), answers(&self.guest) == all && answers(&self.host) == all, &format!("the guest has {}, the host {}", answers(&self.guest), answers(&self.host)));
        };
        let reply = |n: usize, a: Reply, words: &str, which: Which| {
            let spot = self.spot(&self.guest, "row", n)?;
            Some(self.put(change::reply(&self.store, &spot, a, words, which).expect("reply")))
        };
        let back = |done: Option<Done>| done.map(|d| self.store.take_back(&d).expect("take back"));
        reply(1, Reply::No, "Away that day", Which::This);
        hears("an answer for one day", "Waiting No Waiting Waiting");
        let done = reply(0, Reply::Yes, "", Which::All);
        hears("an answer for all", "Yes Yes Yes Yes");
        back(done);
        hears("undo of that", "Waiting No Waiting Waiting");
        reply(0, Reply::Maybe, "", Which::All);
        hears("another answer for all", "Maybe Maybe Maybe Maybe");
        if let Some(spot) = self.spot(&self.guest, "row", 1) {
            let done = self.put(change::delete(&self.store, &spot, Which::This, Some(Mail::All), seconds()).expect("delete"));
            self.go(&self.guest, "the guest removes a day");
            self.wait(&self.host, "the host hears that the guest misses a day", || answers(&self.host) == "Maybe No Maybe Maybe");
            self.say("the guest has the other days", answers(&self.guest).starts_with("Maybe Maybe Maybe none"), &answers(&self.guest));
            back(Some(done));
            hears("undo of removing a day", "Maybe Maybe Maybe Maybe");
        }
        // The host moves one day.
        if let Some(spot) = self.spot(&self.host, "row", 2) {
            self.put(change::alter(&self.store, &spot, to("when", change::span(&hour(23, 15), &hour(23, 16))), Which::This, Some(Mail::Nobody)).expect("alter"));
            self.go(&self.host, "one day moves");
            let at = hour(23, 15).moment(&TimeZone::UTC).timestamp();
            self.wait(&self.guest, "the guest has the day that moved", || self.here(Some(&self.guest), "row").iter().any(|h| h.start.timestamp() == at));
            println!("      the guest has {}, the host {}", answers(&self.guest), answers(&self.host));
        }
    }

    /// Asks Google itself what brings back what a guest removed, and what
    /// an answer to a series does to its days. No copy takes part, so this
    /// needs no first round.
    fn removed(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        let (host, guest) = (&*self.host.calendar.id, &*self.guest.calendar.id);
        let write = |side: &Side, id: &str, to: To, body: Option<Value>| {
            assert!(self.ours.borrow().contains(root(id)));
            for _ in 0..3 {
                std::thread::sleep(Duration::from_secs(1));
                match side.api.write(&mode, &Write { to, mail: Mail::Nobody, etag: None, body: body.clone(), on: None }) {
                    Err(Fault::Wait(_)) => std::thread::sleep(Duration::from_secs(5)),
                    other => return other.map_or_else(|e| e.to_string(), |v| format!("answers {}", text(&v, "status"))),
                }
            }
            "Google is busy".into()
        };
        // What is removed, and what is sent then.
        let ways: [(&str, &[&str]); 5] = [("the event", &["", "accepted"]), ("the event", &["tentative", "declined"]), ("the event", &["tentative", "needsAction"]), ("a day", &["accepted"]), ("the series", &["accepted"])];
        for (n, (what, then)) in ways.into_iter().enumerate() {
            let n = n as i8;
            let id = change::new_id();
            self.ours.borrow_mut().insert(id.clone());
            let mut e = json!({ "id": id, "summary": format!("{TITLE} removed"), "visibility": "private", "reminders": { "useDefault": false }, "extendedProperties": { "shared": { "datebookTrial": "1" } },
                "start": change::written(&hour(1 + n, 10)), "end": change::written(&hour(1 + n, 11)), "attendees": [{ "email": host, "responseStatus": "accepted" }, { "email": guest }] });
            if what != "the event" {
                e["recurrence"] = json!(["RRULE:FREQ=WEEKLY;COUNT=3"]);
            }
            println!("      {what}: {}", write(&self.host, &id, To::Make { calendar: host }, Some(e)));
            let day = change::day_id(&id, &hour(8 + n, 10));
            let look = |side: &Side, id: &str| {
                let v = self.there(side, id);
                let me = v["attendees"].as_array().into_iter().flatten().find(|g| text(g, "email") == guest).cloned().unwrap_or_default();
                format!("{} {} {:?}", text(&v, "status"), text(&me, "responseStatus"), text(&me, "comment"))
            };
            for _ in 0..15 {
                std::thread::sleep(Duration::from_secs(1));
                if look(&self.guest, &id).starts_with("confirmed") {
                    break;
                }
            }
            let answer = |id: &str, reply: &str, words: &str| {
                let body = match reply {
                    "" => json!({ "status": "confirmed" }),
                    _ => json!({ "attendeesOmitted": true, "attendees": [{ "email": guest, "self": true, "responseStatus": reply, "comment": words }] }),
                };
                let said = write(&self.guest, id, To::Patch { calendar: guest, event: id }, Some(body));
                std::thread::sleep(Duration::from_secs(2));
                println!("        {} {reply:?} {said}: guest {}, host {}", if id == day { "day" } else { "all" }, look(&self.guest, id), look(&self.host, id));
            };
            let one = if what == "a day" { &day } else { &id };
            if what == "the series" {
                answer(&day, "declined", "Away that day");
            }
            let said = write(&self.guest, one, To::Delete { calendar: guest, event: one }, None);
            std::thread::sleep(Duration::from_secs(2));
            println!("        removed, {said}: guest {}, host {}", look(&self.guest, one), look(&self.host, one));
            for reply in then {
                answer(one, reply, "");
            }
            if what == "the series" {
                let days = |when: &str| println!("        {when} the day is: guest {}, host {}", look(&self.guest, &day), look(&self.host, &day));
                days("after an answer for all");
                answer(&day, "declined", "Away that day");
                answer(&id, "tentative", "");
                days("after another");
            }
        }
    }

    /// Deletes every event with the mark, by its ID and nothing else.
    fn clean(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        let left = || [&self.host, &self.guest].map(|s| self.google(s).len());
        for _ in 0..6 {
            // (The guest's copies go with the host's.)
            for (side, all) in [(&self.host, self.google(&self.host)), (&self.guest, self.google(&self.guest))] {
                let roots: BTreeSet<String> = all.iter().map(|e| root(text(e, "id")).to_owned()).collect();
                for id in roots {
                    let w = Write { to: To::Delete { calendar: &side.calendar.id, event: &id }, mail: Mail::Nobody, etag: None, body: None, on: None };
                    match side.api.write(&mode, &w) {
                        Ok(_) | Err(Fault::Expired | Fault::Unknown) => {}
                        Err(e) => println!("      cleaning, the {}: {e}", side.name),
                    }
                }
            }
            if left() == [0, 0] {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        let left = left();
        self.say("everything of the trial is deleted", left == [0, 0], &format!("{left:?} left"));
    }
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let (folder, step) = (args.next(), args.next());
    let Some(folder) = folder else {
        eprintln!("usage: first_guests FOLDER [--clean | STEP]");
        return 2.into();
    };
    // (A trial against the stand-in says it when it runs: a debug build
    // can't reach anything else.)
    let named = option_env!("DATEBOOK_ONLY_BETWEEN").map(str::to_owned).filter(|c| !c.is_empty());
    let Some((host, guest)) = named.as_deref().and_then(|n| n.split_once(',')) else {
        eprintln!("first_guests: only in a build with DATEBOOK_ONLY_BETWEEN=HOST,GUEST");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_guests: {e}");
        return 2.into();
    }
    let store = Store::open(folder.as_ref()).expect("the folder can be used");
    assert_eq!(Mode::of(&store).expect("mode"), Mode::Between(vec![host.to_owned(), guest.to_owned()]));
    let side = |name, id: &str| {
        let a = account::all().into_iter().find(|a| a.address == id && a.allowed && keeper(&a.address) == Keeper::Google)?;
        Some(Side { name, api: Api::new(&a.address), calendar: CalId::new(&a.address, id) })
    };
    let (Some(host), Some(guest)) = (side("host", host), side("guest", guest)) else {
        eprintln!("first_guests: these aren't the own calendars of two accounts");
        return 2.into();
    };
    let t = Trial { store, host, guest, ours: RefCell::default(), wrong: RefCell::default() };
    if step.as_deref() != Some("--clean") {
        assert!(t.google(&t.host).is_empty() && t.google(&t.guest).is_empty(), "events of an earlier trial are still there: --clean first");
        let steps: [(&str, Step); 4] = [("busy", Trial::busy), ("removed", Trial::removed), ("an invitation", Trial::an_invitation), ("a series", Trial::a_series)];
        let steps: Vec<_> = steps.into_iter().filter(|s| step.as_deref().is_none_or(|w| w.split(',').any(|w| w == s.0))).collect();
        if steps.iter().any(|s| !matches!(s.0, "busy" | "removed")) {
            let began = Instant::now();
            for s in [&t.host, &t.guest] {
                t.go(s, "the first round");
            }
            println!("both accounts read in {} s", began.elapsed().as_secs());
        }
        for (name, step) in steps {
            println!("\n{name}");
            if std::panic::catch_unwind(AssertUnwindSafe(|| step(&t))).is_err() {
                t.say(name, false, "stopped halfway");
            }
        }
        println!();
    }
    t.clean();
    let wrong = *t.wrong.borrow();
    println!("{wrong} wrong");
    if wrong == 0 { 0.into() } else { 1.into() }
}
