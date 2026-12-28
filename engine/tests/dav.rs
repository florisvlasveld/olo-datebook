//! The sync against stand-in CalDAV servers, going right and going wrong.

use datebook_core::{
    CalId,
    net::Fault,
    standin::dav::{CHOIR, CLOUD, CLOUD_KEY, FASTMAIL, FASTMAIL_KEY, GARDEN, PASSWORD, PERSONAL, TERMS},
    sync::{self, Failure, Report, Why},
};
use serde_json::{Value, json};

mod desk;
use desk::{Away, all_of, away};

fn personal() -> CalId {
    CalId::new(FASTMAIL_KEY, PERSONAL)
}

fn garden() -> CalId {
    CalId::new(CLOUD_KEY, GARDEN)
}

fn text(uid: &str, title: &str, more: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20270113T120000Z\r\nDTEND:20270113T130000Z\r\nSUMMARY:{title}\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n")
}

impl Away {
    fn titles(&self, calendar: &CalId) -> Vec<String> {
        let mut t: Vec<String> = self.book().events(calendar).map(|e| e.all.values().map(|e| e.title.clone()).collect()).unwrap_or_default();
        t.sort();
        t
    }

    fn has(&self, calendar: &CalId, title: &str) -> bool {
        self.titles(calendar).iter().any(|t| t == title)
    }

    fn put(&self, account: &str, calendar: &str, file: &str, text: &str) {
        self.server.tell(&json!({ "put": { "account": account, "calendar": calendar, "file": file, "text": text } }));
    }

    fn tell(&self, what: &str, account: &str, calendar: &str, file: &str) {
        self.server.tell(&json!({ what: { "account": account, "calendar": calendar, "file": file } }));
    }


    /// What was asked since, as "METHOD last-of-the-path".
    fn asked(&self) -> Vec<String> {
        let all = self.server.asked();
        self.server.forget_asked();
        assert!(all.iter().all(|a| a.clean), "a password outside its header: {all:?}");
        all.iter().map(|a| format!("{} {}", a.method, a.path.trim_end_matches('/').rsplit('/').next().unwrap())).collect()
    }

    fn why(&self, key: &str) -> Option<Why> {
        self.book().account(key).unwrap().state.why
    }
}

#[test]
fn an_invitation_is_theirs_without_a_mail_address_from_the_server() {
    let d = away("fastmail");
    d.server.tell(&json!({ "unnamed": FASTMAIL }));
    d.round(FASTMAIL_KEY).unwrap();
    let book = d.book();
    let e = book.events(&personal()).unwrap().all.values().find(|e| e.title == "Dinner with the neighbours").unwrap();
    assert_eq!(e.reply, Some(datebook_core::model::Reply::Waiting), "{:?}", e.guests);
}

#[test]
fn everything_comes_and_then_only_what_changed() {
    let d = away("both");
    let server = d.dav(FASTMAIL_KEY);
    let first = d.with(&server, false).unwrap();
    // (Not the list of tasks, and not where invitations arrive.)
    assert_eq!((first.calendars, first.whole), (3, 3));
    // (What came first, of the days around today, counts as well. A series
    // and its changed days are one.)
    let uids: usize = [PERSONAL, CHOIR, TERMS].iter().map(|c| d.book().events(&CalId::new(FASTMAIL_KEY, c)).unwrap().all.values().map(|e| e.uid.to_string()).collect::<std::collections::BTreeSet<_>>().len()).sum();
    assert_eq!(first.events, uids);
    assert!(d.server.asked().iter().all(|a| a.account == FASTMAIL && a.clean && !matches!(a.method.as_str(), "PUT" | "DELETE" | "POST")));
    let book = d.book();
    assert!(book.read(FASTMAIL_KEY) && !book.read(CLOUD_KEY), "only the account that was read is");
    let names: Vec<&str> = book.of(FASTMAIL_KEY).iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Personal", "Choir", "School terms"]);
    use datebook_core::model::Access;
    let of = |path: &str| book.calendar(&CalId::new(FASTMAIL_KEY, path)).unwrap().clone();
    assert_eq!((of(PERSONAL).primary, of(PERSONAL).access, of(PERSONAL).colour), (true, Access::Own, [0x00, 0x72, 0xce]));
    assert_eq!((of(CHOIR).primary, of(CHOIR).access, of(TERMS).access), (false, Access::Write, Access::Read));
    assert_eq!(d.titles(&personal()), ["Book club", "Book club, at Tom’s", "Day off", "Dinner with the neighbours", "Flight to Lisbon", "Physio"]);

    // Without news a round is one question for the whole account.
    d.asked();
    assert_eq!(d.with(&server, false).unwrap(), Report { calendars: 3, ..Report::default() });
    assert_eq!(d.asked(), ["PROPFIND sam%40example.org"]);

    d.put(FASTMAIL, PERSONAL, "new1.ics", &text("new1", "Drinks", ""));
    d.tell("remove", FASTMAIL, PERSONAL, "physio2.ics");
    assert_eq!(d.with(&server, false).unwrap().events, 2);
    assert_eq!(d.asked(), ["PROPFIND sam%40example.org", "REPORT Default", "REPORT Default"]);
    assert!(d.has(&personal(), "Drinks") && !d.has(&personal(), "Physio"));

    // The same for one that has to find its calendars anew.
    d.asked();
    assert_eq!(d.round(FASTMAIL_KEY).unwrap().events, 0);
}

/// A server that names no changes has everything compared.
#[test]
fn a_server_without_tokens_is_compared_with() {
    let d = away("both");
    let server = d.dav(CLOUD_KEY);
    d.with(&server, false).unwrap();
    assert_eq!(d.titles(&garden()), ["Compost delivery", "Open garden", "Water the beds"]);
    assert!(d.server.asked().iter().all(|a| a.account == CLOUD));
    d.asked();
    d.with(&server, false).unwrap();
    assert_eq!(d.asked(), ["PROPFIND sam"], "nothing changed there");

    d.put(CLOUD, GARDEN, "compost.ics", &text("compost", "Compost, two loads", ""));
    d.put(CLOUD, GARDEN, "seeds.ics", &text("seeds", "Order seeds", ""));
    d.tell("remove", CLOUD, GARDEN, "beds.ics");
    assert_eq!(d.with(&server, false).unwrap().events, 2);
    // (The one that is missing is asked for by itself, and the calendar too.)
    assert_eq!(d.asked(), ["PROPFIND sam", "PROPFIND garden", "REPORT garden", "GET beds.ics", "PROPFIND garden"]);
    assert_eq!(d.titles(&garden()), ["Compost, two loads", "Open garden", "Order seeds"]);
}

#[test]
fn a_token_that_is_too_old_loses_nothing() {
    let d = away("fastmail");
    let server = d.dav(FASTMAIL_KEY);
    d.with(&server, false).unwrap();
    let before = d.titles(&personal());
    d.tell("vanish", FASTMAIL, PERSONAL, "physio2.ics");
    d.tell("unlist", FASTMAIL, PERSONAL, "dayoff.ics");
    d.put(FASTMAIL, PERSONAL, "new1.ics", &text("new1", "Drinks", ""));
    d.tell("forget", FASTMAIL, PERSONAL, "");

    // The new read breaks off halfway. All is still there.
    d.server.forget_asked();
    let stop = || d.server.asked().iter().filter(|a| a.path.ends_with("Default/")).count() > 1;
    assert_eq!(sync::round(&d.store, &server, datebook_core::clock::seconds(), false, &stop), Err(Failure::Net(Fault::Stopped)));
    assert_eq!(d.titles(&personal()), before, "half a new read took something away");

    // Of the two that a new list leaves out one is still there when it is
    // asked for by itself. What didn't change isn't read again.
    d.asked();
    assert_eq!(d.with(&server, false).unwrap().whole, 1);
    let asked = d.asked();
    assert!(!asked.iter().any(|a| a.contains("club")) && asked.contains(&"GET physio2.ics".to_owned()) && asked.contains(&"GET dayoff.ics".to_owned()), "{asked:?}");
    assert!(d.has(&personal(), "Day off") && d.has(&personal(), "Drinks") && !d.has(&personal(), "Physio"));
    assert_eq!(d.titles(&personal()).len(), before.len());

    // It turns up again, and is back.
    d.put(FASTMAIL, PERSONAL, "physio2.ics", &text("physio2", "Physio", ""));
    d.with(&server, false).unwrap();
    assert!(d.has(&personal(), "Physio"));
}

/// A server that is being repaired can say "not found" to everything.
#[test]
fn not_found_for_everything_takes_nothing_away() {
    let d = away("both");
    for (key, account, calendar, path) in [(FASTMAIL_KEY, FASTMAIL, personal(), PERSONAL), (CLOUD_KEY, CLOUD, garden(), GARDEN)] {
        let server = d.dav(key);
        d.with(&server, false).unwrap();
        let before = d.titles(&calendar);
        // Everything, then all but the list of calendars, then only the
        // events and the calendar.
        for (of, rounds) in [("", 1), (path.trim_end_matches('/').rsplit('/').next().unwrap(), 2)] {
            d.tell("forget", account, path, "");
            d.server.tell(&json!({ "fault": { "status": 404, "path": of, "account": account, "always": true } }));
            for _ in 0..rounds {
                _ = d.with(&server, true);
                _ = d.round(key);
            }
            assert_eq!(d.titles(&calendar), before, "{of:?}");
            d.server.tell(&json!({ "clear": true }));
            d.with(&server, true).unwrap();
            assert_eq!(d.titles(&calendar), before, "{of:?}, afterwards");
        }
    }
    // An event left out of a list, and 404 for it and its calendar alike.
    let server = d.dav(CLOUD_KEY);
    d.tell("unlist", CLOUD, GARDEN, "beds.ics");
    d.put(CLOUD, GARDEN, "seeds.ics", &text("seeds", "Order seeds", ""));
    d.server.tell(&json!({ "fault": { "status": 404, "path": "beds.ics", "always": true } }));
    let stop = || {
        // (From the question about the event on, the calendar is away too.)
        if d.server.asked().iter().any(|a| a.path.ends_with("beds.ics")) {
            d.server.tell(&json!({ "fault": { "status": 404, "path": "garden", "always": true } }));
        }
        false
    };
    d.server.forget_asked();
    _ = sync::round(&d.store, &server, datebook_core::clock::seconds(), false, &stop);
    assert!(d.asked().contains(&"GET beds.ics".to_owned()));
    assert!(d.has(&garden(), "Water the beds"));
}

#[test]
fn a_calendar_that_is_not_in_the_list_keeps_its_events() {
    let d = away("fastmail");
    let server = d.dav(FASTMAIL_KEY);
    d.with(&server, false).unwrap();
    let choir = CalId::new(FASTMAIL_KEY, CHOIR);
    d.server.tell(&json!({ "away": { "account": FASTMAIL, "calendar": CHOIR } }));
    d.with(&server, false).unwrap();
    assert!(d.book().calendar(&choir).is_none());
    assert_eq!(d.titles(&choir), ["Concert", "Rehearsal"], "its events were dropped");
    // One that may not be read any more is closed, and the others go on.
    d.server.tell(&json!({ "fault": { "status": 403, "path": "Default", "always": true } }));
    d.put(FASTMAIL, PERSONAL, "new1.ics", &text("new1", "Drinks", ""));
    d.put(FASTMAIL, TERMS, "new2.ics", &text("new2", "Easter", ""));
    d.with(&server, false).unwrap();
    assert!(d.book().calendar(&personal()).unwrap().closed && d.has(&personal(), "Physio"));
    assert!(d.has(&CalId::new(FASTMAIL_KEY, TERMS), "Easter"));
    // It is asked for once more, and then not each minute. Try Now does.
    d.with(&server, false).unwrap();
    d.server.tell(&json!({ "clear": true }));
    d.with(&server, false).unwrap();
    assert!(!d.has(&personal(), "Drinks"));
    d.with(&server, true).unwrap();
    assert!(d.has(&personal(), "Drinks") && !d.book().calendar(&personal()).unwrap().closed);
}

#[test]
fn an_answer_in_pieces_is_read_to_its_end() {
    let d = away("fastmail");
    let server = d.dav(FASTMAIL_KEY);
    d.with(&server, false).unwrap();
    for n in 0..120 {
        d.put(FASTMAIL, PERSONAL, &format!("many{n}.ics"), &text(&format!("many{n}"), &format!("Many {n}"), ""));
    }
    d.server.tell(&json!({ "page": 50 }));
    d.asked();
    assert_eq!(d.with(&server, false).unwrap().events, 120);
    // Three pieces of what changed, then fifty events at a time.
    assert_eq!(d.asked(), [&["PROPFIND sam%40example.org"][..], &["REPORT Default"; 6]].concat());
    assert_eq!(d.titles(&personal()).iter().filter(|t| t.starts_with("Many")).count(), 120);
}

/// A server can lock an account after some wrong tries.
#[test]
fn a_refused_password_is_tried_once() {
    let d = away("fastmail");
    d.round(FASTMAIL_KEY).unwrap();
    d.server.tell(&json!({ "password": { "account": FASTMAIL, "password": "another one" } }));
    d.server.forget_asked();
    for _ in 0..5 {
        assert_eq!(d.round(FASTMAIL_KEY), Err(Failure::Net(Fault::SignIn)));
    }
    assert_eq!(d.server.asked().len(), 1, "{:?}", d.server.asked());
    assert_eq!(d.why(FASTMAIL_KEY), Some(Why::SignIn));
    assert!(d.has(&personal(), "Physio"));
    // Try Now tries, once.
    assert_eq!(d.with(&d.dav(FASTMAIL_KEY), true), Err(Failure::Net(Fault::SignIn)));
    assert_eq!(d.server.asked().len(), 2);
    // Olo's list was written again, still with the wrong one, and then with
    // the right one.
    d.password.lock().unwrap().1 += 1;
    assert_eq!((d.round(FASTMAIL_KEY), d.round(FASTMAIL_KEY)), (Err(Failure::Net(Fault::SignIn)), Err(Failure::Net(Fault::SignIn))));
    assert_eq!(d.server.asked().len(), 3);
    *d.password.lock().unwrap() = ("another one".into(), 7);
    d.round(FASTMAIL_KEY).unwrap();
    assert_eq!(d.why(FASTMAIL_KEY), None);
}

#[test]
fn a_password_goes_nowhere_else() {
    let (d, other) = (away("fastmail"), away("fastmail"));
    // Without https nothing is sent. (Only a test's server on this computer
    // may do without.)
    for start in ["http://dav.example.org/", &format!("http://localhost:{}/", d.server.port), "https://sam@example.org@dav.example.org/", ""] {
        assert_eq!(d.with(&d.dav_at(FASTMAIL_KEY, start), true), Err(Failure::Net(Fault::NoHttps)), "{start}");
        assert_eq!(d.why(FASTMAIL_KEY), Some(Why::NoHttps));
    }
    assert!(d.server.asked().is_empty());
    // Nor by a redirect to such an address, or round and round.
    let to = |url: String| d.server.tell(&json!({ "fault": { "status": 302, "reason": url, "always": true } }));
    to(format!("http://localhost:{}/", other.server.port));
    assert_eq!(d.with(&d.dav(FASTMAIL_KEY), true), Err(Failure::Net(Fault::NoHttps)));
    assert!(other.server.asked().is_empty());
    d.server.tell(&json!({ "clear": true }));
    to("/again/".into());
    d.server.forget_asked();
    assert!(matches!(d.with(&d.dav(FASTMAIL_KEY), true), Err(Failure::Net(Fault::Unreachable(_)))));
    assert_eq!(d.server.asked().len(), 5);
    d.server.tell(&json!({ "clear": true }));
    d.round(FASTMAIL_KEY).unwrap();
    // Nothing of it is on the disk.
    use base64::Engine as _;
    let kept = all_of(d.folder.path());
    let there = |s: &str| kept.windows(s.len()).any(|w| w == s.as_bytes());
    assert!(there("Dinner with the neighbours"), "the search finds nothing at all");
    assert!(!there(PASSWORD) && !there(&base64::engine::general_purpose::STANDARD.encode(format!("{FASTMAIL}:{PASSWORD}"))));
}

#[test]
fn a_server_that_goes_wrong_changes_nothing() {
    let d = away("both");
    d.round(FASTMAIL_KEY).unwrap();
    d.put(FASTMAIL, PERSONAL, "new1.ics", &text("new1", "Drinks", ""));
    let before = d.titles(&personal());
    let wrong = |f: Value| {
        d.server.tell(&json!({ "fault": f }));
        let e = d.round(FASTMAIL_KEY).unwrap_err();
        d.server.tell(&json!({ "clear": true }));
        assert_eq!(d.titles(&personal()), before);
        e
    };
    for path in ["", "Default"] {
        assert_eq!(wrong(json!({ "status": 500, "path": path, "always": true })), Failure::Net(Fault::Server(500)));
        for kind in ["cut", "drop"] {
            assert!(matches!(wrong(json!({ "kind": kind, "path": path, "always": true })), Failure::Net(Fault::Unreachable(_))), "{kind} {path}");
        }
    }
    // A connection that was closed without a word gets the question once more,
    // on a new one. Nobody has to hear of that.
    for how in ["PROPFIND", "REPORT", "GET"] {
        d.server.tell(&json!({ "fault": { "kind": "drop", "path": how } }));
    }
    d.put(FASTMAIL, PERSONAL, "new2.ics", &text("new2", "Later drinks", ""));
    d.round(FASTMAIL_KEY).unwrap();
    assert!(d.has(&personal(), "Later drinks"));
    d.server.tell(&json!({ "clear": true }));
    let before = d.titles(&personal());
    let wrong = |f: Value| {
        d.server.tell(&json!({ "fault": f }));
        let e = d.round(FASTMAIL_KEY).unwrap_err();
        d.server.tell(&json!({ "clear": true }));
        assert_eq!(d.titles(&personal()), before);
        e
    };
    // It waits as long as it is asked to, and asks nothing meanwhile.
    assert_eq!(wrong(json!({ "status": 503, "reason": "120" })), Failure::Net(Fault::Wait(Some(120))));
    d.server.forget_asked();
    assert!(matches!(d.round(FASTMAIL_KEY), Err(Failure::Net(Fault::Wait(_)))));
    assert!(d.server.asked().is_empty());
}

#[test]
fn where_there_are_no_calendars() {
    let d = away("cloud");
    d.server.tell(&json!({ "fault": { "status": 404, "always": true } }));
    assert_eq!(d.round(CLOUD_KEY), Err(Failure::Net(Fault::NoCalendars)));
    assert_eq!(d.why(CLOUD_KEY), Some(Why::NoCalendars));
    d.server.tell(&json!({ "clear": true }));
    d.server.tell(&json!({ "away": { "account": CLOUD, "calendar": GARDEN } }));
    assert_eq!(d.round(CLOUD_KEY), Err(Failure::Net(Fault::NoCalendars)));
    // An account that had some keeps them.
    let d = away("cloud");
    d.round(CLOUD_KEY).unwrap();
    d.server.tell(&json!({ "away": { "account": CLOUD, "calendar": GARDEN } }));
    assert_eq!(d.round(CLOUD_KEY), Err(Failure::Net(Fault::NoCalendars)));
    assert!(d.book().calendar(&garden()).is_some() && d.has(&garden(), "Compost delivery"));
}

/// One event that a server can't give, or that can't be read, is no reason
/// to have none of the others.
#[test]
fn one_bad_event_spoils_nothing() {
    let d = away("both");
    for (key, account, calendar, path) in [(FASTMAIL_KEY, FASTMAIL, personal(), PERSONAL), (CLOUD_KEY, CLOUD, garden(), GARDEN)] {
        let server = d.dav(key);
        d.with(&server, false).unwrap();
        d.put(account, path, "one.ics", &text("one", "One", ""));
        d.put(account, path, "two.ics", &text("two", "Two", ""));
        d.with(&server, false).unwrap();
        // Its new text is no calendar, and that of another can't be had, nor
        // any that is asked for together with it.
        d.put(account, path, "one.ics", "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:No time\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        d.put(account, path, "two.ics", &text("two", "Two, later", ""));
        d.put(account, path, "three.ics", &text("three", "Three", ""));
        d.server.tell(&json!({ "fault": { "status": 500, "path": "two.ics", "always": true } }));
        d.server.tell(&json!({ "fault": { "status": 500, "path": "REPORT", "account": if account == CLOUD { account } else { "nobody" } } }));
        d.with(&server, false).unwrap();
        assert!(["One", "Three"].iter().all(|t| d.has(&calendar, t)) && !d.has(&calendar, "No time"), "{:?}", d.titles(&calendar));
        d.server.tell(&json!({ "clear": true }));
    }
}

#[test]
fn an_event_and_its_days_go_together() {
    let d = away("fastmail");
    let server = d.dav(FASTMAIL_KEY);
    d.with(&server, false).unwrap();
    let days = |d: &Away| {
        let book = d.book();
        let events = book.events(&personal()).unwrap();
        let of = events.series.values().find(|s| s.of.title.starts_with("Weekly")).map(|s| (s.of.title.clone(), s.days.iter().map(|e| e.title.clone()).collect::<Vec<_>>()));
        (of, events.all.values().filter(|e| e.title.starts_with("Moved")).count())
    };
    let series = |title: &str, days: &[&str]| {
        let part = |d: &str| format!("BEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:{d}T120000Z\r\nDTSTART:{d}T150000Z\r\nDTEND:{d}T160000Z\r\nSUMMARY:Moved {d}\r\nEND:VEVENT\r\n");
        text("w", title, "RRULE:FREQ=WEEKLY\r\n").replace("END:VCALENDAR", &format!("{}END:VCALENDAR", days.iter().map(|d| part(d)).collect::<String>()))
    };
    d.put(FASTMAIL, PERSONAL, "W-1.ics", &series("Weekly", &["20270120", "20270127"]));
    d.with(&server, false).unwrap();
    let (of, moved) = days(&d);
    assert_eq!((of.unwrap().1.len(), moved), (2, 2));
    // One day is as the others again, in the same version.
    d.put(FASTMAIL, PERSONAL, "W-1.ics", &series("Weekly, now", &["20270127"]));
    d.with(&server, false).unwrap();
    assert_eq!(days(&d), (Some(("Weekly, now".into(), vec!["Moved 20270127".into()])), 1));
    // Someone who is taken off the series but for one day has that day.
    let whole = series("Weekly", &["20270127"]);
    let (from, to) = (whole.find("BEGIN:VEVENT").unwrap(), whole.find("END:VEVENT\r\n").unwrap() + 12);
    d.put(FASTMAIL, PERSONAL, "W-1.ics", &format!("{}{}", &whole[..from], &whole[to..]));
    d.with(&server, false).unwrap();
    let book = d.book();
    let alone: Vec<&str> = book.events(&personal()).unwrap().single().filter(|e| e.title.starts_with("Moved")).map(|e| e.title.as_str()).collect();
    assert_eq!((alone, days(&d).0), (vec!["Moved 20270127"], None));
    // And all of it goes at once.
    d.tell("remove", FASTMAIL, PERSONAL, "W-1.ics");
    d.with(&server, false).unwrap();
    assert_eq!(days(&d), (None, 0));
}

/// Google ends a daily series after two years. The standard doesn't, and a
/// series “on the 13th, every year” is each month's there.
#[test]
fn a_series_goes_by_the_standard() {
    use datebook_core::days::{Pick, between};
    use jiff::ToSpan as _;
    let d = away("both");
    let now = datebook_core::clock::now();
    let first = now.checked_sub(1000.days()).unwrap().strftime("%Y%m%dT120000Z").to_string();
    let daily = |title: &str| text("daily-1", title, "RRULE:FREQ=DAILY\r\n").replace("20270113T120000Z", &first).replace("20270113T130000Z", &first.replace("T12", "T13"));
    d.put(FASTMAIL, PERSONAL, "daily1.ics", &daily("Every day"));
    // The same event in a calendar elsewhere is drawn once.
    d.put(CLOUD, GARDEN, "DAILY.ics", &daily("Every day"));
    // Counted, more often than anyone looks.
    d.put(CLOUD, GARDEN, "counted.ics", &text("counted", "Counted", "RRULE:FREQ=DAILY;COUNT=4000000000\r\n").replace("20270113T1", &first.replace("T120000Z", "T1")));
    d.round(FASTMAIL_KEY).unwrap();
    d.round(CLOUD_KEY).unwrap();
    let book = d.book();
    let (from, to) = (now.start_of_day().unwrap(), now.start_of_day().unwrap().checked_add(10.days()).unwrap());
    let all = between(&book, &from, &to, &Pick { calendar: &|_| true, declined: true });
    let days: Vec<_> = all.iter().filter(|h| h.event.title == "Every day").collect();
    assert_eq!((days.len(), days[0].also.len()), (10, 1));
    assert_eq!(all.iter().filter(|h| h.event.title == "Counted").count(), 10);
}

/// Olo's own Calendar reminds of these accounts too, and says when. What it
/// says is written here as it writes it.
#[test]
fn a_reminder_that_olo_rings_is_not_rung_again() {
    use datebook_core::remind::{self, Ring};
    use olo_protocol::calendar::{Coming, Event as Theirs};
    let d = away("both");
    let now = datebook_core::clock::now();
    let start = now.timestamp().as_second() + 600;
    let at = |t: i64| jiff::Timestamp::from_second(t).unwrap().strftime("%Y%m%dT%H%M%SZ").to_string();
    let soon = text("soon-1", "Soon", "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n").replace("20270113T120000Z", &at(start)).replace("20270113T130000Z", &at(start + 1800));
    d.put(FASTMAIL, PERSONAL, "soon1.ics", &soon);
    d.round(FASTMAIL_KEY).unwrap();
    let due = |d: &Away| -> Vec<Ring> { remind::due(&d.book(), &Default::default(), 0, &now).ring.into_iter().filter(|r| r.of.event.title == "Soon").collect() };
    let [ring] = &due(&d)[..] else { panic!("one reminder is due") };
    let until = |days: i64| now.start_of_day().unwrap().checked_add(jiff::Span::new().days(days)).unwrap().timestamp().as_second();
    // (It writes the address of an account as the server or the person has it.)
    let href = format!("https://caldav.example.org{PERSONAL}soon1.ics").replace("%40", "@");
    let coming = |until: i64, event: Theirs| Coming { set_up: true, until, events: vec![event] };
    let theirs = Theirs { href, title: "Soon".into(), start, end: start + 1800, reminds: vec![start - 600], ..Theirs::default() };
    let address = |e: &datebook_core::model::Event| d.store.address(&e.calendar, &e.id).unwrap();
    let quiet = |c: &Coming| remind::elsewhere(c, ring, address, &now);
    assert!(quiet(&coming(until(14), theirs.clone())));
    // From yesterday: nobody rings there.
    assert!(!quiet(&coming(until(13), theirs.clone())));
    assert!(!quiet(&Coming::default()));
    // At another time, of another day of it, or of something else.
    assert!(!quiet(&coming(until(14), Theirs { reminds: vec![start - 300], ..theirs.clone() })));
    assert!(!quiet(&coming(until(14), Theirs { reminds: vec![], ..theirs.clone() })));
    assert!(!quiet(&coming(until(14), Theirs { start: start + 86_400, ..theirs.clone() })));
    assert!(!quiet(&coming(until(14), Theirs { href: theirs.href.replace("soon1", "soon2"), ..theirs.clone() })));
}
