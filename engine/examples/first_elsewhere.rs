//! Tries an account at Fastmail or another CalDAV server, and says where the
//! server does something else than Datebook expects.
//!
//!     first_elsewhere FOLDER where NAME FILE
//!     first_elsewhere FOLDER [STEP | --clean]
//!
//! `where` only reads. It looks for the one calendar called NAME and writes
//! what a build calls it to FILE, because that has the account's address.
//!
//! The rest only runs in a build for that calendar. With
//! `DATEBOOK_ONLY_CALENDAR="fastmail:ADDRESS /dav/…/"` it makes, changes and
//! deletes events without guests. With
//! `DATEBOOK_ONLY_BETWEEN="GOOGLE,fastmail:ADDRESS /dav/…/"` it invites one
//! account of a person from the other, and nobody else is ever invited.
//! Nothing but its own events is changed: they are in 2028, have a title of
//! their own, and all of them are deleted at the end, also when something
//! fails. What is printed is about those alone. FOLDER is empty and private;
//! tools/first-elsewhere makes it.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    panic::AssertUnwindSafe,
    path::PathBuf,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId, Event,
    account::{self, Keeper, keeper},
    change::{self, Act, Do, Draft, Mail, Parts, Spot, Which},
    clock::seconds,
    days::{self, Happening, Pick},
    model::{Reply, text, yes},
    net::{Api, Fault, Mode, To, Write, escape},
    people::{self, Sees},
    queue::{Done, Held},
    server::{Ask, Server, Text},
    store::Store,
    sync::{self, Failure},
};
use jiff::{civil::date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

const TITLE: &str = "Datebook trial";
const MARK: &str = "datebookTrial=1";

type Step = fn(&Trial);

struct Trial {
    folder: PathBuf,
    store: Store,
    server: Box<dyn Server>,
    calendar: CalId,
    /// The other account, in a build that invites.
    google: Option<(Api, String)>,
    ours: RefCell<BTreeSet<String>>,
    wrong: Cell<usize>,
    copies: Cell<usize>,
}

/// The event an ID is about: a day's is that of its series and a time.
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

fn moment(w: &When) -> jiff::Timestamp {
    w.moment(&TimeZone::UTC).timestamp()
}

/// A stand-in brings no mail from one account to the other, so what waits for
/// that goes wrong there, and soon.
fn rehearsed() -> bool {
    std::env::var_os("OLO_CALENDAR_SERVER").is_some()
}

/// A fault without the server's words, which can name an address.
fn plain(f: &Failure) -> String {
    match f {
        Failure::Net(Fault::Refused(n, _)) => format!("refused ({n})"),
        Failure::Net(Fault::Unreachable(_)) => "not reached".into(),
        other => other.to_string(),
    }
}

/// Lines of an event's text in one piece each, without the times of writing.
fn lines(t: &str) -> Vec<String> {
    let t = t.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    t.lines().filter(|l| !l.starts_with("DTSTAMP") && !l.starts_with("LAST-MODIFIED")).map(str::to_owned).collect()
}

impl Trial {
    fn say(&self, what: &str, fine: bool, more: &str) {
        if !fine {
            self.wrong.set(self.wrong.get() + 1);
        }
        println!("{} {what}{}{more}", if fine { "ok   " } else { "WRONG" }, if more.is_empty() { "" } else { ": " });
    }

    fn ask<'a>(&'a self, stop: &'a dyn Fn() -> bool) -> Ask<'a> {
        Ask { store: &self.store, now: seconds(), stop }
    }

    /// The last guard: only what this trial made, and only these two people.
    fn put(&self, act: Act) -> Done {
        let known = |g: &Value| self.google.as_ref().is_some_and(|(_, a)| text(g, "email").eq_ignore_ascii_case(a)) || text(g, "email").eq_ignore_ascii_case(account::login(&self.calendar.account));
        for c in &act {
            assert!(c.calendar == self.calendar, "another calendar");
            assert!(self.google.is_some() || c.mail != Some(Mail::All), "mail");
            match &c.what {
                Do::Make { event } => {
                    assert!(text(event, "summary").starts_with(TITLE), "an event without its title");
                    assert!(event["attendees"].as_array().into_iter().flatten().all(known), "an event for someone else");
                    self.ours.borrow_mut().insert(c.event.clone());
                }
                Do::Edit { to, .. } => assert!(!to.contains_key("guests") && !to.contains_key("attendees") || self.google.is_some(), "guests"),
                _ => {}
            }
            assert!(self.ours.borrow().contains(root(&c.event)), "an event this trial didn't make");
        }
        self.store.put(&act).expect("put")
    }

    fn make(&self, more: &str, change: impl FnOnce(&mut Draft), start: When, end: When) -> String {
        let mut d = Draft { title: format!("{TITLE} {more}"), reminders: Some(Vec::new()), ..Draft::new(self.calendar.clone(), start, end) };
        change(&mut d);
        let mail = if d.guests.is_empty() { None } else { Some(Mail::All) };
        let done = self.put(d.act(mail));
        self.go(&format!("make {more}"));
        done.act[0].event.clone()
    }

    /// A round, later than any deletion waits.
    fn go(&self, what: &str) {
        for w in self.quietly(what) {
            self.say(what, false, &format!("held {:?}: {}", w.0, w.1));
        }
    }

    /// The same. Answers with what waits then, which is let go.
    fn quietly(&self, what: &str) -> Vec<(Held, String)> {
        for _ in 0..3 {
            match sync::round(&self.store, &*self.server, seconds() + 60, false, &|| false) {
                Ok(_) => {
                    let all = self.store.waiting().expect("waiting");
                    all.iter().for_each(|w| self.store.discard(w.n).expect("discard"));
                    return all.into_iter().map(|w| (w.held, w.why)).collect();
                }
                Err(e) => println!("      {what}: {}, once more", plain(&e)),
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        self.say(what, false, "no round went well");
        Vec::new()
    }

    /// The trial's own events of this account as a copy has them.
    fn of(&self, store: &Store, title: &str) -> Vec<Happening> {
        let book = Book::open(store).expect("book");
        let day = |y| date(y, 1, 1).to_zoned(zone()).unwrap();
        let pick = Pick { calendar: &|c| c.id.account == self.calendar.account, declined: true };
        days::between(&book, &day(2028), &day(2029), &pick).into_iter().filter(|h| h.event.title.starts_with(TITLE) && h.event.title.contains(title)).collect()
    }

    fn here(&self, title: &str) -> Vec<Happening> {
        self.of(&self.store, title)
    }

    fn spot(&self, title: &str, n: usize) -> Spot {
        Spot::of(self.here(title).get(n).unwrap_or_else(|| panic!("no {title} {n}")))
    }

    fn alter(&self, title: &str, n: usize, parts: Parts, which: Which, mail: Option<Mail>) -> Done {
        self.put(change::alter(&self.store, &self.spot(title, n), parts, which, mail).expect("alter"))
    }

    fn delete(&self, title: &str, n: usize, which: Which, mail: Option<Mail>) -> Done {
        self.put(change::delete(&self.store, &self.spot(title, n), which, mail, seconds()).expect("delete"))
    }

    fn starts(&self, title: &str) -> String {
        self.here(title).iter().map(|h| h.start.strftime("%d-%m %H:%M").to_string()).collect::<Vec<_>>().join(", ")
    }

    /// The text of one event as the server has it now.
    fn text(&self, id: &str) -> Option<Text> {
        assert!(self.ours.borrow().contains(root(id)));
        match self.server.event(&self.ask(&|| false), &self.calendar, id) {
            Ok(p) => p.texts.into_iter().next(),
            Err(_) => None,
        }
    }

    /// A copy that begins anew has the same of the trial's events.
    fn same(&self, what: &str) {
        self.copies.set(self.copies.get() + 1);
        let fresh = Store::open(&self.folder.join(format!("fresh{}", self.copies.get()))).expect("a second copy");
        if let Err(e) = sync::round(&fresh, &*account::connect(&self.calendar.account), seconds(), false, &|| false) {
            return self.say(what, false, &format!("the second copy: {}", plain(&e)));
        }
        let shown = |s: &Store| self.of(s, "").iter().map(|h| format!("{} {} {:?}", h.start, h.end, h.event)).collect::<BTreeSet<_>>();
        let (a, b) = (shown(&self.store), shown(&fresh));
        self.say(&format!("{what}, and a new copy has the same"), a == b, &if a == b { format!("{} events", a.len()) } else { format!("only here {:?}, only there {:?}", a.difference(&b).collect::<Vec<_>>(), b.difference(&a).collect::<Vec<_>>()) });
    }

    // Without guests.

    fn one(&self) {
        let odd = "one, with; signs \\ and “words” in a line that is long enough to be folded somewhere, é, 日本 and 🎻 too";
        let id = self.make(odd, |d| {
            d.place = "Kade 12; back door".into();
            d.notes = "One\nTwo, three".into();
            d.reminders = Some(vec![15]);
        }, hour(3, 8, 10), hour(3, 8, 11));
        let Some(t) = self.text(&id) else { return self.say("a new event is there", false, "") };
        let all = lines(&t.text);
        self.say("a new event is there", all.iter().any(|l| l.contains('🎻')) && !t.text.contains("ATTENDEE"), &format!("{} bytes, {}", t.text.len(), if t.etag.is_empty() { "no sign" } else { "with a sign" }));
        self.say("with its reminder", all.iter().any(|l| l.starts_with("TRIGGER") && l.ends_with("-PT15M")), "");
        let names: BTreeSet<&str> = all.iter().filter_map(|l| l.split([':', ';']).next()).collect();
        println!("      its lines: {}", names.into_iter().collect::<Vec<_>>().join(" "));
        self.same("a new event");
        self.alter("one", 0, to("when", change::span(&hour(3, 9, 14), &hour(3, 9, 16))), Which::This, None);
        self.go("move");
        self.say("it moved", self.starts("one") == "09-03 14:00", &self.starts("one"));
        self.alter("one", 0, to("location", json!("")), Which::This, None);
        self.alter("one", 0, to("reminders", change::reminders(Some(&[5, 60]))), Which::This, None);
        self.go("two changes at once");
        let e = self.here("one")[0].event.clone();
        self.say("two changes at once", e.place.is_empty() && e.reminders.as_ref().is_some_and(|r| r.len() == 2), &format!("{:?}", e.reminders));
        self.same("changes of it");
        let gone = self.delete("one", 0, Which::This, None);
        self.go("delete");
        self.say("it is deleted", self.here("one").is_empty() && self.text(&id).is_none(), "");
        self.store.take_back(&gone).expect("take back");
        self.go("undo of that");
        self.say("undo brings it back", self.here("one").len() == 1 && self.text(&id).is_some(), "");
        self.same("undo of a deletion");
    }

    fn whole_days(&self) {
        let d = |n| When::Date(date(2028, 3, n));
        let id = self.make("days", |_| {}, d(13), d(15));
        let t = self.text(&id).map(|t| lines(&t.text)).unwrap_or_default();
        self.say("two whole days", t.iter().any(|l| l.starts_with("DTSTART;VALUE=DATE:20280313")) && t.iter().any(|l| l.starts_with("DTEND;VALUE=DATE:20280315")), "");
        self.alter("days", 0, to("when", change::span(&hour(3, 13, 9), &hour(3, 13, 10))), Which::This, None);
        self.go("days become a time");
        self.say("days become a time", self.here("days").first().is_some_and(|h| !h.all_day), &self.starts("days"));
        self.alter("days", 0, to("when", change::span(&d(16), &d(17))), Which::This, None);
        self.go("and back");
        self.say("and back", self.here("days").first().is_some_and(|h| h.all_day), &self.starts("days"));
        let far = |h| When::Zoned(date(2028, 3, 20).at(h, 0, 0, 0).in_tz("America/New_York").unwrap());
        self.make("far", |_| {}, far(9), far(10));
        self.say("a time in another zone", self.here("far").first().is_some_and(|h| h.start.timestamp() == moment(&far(9))), &self.starts("far"));
        self.same("days and zones");
    }

    fn a_series(&self) {
        // (Over the last Sunday of March, when the clocks change.)
        let id = self.make("row", |d| d.repeat = Some("FREQ=WEEKLY;COUNT=5".into()), hour(3, 14, 10), hour(3, 14, 11));
        let is = |what: &str, all: &str| self.say(what, self.starts("row") == all, &self.starts("row"));
        is("a series", "14-03 10:00, 21-03 10:00, 28-03 10:00, 04-04 10:00, 11-04 10:00");
        self.alter("row", 1, to("when", change::span(&hour(3, 22, 15), &hour(3, 22, 16))), Which::This, None);
        self.go("one day moves");
        self.delete("row", 2, Which::This, None);
        self.go("one day goes");
        is("one day moved and one gone", "14-03 10:00, 22-03 15:00, 04-04 10:00, 11-04 10:00");
        self.same("days of a series");
        let split = self.alter("row", 2, to("location", json!("Old church")), Which::Following, None);
        self.go("this and following");
        self.say("this and following", self.here("row").iter().map(|h| h.event.place.as_str()).collect::<Vec<_>>() == ["", "", "Old church", "Old church"], &self.starts("row"));
        self.same("a series in two");
        self.store.take_back(&split).expect("take back");
        self.go("undo of that");
        self.say("undo makes it one again", self.here("row").len() == 4 && self.here("row").iter().all(|h| h.event.place.is_empty()), &self.starts("row"));
        self.same("undo of a split");
        self.alter("row", 0, to("when", change::span(&hour(3, 14, 12), &hour(3, 14, 13))), Which::All, None);
        self.go("the whole series moves");
        println!("      the whole series two hours later: {}", self.starts("row"));
        self.same("a series that moves");
        let gone = self.delete("row", 0, Which::All, None);
        self.go("the series goes");
        self.say("the series is deleted", self.here("row").is_empty() && self.text(&id).is_none(), "");
        self.store.take_back(&gone).expect("take back");
        self.go("undo of that");
        self.say("undo brings the series back", self.here("row").len() == 4, &self.starts("row"));
        self.same("undo of deleting a series");
    }

    /// Another program changes the same event meanwhile.
    fn a_clash(&self) {
        let id = self.make("clash", |_| {}, hour(4, 18, 10), hour(4, 18, 11));
        let other = Store::open(&self.folder.join("other")).expect("another copy");
        let theirs = account::connect(&self.calendar.account);
        let round = |what: &str| {
            if let Err(e) = sync::round(&other, &*theirs, seconds() + 60, false, &|| false) {
                self.say(what, false, &plain(&e));
            }
        };
        round("the other program reads");
        let spot = self.of(&other, "clash").first().map(Spot::of).expect("the other has it");
        let change = change::alter(&other, &spot, to("summary", json!(format!("{TITLE} clash, theirs"))), Which::This, None).expect("alter");
        assert!(change.iter().all(|c| c.calendar == self.calendar && root(&c.event) == id));
        other.put(&change).expect("put");
        round("the other program writes");
        // The same part in both places: the person is asked.
        self.alter("clash", 0, to("summary", json!(format!("{TITLE} clash, ours"))), Which::This, None);
        let held = self.quietly("both changed the title");
        self.say("both changed the title, and the person is asked", held.iter().map(|h| h.0).collect::<Vec<_>>() == [Held::Clash], &format!("{held:?}"));
        let there = self.text(&id).map(|t| t.text).unwrap_or_default();
        self.say("nothing was written over", there.contains("clash\\, theirs"), "");
        self.go("read");
        // Other parts: both stay.
        let spot = self.of(&other, "clash").first().map(Spot::of).expect("the other has it");
        let change = change::alter(&other, &spot, to("location", json!("Theirs")), Which::This, None).expect("alter");
        other.put(&change).expect("put");
        round("the other program writes");
        self.alter("clash", 0, to("description", json!("Ours")), Which::This, None);
        self.go("both changed another part");
        let e = self.here("clash")[0].event.clone();
        self.say("both changed another part, and both stay", e.place == "Theirs" && e.notes.contains("Ours"), "");
        self.same("changes in two places");
    }

    // Between two accounts of one person.

    fn other(&self) -> &(Api, String) {
        self.google.as_ref().expect("the other account")
    }

    /// Waits for what comes by mail, and says how long that took.
    fn wait(&self, what: &str, long: u64, so: impl Fn() -> bool) -> bool {
        let began = Instant::now();
        let long = if rehearsed() { 1 } else { long };
        loop {
            let fine = so();
            if fine || began.elapsed() > Duration::from_secs(long) {
                self.say(what, fine, &format!("{} s", began.elapsed().as_secs()));
                return fine;
            }
            std::thread::sleep(Duration::from_secs(if rehearsed() { 1 } else { 5 }));
        }
    }

    /// The other account's copy of one of our events, by the ID that both have.
    fn at_google(&self, uid: &str) -> Option<Value> {
        let (api, who) = self.other();
        let v = api.get(&format!("calendars/{}/events?iCalUID={}&showDeleted=true", escape(who), escape(uid))).ok()?;
        v["items"].as_array()?.iter().find(|e| text(e, "summary").starts_with(TITLE) || text(e, "status") == "cancelled").cloned()
    }

    fn google_write(&self, to: To, mail: Mail, body: Option<Value>) -> Result<Value, Fault> {
        let mode = Mode::of(&self.store).expect("mode");
        for _ in 0..3 {
            match self.other().0.write(&mode, &Write { to, mail, etag: None, body: body.clone(), on: None }) {
                Err(Fault::Wait(_)) => std::thread::sleep(Duration::from_secs(5)),
                other => return other,
            }
        }
        Err(Fault::Unknown)
    }

    fn reply_of(e: &Event, who: &str) -> Option<Reply> {
        e.guests.iter().find(|g| g.address.eq_ignore_ascii_case(who)).map(|g| g.reply)
    }

    fn invites_google(&self) {
        let who = self.other().1.clone();
        // (Gmail lays mails with the same title together, and then an answer
        // can go to an earlier trial's.)
        let id = self.make(&format!("ours {}", datebook_core::clock::now().strftime("%H.%M")), |d| d.guests = vec![(who.clone(), String::new())], hour(5, 8, 10), hour(5, 8, 11));
        let Some(t) = self.text(&id) else { return self.say("the meeting is there", false, "") };
        // (Without the addresses.)
        for l in lines(&t.text).iter().filter(|l| l.starts_with("ATTENDEE") || l.starts_with("ORGANIZER")) {
            let (head, _) = l.split_once(":mailto:").or_else(|| l.split_once(":MAILTO:")).unwrap_or((l, ""));
            let kept: Vec<&str> = head.split(';').filter(|p| !p.starts_with("CN=") && !p.contains('@')).collect();
            println!("      {}", kept.join(";"));
        }
        let e = self.here("ours")[0].event.clone();
        self.say("the meeting is there, and the guest was reached", e.others().count() == 1 && e.guests.iter().all(|g| g.unreached.is_none()), &format!("{:?}", e.guests.iter().map(|g| (g.me, g.reply, g.unreached.is_some())).collect::<Vec<_>>()));
        let uid = e.uid.to_string();
        let is_there = || self.at_google(&uid).is_some_and(|v| text(&v, "status") != "cancelled");
        let mut came = false;
        if std::env::var_os("DATEBOOK_BY_HAND").is_some() {
            // (Google can be set to wait for an answer to the mail before it
            // puts an invitation in the calendar.)
            println!("      now the person answers the mail, within ten minutes");
            self.wait("the host hears what was answered to the mail", 600, || {
                self.go("an answer to the mail");
                self.here("ours").first().and_then(|h| Self::reply_of(&h.event, &who)).is_some_and(|r| r != Reply::Waiting)
            });
            println!("      the answer is {:?}", self.here("ours").first().and_then(|h| Self::reply_of(&h.event, &who)));
            came = self.wait("the invitation is in the calendar at Google", 30, is_there);
        } else if self.wait("the invitation is in the calendar at Google", 60, is_there) {
            came = true;
            let v = self.at_google(&uid).unwrap_or_default();
            let event = text(&v, "id").to_owned();
            println!("      there it is {}, and says {:?} of its guest", text(&v, "status"), v["attendees"].as_array().into_iter().flatten().find(|g| yes(g, "self")).map(|g| text(g, "responseStatus").to_owned()));
            let answer = json!({ "attendeesOmitted": true, "attendees": [{ "email": who, "self": true, "responseStatus": "accepted" }] });
            match self.google_write(To::Patch { calendar: &who, event: &event }, Mail::All, Some(answer)) {
                Ok(_) => {
                    self.wait("the host hears the answer", 240, || {
                        self.go("an answer");
                        self.here("ours").first().is_some_and(|h| Self::reply_of(&h.event, &who) == Some(Reply::Yes))
                    });
                }
                Err(e) => self.say("an answer at Google", false, &plain(&Failure::Net(e))),
            }
        }
        let answered = Self::reply_of(&self.here("ours")[0].event, &who);
        // A reminder is nobody else's, so no mail goes.
        let before = self.at_google(&uid).map(|v| text(&v, "updated").to_owned());
        self.alter("ours", 0, to("reminders", change::reminders(Some(&[5]))), Which::This, None);
        self.go("one's own reminder");
        std::thread::sleep(Duration::from_secs(if rehearsed() { 1 } else { 30 }));
        self.say("one's own reminder tells nobody", self.at_google(&uid).map(|v| text(&v, "updated").to_owned()) == before && self.here("ours")[0].event.reminders == Some(vec![5]), "");
        self.say("the answer is still there", Self::reply_of(&self.here("ours")[0].event, &who) == answered, &format!("{answered:?}"));
        // A change of which nobody said that the guest may hear, isn't sent.
        self.alter("ours", 0, to("location", json!("Unasked")), Which::This, None);
        let held = self.quietly("a change that nobody was asked about");
        self.say("a change waits for the question about mail", held.iter().map(|h| h.0).collect::<Vec<_>>() == [Held::Asks], &format!("{:?}", held.iter().map(|h| h.0).collect::<Vec<_>>()));
        self.go("read");
        let at = hour(5, 9, 14);
        self.alter("ours", 0, to("when", change::span(&at, &hour(5, 9, 15))), Which::This, Some(Mail::All));
        self.go("another time");
        if came {
            self.wait("the new time is at Google", 180, || self.at_google(&uid).and_then(|v| v.pointer("/start/dateTime")?.as_str()?.parse::<jiff::Timestamp>().ok()) == Some(moment(&at)));
        }
        println!("      after another time the host has {:?} of the guest", Self::reply_of(&self.here("ours")[0].event, &who));
        self.same("a meeting");
        self.delete("ours", 0, Which::This, Some(Mail::All));
        self.go("cancel");
        self.say("the meeting is cancelled", self.here("ours").is_empty() && self.text(&id).is_none(), "");
        if came {
            self.wait("it goes from the calendar at Google", 180, || self.at_google(&uid).is_none_or(|v| text(&v, "status") == "cancelled"));
        }
    }

    fn google_invites(&self) {
        let (host, guest) = (self.other().1.clone(), account::login(&self.calendar.account).to_owned());
        let id = change::new_id();
        let e = json!({ "id": id, "summary": format!("{TITLE} theirs {}", datebook_core::clock::now().strftime("%H.%M")), "visibility": "private", "reminders": { "useDefault": false }, "extendedProperties": { "shared": { "datebookTrial": "1" } },
            "start": change::written(&hour(5, 15, 10)), "end": change::written(&hour(5, 15, 11)), "attendees": [{ "email": host, "responseStatus": "accepted" }, { "email": guest }] });
        self.ours.borrow_mut().insert(id.clone());
        if let Err(e) = self.google_write(To::Make { calendar: &host }, Mail::All, Some(e)) {
            return self.say("Google invites", false, &plain(&Failure::Net(e)));
        }
        let there = || {
            self.go("an invitation");
            self.here("theirs").into_iter().next()
        };
        if !self.wait("Google's invitation is in a calendar there", 240, || there().is_some()) {
            return;
        }
        let h = there().expect("it is there");
        let own = h.event.calendar == self.calendar;
        println!("      it is in {}", if own { "the calendar of the trial" } else { "another calendar, so it is only looked at" });
        self.say("it asks for an answer", h.event.reply == Some(Reply::Waiting) && h.event.organiser.as_ref().is_some_and(|o| !o.me), &format!("{:?}", h.event.reply));
        if own {
            // (The server gave it a name of its own.)
            self.ours.borrow_mut().insert(root(&h.event.id).to_owned());
            for a in [Reply::Maybe, Reply::Yes] {
                self.put(change::reply(&self.store, &self.spot("theirs", 0), a, "", Which::This).expect("reply"));
                self.go("an answer");
                let word = if a == Reply::Yes { "accepted" } else { "tentative" };
                self.wait(&format!("Google hears {a:?}"), 240, || {
                    let v = self.other().0.get(&format!("calendars/{}/events/{}", escape(&host), escape(&id))).unwrap_or_default();
                    v["attendees"].as_array().into_iter().flatten().any(|g| text(g, "email").eq_ignore_ascii_case(&guest) && text(g, "responseStatus") == word)
                });
            }
            self.same("an invitation");
        }
        let at = hour(5, 16, 14);
        let when = json!({ "start": change::written(&at), "end": change::written(&hour(5, 16, 15)) });
        if let Err(e) = self.google_write(To::Patch { calendar: &host, event: &id }, Mail::All, Some(when)) {
            self.say("Google moves it", false, &plain(&Failure::Net(e)));
        }
        self.wait("the new time is there", 240, || there().is_some_and(|h| h.start.timestamp() == moment(&at)));
        println!("      after another time the answer there is {:?}", there().map(|h| h.event.reply));
        if let Err(e) = self.google_write(To::Delete { calendar: &host, event: &id }, Mail::All, None) {
            self.say("Google cancels", false, &plain(&Failure::Net(e)));
        }
        self.wait("it is cancelled there", 240, || there().is_none());
        // (Some servers leave it, with the word that it was cancelled.)
        println!("      afterwards {} of it there, in {}", self.here("theirs").len(), if own { "the calendar of the trial" } else { "another calendar" });
    }

    fn busy(&self) {
        self.make("busy", |_| {}, hour(5, 22, 10), hour(5, 22, 11));
        let span = (moment(&hour(5, 22, 0)).as_second(), moment(&hour(5, 23, 0)).as_second());
        let mine = account::login(&self.calendar.account).to_owned();
        let mut who = vec![mine];
        who.extend(self.google.as_ref().map(|g| g.1.clone()));
        match people::ask(&[&*self.server], &who, span, None) {
            Ok(all) => {
                let of = |p: &people::Person| format!("{}, {} times", match p.sees { Sees::Nothing => "sees nothing", Sees::Busy => "sees busy times", Sees::Details => "sees what it is" }, p.busy.len());
                let wanted = [(moment(&hour(5, 22, 10)).as_second(), moment(&hour(5, 22, 11)).as_second())];
                // (Fastmail says nothing of someone whose address isn't the
                // account's own name. Datebook has one's own times itself.)
                if all[0].sees == Sees::Nothing {
                    println!("      it doesn't say when one is busy oneself");
                } else {
                    self.say("when one is busy oneself", all[0].busy.iter().map(|b| (b.from, b.to)).collect::<Vec<_>>() == wanted, &of(&all[0]));
                }
                if let Some(p) = all.get(1) {
                    println!("      about somebody at Google it {}", of(p));
                }
            }
            Err(e) => self.say("when people are busy", false, &plain(&Failure::Net(e.1))),
        }
    }

    // At the end.

    /// The trial's events in its calendar, as the server has them, and the
    /// signs of the versions of all others. It asks with an empty copy:
    /// what a copy knows already isn't told again.
    fn both(&self) -> (Vec<Text>, BTreeSet<(String, String)>) {
        let (mut all, mut others) = (Vec::new(), BTreeSet::new());
        let ours = |t: &Text| {
            let events = t.events.as_deref().unwrap_or_default();
            let at = |e: &Value| ["/start/dateTime", "/start/date"].iter().find_map(|p| e.pointer(p)?.as_str()).is_some_and(|s| s.starts_with("2028-"));
            // (A day that was taken out of a series has no title. An event
            // with none at all isn't the trial's.)
            let mut named = events.iter().filter(|e| !text(e, "summary").is_empty()).peekable();
            named.peek().is_some() && named.all(|e| text(e, "summary").starts_with(TITLE) && at(e))
        };
        self.copies.set(self.copies.get() + 1);
        let empty = Store::open(&self.folder.join(format!("empty{}", self.copies.get()))).expect("an empty copy");
        let asked = self.server.changes(&Ask { store: &empty, now: seconds(), stop: &|| false }, &self.calendar, None, &mut |p| {
            let (mine, not): (Vec<Text>, Vec<Text>) = p.texts.into_iter().partition(ours);
            all.extend(mine);
            others.extend(not.into_iter().map(|t| (t.address, t.etag)));
            Ok(())
        });
        // (Not knowing isn't the same as nothing.)
        if let Err(e) = asked {
            panic!("the calendar can't be read: {}", plain(&e));
        }
        (all, others)
    }

    fn left(&self) -> Vec<Text> {
        self.both().0
    }

    fn left_at_google(&self) -> Vec<Value> {
        let Some((api, who)) = &self.google else { return Vec::new() };
        let mine = account::login(&self.calendar.account);
        let ours = |e: &Value| {
            let made = e.pointer("/extendedProperties/shared/datebookTrial").and_then(Value::as_str) == Some("1");
            let came = e.pointer("/organizer/email").and_then(Value::as_str).is_some_and(|o| o.eq_ignore_ascii_case(mine));
            text(e, "status") != "cancelled" && text(e, "summary").starts_with(TITLE) && (made || came)
        };
        let mut all: Vec<Value> = Vec::new();
        for ask in [format!("sharedExtendedProperty={}", escape(MARK)), format!("q={}", escape(TITLE))] {
            let v = api.get(&format!("calendars/{}/events?{ask}&timeMin=2028-01-01T00:00:00Z&timeMax=2029-01-01T00:00:00Z&maxResults=2500", escape(who))).unwrap_or_default();
            all.extend(v["items"].as_array().into_iter().flatten().filter(|e| ours(e)).cloned());
        }
        all.sort_by(|a, b| text(a, "id").cmp(text(b, "id")));
        all.dedup_by(|a, b| a["id"] == b["id"]);
        all
    }

    /// Deletes every event of the trial, each by its address and nothing else.
    fn clean(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        // (The guards know a calendar by the copy's list.)
        self.go("the last round");
        println!("      {} and {} to delete", self.left().len(), self.left_at_google().len());
        for _ in 0..4 {
            for e in self.left_at_google() {
                let (id, who) = (text(&e, "id"), &self.other().1);
                // (Of one that was made there the guest has a copy, which
                // goes when they hear of it.)
                let mail = if e.pointer("/extendedProperties/shared/datebookTrial").is_some() { Mail::All } else { Mail::Nobody };
                if let Err(e) = self.google_write(To::Delete { calendar: who, event: root(id) }, mail, None)
                    && !matches!(e, Fault::Expired | Fault::Unknown)
                {
                    println!("      cleaning at Google: {}", plain(&Failure::Net(e)));
                }
            }
            for t in self.left() {
                let mail = if self.google.is_some() { Mail::All } else { Mail::Nobody };
                let w = Write { to: To::Delete { calendar: &self.calendar.id, event: &t.id }, mail, etag: None, body: None, on: Some(&t) };
                if let Err(e) = self.server.write(&self.ask(&|| false), &mode, &w) {
                    println!("      cleaning: {}", plain(&e));
                }
            }
            if self.left().is_empty() && self.left_at_google().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        let (here, google) = (self.left().len(), self.left_at_google().len());
        self.say("everything of the trial is deleted", here + google == 0, &format!("{here} and {google} left"));
    }
}

/// Finds the one calendar with a name, and writes to a private file what a
/// build calls it.
fn find(store: &Store, name: &str, file: &str) -> bool {
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
    let mut found = Vec::new();
    for a in account::all().into_iter().filter(|a| keeper(&a.address) != Keeper::Google) {
        let server = account::connect(&a.address);
        match server.list(&Ask { store, now: seconds(), stop: &|| false }, None) {
            Ok(l) => {
                println!("{} calendars, and it {} guests", l.items.len(), match l.mails.unwrap_or_default().word() { "itself" => "mails", "never" => "never mails", _ => "doesn't say whether it mails" });
                for c in l.items.iter().filter(|c| text(c, "summary") == name) {
                    println!("one has that name: {}{}", text(c, "accessRole"), if yes(c, "primary") { ", and invitations go there" } else { ", and invitations go to another" });
                    found.push(format!("{} {}", a.address, text(c, "id")));
                }
            }
            Err(e) => println!("the calendars: {}", plain(&e)),
        }
    }
    let [one] = found.as_slice() else {
        println!("{} calendars have that name", found.len());
        return false;
    };
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file).expect("the file can be written");
    f.write_all(one.as_bytes()).is_ok()
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some((folder, rest)) = args.split_first() else {
        eprintln!("usage: first_elsewhere FOLDER [where NAME FILE | STEP | --clean]");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_elsewhere: {e}");
        return 2.into();
    }
    let folder = PathBuf::from(folder);
    let store = Store::open(&folder.join("copy")).expect("the folder can be used");
    if let ["where", name, file] = rest {
        return if find(&store, name, file) { 0.into() } else { 1.into() };
    }
    let (only, between) = (option_env!("DATEBOOK_ONLY_CALENDAR").unwrap_or(""), option_env!("DATEBOOK_ONLY_BETWEEN").unwrap_or(""));
    let (google, id) = match (only, between.split_once(',')) {
        (id, None) if !id.is_empty() => (None, id),
        ("", Some((google, id))) => (Some(google), id),
        _ => {
            eprintln!("first_elsewhere: only in a build for one calendar (see the top of tools/first-elsewhere)");
            return 2.into();
        }
    };
    let there = |key: &str| account::all().into_iter().any(|a| a.address == key && a.allowed);
    let Some((key, path)) = id.split_once(' ').filter(|(key, _)| keeper(key) != Keeper::Google && there(key)) else {
        eprintln!("first_elsewhere: this isn't a calendar of an account at another server");
        return 2.into();
    };
    let google = match google {
        Some(g) if there(g) && keeper(g) == Keeper::Google => Some((Api::new(g), g.to_owned())),
        None => None,
        _ => {
            eprintln!("first_elsewhere: the other isn't an account at Google");
            return 2.into();
        }
    };
    let mode = Mode::of(&store).expect("mode");
    assert_eq!(mode, if google.is_some() { Mode::Between(between.split(',').map(str::to_owned).collect()) } else { Mode::Only(only.to_owned()) });
    let t = Trial { folder, store, server: account::connect(key), calendar: CalId::new(key, path), google, ours: RefCell::default(), wrong: Cell::new(0), copies: Cell::new(0) };
    let step = rest.first().copied();
    t.go("the first round");
    let before = t.both().1;
    if step != Some("--clean") {
        assert!(t.left().is_empty() && t.left_at_google().is_empty(), "events of an earlier trial are still there: --clean first");
        let steps: &[(&str, Step)] = if t.google.is_some() { &[("busy", Trial::busy), ("from there", Trial::invites_google), ("from Google", Trial::google_invites)] } else { &[("one", Trial::one), ("days", Trial::whole_days), ("a series", Trial::a_series), ("a clash", Trial::a_clash), ("busy", Trial::busy)] };
        for (name, step) in steps.iter().filter(|s| step.is_none_or(|w| w.split(',').any(|w| w == s.0))) {
            println!("\n{name}");
            if std::panic::catch_unwind(AssertUnwindSafe(|| step(&t))).is_err() {
                t.say(name, false, "stopped halfway");
            }
        }
        println!();
    }
    t.clean();
    let after = t.both().1;
    t.say("what was in the calendar is as it was", before == after, &format!("{} events", after.len()));
    println!("{} wrong", t.wrong.get());
    if t.wrong.get() == 0 { 0.into() } else { 1.into() }
}
