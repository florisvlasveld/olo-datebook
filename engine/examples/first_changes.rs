//! Makes, changes and deletes events of its own in one real calendar, and
//! says where Google does something else than Datebook expects.
//!
//!     first_changes FOLDER [--clean]
//!
//! It only runs in a build for one calendar (`DATEBOOK_ONLY_CALENDAR`, an
//! account's own calendar). Nothing but its own events is changed: each
//! has an ID it chose, and a mark that only this account sees. They are
//! private, free, without reminders and guests, in 2028, and all of them
//! are deleted at the end, also when something fails. (Focus time, absences
//! and places of work are as Datebook makes them, so colleagues can see them
//! for as long as the trial runs. They never decline anything.) `--clean` only does
//! that, and STEP is one part of it, or several with commas. FOLDER is empty and private; tools/first-changes makes it.
//! What is printed is about its own events alone.

use std::{cell::RefCell, collections::BTreeSet, panic::AssertUnwindSafe};

use datebook_core::{
    Book, CalId,
    account::{self, Keeper, keeper},
    busy::{self, Block},
    change::{self, Act, Do, Draft, Mail, Parts, Spot, Which},
    clock::seconds,
    days::{self, Happening, Pick},
    model::{Decline, Guard, Kind, Work, text},
    net::{Api, Fault, Mode, To, Write, escape},
    queue::{Done, Held},
    status,
    store::Store,
    sync,
};
use jiff::{ToSpan as _, Zoned, civil::date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

const TITLE: &str = "Datebook trial";
const MARK: &str = "datebookTrial=1";

/// A part of the trial.
type Step = fn(&Trial);
/// What happens to the series of that name.
type Named<'a> = &'a dyn Fn(&str);

struct Trial {
    store: Store,
    api: Api,
    calendar: CalId,
    ours: RefCell<BTreeSet<String>>,
    wrong: RefCell<usize>,
}

/// The kinds that Google may give a title of its own.
const KINDS: [&str; 3] = ["focusTime", "outOfOffice", "workingLocation"];

fn is_ours(e: &Value) -> bool {
    e.pointer("/extendedProperties/private/datebookTrial").and_then(Value::as_str) == Some("1") && (text(e, "summary").starts_with(TITLE) || KINDS.contains(&text(e, "eventType")))
}

/// Whether this declines invitations, which sends mail to others.
fn declines(e: &Value) -> bool {
    ["focusTimeProperties", "outOfOfficeProperties"].iter().filter_map(|k| e.get(*k)).any(|p| text(p, "autoDeclineMode") != "declineNone")
}

/// The mark on what is made for an event of the trial.
fn marked(mut act: Act) -> Act {
    for c in &mut act {
        if let Do::Make { event } = &mut c.what {
            event["extendedProperties"]["private"]["datebookTrial"] = json!("1");
        }
    }
    act
}

/// The event an ID is about: a day's is that of its series and a time.
fn root(id: &str) -> &str {
    let id = id.split('_').next().unwrap_or(id);
    id.strip_suffix("again").unwrap_or(id)
}

fn hour(y: i16, m: i8, d: i8, h: i8) -> When {
    When::Zoned(date(y, m, d).at(h, 0, 0, 0).to_zoned(TimeZone::get("Europe/Amsterdam").unwrap()).unwrap())
}

fn later(w: &Zoned, hours: i64) -> When {
    When::Zoned(w.saturating_add(hours.hours()))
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

    /// The third guard: only what this trial made.
    fn put(&self, act: Act) -> Done {
        for c in &act {
            assert!(c.calendar == self.calendar, "another calendar");
            assert!(c.mail != Some(Mail::All), "mail");
            if let Do::Edit { to, .. } = &c.what {
                assert!(!declines(&json!(to)), "it would decline invitations");
            }
            if let Do::Make { event } = &c.what {
                assert!(!declines(event), "it would decline invitations");
                assert!(event.pointer("/extendedProperties/private/datebookTrial").is_some() && event.get("attendees").is_none(), "an event without the mark");
                self.ours.borrow_mut().insert(c.event.clone());
            }
            assert!(self.ours.borrow().contains(root(&c.event)), "an event this trial didn't make");
        }
        self.store.put(&act).expect("put")
    }

    /// Takes an act back, which may make nothing new.
    fn back(&self, done: &Done) -> Done {
        self.store.take_back(done).expect("take back")
    }

    fn make(&self, more: &str, change: impl FnOnce(&mut Draft), start: When, end: When) -> String {
        let mut d = Draft { title: format!("{TITLE} {more}"), reminders: Some(Vec::new()), ..Draft::new(self.calendar.clone(), start, end) };
        change(&mut d);
        let mut e = d.event();
        e["visibility"] = json!("private");
        e["transparency"] = json!("transparent");
        e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
        let id = text(&e, "id").to_owned();
        self.put(change::make(&self.calendar, e, None));
        id
    }

    /// A round, later than any deletion waits. How many changes went.
    fn go(&self, what: &str) -> usize {
        for _ in 0..3 {
            match sync::round(&self.store, &self.api, seconds() + 60, false, &|| false) {
                Ok(r) => {
                    for w in self.store.waiting().expect("waiting") {
                        self.say(what, false, &format!("held {:?}: {}", w.held, w.why));
                        self.store.discard(w.n).expect("discard");
                    }
                    return r.sent;
                }
                Err(e) => println!("      {what}: {e}, once more"),
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        self.say(what, false, "no round went well");
        0
    }

    fn there(&self, id: &str) -> Value {
        assert!(self.ours.borrow().contains(root(id)));
        self.api.get(&format!("calendars/{}/events/{}", escape(&self.calendar.id), escape(id))).unwrap_or_default()
    }

    /// The trial's own events in these years, as Datebook has them.
    fn here(&self, title: &str) -> Vec<Happening> {
        let book = Book::open(&self.store).expect("book");
        let zone = TimeZone::get("Europe/Amsterdam").unwrap();
        let day = |y, m| date(y, m, 1).to_zoned(zone.clone()).unwrap();
        let pick = Pick { calendar: &|c| c.id == self.calendar, declined: true };
        days::between(&book, &day(2028, 1), &day(2029, 1), &pick).into_iter().filter(|h| h.event.title.starts_with(TITLE) && h.event.title.contains(title)).collect()
    }

    fn spot(&self, title: &str, n: usize) -> Spot {
        Spot::of(self.here(title).get(n).unwrap_or_else(|| panic!("no {title}")))
    }

    fn alter(&self, title: &str, n: usize, parts: Parts, which: Which) -> Done {
        self.put(change::alter(&self.store, &self.spot(title, n), parts, which, None).expect("alter"))
    }

    /// Everything with the mark, as Google works it out. The mark is looked
    /// at here too: were Google to pass over that part of the question, it
    /// would answer with everything there is.
    fn google(&self, more: &str) -> Vec<Value> {
        let base = format!("calendars/{}/events?privateExtendedProperty={}&maxResults=2500{more}", escape(&self.calendar.id), escape(MARK));
        let (mut path, mut all) = (base.clone(), Vec::new());
        loop {
            let v = self.api.get(&path).expect("the trial's events");
            all.extend(v["items"].as_array().cloned().unwrap_or_default());
            // (A day taken out of a series comes along, without its fields.)
            all.retain(|e: &Value| text(e, "status") != "cancelled");
            let before = all.len();
            all.retain(is_ours);
            assert!(all.len() == before, "Google sent events that aren't the trial's");
            match text(&v, "nextPageToken") {
                "" => return all,
                t => path = format!("{base}&pageToken={}", escape(t)),
            }
        }
    }

    /// Both have the same days of the trial's events.
    fn same(&self, what: &str) {
        let google: BTreeSet<String> = self
            .google("&singleEvents=true&timeMin=2028-01-01T00:00:00Z&timeMax=2028-12-31T00:00:00Z")
            .iter()
            .map(|e| {
                let at = |k: &str| match e[k]["dateTime"].as_str() {
                    Some(t) => t.parse::<jiff::Timestamp>().map(|t| t.to_string()).unwrap_or_default(),
                    None => text(&e[k], "date").to_owned(),
                };
                format!("{} {} {}", at("start"), at("end"), text(e, "summary"))
            })
            .collect();
        let here: BTreeSet<String> = self
            .here("")
            .iter()
            .map(|h| {
                // (Whole days of an absence are hours at Google.)
                let at = |z: &Zoned| if h.all_day && !status::guards(h.event.kind) { z.date().to_string() } else { z.timestamp().to_string() };
                format!("{} {} {}", at(&h.start), at(&h.end), h.event.title)
            })
            .collect();
        let odd: Vec<String> = google.difference(&here).map(|x| format!("only Google: {x}")).chain(here.difference(&google).map(|x| format!("only Datebook: {x}"))).take(6).collect();
        self.say(what, odd.is_empty(), &if odd.is_empty() { format!("{} days", google.len()) } else { odd.join("; ") });
    }

    fn one_event(&self) {
        let id = self.make("one", |d| (d.place, d.notes) = ("Kade 12".into(), "First line\nSecond line".into()), hour(2028, 3, 7, 10), hour(2028, 3, 7, 11));
        let sent = self.store.event(&self.calendar, &id).unwrap().unwrap();
        self.go("a new event");
        let there = self.there(&id);
        let fields = |v: &Value| v.as_object().into_iter().flatten().map(|x| x.0.clone()).collect::<BTreeSet<_>>();
        let changed: Vec<String> = fields(&sent).into_iter().filter(|k| there.get(k) != sent.get(k)).map(|k| format!("{k}: {} became {}", sent[&k], there.get(&k).unwrap_or(&Value::Null)).replace(&*self.calendar.id, "(address)")).collect();
        self.say("a new event is there", text(&there, "summary").ends_with("one") && text(&there, "location") == "Kade 12", &format!("Google wrote differently: [{}]; and added {:?}", changed.join("; "), fields(&there).difference(&fields(&sent)).collect::<Vec<_>>()));
        self.same("the same after making");

        let at = hour(2028, 3, 7, 10).moment(&TimeZone::UTC).with_time_zone(TimeZone::get("Europe/Amsterdam").unwrap());
        self.alter("one", 0, to("location", json!("Kade 14")), Which::This);
        let moved = self.alter("one", 0, to("when", change::span(&later(&at, 3), &later(&at, 5))), Which::This);
        let n = self.go("two edits");
        self.say("two edits", text(&self.there(&id), "location") == "Kade 14", &format!("{n} changes sent"));
        self.same("the same after moving");
        self.back(&moved);
        self.go("undo of a move");
        self.same("the same after undoing it");

        let day = |d| When::Date(date(2028, 3, d));
        let long = self.alter("one", 0, to("when", change::span(&day(8), &day(10))), Which::This);
        self.go("an hour becomes days");
        self.say("an hour becomes days", self.there(&id)["start"].get("dateTime").is_none(), &self.there(&id)["start"].to_string());
        self.same("the same as days");
        self.back(&long);
        self.go("days become an hour");
        self.same("the same as an hour again");

        let mut both = to("colorId", json!("5"));
        both.insert("reminders".into(), change::reminders(Some(&[30])));
        self.alter("one", 0, both, Which::This);
        self.alter("one", 0, to("description", Value::Null), Which::This);
        self.go("a colour, a reminder and no notes");
        let v = self.there(&id);
        self.say("a colour, a reminder and no notes", text(&v, "colorId") == "5" && v.get("description").is_none(), &v["reminders"].to_string());
        self.alter("one", 0, { let mut p = to("colorId", Value::Null); p.insert("reminders".into(), change::reminders(Some(&[]))); p }, Which::This);
        self.go("back to the calendar's colour");
        let v = self.there(&id);
        self.say("back to the calendar's colour", v.get("colorId").is_none(), &v["reminders"].to_string());
    }

    fn a_meet(&self) {
        let id = self.make("meet", |_| {}, hour(2028, 3, 9, 10), hour(2028, 3, 9, 11));
        self.go("an event for a Meet");
        self.alter("meet", 0, to("meet", json!({ "new": change::new_id() })), Which::This);
        self.go("a Meet");
        let v = self.there(&id);
        let shape = |v: &Value| format!("status {}, link {}, kind {}, fields {:?}", v.pointer("/conferenceData/createRequest/status/statusCode").unwrap_or(&Value::Null), v.get("hangoutLink").is_some(), v.pointer("/conferenceData/conferenceSolution/key/type").unwrap_or(&Value::Null), v["conferenceData"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
        self.say("a Meet is made", v.get("hangoutLink").is_some(), &shape(&v));
        self.alter("meet", 0, to("meet", Value::Null), Which::This);
        self.go("no Meet");
        let v = self.there(&id);
        self.say("the Meet is gone", v.get("hangoutLink").is_none() && v.get("conferenceData").is_none(), "");
    }

    fn a_deletion(&self) {
        let id = self.make("gone", |_| {}, hour(2028, 3, 10, 10), hour(2028, 3, 10, 11));
        self.go("an event to delete");
        let done = self.put(change::delete(&self.store, &self.spot("gone", 0), Which::This, None, seconds()).expect("delete"));
        self.go("a deletion");
        self.say("a deletion", text(&self.there(&id), "status") == "cancelled", &format!("Google says {:?}", text(&self.there(&id), "status")));
        self.same("the same after a deletion");
        self.back(&done);
        self.go("undo of a deletion Google has");
        let back = self.google("").iter().filter(|e| text(e, "summary").ends_with("gone")).map(|e| if text(e, "id") == id { "the same event" } else { "a new event" }.to_owned()).collect::<Vec<_>>();
        self.say("undo of a deletion Google has", back.len() == 1, &back.join(", "));
        self.same("the same after undoing it");
    }

    fn a_clash(&self) {
        let id = self.make("clash", |_| {}, hour(2028, 3, 13, 10), hour(2028, 3, 13, 11));
        self.go("an event for a clash");
        self.alter("clash", 0, to("location", json!("Mine")), Which::This);
        let elsewhere = Write { to: To::Patch { calendar: &self.calendar.id, event: &id }, mail: Mail::Nobody, etag: None, body: Some(json!({ "location": "Theirs" })), on: None };
        let mode = Mode::of(&self.store).expect("mode");
        self.api.write(&mode, &elsewhere).expect("the other change");
        let old = Write { etag: Some("\"1\"".into()), ..elsewhere.clone() };
        let said = self.api.write(&mode, &old);
        self.say("an old version is refused", said == Err(Fault::Changed), &format!("{:?}", said.err()));
        _ = sync::round(&self.store, &self.api, seconds() + 60, false, &|| false);
        let held = self.store.waiting().expect("waiting");
        self.say("a clash is held", held.len() == 1 && held[0].held == Held::Clash, &held.iter().map(|w| format!("{:?} {}", w.held, w.why)).collect::<Vec<_>>().join("; "));
        for w in held {
            self.store.retry(w.n, None).expect("retry");
        }
        self.go("the person's version");
        self.say("the person's version wins", text(&self.there(&id), "location") == "Mine", "");
        let again = Write { to: To::Make { calendar: &self.calendar.id }, mail: Mail::Nobody, etag: None, body: Some(json!({ "id": id, "summary": TITLE, "start": change::written(&hour(2028, 3, 13, 10)), "end": change::written(&hour(2028, 3, 13, 11)) })), on: None };
        let said = self.api.write(&mode, &again);
        self.say("the same ID twice is refused", said == Err(Fault::Exists), &format!("{:?}", said.err()));
    }

    /// Over the change to summer time, on 26 March.
    fn a_series(&self) {
        self.make("row", |d| d.repeat = Some("FREQ=WEEKLY;COUNT=10".into()), hour(2028, 3, 6, 18), hour(2028, 3, 6, 19));
        self.go("a series");
        self.same("a series");
        let start = |n: usize| self.here("row")[n].start.clone();
        let s = self.spot("row", 1);
        self.say("a day's ID is Google's", !self.there(&s.id).is_null(), "");
        let (a, b) = (later(&start(1), 1), later(&start(1), 2));
        self.alter("row", 1, to("when", change::span(&a, &b)), Which::This);
        self.go("one day moves");
        self.same("one day of it moves");
        let gone = self.put(change::delete(&self.store, &self.spot("row", 2), Which::This, None, seconds()).expect("delete"));
        self.go("one day goes");
        self.same("one day of it goes");
        self.back(&gone);
        self.go("the day comes back");
        self.same("that day comes back");
        let (a, b) = (later(&start(5), -2), later(&start(5), 0));
        let cut = self.alter("row", 5, to("when", change::span(&a, &b)), Which::Following);
        self.go("this and following");
        self.same("this and following move");
        self.back(&cut);
        self.go("undo of this and following");
        self.same("undo of that");
        let ends = self.put(change::delete(&self.store, &self.spot("row", 7), Which::Following, None, seconds()).expect("delete"));
        self.go("this and following go");
        self.same("this and following go");
        self.back(&ends);
        self.go("undo of that");
        self.same("they come back");
        let (a, b) = (later(&start(0), 24), later(&start(0), 25));
        self.alter("row", 0, to("when", change::span(&a, &b)), Which::All);
        self.go("the whole series moves");
        self.same("the whole series moves a day");
        self.alter("row", 0, to("recurrence", json!(["RRULE:FREQ=WEEKLY;UNTIL=20280501T215959Z;BYDAY=TU,TH"])), Which::All);
        self.go("another rule");
        self.same("another rule");
        self.make("days", |d| d.repeat = Some("FREQ=MONTHLY;BYDAY=-1FR;UNTIL=20281001".into()), When::Date(date(2028, 3, 31)), When::Date(date(2028, 4, 1)));
        self.go("a series of days");
        self.same("a series of days");
        self.put(change::delete(&self.store, &self.spot("days", 2), Which::This, None, seconds()).expect("delete"));
        self.go("a day of days goes");
        self.same("a day of those goes");
        self.put(change::copy(&self.store, &self.spot("row", 0), Some(change::span(&hour(2028, 4, 6, 9), &hour(2028, 4, 6, 10))), &self.calendar).expect("copy"));
        self.go("a copy");
        self.same("a copy of a day");
        let days = self.here("days").len();
        self.alter("days", 1, to("location", json!("Elsewhere")), Which::This);
        self.go("a day of days changes");
        let gone = self.put(change::delete(&self.store, &self.spot("days", 0), Which::All, None, seconds()).expect("delete"));
        self.go("a whole series goes");
        self.same("a whole series with changed days goes");
        self.back(&gone);
        self.go("a whole series comes back");
        self.same("a whole series comes back");
        self.say("as many days as before", self.here("days").len() == days, &format!("{days}, now {}", self.here("days").len()));
    }

    /// What becomes of days that were changed by themselves when their
    /// series changes: one with another place, one at another hour, and one
    /// taken out. Each row is what Google gives after it.
    fn rows(&self, id: &str, what: &str) {
            let v = self.api.get(&format!("calendars/{}/events/{id}/instances?maxResults=50&showDeleted=true", escape(&self.calendar.id))).unwrap_or_default();
            let mut all: Vec<String> = v["items"].as_array().into_iter().flatten().map(|e| {
                let at = |k: &str| e[k]["dateTime"].as_str().map_or("-", |s| &s[5..16]).to_owned();
                let own = if text(e, "status") == "cancelled" { " taken out".to_owned() } else if text(e, "location") != "Usual" { format!(" at {:?}", text(e, "location")) } else { String::new() };
                if at("start") == at("originalStartTime") { format!("{}{own}", at("start")) } else { format!("{} as {}{own}", at("originalStartTime"), at("start")) }
            }).collect();
            all.sort();
            println!("      {what}: {}", all.join(", "));
    }

    fn changed_days(&self) {
        let rows = |id: &str, what: &str| self.rows(id, what);
        let steps: [(&str, Named); 7] = [
            ("another title", &|t| _ = self.alter(t, 0, to("description", json!("New notes")), Which::All)),
            ("another place for all", &|t| _ = self.alter(t, 0, to("location", json!("Usual")), Which::All)),
            ("an hour later", &|t| { let s = self.here(t)[0].start.clone(); _ = self.alter(t, 0, to("when", change::span(&later(&s, 1), &later(&s, 2))), Which::All); }),
            ("only longer", &|t| { let s = self.here(t)[0].start.clone(); _ = self.alter(t, 0, to("when", change::span(&later(&s, 0), &later(&s, 2))), Which::All); }),
            ("a day later", &|t| { let s = self.here(t)[0].start.clone(); _ = self.alter(t, 0, to("when", change::span(&later(&s, 24), &later(&s, 25))), Which::All); }),
            ("one time more", &|t| _ = self.alter(t, 0, to("recurrence", json!(["RRULE:FREQ=WEEKLY;COUNT=7"])), Which::All)),
            ("deleted and brought back", &|t| {
                let gone = self.put(change::delete(&self.store, &self.spot(t, 0), Which::All, None, seconds()).expect("delete"));
                self.go("deleted");
                self.back(&gone);
            }),
        ];
        let ids: Vec<(String, String)> = (0..steps.len()).map(|n| {
            let name = format!("own{n}");
            let id = self.make(&name, |d| (d.repeat, d.place) = (Some("FREQ=WEEKLY;COUNT=6".into()), "Usual".into()), hour(2028, 6, 5, 8 + n as i8), hour(2028, 6, 5, 9 + n as i8));
            (name, id)
        }).collect();
        self.go("series");
        for (name, _) in &ids {
            self.alter(name, 1, to("location", json!("Own")), Which::This);
            let s = self.here(name)[2].start.clone();
            self.alter(name, 2, to("when", change::span(&later(&s, 5), &later(&s, 6))), Which::This);
            self.put(change::delete(&self.store, &self.spot(name, 3), Which::This, None, seconds()).expect("delete"));
        }
        self.go("their own changes");
        rows(&ids[0].1, "before");
        for ((what, step), (name, _)) in steps.iter().zip(&ids) {
            step(name);
            _ = what;
        }
        self.go("the series change");
        for ((what, _), (_, id)) in steps.iter().zip(&ids) {
            rows(id, what);
        }
        self.same("Datebook has the same");
    }

    /// The same for series that move and move back, which have the same
    /// days again, and for days taken out that should stay so.
    fn moved_days(&self) {
        let rules = [("hour", "FREQ=WEEKLY;COUNT=6"), ("daily", "FREQ=DAILY;COUNT=8"), ("cut", "FREQ=WEEKLY;COUNT=6"), ("line", "FREQ=WEEKLY;COUNT=6")];
        let ids: Vec<String> = (8..).zip(rules).map(|(h, (name, rule))| self.make(name, |d| (d.repeat, d.place) = (Some(rule.into()), "Usual".into()), hour(2028, 6, 5, h), hour(2028, 6, 5, h + 1))).collect();
        self.go("series");
        for (name, _) in rules {
            self.alter(name, 2, to("location", json!("Own")), Which::This);
            self.put(change::delete(&self.store, &self.spot(name, 3), Which::This, None, seconds()).expect("delete"));
        }
        self.go("their own changes");
        self.same("before");
        let look = |name: &str| self.here(name).iter().map(|h| format!("{} {}", h.start.strftime("%d %H"), h.event.place)).collect::<Vec<_>>();
        let before = [look("hour"), look("cut")];
        let by = |name: &str, hours: i64| {
            let s = self.here(name)[0].start.clone();
            to("when", change::span(&later(&s, hours), &later(&s, hours + 1)))
        };
        let by_day = |name: &str, n: usize, hours: i64| {
            let s = self.here(name)[n].start.clone();
            to("when", change::span(&later(&s, hours), &later(&s, hours + 1)))
        };
        let hour = self.alter("hour", 0, by("hour", 1), Which::All);
        self.alter("daily", 0, by("daily", 24), Which::All);
        let cut = self.put(change::delete(&self.store, &self.spot("cut", 2), Which::Following, None, seconds()).expect("delete"));
        self.alter("line", 1, by_day("line", 1, 1), Which::Following);
        self.go("they move");
        for ((name, _), id) in rules.iter().zip(&ids) {
            self.rows(id, name);
        }
        self.same("after moving");
        for (name, n) in [("hour", 5), ("daily", 7), ("cut", 2), ("line", 5)] {
            self.say(&format!("{name}: what was taken out stays out"), look(name).len() == n, &look(name).join(", "));
        }
        self.back(&hour);
        self.back(&cut);
        self.go("two move back");
        for ((name, _), id) in rules.iter().zip(&ids).filter(|r| r.0.0 == "hour" || r.0.0 == "cut") {
            self.rows(id, name);
        }
        self.same("after moving back");
        self.say("both are as they were", [look("hour"), look("cut")] == before, &format!("{} | {}", look("hour").join(", "), look("cut").join(", ")));
    }

    /// How far Google goes with a long series.
    fn long_series(&self) {
        let rules = ["FREQ=DAILY", "FREQ=DAILY;COUNT=800", "FREQ=DAILY;UNTIL=20300601T215959Z", "FREQ=WEEKLY", "FREQ=MONTHLY", "FREQ=YEARLY"];
        let ids: Vec<String> = rules.iter().enumerate().map(|(n, r)| self.make(&format!("long{n}"), |d| d.repeat = Some((*r).into()), hour(2028, 2, 1, 5), hour(2028, 2, 1, 6))).collect();
        self.go("long series");
        for (r, id) in rules.iter().zip(ids) {
            let base = format!("calendars/{}/events/{id}/instances?maxResults=2500", escape(&self.calendar.id));
            let (mut path, mut all) = (base.clone(), Vec::new());
            let said = loop {
                match self.api.get(&path) {
                    Err(e) => break e.to_string(),
                    Ok(v) => {
                        all.extend(v["items"].as_array().into_iter().flatten().filter_map(|e| e["start"]["dateTime"].as_str().map(|s| s[..10].to_owned())));
                        match text(&v, "nextPageToken") {
                            "" => break format!("{} days, the last {}", all.len(), all.iter().max().cloned().unwrap_or_default()),
                            t => path = format!("{base}&pageToken={}", escape(t)),
                        }
                    }
                }
            };
            println!("      {r}: {said}");
        }
    }

    /// One of Google's own kinds, as New Event makes it.
    fn of_kind(&self, more: &str, kind: Kind, work: &Work, repeat: Option<&str>, start: When, end: When) -> String {
        let d = Draft { title: format!("{TITLE} {more}"), reminders: Some(Vec::new()), repeat: repeat.map(Into::into), ..Draft::new(self.calendar.clone(), start, end) };
        let mut e = d.event();
        status::shape(&mut e, kind, &status::USUAL, work, &TimeZone::get("Europe/Amsterdam").unwrap());
        e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
        let id = text(&e, "id").to_owned();
        let act = change::make(&self.calendar, e, None);
        for c in &act {
            println!("      made {}", c.event);
            self.ours.borrow_mut().insert(c.event.clone());
        }
        self.put(act);
        id
    }

    /// What Google made of an event that was sent.
    fn differs(&self, what: &str, id: &str, sent: &Value) {
        let there = self.there(id);
        let fields = |v: &Value| v.as_object().into_iter().flatten().map(|x| x.0.clone()).collect::<BTreeSet<_>>();
        let changed: Vec<String> = fields(sent).into_iter().filter(|k| there.get(k) != sent.get(k)).map(|k| format!("{k}: {} became {}", sent[&k], there.get(&k).unwrap_or(&Value::Null)).replace(&*self.calendar.id, "(address)")).collect();
        let marked = there.pointer("/extendedProperties/private/datebookTrial").is_some();
        self.say(what, !there.is_null() && marked, &format!("Google wrote differently: [{}]; and added {:?}", changed.join("; "), fields(&there).difference(&fields(sent)).collect::<Vec<_>>()));
    }

    /// Focus time and an absence.
    fn focus(&self) {
        let sent = |id: &str| self.store.event(&self.calendar, id).unwrap().unwrap();
        let focus = self.of_kind("focus", Kind::Focus, &Work::Home, None, hour(2028, 3, 14, 10), hour(2028, 3, 14, 12));
        let away = self.of_kind("away", Kind::OutOfOffice, &Work::Home, None, When::Date(date(2028, 3, 15)), When::Date(date(2028, 3, 17)));
        let (a, b) = (sent(&focus), sent(&away));
        self.go("focus time and an absence");
        self.differs("focus time is there", &focus, &a);
        self.differs("an absence is there", &away, &b);
        self.same("the same after making");
        self.say("the absence is whole days here", self.here("away").iter().all(|h| h.all_day), "");

        let s = self.here("focus")[0].start.clone();
        let mut both = to("when", change::span(&later(&s, 3), &later(&s, 5)));
        both.insert("summary".into(), json!(format!("{TITLE} focus, moved")));
        let moved = self.alter("focus", 0, both, Which::This);
        self.alter("focus", 0, to("focusTimeProperties", status::guard(Kind::Focus, &Guard { quiet: false, ..status::USUAL })), Which::This);
        self.go("focus time moves");
        let v = self.there(&focus);
        self.say("focus time moved, and says so in Chat", text(&v, "summary").ends_with("moved") && text(&v["focusTimeProperties"], "chatStatus") != "doNotDisturb", &v["focusTimeProperties"].to_string());
        self.same("the same after moving");
        self.back(&moved);
        self.go("undo of that");
        self.same("the same after undoing it");
        self.alter("away", 0, to("visibility", json!("private")), Which::This);
        self.alter("focus", 0, to("description", json!("Notes")), Which::This);
        self.go("a private absence, and focus time with notes");
        self.say("a private absence, and focus time with notes", self.there(&away)["visibility"] == "private" && self.there(&focus)["description"] == "Notes", "");
        self.alter("focus", 0, to("when", change::span(&hour(2028, 3, 18, 9), &hour(2028, 3, 20, 9))), Which::This);
        self.go("focus time of two days");
        self.say("focus time of two days isn't quiet", self.there(&focus)["focusTimeProperties"]["chatStatus"] == "available", "");
        self.put(change::copy(&self.store, &self.spot("focus", 0), Some(change::span(&hour(2028, 3, 21, 9), &hour(2028, 3, 21, 10))), &self.calendar).expect("copy"));
        self.go("a copy of focus time");
        self.same("a copy of focus time");

        let gone = self.put(change::delete(&self.store, &self.spot("away", 0), Which::This, None, seconds()).expect("delete"));
        self.go("an absence goes");
        self.same("the same after a deletion");
        self.back(&gone);
        self.go("it comes back");
        self.same("the same after undoing it");
        self.say("it is an absence still", self.here("away").iter().all(|h| h.event.kind == Kind::OutOfOffice && h.event.guard.as_ref().is_some_and(|g| g.decline == Decline::Nothing)), "");

        self.of_kind("weekly", Kind::Focus, &Work::Home, Some("FREQ=WEEKLY;COUNT=5"), hour(2028, 4, 4, 9), hour(2028, 4, 4, 11));
        self.go("a series of focus time");
        self.same("a series of focus time");
        let s = self.here("weekly")[1].start.clone();
        self.alter("weekly", 1, to("when", change::span(&later(&s, 1), &later(&s, 3))), Which::This);
        self.put(change::delete(&self.store, &self.spot("weekly", 2), Which::This, None, seconds()).expect("delete"));
        self.go("two days of it change");
        self.same("two days of it change");
        let s = self.here("weekly")[2].start.clone();
        self.alter("weekly", 2, to("when", change::span(&later(&s, 2), &later(&s, 4))), Which::Following);
        self.go("this and following");
        self.same("this and following move");
    }

    fn places(&self) {
        let sent = |id: &str| self.store.event(&self.calendar, id).unwrap().unwrap();
        let day = |d| When::Date(date(2028, 3, d));
        let home = self.of_kind("home", Kind::Place, &Work::Home, None, day(22), day(23));
        let office = self.of_kind("office", Kind::Place, &Work::Office("Trial office".into()), None, day(23), day(24));
        let days = self.of_kind("days", Kind::Place, &Work::Elsewhere("Trial library".into()), None, day(27), day(30));
        let part = self.of_kind("part", Kind::Place, &Work::Home, None, hour(2028, 3, 24, 9), hour(2028, 3, 24, 13));
        let all = [&home, &office, &days, &part].map(|id| (id.clone(), sent(id)));
        self.go("places of work");
        for ((id, v), name) in all.iter().zip(["home", "an office", "three days elsewhere", "a part of a day"]) {
            self.differs(name, id, v);
        }
        self.same("the same after making");
        for (what, work) in [("home becomes an office", Work::Office("Trial office".into())), ("an office becomes elsewhere", Work::Elsewhere("Trial library".into())), ("elsewhere becomes home", Work::Home)] {
            self.alter("home", 0, to("workingLocationProperties", status::work(&work)), Which::This);
            self.go(what);
            let v = self.there(&home)["workingLocationProperties"].clone();
            self.say(what, status::read_work(&v) == Some(work), &v.to_string());
        }
        self.put(change::delete(&self.store, &self.spot("days", 1), Which::This, None, seconds()).expect("delete"));
        self.alter("days", 0, to("workingLocationProperties", status::work(&Work::Home)), Which::This);
        self.go("one of three days goes, one changes");
        self.same("one of three days goes, one changes");
        self.alter("home", 0, to("when", change::span(&day(20), &day(21))), Which::This);
        self.go("a place moves to another day");
        self.same("a place moves to another day");
        self.alter("home", 0, to("when", change::span(&day(20), &day(22))), Which::This);
        self.go("one day becomes two");
        self.same("one day becomes two");

        let far = |m, d| When::Date(date(2028, m, d));
        self.of_kind("row", Kind::Place, &Work::Home, Some("FREQ=WEEKLY;BYDAY=TU,TH;COUNT=6"), far(5, 2), far(5, 3));
        self.go("two days of each week");
        self.same("two days of each week");
        self.say("two days of each week are six", self.here("row").len() == 6, "");
        let moved = self.alter("row", 2, to("when", change::span(&far(5, 10), &far(5, 11))), Which::This);
        self.go("one Tuesday becomes a Wednesday");
        self.same("one Tuesday becomes a Wednesday");
        self.back(&moved);
        self.go("undo of that");
        self.same("undo of that");
        let done = self.alter("row", 3, to("workingLocationProperties", status::work(&Work::Office("Trial office".into()))), Which::This);
        self.go("one Thursday at the office");
        self.same("one Thursday at the office");
        let gone = self.put(change::delete(&self.store, &self.spot("row", 0), Which::This, None, seconds()).expect("delete"));
        self.go("the first Tuesday goes");
        self.same("the first Tuesday goes");
        self.back(&gone);
        self.back(&done);
        self.go("undo of both");
        self.same("undo of both");
        self.say("they are six again", self.here("row").len() == 6, "");
        self.alter("row", 2, to("when", change::span(&hour(2028, 5, 9, 9), &hour(2028, 5, 9, 12))), Which::This);
        self.go("one Tuesday becomes a morning");
        self.same("one Tuesday becomes a morning");
        self.alter("row", 4, to("when", change::span(&far(5, 17), &far(5, 18))), Which::Following);
        self.go("the last Tuesday goes to a Wednesday, with what follows");
        self.same("the last Tuesday goes to a Wednesday, with what follows");
        self.alter("row", 1, to("when", change::span(&far(5, 5), &far(5, 6))), Which::All);
        self.go("the Thursdays become Fridays");
        self.same("the Thursdays become Fridays");
    }

    /// What Google takes in its own kinds of events, one field at a time.
    /// Its pages don't say. Nothing here is right or wrong.
    fn rules(&self) {
        let day = |d| When::Date(date(2028, 11, d));
        let ids = [
            ("focus", self.of_kind("focus", Kind::Focus, &Work::Home, None, hour(2028, 11, 7, 10), hour(2028, 11, 7, 12))),
            ("away", self.of_kind("away", Kind::OutOfOffice, &Work::Home, None, hour(2028, 11, 8, 10), hour(2028, 11, 8, 12))),
            ("place", self.of_kind("place", Kind::Place, &Work::Home, None, day(9), day(10))),
            ("part", self.of_kind("part", Kind::Place, &Work::Home, None, hour(2028, 11, 10, 9), hour(2028, 11, 10, 13))),
        ];
        self.go("one of each");
        let mode = Mode::of(&self.store).expect("mode");
        let write = |what: &str, to: To, body: Value| {
            assert!(!declines(&body), "it would decline invitations");
            let said = self.api.write(&mode, &Write { to, mail: Mail::Nobody, etag: None, body: Some(body), on: None });
            println!("      {what}: {}", said.map_or_else(|e| e.to_string(), |_| "taken".into()));
        };
        let span = |a: &When, b: &When| change::span(a, b);
        let long = [hour(2028, 11, 14, 0), hour(2028, 11, 16, 0)];
        for (kind, id) in &ids {
            for (what, body) in [
                ("notes", json!({ "description": "Notes" })),
                ("a colour", json!({ "colorId": "5" })),
                ("a reminder", json!({ "reminders": { "useDefault": false, "overrides": [{ "method": "popup", "minutes": 30 }] } })),
                ("a location", json!({ "location": "Kade 12" })),
                ("private", json!({ "visibility": "private" })),
                ("free", json!({ "transparency": "transparent" })),
                ("busy", json!({ "transparency": "opaque" })),
                ("another title", json!({ "summary": format!("{TITLE} renamed") })),
                ("no title", json!({ "summary": "" })),
                ("midnight to midnight, two days", { let v = span(&long[0], &long[1]); json!({ "start": v["start"], "end": v["end"] }) }),
                ("two whole days", { let v = span(&day(20), &day(22)); json!({ "start": v["start"], "end": v["end"] }) }),
                ("every day", json!({ "recurrence": ["RRULE:FREQ=DAILY;COUNT=3"] })),
                ("a Meet", json!({ "conferenceData": { "createRequest": { "requestId": change::new_id(), "conferenceSolutionKey": { "type": "hangoutsMeet" } } } })),
            ] {
                write(&format!("{kind}, {what}"), To::Patch { calendar: &self.calendar.id, event: id }, body);
            }
        }
        for (what, whole, rule) in [
            ("a whole day, every Tuesday", true, "FREQ=WEEKLY;COUNT=3"),
            ("a whole day, Tuesdays and Thursdays", true, "FREQ=WEEKLY;COUNT=4;BYDAY=TU,TH"),
            ("a whole day, every second Tuesday of a month", true, "FREQ=MONTHLY;COUNT=3;BYDAY=2TU"),
            ("a whole day, every month", true, "FREQ=MONTHLY;COUNT=3"),
            ("a morning, every day", false, "FREQ=DAILY;COUNT=3"),
            ("a morning, Tuesdays and Thursdays", false, "FREQ=WEEKLY;COUNT=4;BYDAY=TU,TH"),
        ] {
            let (a, b) = if whole { (day(14), day(15)) } else { (hour(2028, 11, 14, 9), hour(2028, 11, 14, 12)) };
            let d = Draft { title: format!("{TITLE} row"), reminders: Some(Vec::new()), repeat: Some(rule.into()), ..Draft::new(self.calendar.clone(), a, b) };
            let mut e = d.event();
            status::shape(&mut e, Kind::Place, &status::USUAL, &Work::Home, &TimeZone::get("Europe/Amsterdam").unwrap());
            e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
            self.ours.borrow_mut().insert(text(&e, "id").to_owned());
            write(what, To::Make { calendar: &self.calendar.id }, e);
        }
    }

    /// From what length Google calls focus time long, and whether a day of
    /// a weekly place may go to another day of the week.
    fn limits(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        let write = |what: &str, to: To, body: Value| {
            assert!(!declines(&body), "it would decline invitations");
            let said = self.api.write(&mode, &Write { to, mail: Mail::Nobody, etag: None, body: Some(body), on: None });
            println!("      {what}: {}", said.map_or_else(|e| e.to_string(), |_| "taken".into()));
        };
        let zone = TimeZone::get("Europe/Amsterdam").unwrap();
        for (what, from, to) in [
            ("8 hours", hour(2028, 11, 7, 9), hour(2028, 11, 7, 17)),
            ("12 hours", hour(2028, 11, 7, 9), hour(2028, 11, 7, 21)),
            ("23 hours", hour(2028, 11, 7, 0), hour(2028, 11, 7, 23)),
            ("22 to 8, over midnight", hour(2028, 11, 7, 22), hour(2028, 11, 8, 8)),
            ("24 hours, from 10", hour(2028, 11, 7, 10), hour(2028, 11, 8, 10)),
            ("24 hours, from midnight", hour(2028, 11, 7, 0), hour(2028, 11, 8, 0)),
            ("25 hours, from 10", hour(2028, 11, 7, 10), hour(2028, 11, 8, 11)),
        ] {
            let d = Draft { title: format!("{TITLE} long"), reminders: Some(Vec::new()), ..Draft::new(self.calendar.clone(), from, to) };
            let mut e = d.event();
            status::shape(&mut e, Kind::Focus, &status::USUAL, &Work::Home, &zone);
            e["focusTimeProperties"]["chatStatus"] = json!("doNotDisturb");
            e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
            self.ours.borrow_mut().insert(text(&e, "id").to_owned());
            write(&format!("quiet focus time of {what}"), To::Make { calendar: &self.calendar.id }, e);
        }
        let day = |d| When::Date(date(2028, 11, d));
        let d = Draft { title: format!("{TITLE} row"), reminders: Some(Vec::new()), repeat: Some("FREQ=WEEKLY;COUNT=3".into()), ..Draft::new(self.calendar.clone(), day(14), day(15)) };
        let mut e = d.event();
        status::shape(&mut e, Kind::Place, &status::USUAL, &Work::Home, &zone);
        e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
        let id = text(&e, "id").to_owned();
        self.ours.borrow_mut().insert(id.clone());
        write("a place every Tuesday", To::Make { calendar: &self.calendar.id }, e);
        let v = change::span(&day(22), &day(23));
        let one = format!("{id}_20281121");
        write("one of its days to a Wednesday", To::Patch { calendar: &self.calendar.id, event: &one }, json!({ "start": v["start"], "end": v["end"] }));
        let v = change::span(&hour(2028, 11, 28, 9), &hour(2028, 11, 28, 12));
        let one = format!("{id}_20281128");
        write("one of its days to a morning", To::Patch { calendar: &self.calendar.id, event: &one }, json!({ "start": { "dateTime": v["start"]["dateTime"], "timeZone": v["start"]["timeZone"], "date": null }, "end": { "dateTime": v["end"]["dateTime"], "timeZone": v["end"]["timeZone"], "date": null } }));
    }

    /// What may happen to one day of a weekly place on whole days.
    fn one_day(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        let write = |what: &str, to: To, body: Option<Value>| {
            let said = self.api.write(&mode, &Write { to, mail: Mail::Nobody, etag: None, body, on: None });
            println!("      {what}: {}", said.as_ref().map_or_else(|e| e.to_string(), |v| format!("taken, {}", text(v, "status"))));
        };
        let day = |d| When::Date(date(2028, 11, d));
        let row = |rule: &str, a: When, b: When| {
            let d = Draft { title: format!("{TITLE} row"), reminders: Some(Vec::new()), repeat: Some(rule.into()), ..Draft::new(self.calendar.clone(), a, b) };
            let mut e = d.event();
            status::shape(&mut e, Kind::Place, &status::USUAL, &Work::Home, &TimeZone::get("Europe/Amsterdam").unwrap());
            e["extendedProperties"] = json!({ "private": { "datebookTrial": "1" } });
            let id = text(&e, "id").to_owned();
            self.ours.borrow_mut().insert(id.clone());
            write("a row", To::Make { calendar: &self.calendar.id }, Some(e));
            id
        };
        let id = row("FREQ=WEEKLY;COUNT=6", day(7), day(8));
        let of = |n: &str| format!("{id}_202811{n}");
        let patch = |what: &str, n: &str, body: Value| write(what, To::Patch { calendar: &self.calendar.id, event: &of(n) }, Some(body));
        patch("one day elsewhere", "14", json!({ "workingLocationProperties": status::work(&Work::Office("Trial office".into())), "summary": format!("{TITLE} office") }));
        patch("only the place", "14", json!({ "workingLocationProperties": status::sent("workingLocationProperties", &status::work(&Work::Home)) }));
        patch("another title", "14", json!({ "summary": format!("{TITLE} other") }));
        patch("a colour", "14", json!({ "colorId": "5" }));
        patch("a reminder", "14", json!({ "reminders": { "useDefault": false, "overrides": [{ "method": "popup", "minutes": 30 }] } }));
        patch("cancelled", "21", json!({ "status": "cancelled" }));
        write("a deletion", To::Delete { calendar: &self.calendar.id, event: &of("21") }, None);
        patch("back", "21", json!({ "status": "confirmed" }));
        let v = json!({ "recurrence": ["EXDATE;VALUE=DATE:20281128", "RRULE:FREQ=WEEKLY;COUNT=6"] });
        write("a line that leaves a day out", To::Patch { calendar: &self.calendar.id, event: &id }, Some(v));
        write("and without it", To::Patch { calendar: &self.calendar.id, event: &id }, Some(json!({ "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=6"] })));
        let v = change::span(&day(8), &day(9));
        write("the whole row a day later", To::Patch { calendar: &self.calendar.id, event: &id }, Some(json!({ "start": v["start"], "end": v["end"] })));
        let id = row("FREQ=WEEKLY;COUNT=4", hour(2028, 11, 10, 9), hour(2028, 11, 10, 12));
        let of = |n: &str| format!("{id}_202811{n}T080000Z");
        let patch = |what: &str, n: &str, body: Value| write(what, To::Patch { calendar: &self.calendar.id, event: &of(n) }, Some(body));
        patch("one morning elsewhere", "17", json!({ "workingLocationProperties": status::sent("workingLocationProperties", &status::work(&Work::Office("Trial office".into()))) }));
        let v = change::span(&hour(2028, 11, 18, 9), &hour(2028, 11, 18, 12));
        patch("one morning to another day", "17", json!({ "start": v["start"], "end": v["end"] }));
        patch("one morning cancelled", "24", json!({ "status": "cancelled" }));
        patch("back", "24", json!({ "status": "confirmed" }));
    }

    /// The times of the events with that in their title, as Google has them.
    fn times(&self, title: &str) -> Vec<String> {
        let mut all: Vec<String> = self.google("&singleEvents=true&timeMin=2028-01-01T00:00:00Z&timeMax=2028-12-31T00:00:00Z").iter().filter(|e| text(e, "summary").contains(title)).map(|e| format!("{} to {}", text(&e["start"], "dateTime"), text(&e["end"], "dateTime"))).collect();
        all.sort();
        all
    }

    /// The block is beside its event at Google, day by day.
    fn beside(&self, what: &str, of: &str, block: &str) {
        let (a, b) = (self.times(of), self.times(block));
        self.say(what, a == b && !a.is_empty(), &format!("{} and {} times{}", a.len(), b.len(), if a == b { String::new() } else { format!(": {a:?} | {b:?}") }));
    }

    /// “Busy” for an event. Both are in the one calendar that may change,
    /// where in life they are in two.
    fn blocks(&self) {
        let today = date(2028, 1, 1);
        let one = |id: &str| vec![Block { calendar: self.calendar.clone(), id: id.into() }];
        self.make("dentist", |_| {}, hour(2028, 5, 9, 10), hour(2028, 5, 9, 11));
        self.go("an event");
        let act = marked(busy::make(&self.store, &self.spot("dentist", 0), &self.calendar, &format!("{TITLE} block"), today).expect("a block"));
        let id = act[0].event.clone();
        self.put(act);
        let sent = self.store.event(&self.calendar, &id).unwrap().unwrap();
        self.go("a block");
        self.differs("a block is there", &id, &sent);
        let v = self.there(&id);
        self.say("it is private, takes time and says nothing", text(&v, "visibility") == "private" && text(&v, "transparency") != "transparent" && !v.to_string().contains("dentist"), "");
        let move_by = |hours: i64| {
            let h = &self.here("dentist")[0];
            let (spot, parts) = (Spot::of(h), to("when", change::span(&later(&h.start, hours), &later(&h.start, hours + 1))));
            let act = change::alter(&self.store, &spot, parts.clone(), Which::This, None).expect("alter");
            self.put(busy::follow(&self.store, act, &spot, &one(&id), &parts, Which::This).expect("follow"))
        };
        let moved = move_by(2);
        self.go("both move");
        self.beside("both move", "dentist", "block");
        self.back(&moved);
        self.go("both move back");
        self.beside("both move back", "dentist", "block");
        self.alter("dentist", 0, to("when", change::span(&hour(2028, 5, 10, 14), &hour(2028, 5, 10, 15))), Which::This);
        self.go("only the event moves");
        self.put(marked(busy::correct(&self.store, &self.spot("dentist", 0), &one(&id)[0], &format!("{TITLE} block"), today, seconds()).expect("correct")));
        self.go("the block is put right");
        self.beside("the block is put right", "dentist", "block");
        let spot = self.spot("dentist", 0);
        let act = change::delete(&self.store, &spot, Which::This, None, seconds()).expect("delete");
        let gone = self.put(busy::away(&self.store, act, &spot, &one(&id), Which::This, seconds()).expect("away"));
        self.go("both go");
        self.say("both go", self.times("dentist").is_empty() && self.times("block").is_empty(), "");
        self.back(&gone);
        self.go("both come back");
        self.beside("both come back", "dentist", "block");

        self.make("choir", |d| d.repeat = Some("FREQ=WEEKLY;COUNT=6".into()), hour(2028, 9, 5, 20), hour(2028, 9, 5, 22));
        self.go("a series");
        let s = self.here("choir")[1].start.clone();
        self.alter("choir", 1, to("when", change::span(&later(&s, -1), &later(&s, 1))), Which::This);
        self.put(change::delete(&self.store, &self.spot("choir", 2), Which::This, None, seconds()).expect("delete"));
        self.go("two of its days change");
        let act = marked(busy::make(&self.store, &self.spot("choir", 0), &self.calendar, &format!("{TITLE} evening"), today).expect("a block"));
        let id = act[0].event.clone();
        self.put(act);
        self.go("a block for a series");
        self.beside("a block for a series", "choir", "evening");
        let h = self.here("choir")[3].clone();
        let (spot, parts) = (Spot::of(&h), to("when", change::span(&later(&h.start, 1), &later(&h.start, 3))));
        let act = change::alter(&self.store, &spot, parts.clone(), Which::Following, None).expect("alter");
        let cut = self.put(marked(busy::follow(&self.store, act, &spot, &one(&id), &parts, Which::Following).expect("follow")));
        self.go("both series are cut");
        self.beside("both series are cut", "choir", "evening");
        self.back(&cut);
        self.go("undo of that");
        self.beside("undo of that", "choir", "evening");
        self.same("Datebook has the same");
    }

    /// Deletes every event with the mark, by its ID and nothing else, and
    /// then what it made and Google has without the mark.
    fn clean(&self) {
        let mode = Mode::of(&self.store).expect("mode");
        for round in 0..4 {
            let all = self.google("");
            if all.is_empty() {
                break;
            }
            // (First the series: their days go with them.)
            let roots: BTreeSet<&str> = all.iter().map(|e| if round > 0 || text(e, "recurringEventId").is_empty() { text(e, "id") } else { text(e, "recurringEventId") }).collect();
            for id in roots {
                let w = Write { to: To::Delete { calendar: &self.calendar.id, event: id }, mail: Mail::Nobody, etag: None, body: None, on: None };
                match self.api.write(&mode, &w) {
                    Ok(_) | Err(Fault::Expired | Fault::Unknown) => {}
                    Err(e) => println!("      cleaning, round {round}: {e}"),
                }
            }
        }
        let there: Vec<String> = self.ours.borrow().iter().filter(|id| !matches!(text(&self.there(id), "status"), "" | "cancelled")).cloned().collect();
        for id in &there {
            let w = Write { to: To::Delete { calendar: &self.calendar.id, event: id }, mail: Mail::Nobody, etag: None, body: None, on: None };
            println!("      {id} had no mark: {}", self.api.write(&mode, &w).map_or_else(|e| e.to_string(), |_| "deleted".into()));
        }
        let left = self.google("").len() + there.iter().filter(|id| !matches!(text(&self.there(id), "status"), "" | "cancelled")).count();
        self.say("everything of the trial is deleted", left == 0, &format!("{left} left"));
    }
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let (folder, step) = (args.next(), args.next());
    let clean = step.as_deref() == Some("--clean");
    let Some(folder) = folder else {
        eprintln!("usage: first_changes FOLDER [--clean | STEP]");
        return 2.into();
    };
    let Some(only) = option_env!("DATEBOOK_ONLY_CALENDAR").filter(|c| !c.is_empty()) else {
        eprintln!("first_changes: only in a build with DATEBOOK_ONLY_CALENDAR");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_changes: {e}");
        return 2.into();
    }
    let store = Store::open(folder.as_ref()).expect("the folder can be used");
    assert_eq!(Mode::of(&store).expect("mode"), Mode::Only(only.to_owned()));
    let Some(a) = account::all().into_iter().find(|a| a.address == only && a.allowed && keeper(&a.address) == Keeper::Google) else {
        eprintln!("first_changes: no account has this calendar as its own");
        return 2.into();
    };
    let t = Trial { api: Api::new(&a.address), calendar: CalId::new(&a.address, only), store, ours: RefCell::default(), wrong: RefCell::default() };
    if !clean {
        assert!(t.google("").is_empty(), "events of an earlier trial are still there: --clean first");
        t.go("the first round");
        let steps: [(&str, Step); 14] = [("one event", Trial::one_event), ("a Meet", Trial::a_meet), ("a deletion", Trial::a_deletion), ("a clash", Trial::a_clash), ("a series", Trial::a_series), ("long series", Trial::long_series), ("changed days", Trial::changed_days), ("moved days", Trial::moved_days), ("focus", Trial::focus), ("places", Trial::places), ("rules", Trial::rules), ("limits", Trial::limits), ("one-day", Trial::one_day), ("blocks", Trial::blocks)];
        for (name, step) in steps.into_iter().filter(|s| step.as_deref().is_none_or(|w| w.split(',').any(|w| w == s.0))) {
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
