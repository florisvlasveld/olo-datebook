//! Tries a whole calendar shown as busy between two real accounts of one
//! person, from Fastmail or another CalDAV server into Google, and says where
//! something else happens than Datebook expects.
//!
//!     first_whole FOLDER [--clean]
//!
//! It only runs in a build for these two calendars alone:
//! `DATEBOOK_ONLY_BETWEEN="GOOGLE,fastmail:ADDRESS /dav/…/"`. The one at the
//! server is best empty from today on, because every event in it gets a block:
//! those of somebody else are taken out of the trial's copy first, so that it
//! doesn't see them. The trial's events are in 2028 and have a title of their own, and so
//! have their blocks. Nobody is invited, nothing else is changed, and all of
//! it is deleted at the end, also when something fails. What is printed is
//! about those alone. FOLDER is empty and private; tools/first-whole makes it.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    panic::AssertUnwindSafe,
    path::PathBuf,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId,
    account::{self, Keeper, keeper},
    busy,
    change::{self, Act, Do, Draft, Mail, Parts, Spot, Which},
    clock::{self, seconds},
    days::{self, Happening, Pick},
    model::{Status, text, uid},
    net::{Api, Fault, Mode, To, Write, escape},
    queue::Done,
    server::{Ask, Server, Text},
    store::Store,
    sync::{self, Failure},
    whole::{self, Turn},
};
use jiff::{civil::date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

const TITLE: &str = "Datebook trial";

struct Trial {
    folder: PathBuf,
    store: Store,
    server: Box<dyn Server>,
    google: Api,
    from: CalId,
    into: CalId,
    ours: RefCell<BTreeSet<String>>,
    /// The numbers that blocks of the trial's events have.
    signs: RefCell<BTreeSet<u64>>,
    blocks: RefCell<BTreeSet<String>>,
    wrong: Cell<usize>,
    copies: Cell<usize>,
}

fn root(id: &str) -> &str {
    id.split('_').next().unwrap_or(id)
}

fn zone() -> TimeZone {
    TimeZone::get("Europe/Amsterdam").unwrap()
}

fn hour(m: i8, d: i8, h: i8) -> When {
    When::Zoned(date(2028, m, d).at(h, 0, 0, 0).to_zoned(zone()).unwrap())
}

fn to(name: &str, value: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), value)])
}

fn at(m: i8, d: i8, from: i8, till: i8) -> Parts {
    to("when", change::span(&hour(m, d, from), &hour(m, d, till)))
}

/// A fault without the server's words, which can name an address.
fn plain(f: &Failure) -> String {
    match f {
        Failure::Net(Fault::Refused(n, _)) => format!("refused ({n})"),
        Failure::Net(Fault::Unreachable(_)) => "not reached".into(),
        other => other.to_string(),
    }
}

impl Trial {
    fn say(&self, what: &str, fine: bool, more: &str) {
        if !fine {
            self.wrong.set(self.wrong.get() + 1);
        }
        println!("{} {what}{}{more}", if fine { "ok   " } else { "WRONG" }, if more.is_empty() { "" } else { ": " });
    }

    /// Only the trial's own events and blocks may be in the queue.
    fn guard(&self, store: &Store) {
        for w in store.waiting().expect("waiting") {
            let c = &w.change;
            assert!(c.mail != Some(Mail::All), "mail");
            let known = if c.calendar == self.from { &self.ours } else { &self.blocks };
            assert!(c.calendar == self.from || c.calendar == self.into, "another calendar");
            if let Do::Make { event } = &c.what {
                assert!(text(event, "summary").starts_with(TITLE), "an event without its title");
                assert!(event["attendees"].as_array().is_none_or(Vec::is_empty), "an event with guests");
                let begins = ["/start/dateTime", "/start/date"].iter().find_map(|p| event.pointer(p)?.as_str()).unwrap_or("");
                assert!(begins.starts_with("2028-"), "an event outside the trial's year");
                if c.calendar == self.from {
                    self.signs.borrow_mut().insert(busy::sign(&uid(event)));
                } else {
                    let of = event.pointer("/extendedProperties/private/datebookBusy").and_then(Value::as_str).and_then(|n| u64::from_str_radix(n, 16).ok());
                    assert!(of.is_some_and(|n| self.signs.borrow().contains(&n)), "a block for an event that isn't the trial's");
                }
                known.borrow_mut().insert(c.event.clone());
            }
            if let Do::Edit { to, .. } = &c.what {
                assert!(!to.contains_key("guests") && !to.contains_key("attendees"), "guests");
            }
            assert!(known.borrow().contains(root(&c.event)), "an event this trial didn't make");
        }
    }

    /// Takes events out of the trial's own copy, which is thrown away: nothing
    /// is asked for them, and they stay at the server as they are.
    fn pass_over(&self, ids: &[String]) -> rusqlite::Result<()> {
        let db = rusqlite::Connection::open(self.folder.join("copy/copy.db"))?;
        for id in ids {
            db.execute("DELETE FROM events WHERE account=?1 AND calendar=?2 AND (id=?3 OR substr(id, 1, length(?3) + 1)=?3 || '_')", [&*self.from.account, &*self.from.id, id])?;
        }
        Ok(())
    }

    fn put(&self, act: Act) -> Done {
        let done = self.store.put(&act).expect("put");
        self.guard(&self.store);
        done
    }

    fn make(&self, more: &str, start: When, end: When, change: impl FnOnce(&mut Draft)) {
        let mut d = Draft { title: format!("{TITLE} {more}"), reminders: Some(Vec::new()), ..Draft::new(self.from.clone(), start, end) };
        change(&mut d);
        self.put(d.act(None));
    }

    fn round(&self, server: &dyn Server) -> usize {
        for _ in 0..3 {
            match sync::round(&self.store, server, seconds() + 60, false, &|| false) {
                Ok(r) => return r.sent,
                Err(e) => println!("      a round: {}, once more", plain(&e)),
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        panic!("no round went well");
    }

    fn book(&self) -> Book {
        Book::open(&self.store).expect("book")
    }

    /// Rounds of both accounts and looks, until nothing changes any more.
    fn settle(&self, what: &str) {
        let began = Instant::now();
        for n in 0..12 {
            let mut did = self.round(&*self.server) + self.round(&self.google) > 0;
            let ran = whole::run(&self.store, &self.book(), TITLE, &clock::now()).expect("a look");
            self.guard(&self.store);
            did |= ran.did || ran.more;
            if ran.later {
                self.say(what, false, "it wouldn't look");
            }
            for w in self.store.waiting().expect("waiting").iter().filter(|w| w.held != datebook_core::queue::Held::Waits) {
                self.say(what, false, &format!("held {:?}", w.held));
                self.store.discard(w.n).expect("discard");
            }
            if !did {
                println!("      {what}: {n} rounds, {} s", began.elapsed().as_secs());
                return;
            }
        }
        self.say(what, false, "it never ends");
    }

    fn of(&self, store: &Store, title: &str) -> Vec<Happening> {
        let book = Book::open(store).expect("book");
        let day = |y| date(y, 1, 1).to_zoned(zone()).unwrap();
        let pick = Pick { calendar: &|c| c.id == self.from, declined: true };
        days::between(&book, &day(2028), &day(2029), &pick).into_iter().filter(|h| h.event.title == format!("{TITLE} {title}")).collect()
    }

    fn alter(&self, title: &str, n: usize, parts: Parts, which: Which) {
        let spot = Spot::of(&self.of(&self.store, title)[n]);
        self.put(change::alter(&self.store, &spot, parts, which, None).expect("alter"));
    }

    /// The blocks as Google itself has them, a series as its days.
    fn at_google(&self, days: bool) -> Vec<Value> {
        let ask = format!("calendars/{}/events?privateExtendedProperty={}&timeMin=2028-01-01T00:00:00Z&timeMax=2029-01-01T00:00:00Z&maxResults=2500&singleEvents={days}", escape(&self.into.id), escape("datebookWhole=1"));
        let v = self.google.get(&ask).unwrap_or_else(|e| panic!("the blocks can't be read: {}", plain(&Failure::Net(e))));
        // (Only the trial's. Nothing else has its title.)
        v["items"].as_array().into_iter().flatten().filter(|e| text(e, "summary") == TITLE && text(e, "status") != "cancelled").cloned().collect()
    }

    fn times(&self) -> Vec<String> {
        let mut all: Vec<String> = self
            .at_google(true)
            .iter()
            .map(|e| {
                let t = |k: &str| e[k]["dateTime"].as_str().and_then(|s| s.parse::<jiff::Timestamp>().ok()).map(|t| t.to_zoned(zone()));
                match (t("start"), t("end")) {
                    (Some(a), Some(b)) => format!("{}-{}", a.strftime("%m-%d %H"), b.strftime("%H")),
                    _ => format!("{} to {}", &text(&e["start"], "date")[5..], &text(&e["end"], "date")[5..]),
                }
            })
            .collect();
        all.sort();
        all
    }

    fn are(&self, what: &str, wanted: &[&str]) {
        let is = self.times();
        self.say(what, is == wanted, &is.join(", "));
    }

    fn write(&self, to: To, body: Option<Value>) -> Result<Value, Fault> {
        let mode = Mode::of(&self.store).expect("mode");
        for _ in 0..3 {
            match self.google.write(&mode, &Write { to, mail: Mail::Nobody, etag: None, body: body.clone(), on: None }) {
                Err(Fault::Wait(_)) => std::thread::sleep(Duration::from_secs(5)),
                other => return other,
            }
        }
        Err(Fault::Unknown)
    }

    fn block_of(&self, title: &str) -> busy::Block {
        let h = &self.of(&self.store, title)[0];
        busy::blocks(&self.book(), &h.event).into_iter().find(|b| b.calendar == self.into).expect("its block")
    }

    fn trial(&self) {
        self.make("morning", hour(3, 8, 10), hour(3, 8, 11), |d| d.place = "A place that nobody sees".into());
        self.make("evening", hour(3, 9, 20), hour(3, 9, 21), |_| {});
        self.make("days", When::Date(date(2028, 3, 16)), When::Date(date(2028, 3, 18)), |_| {});
        self.make("row", hour(3, 14, 10), hour(3, 14, 11), |d| d.repeat = Some("FREQ=WEEKLY;COUNT=5".into()));
        self.round(&*self.server);
        self.alter("days", 0, to("transparency", json!("opaque")), Which::This);
        self.alter("row", 1, at(3, 22, 15, 16), Which::This);
        self.put(change::delete(&self.store, &Spot::of(&self.of(&self.store, "row")[2]), Which::This, None, seconds()).expect("delete"));
        self.round(&*self.server);
        let many = whole::count(&self.book(), &self.from, &self.into, true, &clock::now());
        self.say("the form would say 3 events, and 4 with the evening", (many, whole::count(&self.book(), &self.from, &self.into, false, &clock::now())) == (3, 4), &many.to_string());

        println!("\nit starts");
        let turn = Turn { from: self.from.clone(), into: self.into.clone(), hours: true, on: true, keep: false, anew: true };
        whole::turn(&self.store, &turn).expect("turn");
        self.settle("it starts");
        self.are("the blocks", &["03-08 10-11", "03-14 10-11", "03-16 to 03-18", "03-22 15-16", "04-04 10-11", "04-11 10-11"]);
        // (The names of the fields alone, and only of the trial's own blocks.)
        let odd = |e: &Value| {
            let mut odd: Vec<&str> = ["attendees", "location", "description", "hangoutLink", "conferenceData", "attachments"].into_iter().filter(|k| e.get(*k).is_some_and(|x| !x.is_null() && x.as_array().is_none_or(|a| !a.is_empty()))).collect();
            odd.extend((text(e, "visibility") != "private").then_some("visibility"));
            odd.extend((text(e, "transparency") == "transparent").then_some("transparency"));
            odd.extend((e["reminders"]["useDefault"] == true || e["reminders"]["overrides"].as_array().is_some_and(|r| !r.is_empty())).then_some("reminders"));
            odd
        };
        let found: BTreeSet<&str> = self.at_google(false).iter().flat_map(odd).collect::<Vec<_>>().into_iter().collect();
        self.say("they are private and say nothing else", found.is_empty(), &found.into_iter().collect::<Vec<_>>().join(", "));

        println!("\nit follows");
        // (Another program at the server.)
        let other = Store::open(&self.folder.join("other")).expect("another copy");
        let theirs = account::connect(&self.from.account);
        let round = || _ = sync::round(&other, &*theirs, seconds() + 60, false, &|| false).map_err(|e| self.say("the other program", false, &plain(&e)));
        round();
        let spot = Spot::of(&self.of(&other, "morning")[0]);
        other.put(&change::alter(&other, &spot, at(3, 9, 14, 16), Which::This, None).expect("alter")).expect("put");
        self.guard(&other);
        round();
        self.settle("one was moved elsewhere");
        self.are("one was moved elsewhere", &["03-09 14-16", "03-14 10-11", "03-16 to 03-18", "03-22 15-16", "04-04 10-11", "04-11 10-11"]);
        self.alter("days", 0, to("transparency", json!("transparent")), Which::This);
        self.alter("evening", 0, at(3, 10, 17, 19), Which::This);
        self.alter("row", 2, at(4, 4, 12, 13), Which::This);
        self.settle("one is free, one comes into the hours, one day moves");
        self.are("one is free, one comes into the hours, one day moves", &["03-09 14-16", "03-10 17-19", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);

        println!("\nin a window");
        let (h, b) = (self.of(&self.store, "morning")[0].clone(), self.block_of("morning"));
        let (spot, parts) = (Spot::of(&h), at(3, 9, 15, 17));
        let act = change::alter(&self.store, &spot, parts.clone(), Which::This, None).expect("alter");
        let done = self.put(busy::follow(&self.store, act, &spot, &[b], &parts, Which::This).expect("follow"));
        self.settle("both in one step");
        self.are("both in one step", &["03-09 15-17", "03-10 17-19", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);
        self.store.take_back(&done).expect("take back");
        self.settle("Undo of that");
        self.are("Undo of that", &["03-09 14-16", "03-10 17-19", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);

        println!("\nnot this one");
        let b = self.block_of("evening");
        assert!(self.blocks.borrow().contains(root(&b.id)));
        self.say("its block is deleted at Google", self.write(To::Delete { calendar: &self.into.id, event: &b.id }, None).is_ok(), "");
        self.settle("it is deleted at Google");
        self.alter("evening", 0, at(3, 10, 16, 18), Which::This);
        self.settle("and its event moves");
        self.are("it stays away", &["03-09 14-16", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);
        let h = self.of(&self.store, "evening")[0].clone();
        match whole::again(&self.book(), &h.event, &self.into, TITLE, &clock::now()) {
            Some(act) => _ = self.put(act),
            None => self.say("the tick brings it back", false, "it isn't offered"),
        }
        self.settle("the tick brings it back");
        self.are("the tick brings it back", &["03-09 14-16", "03-10 16-18", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);

        println!("\nwhat Google does by itself");
        let row = self.block_of("row");
        assert!(self.blocks.borrow().contains(root(&row.id)));
        let none = format!("{}_20280315T090000Z", row.id);
        let said = |r: Result<Value, Fault>| match r {
            Ok(v) => format!("taken, {}", text(&v, "status")),
            Err(e) => plain(&Failure::Net(e)),
        };
        println!("      a day that the series doesn't have is read: {}", said(self.google.get(&format!("calendars/{}/events/{none}", escape(&self.into.id)))));
        println!("      and changed: {}", said(self.write(To::Patch { calendar: &self.into.id, event: &none }, Some(json!({ "start": { "dateTime": "2028-03-15T06:00:00+01:00" }, "end": { "dateTime": "2028-03-15T07:00:00+01:00" } })))));
        self.settle("after that");
        self.are("nothing of it is left", &["03-09 14-16", "03-10 16-18", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);
        let again = self.at_google(false).into_iter().find(|e| text(e, "id") == &*self.block_of("morning").id).expect("the block");
        let twice = json!({ "id": again["id"], "summary": TITLE, "visibility": "private", "start": again["start"], "end": again["end"], "extendedProperties": again["extendedProperties"], "reminders": { "useDefault": false } });
        println!("      a block that is there already is made once more: {}", said(self.write(To::Make { calendar: &self.into.id }, Some(twice))));

        println!("\nit stops");
        let off = whole::turn(&self.store, &Turn { on: false, anew: false, ..turn.clone() }).expect("turn");
        self.settle("it stops");
        self.are("no block is left", &[]);
        self.store.take_back(&off).expect("take back");
        self.settle("Undo");
        self.are("Undo brings them back", &["03-09 14-16", "03-10 16-18", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);
        whole::turn(&self.store, &Turn { on: false, keep: true, anew: false, ..turn }).expect("turn");
        self.alter("morning", 0, at(3, 9, 9, 10), Which::This);
        self.settle("it stops, and the blocks are kept");
        self.are("kept blocks stay as they are", &["03-09 14-16", "03-10 16-18", "03-14 10-11", "03-22 15-16", "04-04 12-13", "04-11 10-11"]);
        self.say("nothing was held or refused", self.store.waiting().expect("waiting").is_empty(), "");
    }

    /// The trial's events at the server, the versions of all others, and how
    /// many of those a choice would make blocks for.
    fn there(&self) -> (Vec<Text>, BTreeSet<(String, String)>) {
        let (mut all, mut others) = (Vec::new(), BTreeSet::new());
        let ours = |t: &Text| {
            let events = t.events.as_deref().unwrap_or_default();
            let begins = |e: &Value| ["/start/dateTime", "/start/date"].iter().find_map(|p| e.pointer(p)?.as_str()).is_some_and(|s| s.starts_with("2028-"));
            let mut named = events.iter().filter(|e| !text(e, "summary").is_empty()).peekable();
            named.peek().is_some() && named.all(|e| text(e, "summary").starts_with(TITLE) && begins(e))
        };
        self.copies.set(self.copies.get() + 1);
        let empty = Store::open(&self.folder.join(format!("empty{}", self.copies.get()))).expect("an empty copy");
        let asked = self.server.changes(&Ask { store: &empty, now: seconds(), stop: &|| false }, &self.from, None, &mut |p| {
            let (mine, not): (Vec<Text>, Vec<Text>) = p.texts.into_iter().partition(ours);
            all.extend(mine);
            others.extend(not.into_iter().map(|t| (t.address, t.etag)));
            Ok(())
        });
        if let Err(e) = asked {
            panic!("the calendar can't be read: {}", plain(&e));
        }
        (all, others)
    }

    /// Deletes every event and block of the trial, each by its address.
    fn clean(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        println!("      {} events and {} blocks to delete", self.there().0.len(), self.at_google(false).len());
        for _ in 0..4 {
            for e in self.at_google(false) {
                if let Err(e) = self.write(To::Delete { calendar: &self.into.id, event: root(text(&e, "id")) }, None)
                    && !matches!(e, Fault::Expired | Fault::Unknown)
                {
                    println!("      cleaning at Google: {}", plain(&Failure::Net(e)));
                }
            }
            for t in self.there().0 {
                let w = Write { to: To::Delete { calendar: &self.from.id, event: &t.id }, mail: Mail::Nobody, etag: None, body: None, on: Some(&t) };
                if let Err(e) = self.server.write(&Ask { store: &self.store, now: seconds(), stop: &|| false }, &mode, &w) {
                    println!("      cleaning: {}", plain(&e));
                }
            }
            if self.there().0.is_empty() && self.at_google(false).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        let (a, b) = (self.there().0.len(), self.at_google(false).len());
        self.say("everything of the trial is deleted", a + b == 0, &format!("{a} events and {b} blocks left"));
        // (In every year, and whatever it is called.)
        let any = self.google.get(&format!("calendars/{}/events?privateExtendedProperty={}&maxResults=2500", escape(&self.into.id), escape("datebookWhole=1")));
        let any = any.map(|v| v["items"].as_array().into_iter().flatten().filter(|e| text(e, "status") != "cancelled").count());
        self.say("no block of a whole calendar is in the calendar at all", any == Ok(0), &format!("{any:?}"));
    }
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let (folder, step) = (args.next(), args.next());
    let Some(folder) = folder.map(PathBuf::from) else {
        eprintln!("usage: first_whole FOLDER [--clean]");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_whole: {e}");
        return 2.into();
    }
    let between = option_env!("DATEBOOK_ONLY_BETWEEN").unwrap_or("");
    let there = |key: &str| account::all().into_iter().any(|a| a.address == key && a.allowed);
    let of = |id: &str| id.split_once(' ').filter(|(key, _)| keeper(key) != Keeper::Google && there(key)).map(|(key, path)| CalId::new(key, path));
    let Some((google, from)) = between.split_once(',').filter(|(g, _)| there(g) && keeper(g) == Keeper::Google).and_then(|(g, id)| Some((g, of(id)?))) else {
        eprintln!("first_whole: only in a build for two calendars of one person (see the top of tools/first-whole)");
        return 2.into();
    };
    let store = Store::open(&folder.join("copy")).expect("the folder can be used");
    assert_eq!(Mode::of(&store).expect("mode"), Mode::Between(between.split(',').map(str::to_owned).collect()));
    let t = Trial { folder, store, server: account::connect(&from.account), google: Api::new(google), into: CalId::new(google, google), from, ours: RefCell::default(), signs: RefCell::default(), blocks: RefCell::default(), wrong: Cell::new(0), copies: Cell::new(0) };
    // Every event in the calendar gets a block, so there may be no others.
    t.round(&*t.server);
    let before = t.there().1;
    if step.as_deref() != Some("--clean") {
        assert!(t.there().0.is_empty() && t.at_google(false).is_empty(), "events of an earlier trial are still there: --clean first");
        // (Counted from the calendar itself. What a choice would do is what is
        // being tried here.)
        let to_come = |e: &datebook_core::Event| e.status != Status::Cancelled && (!e.repeat.is_empty() || e.end.moment(&zone()).timestamp().as_second() > seconds());
        let book = t.book();
        let Some(events) = book.events(&t.from) else {
            eprintln!("first_whole: the calendar isn't there");
            return 2.into();
        };
        let others: Vec<_> = events.all.values().filter(|e| to_come(e)).collect();
        if !others.is_empty() {
            println!("the calendar has {} events of somebody's from today on: they are taken out of the trial's copy, and stay as they are\n", others.len());
            let ids: Vec<String> = others.iter().map(|e| e.id.to_string()).collect();
            if let Err(e) = t.pass_over(&ids) {
                eprintln!("first_whole: they can't be passed over: {e}");
                return 2.into();
            }
        }
        if t.book().events(&t.from).is_none_or(|all| all.all.values().any(|e| to_come(e))) {
            eprintln!("first_whole: events of somebody's would get blocks");
            return 2.into();
        }
        let began = Instant::now();
        t.round(&t.google);
        println!("both accounts read in {} s\n", began.elapsed().as_secs());
        if std::panic::catch_unwind(AssertUnwindSafe(|| t.trial())).is_err() {
            t.say("the trial", false, "stopped halfway");
        }
        println!();
    }
    t.clean();
    t.say("what else was in the calendar is as it was", before == t.there().1, &format!("{} events", before.len()));
    println!("{} wrong", t.wrong.get());
    if t.wrong.get() == 0 { 0.into() } else { 1.into() }
}
