//! What a person changes at a CalDAV server, all the way to the stand-in:
//! also when an answer is lost, someone else is at the same event, or they
//! think better of it.

use datebook_core::{
    Book, CalId, Store,
    account::Account,
    book::Invites,
    busy,
    change::{self, Act, Draft, Mail, No, Parts, Spot, Which},
    clock,
    dav::Dav,
    days::{self, Happening, Pick, midnight},
    files,
    model::{Reply, text},
    net::{READ_ONLY, Token},
    people::{self, Sees},
    queue::{Done, Held},
    standin::{
        Standin,
        accounts::PRIVATE,
        dav::{CHOIR, CLOUD, CLOUD_KEY, FASTMAIL, FASTMAIL_KEY, GARDEN, PERSONAL},
    },
    sync::Failure,
};
use jiff::{ToSpan as _, Zoned, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

mod desk;
use desk::{Away, away};

fn personal() -> CalId {
    CalId::new(FASTMAIL_KEY, PERSONAL)
}

fn choir() -> CalId {
    CalId::new(FASTMAIL_KEY, CHOIR)
}

fn garden() -> CalId {
    CalId::new(CLOUD_KEY, GARDEN)
}

/// The stand-in's own name of an account.
fn who(key: &str) -> &'static str {
    if key == FASTMAIL_KEY { FASTMAIL } else { CLOUD }
}

/// A day and an hour of this week, from its Monday on.
fn hour(day: i64, h: i8) -> When {
    When::Zoned(monday().saturating_add(day.days()).at(h, 0, 0, 0).to_zoned(clock::now().time_zone().clone()).unwrap())
}

fn monday() -> jiff::civil::Date {
    let today = clock::now().date();
    today.saturating_sub(i64::from(today.weekday().to_monday_zero_offset()).days())
}

fn later(w: &Zoned, hours: i64) -> When {
    When::Zoned(w.saturating_add(hours.hours()))
}

fn to(name: &str, value: impl Into<Value>) -> Parts {
    Parts::from_iter([(name.to_owned(), value.into())])
}

/// Everything with this title from two weeks back to ten ahead.
fn all(book: &Book, title: &str) -> Vec<Happening> {
    let zone = clock::now().time_zone().clone();
    let day = |n: i64| midnight(clock::now().date().saturating_add(n.days()), &zone);
    days::between(book, &day(-14), &day(70), &Pick { calendar: &|_| true, declined: true }).into_iter().filter(|h| h.event.title == title).collect()
}

/// The lines of a text without those that say when and how often it changed,
/// and how the server marks what it kept.
fn lines(text: &str) -> Vec<String> {
    let own = |l: &&str| !["DTSTAMP", "LAST-MODIFIED", "SEQUENCE", "X-KEPT-BY"].iter().any(|n| l.starts_with(n));
    text.split_inclusive('\n').filter(own).map(str::to_owned).collect()
}

/// A line of a time in this week, in UTC: such a text needs no time zone.
fn utc(name: &str, w: &When) -> String {
    format!("{name}:{}", w.moment(&TimeZone::UTC).with_time_zone(TimeZone::UTC).strftime("%Y%m%dT%H%M%SZ"))
}

fn odd_text(uid: &str, title: &str, start: &When, end: &When, more: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Someone//Else//EN\r\nX-WR-CALNAME:Kept\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20270101T000000Z\r\n{}\r\n{}\r\nsummary;X-ODD=1:{title}\r\nX-SOMEONE;X-A=\"b;c\":kept \\, as it\r\n  is\r\nCATEGORIES:A,B\r\n{more}BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER;RELATED=END:PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        utc("DTSTART", start),
        utc("DTEND", end),
    )
}

impl Away {
    fn synced(accounts: &str) -> Away {
        let d = away(accounts);
        for key in d.keys(accounts) {
            d.round(key).unwrap();
        }
        d.server.forget_asked();
        d
    }

    fn keys(&self, accounts: &str) -> &'static [&'static str] {
        match accounts {
            "both" => &[FASTMAIL_KEY, CLOUD_KEY],
            "cloud" => &[CLOUD_KEY],
            _ => &[FASTMAIL_KEY],
        }
    }

    fn find(&self, title: &str) -> Vec<Happening> {
        all(&self.book(), title)
    }

    fn at(&self, title: &str, n: usize) -> Spot {
        Spot::of(self.find(title).get(n).unwrap_or_else(|| panic!("no {title}")))
    }

    fn spot(&self, title: &str) -> Spot {
        self.at(title, 0)
    }

    fn put(&self, act: Result<Act, No>) -> Done {
        self.store.put(&act.unwrap()).unwrap()
    }

    fn alter(&self, title: &str, parts: Parts) -> Done {
        self.put(change::alter(&self.store, &self.spot(title), parts, Which::This, None))
    }

    fn try_with(&self, server: &Dav) -> Result<usize, Failure> {
        datebook_core::sync::round(&self.store, server, clock::seconds() + 60, false, &|| false).map(|r| r.sent)
    }

    /// A round later than any deletion waits.
    fn go(&self, key: &str) -> usize {
        self.try_with(&self.dav(key)).unwrap()
    }

    /// The same, and the server takes it all.
    fn goes(&self, key: &str) -> usize {
        let n = self.go(key);
        let held: Vec<_> = self.held().into_iter().filter(|h| h.0 != Held::Waits).collect();
        assert!(held.is_empty(), "{held:?}");
        n
    }

    fn text(&self, c: &CalId, file: &str) -> Option<String> {
        self.server.text(who(&c.account), &c.id, file)
    }

    fn files(&self, c: &CalId) -> Vec<String> {
        self.server.files(who(&c.account), &c.id)
    }

    fn elsewhere(&self, c: &CalId, file: &str, text: &str) {
        self.server.tell(&json!({ "put": { "account": who(&c.account), "calendar": &*c.id, "file": file, "text": text } }));
    }

    /// What was asked that isn't reading.
    fn writes(&self) -> Vec<String> {
        let all = self.server.asked();
        assert!(all.iter().all(|a| a.clean), "a password outside its header");
        all.into_iter().filter(|a| !matches!(a.method.as_str(), "GET" | "PROPFIND" | "REPORT" | "OPTIONS")).map(|a| format!("{} {}", a.method, a.path.rsplit('/').next().unwrap())).collect()
    }

    fn held(&self) -> Vec<(Held, String)> {
        self.store.waiting().unwrap().into_iter().map(|w| (w.held, w.why)).collect()
    }

    fn fault(&self, fault: Value) {
        self.server.tell(&json!({ "fault": fault }));
    }

    /// The person's own version counts, for all that waits.
    fn mine(&self) {
        for w in self.store.waiting().unwrap() {
            self.store.retry(w.n, None).unwrap();
        }
    }

    /// The person lets it all go.
    fn let_go(&self) {
        for w in self.store.waiting().unwrap() {
            self.store.discard(w.n).unwrap();
        }
    }

    /// What is here is what a second copy gets from the server, and nothing
    /// waits.
    fn is_level(&self, key: &str) {
        assert!(self.store.waiting().unwrap().is_empty(), "{:?}", self.held());
        let folder = tempfile::tempdir_in("/var/tmp").unwrap();
        let fresh = Store::open(&folder.path().join("datebook")).unwrap();
        datebook_core::sync::round(&fresh, &self.dav(key), clock::seconds(), true, &|| false).unwrap();
        let shown = |store: &Store| {
            let mut book = Book::default();
            book.refresh(store, vec![Account { address: key.into(), allowed: true, ticked: true }]).unwrap();
            let mut all: Vec<String> = book.of(key).iter().filter_map(|c| book.events(&c.id)).flat_map(|e| e.all.values().map(|e| format!("{e:?}")).collect::<Vec<_>>()).collect();
            all.sort();
            all
        };
        assert_eq!(shown(&self.store), shown(&fresh));
        self.server.forget_asked();
    }
}

#[test]
fn an_edit_changes_its_own_lines_and_no_others() {
    let d = Away::synced("both");
    let utc_hour = |d: i64, h: i8| When::Zoned(hour(d, h).moment(&TimeZone::UTC).with_time_zone(TimeZone::UTC));
    let (a, b) = (hour(8, 9), hour(8, 10));
    for (c, file) in [(garden(), "odd.ics"), (personal(), "odd.ics")] {
        d.elsewhere(&c, file, &odd_text("odd", "Prune the roses", &a, &b, "GEO:52.3;4.8\r\n"));
        d.round(&c.account).unwrap();
        let before = d.text(&c, file).unwrap();
        d.server.forget_asked();
        let done = d.alter("Prune the roses", Parts::from_iter([("location".into(), json!("Shed")), ("when".into(), change::span(&utc_hour(8, 11), &utc_hour(8, 13)))]));
        // It shows at once.
        assert_eq!(d.find("Prune the roses")[0].start, hour(8, 11).moment(&TimeZone::UTC));
        assert_eq!(d.go(&c.account), 1);
        assert_eq!(d.writes(), ["PUT odd.ics"]);
        let now = d.text(&c, file).unwrap();
        let mut wanted: Vec<String> = lines(&before).into_iter().filter(|l| !l.starts_with("GEO")).map(|l| if l.starts_with("DTSTART") { utc("DTSTART", &hour(8, 11)) + "\r\n" } else if l.starts_with("DTEND") { utc("DTEND", &hour(8, 13)) + "\r\n" } else { l }).collect();
        let at = lines(&now).iter().position(|l| l == "LOCATION:Shed\r\n").expect("the place");
        wanted.insert(at, "LOCATION:Shed\r\n".into());
        assert_eq!(lines(&now), wanted);
        d.is_level(&c.account);
        // And back.
        d.store.take_back(&done).unwrap();
        assert_eq!(d.go(&c.account), 1);
        assert_eq!(lines(&d.text(&c, file).unwrap()), lines(&before).into_iter().filter(|l| !l.starts_with("GEO")).collect::<Vec<_>>());
        d.is_level(&c.account);
        d.server.tell(&json!({ "remove": { "account": who(&c.account), "calendar": &*c.id, "file": file } }));
        d.round(&c.account).unwrap();
    }
    assert_eq!(d.server.mail(), Vec::<Value>::new());
}

#[test]
fn a_new_event_is_made_once() {
    let d = Away::synced("both");
    for (c, key) in [(personal(), FASTMAIL_KEY), (garden(), CLOUD_KEY)] {
        for lost in [None, Some("cut"), Some("drop")] {
            let before = d.files(&c).len();
            let act = Draft { title: "Buy seeds".into(), place: "Market; stall 4".into(), notes: "Bring:\n- a bag".into(), repeat: Some("FREQ=WEEKLY;COUNT=3".into()), ..Draft::new(c.clone(), hour(9, 9), hour(9, 10)) }.act(None);
            let id = act[0].event.clone();
            d.store.put(&act).unwrap();
            assert_eq!(d.find("Buy seeds").len(), 3);
            d.server.forget_asked();
            if let Some(kind) = lost {
                d.fault(json!({ "kind": kind, "path": "PUT" }));
                // (Nobody knows whether it is there. It isn't sent again in
                // the same breath.)
                assert!(d.try_with(&d.dav(key)).is_err());
                assert_eq!(d.writes().len(), 1);
                assert_eq!(d.find("Buy seeds").len(), 3, "it stays to be seen");
                assert_eq!(d.store.waiting().unwrap().len(), 1);
            }
            assert_eq!(d.go(key), 1);
            // (One that is there already isn't sent a second time.)
            assert_eq!(d.writes().len(), if lost == Some("drop") { 2 } else { 1 }, "{lost:?}");
            assert_eq!(d.files(&c).len(), before + 1, "once");
            let there = d.text(&c, &format!("{id}.ics")).unwrap();
            for l in ["SUMMARY:Buy seeds\r\n", "LOCATION:Market\\; stall 4\r\n", "DESCRIPTION:Bring:\\n- a bag\r\n", "RRULE:FREQ=WEEKLY;COUNT=3\r\n", "TRIGGER:-PT10M\r\n", &format!("UID:{id}\r\n")] {
                assert!(there.contains(l), "{l} in {there}");
            }
            assert_eq!(d.find("Buy seeds").len(), 3);
            d.is_level(key);
            // Undone, it is gone there too.
            d.put(change::delete(&d.store, &d.spot("Buy seeds"), Which::All, None, clock::seconds()));
            assert_eq!((d.go(key), d.files(&c).len(), d.find("Buy seeds").len()), (1, before, 0));
        }
    }
    assert!(d.server.mail().is_empty());
}

#[test]
fn undo_of_a_new_event_takes_it_away_there() {
    let d = Away::synced("cloud");
    let before = d.files(&garden());
    let done = d.store.put(&Draft { title: "Buy seeds".into(), ..Draft::new(garden(), hour(9, 9), hour(9, 10)) }.act(None)).unwrap();
    d.go(CLOUD_KEY);
    assert_eq!(d.files(&garden()).len(), before.len() + 1);
    let again = d.store.take_back(&done).unwrap();
    d.go(CLOUD_KEY);
    assert_eq!((d.files(&garden()), d.find("Buy seeds").len()), (before.clone(), 0));
    d.store.put(&again.act).unwrap();
    d.go(CLOUD_KEY);
    assert_eq!((d.files(&garden()).len(), d.find("Buy seeds").len()), (before.len() + 1, 1));
    d.is_level(CLOUD_KEY);
}

/// Two people at one event: both changes stay when they are of different
/// parts, and the person is asked when they aren't.
#[test]
fn someone_else_changes_it_too() {
    let d = Away::synced("cloud");
    let c = garden();
    let mine = |title: &str| odd_text("odd", title, &hour(8, 9), &hour(8, 10), "");
    d.elsewhere(&c, "odd.ics", &mine("Prune the roses"));
    d.round(CLOUD_KEY).unwrap();
    // Another part, changed between our look and our change.
    d.alter("Prune the roses", to("location", "Shed"));
    d.elsewhere(&c, "odd.ics", &mine("Prune the old roses"));
    d.fault(json!({ "status": 412, "path": "PUT" }));
    assert_eq!(d.go(CLOUD_KEY), 1);
    assert_eq!(d.writes(), ["PUT odd.ics", "PUT odd.ics"]);
    let there = d.text(&c, "odd.ics").unwrap();
    assert!(there.contains(":Prune the old roses\r\n") && there.contains("LOCATION:Shed\r\n"), "{there}");
    d.is_level(CLOUD_KEY);
    // The same part.
    let done = d.alter("Prune the old roses", to("summary", "Feed the roses"));
    d.elsewhere(&c, "odd.ics", &mine("Dig up the roses"));
    d.server.forget_asked();
    d.go(CLOUD_KEY);
    let held = d.held();
    assert_eq!((held.len(), held[0].0, d.writes().len()), (1, Held::Clash, 0));
    assert!(held[0].1.contains("Dig up the roses"));
    assert_eq!(d.find("Feed the roses").len(), 1);
    // Mine.
    d.mine();
    d.go(CLOUD_KEY);
    assert!(d.text(&c, "odd.ics").unwrap().contains(":Feed the roses\r\n"));
    d.is_level(CLOUD_KEY);
    drop(done);
    // Theirs.
    d.alter("Feed the roses", to("summary", "Water the roses"));
    d.elsewhere(&c, "odd.ics", &mine("Sell the roses"));
    d.go(CLOUD_KEY);
    d.let_go();
    assert_eq!((d.find("Sell the roses").len(), d.go(CLOUD_KEY)), (1, 0));
    d.is_level(CLOUD_KEY);
    // It keeps changing under our hands: that is no reason to give up.
    d.alter("Sell the roses", to("summary", "Buy roses"));
    d.fault(json!({ "status": 412, "path": "PUT", "always": true }));
    d.server.forget_asked();
    _ = d.try_with(&d.dav(CLOUD_KEY));
    assert_eq!((d.writes().len(), d.find("Buy roses").len(), d.store.waiting().unwrap().len()), (5, 1, 1));
    d.server.tell(&json!({ "clear": true }));
    // (A little later.)
    assert_eq!(datebook_core::sync::round(&d.store, &d.dav(CLOUD_KEY), clock::seconds() + 200, false, &|| false).unwrap().sent, 1);
    d.is_level(CLOUD_KEY);
}

/// The person says that their own version of one day counts. The day has no
/// part of its own, so what it was is what the series says.
#[test]
fn a_clash_about_a_day_ends_when_the_person_says_so() {
    let d = Away::synced("cloud");
    let spot = d.at("Water the beds", 1);
    d.put(change::alter(&d.store, &spot, to("summary", "Water the beds twice"), Which::This, None));
    let there = d.text(&garden(), "beds.ics").unwrap();
    d.elsewhere(&garden(), "beds.ics", &there.replace("SUMMARY:Water the beds", "SUMMARY:Water all"));
    d.go(CLOUD_KEY);
    assert_eq!(d.held().iter().map(|h| h.0).collect::<Vec<_>>(), [Held::Clash]);
    d.mine();
    assert_eq!(d.go(CLOUD_KEY), 1);
    let there = d.text(&garden(), "beds.ics").unwrap();
    assert!(there.contains("SUMMARY:Water all\r\n") && there.contains("SUMMARY:Water the beds twice\r\n"), "{there}");
    d.is_level(CLOUD_KEY);
}

#[test]
fn a_deletion_and_what_undoes_it() {
    let d = Away::synced("both");
    // Before it goes, without a trace.
    let done = d.put(change::delete(&d.store, &d.spot("Compost delivery"), Which::All, None, clock::seconds()));
    assert_eq!(d.find("Compost delivery").len(), 0);
    d.store.take_back(&done).unwrap();
    assert_eq!((d.go(CLOUD_KEY), d.writes().len(), d.find("Compost delivery").len()), (0, 0, 1));
    // After, with all that another program wrote in it. (A series, with a
    // day that was changed.)
    for (c, file, title, days) in [(personal(), "9C1E-club.ics", "Book club", 1), (personal(), "5f0d1c.ics", "Flight to Lisbon", 0), (garden(), "beds.ics", "Water the beds", 0)] {
        let before = d.text(&c, file).unwrap();
        let shown = d.find(title).len();
        let done = d.put(change::delete(&d.store, &d.spot(title), Which::All, None, clock::seconds()));
        assert_eq!(d.go(&c.account), 1);
        assert_eq!((d.text(&c, file), d.find(title).len()), (None, 0));
        assert_eq!(d.find("Book club, at Tom’s").len(), 1 - days);
        // (A round between them, as there will be.)
        d.round(&c.account).unwrap();
        d.store.take_back(&done).unwrap();
        assert_eq!(d.find(title).len(), shown, "at once");
        assert!(d.go(&c.account) > 0);
        assert_eq!(lines(&d.text(&c, file).unwrap()), lines(&before));
        assert_eq!(d.find(title).len(), shown);
        assert_eq!(d.find("Book club, at Tom’s").len(), 1);
        d.is_level(&c.account);
    }
    // Someone was first.
    d.server.tell(&json!({ "remove": { "account": CLOUD, "calendar": GARDEN, "file": "compost.ics" } }));
    d.put(change::delete(&d.store, &d.spot("Compost delivery"), Which::All, None, clock::seconds()));
    d.go(CLOUD_KEY);
    d.is_level(CLOUD_KEY);
    assert!(d.server.mail().is_empty());
}

#[test]
fn days_of_a_series() {
    let d = Away::synced("both");
    let c = garden();
    let before = d.text(&c, "beds.ics").unwrap();
    let days = d.find("Water the beds");
    // One day goes to another time, and one is left out.
    let (second, third) = (Spot::of(&days[1]), Spot::of(&days[2]));
    let moved = d.put(change::alter(&d.store, &second, to("when", change::span(&later(&days[1].start, 2), &later(&days[1].start, 3))), Which::This, None));
    let out = d.put(change::delete(&d.store, &third, Which::This, None, clock::seconds()));
    d.goes(CLOUD_KEY);
    let there = d.text(&c, "beds.ics").unwrap();
    assert_eq!((there.matches("BEGIN:VEVENT").count(), there.matches("RECURRENCE-ID").count(), there.matches("EXDATE").count()), (2, 1, 1), "{there}");
    assert_eq!(d.find("Water the beds").len(), days.len() - 1);
    d.is_level(CLOUD_KEY);
    // Both are undone, each by itself.
    d.store.take_back(&out).unwrap();
    d.goes(CLOUD_KEY);
    d.is_level(CLOUD_KEY);
    assert_eq!(d.find("Water the beds").len(), days.len());
    d.store.take_back(&moved).unwrap();
    d.goes(CLOUD_KEY);
    d.is_level(CLOUD_KEY);
    assert_eq!(d.find("Water the beds").iter().map(|h| h.start.clone()).collect::<Vec<_>>(), days.iter().map(|h| h.start.clone()).collect::<Vec<_>>());
    // (That day has its own part still, which says the same as the series.)
    let now = d.text(&c, "beds.ics").unwrap();
    assert!(lines(&before).iter().all(|l| now.contains(l)), "{now}");
}

/// The series moves, and with it goes the day that was changed by itself, as
/// at Google. Undo brings all of it back, letter by letter.
#[test]
fn a_whole_series() {
    let d = Away::synced("fastmail");
    let c = personal();
    let before = d.text(&c, "9C1E-club.ics").unwrap();
    let days = d.find("Book club");
    let spot = Spot::of(&days[0]);
    let done = d.put(change::alter(&d.store, &spot, to("when", change::span(&later(&days[0].start, -1), &later(&days[0].start, 1))), Which::All, None));
    let shown = d.find("Book club").len();
    d.goes(FASTMAIL_KEY);
    let there = d.text(&c, "9C1E-club.ics").unwrap();
    assert_eq!((there.matches("BEGIN:VEVENT").count(), there.contains("RECURRENCE-ID"), there.contains("CONFERENCE;VALUE=URI")), (1, false, true), "{there}");
    assert_eq!((d.find("Book club").len(), d.find("Book club, at Tom’s").len()), (shown, 0));
    d.is_level(FASTMAIL_KEY);
    d.store.take_back(&done).unwrap();
    d.goes(FASTMAIL_KEY);
    assert_eq!(lines(&d.text(&c, "9C1E-club.ics").unwrap()), lines(&before));
    assert_eq!((d.find("Book club").len(), d.find("Book club, at Tom’s").len()), (days.len(), 1));
    d.is_level(FASTMAIL_KEY);
}

#[test]
fn this_day_and_those_after_it() {
    let d = Away::synced("cloud");
    let c = garden();
    let before = d.text(&c, "beds.ics").unwrap();
    // (With a line that Datebook doesn't know: the new series has it too.)
    let before = before.replacen("SUMMARY:", "X-HOSE:12 m\r\nSUMMARY:", 1);
    d.elsewhere(&c, "beds.ics", &before);
    d.round(CLOUD_KEY).unwrap();
    let days = d.find("Water the beds");
    let n = days.len() / 2;
    let done = d.put(change::alter(&d.store, &Spot::of(&days[n]), to("summary", "Water less"), Which::Following, None));
    assert_eq!((d.find("Water the beds").len(), d.find("Water less").len()), (n, days.len() - n));
    d.goes(CLOUD_KEY);
    assert_eq!((d.find("Water the beds").len(), d.find("Water less").len(), d.files(&c).len()), (n, days.len() - n, 4));
    let new = d.files(&c).into_iter().find(|f| d.text(&c, f).unwrap().contains("Water less")).unwrap();
    assert!(d.text(&c, &new).unwrap().contains("X-HOSE:12 m\r\n"));
    d.is_level(CLOUD_KEY);
    d.store.take_back(&done).unwrap();
    d.goes(CLOUD_KEY);
    assert_eq!((lines(&d.text(&c, "beds.ics").unwrap()), d.files(&c).len()), (lines(&before), 3));
    d.is_level(CLOUD_KEY);
    // The same for a deletion.
    let done = d.put(change::delete(&d.store, &Spot::of(&days[n]), Which::Following, None, clock::seconds()));
    d.goes(CLOUD_KEY);
    assert_eq!(d.find("Water the beds").len(), n);
    d.is_level(CLOUD_KEY);
    d.store.take_back(&done).unwrap();
    d.goes(CLOUD_KEY);
    assert_eq!(lines(&d.text(&c, "beds.ics").unwrap()), lines(&before));
}

/// Another calendar is a new event there and then a deletion here, also in
/// one account. All that is in the text comes along, and undo brings it back.
#[test]
fn to_another_calendar() {
    let d = Away::synced("both");
    for (from, file, title, into) in [(personal(), "9C1E-club.ics", "Book club", choir()), (personal(), "9C1E-club.ics", "Book club", garden()), (garden(), "beds.ics", "Water the beds", personal())] {
        let before = d.text(&from, file).unwrap();
        let (shown, there) = (d.find(title), d.files(&into).len());
        let own = d.find("Book club, at Tom’s").len();
        let done = d.put(change::transfer(&d.store, &d.spot(title), &into, None));
        let same = |d: &Away| {
            let now = d.find(title);
            assert_eq!(now.iter().map(|h| (h.start.clone(), h.end.clone())).collect::<Vec<_>>(), shown.iter().map(|h| (h.start.clone(), h.end.clone())).collect::<Vec<_>>());
            assert_eq!(d.find("Book club, at Tom’s").len(), own);
            now[0].event.calendar.clone()
        };
        assert_eq!(same(&d), into, "at once");
        // (The accounts have their rounds in any order.)
        for key in [from.account.clone(), into.account.clone(), from.account.clone()] {
            d.goes(&key);
        }
        assert_eq!(same(&d), into);
        assert_eq!((d.text(&from, file), d.files(&into).len()), (None, there + 1));
        let id = d.spot(title).day.unwrap().0;
        let new = d.text(&into, &format!("{id}.ics")).unwrap();
        let known = |t: &str| lines(t).into_iter().filter(|l| !l.starts_with("UID:") && !l.starts_with("CREATED:") && !l.starts_with("PRODID:")).collect::<Vec<_>>();
        assert_eq!(known(&new), known(&before));
        for key in [FASTMAIL_KEY, CLOUD_KEY] {
            d.is_level(key);
        }
        d.store.take_back(&done).unwrap();
        for key in [into.account.clone(), from.account.clone(), into.account.clone(), from.account.clone()] {
            d.goes(&key);
        }
        assert_eq!(same(&d), from);
        assert_eq!((lines(&d.text(&from, file).unwrap()), d.files(&into).len()), (lines(&before), there));
        for key in [FASTMAIL_KEY, CLOUD_KEY] {
            d.is_level(key);
        }
    }
    assert!(d.server.mail().is_empty());
}

const OURS: &str = "ORGANIZER:mailto:sam@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:sam@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:eva@example.net\r\n";

impl Away {
    /// Two meetings of the person's own, one of them each week, beside the
    /// dinner that they were invited to.
    fn meetings(&self, c: &CalId) {
        let mine = odd_text("ours", "Our meeting", &hour(8, 9), &hour(8, 10), OURS);
        self.elsewhere(c, "ours.ics", &mine);
        self.elsewhere(c, "weekly.ics", &mine.replace("ours", "weekly").replace("Our meeting", "Our weekly").replace("CATEGORIES", "RRULE:FREQ=WEEKLY\r\nCATEGORIES"));
        self.round(&c.account).unwrap();
        self.server.forget_asked();
    }

    /// Whom the server mailed since this was asked last, and about what.
    fn told(&self) -> Vec<String> {
        self.server.take_mail().iter().map(|m| [text(m, "to").split('@').next().unwrap(), text(m, "about"), text(m, "says")].join(" ").trim_end().to_owned()).collect()
    }

    /// A change that the person says others may hear of.
    fn tell_all(&self, title: &str, n: usize, parts: Parts, which: Which) -> Done {
        self.put(change::alter(&self.store, &self.at(title, n), parts, which, Some(Mail::All)))
    }
}

/// Nobody gets mail when the person didn't say so, whatever a window would
/// let through. What is theirs alone goes all the same.
#[test]
fn nobody_gets_mail_unasked() {
    let d = Away::synced("both");
    for c in [personal(), garden()] {
        d.meetings(&c);
    }
    let kept: Vec<(CalId, String, String)> = [personal(), garden()].iter().flat_map(|c| d.files(c).into_iter().map(|f| (c.clone(), f.clone(), d.text(c, &f).unwrap())).collect::<Vec<_>>()).collect();
    let now = clock::seconds();
    let (mut went, mut held) = (0, 0);
    for title in ["Dinner with the neighbours", "Our meeting", "Our weekly"] {
        for n in 0..d.find(title).len().min(2) {
            for mail in [None, Some(Mail::Nobody)] {
                let edits = [
                    to("summary", "Something else"),
                    to("when", change::span(&hour(9, 9), &hour(9, 10))),
                    to("reminders", change::reminders(Some(&[5]))),
                    to("transparency", "transparent"),
                    to("guests", json!({ "remove": [{ "email": "eva@example.net" }, { "email": "lena@example.net" }, { "email": "tom@example.net" }] })),
                    to("guests", json!({ "add": [{ "email": "new@example.net" }] })),
                    to("reply", json!({ "responseStatus": "accepted" })),
                ];
                let spot = d.at(title, n);
                let mut acts: Vec<Result<Act, No>> = Vec::new();
                for which in [Which::This, Which::Following, Which::All] {
                    acts.extend(edits.iter().map(|e| change::alter(&d.store, &spot, e.clone(), which, mail)));
                    acts.push(change::delete(&d.store, &spot, which, mail, now));
                }
                acts.extend([choir(), garden(), personal()].map(|into| change::transfer(&d.store, &spot, &into, mail)));
                for act in acts.into_iter().flatten().filter(|a| !a.is_empty()) {
                    let done = d.store.put(&act).unwrap();
                    d.go(&spot.calendar.account);
                    if d.held().is_empty() { went += 1 } else { held += 1 }
                    assert_eq!(d.told(), Vec::<String>::new(), "{act:?}");
                    d.store.take_back(&done).unwrap();
                    d.go(&spot.calendar.account);
                    assert_eq!(d.told(), Vec::<String>::new(), "undo of {act:?}");
                    // (What went isn't always back: the next one begins with
                    // all as it was.)
                    d.let_go();
                    for (c, f, text) in kept.iter().filter(|k| k.0 == spot.calendar && d.text(&k.0, &k.1).as_ref() != Some(&k.2)) {
                        d.elsewhere(c, f, text);
                    }
                    d.round(&spot.calendar.account).unwrap();
                }
            }
        }
    }
    assert!(went > 20 && held > 20, "{went} went, and {held} were held");
}

/// And everyone who should, once they said it. The guests are asked anew
/// about another time.
#[test]
fn guests_hear_of_what_the_person_says() {
    let d = Away::synced("fastmail");
    d.meetings(&personal());
    let key = FASTMAIL_KEY;
    let answers = |title: &str, n: usize| d.find(title)[n].event.guests.iter().map(|g| (g.address.split('@').next().unwrap().to_owned(), g.reply)).collect::<Vec<_>>();
    let both = |eva: Reply| vec![("sam".to_owned(), Reply::Yes), ("eva".to_owned(), eva)];
    // A new one, with someone whom no mail reaches.
    let act = Draft { title: "Drinks".into(), guests: vec![("eva@example.net".into(), "Eva".into()), ("tom@nowhere.example".into(), String::new())], ..Draft::new(personal(), hour(9, 9), hour(9, 10)) }.act(Some(Mail::All));
    let made = d.store.put(&act).unwrap();
    assert_eq!((d.goes(key), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    let e = d.find("Drinks").remove(0).event;
    assert!(e.organiser.as_ref().is_some_and(|o| o.me && o.name == "Sam Vos") && e.kept_by().is_none());
    assert_eq!(e.guests.iter().map(|g| (g.me, g.reply, g.unreached.as_deref())).collect::<Vec<_>>(), [(true, Reply::Yes, None), (false, Reply::Waiting, None), (false, Reply::Waiting, Some("5.1"))]);
    d.store.take_back(&made).unwrap();
    assert_eq!((d.goes(key), d.told()), (1, vec!["eva CANCEL".to_owned()]));
    // Other words, another time, and back.
    d.tell_all("Our meeting", 0, to("summary", "Our talk"), Which::This);
    assert_eq!((d.goes(key), d.told(), answers("Our talk", 0)), (1, vec!["eva REQUEST".to_owned()], both(Reply::Yes)));
    let done = d.tell_all("Our talk", 0, to("when", change::span(&hour(8, 14), &hour(8, 15))), Which::This);
    assert_eq!((d.goes(key), d.told(), answers("Our talk", 0)), (1, vec!["eva REQUEST".to_owned()], both(Reply::Waiting)));
    d.store.take_back(&done).unwrap();
    assert_eq!((d.goes(key), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    // Someone comes, and someone goes.
    d.tell_all("Our talk", 0, to("guests", json!({ "add": [change::guest("tom@example.net", "Tom")], "remove": [change::guest("eva@example.net", "")] })), Which::This);
    assert_eq!((d.goes(key), d.told()), (1, vec!["eva CANCEL".to_owned(), "tom REQUEST".to_owned()]));
    // One day of a series, and then all of it.
    d.tell_all("Our weekly", 1, to("location", "Outside"), Which::This);
    assert_eq!((d.goes(key), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    d.tell_all("Our weekly", 1, to("guests", json!({ "add": [change::guest("tom@example.net", "Tom")], "remove": [] })), Which::All);
    assert_eq!((d.goes(key), d.told()), (1, vec!["tom REQUEST".to_owned()]));
    assert_eq!((answers("Our weekly", 0).len(), answers("Our weekly", 1).len()), (3, 3));
    d.is_level(key);
}

/// Guests on one day of a series alone. The series has to say who its host
/// is, or a server invites nobody.
#[test]
fn a_guest_comes_to_one_day() {
    let d = Away::synced("fastmail");
    d.elsewhere(&personal(), "tea.ics", &odd_text("tea", "Tea", &hour(7, 9), &hour(7, 10), "RRULE:FREQ=WEEKLY\r\n"));
    d.round(FASTMAIL_KEY).unwrap();
    d.tell_all("Tea", 1, to("guests", json!({ "add": [change::guest("eva@example.net", "Eva")], "remove": [] })), Which::This);
    assert_eq!((d.goes(FASTMAIL_KEY), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    assert_eq!(d.find("Tea").iter().take(3).map(|h| h.event.guests.len()).collect::<Vec<_>>(), [0, 2, 0]);
    // A change of another day is one of the same file, so it asks first.
    let book = d.book();
    assert_eq!(d.find("Tea").iter().take(2).map(|h| book.told(&h.event)).collect::<Vec<_>>(), [1, 1]);
    d.put(change::alter(&d.store, &d.at("Tea", 0), to("summary", "Tea for one"), Which::This, None));
    d.go(FASTMAIL_KEY);
    assert_eq!(d.held()[0].0, Held::Asks);
}

#[test]
fn an_answer_goes_to_its_host() {
    let d = Away::synced("fastmail");
    let (key, title) = (FASTMAIL_KEY, "Dinner with the neighbours");
    let answer = |r| d.put(change::reply(&d.store, &d.spot(title), r, "with pleasure", Which::This));
    let done = answer(Reply::Yes);
    assert_eq!((d.goes(key), d.told()), (1, vec!["lena REPLY ACCEPTED".to_owned()]));
    let e = d.find(title).remove(0).event;
    assert_eq!((e.reply, e.guests.iter().map(|g| g.reply).collect::<Vec<_>>()), (Some(Reply::Yes), vec![Reply::Yes, Reply::Yes, Reply::Maybe]));
    // The same once more is nothing new.
    answer(Reply::Yes);
    assert_eq!((d.goes(key), d.told().len()), (0, 0));
    d.store.take_back(&done).unwrap();
    assert_eq!((d.goes(key), d.told()), (1, vec!["lena REPLY NEEDS-ACTION".to_owned()]));
    // Their own reminder, and that they are free: nobody's business.
    d.alter(title, to("reminders", change::reminders(Some(&[5]))));
    d.put(change::alter(&d.store, &d.spot(title), to("transparency", "transparent"), Which::This, Some(Mail::Nobody)));
    assert_eq!((d.goes(key), d.told().len()), (2, 0));
    assert!(d.find(title)[0].event.free);
    d.is_level(key);
}

/// Someone else's event goes with a word to its host, or without one.
#[test]
fn someone_elses_event_goes() {
    let d = Away::synced("fastmail");
    let (key, title) = (FASTMAIL_KEY, "Dinner with the neighbours");
    d.put(change::reply(&d.store, &d.spot(title), Reply::Yes, "", Which::This));
    d.goes(key);
    d.told();
    for (mail, said) in [(Mail::All, vec!["lena REPLY DECLINED".to_owned()]), (Mail::Nobody, vec![])] {
        let mut done = d.put(change::delete(&d.store, &d.spot(title), Which::This, Some(mail), clock::seconds()));
        assert_eq!((d.goes(key), d.told(), d.find(title).len()), (1, said, 0));
        // Back again, and the host hears that they come. So the person has
        // to say that too.
        done.act.iter_mut().for_each(|c| c.mail = Some(Mail::All));
        d.store.take_back(&done).unwrap();
        assert_eq!((d.goes(key), d.told()), (1, vec!["lena REPLY ACCEPTED".to_owned()]));
        assert_eq!(d.find(title)[0].event.reply, Some(Reply::Yes));
        d.is_level(key);
    }
}

/// To do a deletion again is as quiet, or not, as it was the first time.
#[test]
fn a_deletion_is_done_again() {
    for (title, mail, said, back) in [
        ("Dinner with the neighbours", Some(Mail::Nobody), vec![], vec!["lena REPLY ACCEPTED".to_owned()]),
        ("Dinner with the neighbours", Some(Mail::All), vec!["lena REPLY DECLINED".to_owned()], vec!["lena REPLY ACCEPTED".to_owned()]),
        ("Our meeting", Some(Mail::All), vec!["eva CANCEL".to_owned()], vec!["eva REQUEST".to_owned()]),
        ("Physio", None, vec![], vec![]),
    ] {
        let d = Away::synced("fastmail");
        d.meetings(&personal());
        d.put(change::reply(&d.store, &d.spot("Dinner with the neighbours"), Reply::Yes, "", Which::This));
        d.goes(FASTMAIL_KEY);
        d.told();
        let there = d.files(&personal()).len();
        let mut done = d.put(change::delete(&d.store, &d.spot(title), Which::This, mail, clock::seconds()));
        assert_eq!((d.goes(FASTMAIL_KEY), d.told(), d.find(title).len()), (1, said.clone(), 0));
        done.act.iter_mut().for_each(|c| c.mail = mail.map(|_| Mail::All));
        let mut again = d.store.take_back(&done).unwrap();
        assert_eq!((d.goes(FASTMAIL_KEY), d.told(), d.find(title).len()), (1, back, 1));
        again.act.iter_mut().for_each(|c| c.mail = mail);
        d.store.put(&again.act).unwrap();
        assert_eq!((d.goes(FASTMAIL_KEY), d.told(), d.find(title).len()), (1, said, 0), "{title} {mail:?}: {:?}", again.act);
        // (Not only said to be cancelled, as at Google.)
        assert_eq!(d.files(&personal()).len(), there - 1);
        d.is_level(FASTMAIL_KEY);
    }
}

#[test]
fn a_meeting_that_goes_and_comes_back() {
    let d = Away::synced("fastmail");
    d.meetings(&personal());
    let done = d.put(change::delete(&d.store, &d.spot("Our meeting"), Which::This, Some(Mail::All), clock::seconds()));
    assert_eq!((d.goes(FASTMAIL_KEY), d.told()), (1, vec!["eva CANCEL".to_owned()]));
    d.store.take_back(&done).unwrap();
    assert_eq!((d.goes(FASTMAIL_KEY), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    // One day of a series.
    let done = d.put(change::delete(&d.store, &d.at("Our weekly", 1), Which::This, Some(Mail::All), clock::seconds()));
    assert_eq!((d.goes(FASTMAIL_KEY), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    d.store.take_back(&done).unwrap();
    assert_eq!((d.goes(FASTMAIL_KEY), d.told()), (1, vec!["eva REQUEST".to_owned()]));
    d.is_level(FASTMAIL_KEY);
}

/// A server that sends nothing: a meeting there goes without a word, and
/// nobody is promised one. It can begin to mail while Datebook runs.
#[test]
fn a_server_that_never_mails() {
    let d = Away::synced("cloud");
    d.meetings(&garden());
    let e = d.find("Our meeting").remove(0).event;
    assert_eq!((d.book().invites(&garden()), d.book().told(&e)), (Invites::Never, 0));
    d.tell_all("Our weekly", 0, to("summary", "Our hour"), Which::All);
    let server = d.dav(CLOUD_KEY);
    d.try_with(&server).unwrap();
    assert_eq!(d.held()[0].0, Held::Refused);
    d.let_go();
    d.put(change::delete(&d.store, &d.spot("Our meeting"), Which::This, None, clock::seconds()));
    assert_eq!((d.try_with(&server).unwrap(), d.find("Our meeting").len(), d.told().len()), (1, 0, 0));
    // From now on it does, and this one was signed in before that.
    d.server.tell(&json!({ "mails": CLOUD }));
    d.put(change::delete(&d.store, &d.at("Our weekly", 0), Which::All, None, clock::seconds()));
    d.try_with(&server).unwrap();
    assert_eq!((d.held()[0].0, d.told().len()), (Held::Refused, 0));
    assert!(d.text(&garden(), "weekly.ics").is_some());
}

/// Whom people can be invited from.
#[test]
fn where_guests_can_be_invited() {
    let b = Both::new();
    let book = b.book();
    let of = [personal(), choir(), garden(), private(), CalId::new("fastmail:eva@example.org", "/c/")].map(|c| book.invites(&c));
    assert_eq!(of, [Invites::Yes, Invites::NotOwn, Invites::Never, Invites::Yes, Invites::Unknown]);
    // And who can be asked when others are busy.
    let of = book.askable();
    assert!(of.iter().any(|a| a == FASTMAIL_KEY) && !of.iter().any(|a| a == CLOUD_KEY) && of.iter().any(|a| !a.contains(':')), "{of:?}");
}

#[test]
fn when_others_are_busy() {
    let d = Away::synced("both");
    let who: Vec<String> = ["Lena@example.net", "tom@example.net", "mona@example.net"].map(str::to_owned).to_vec();
    let at = |h: &When| h.moment(&TimeZone::UTC).timestamp().as_second();
    let within = (at(&hour(7, 0)), at(&hour(9, 0)));
    // (The first can't be asked such a thing, and isn't where it ends.)
    let all = people::ask(&[&d.dav(CLOUD_KEY), &d.dav(FASTMAIL_KEY)], &who, within, None).unwrap();
    assert_eq!(all.iter().map(|p| (p.sees, p.busy.len())).collect::<Vec<_>>(), [(Sees::Busy, 4), (Sees::Busy, 1), (Sees::Nothing, 0)]);
    assert_eq!((all[0].busy[0].from, all[0].busy[0].title.as_str(), all[0].hours.clone()), (at(&hour(7, 9)), "", None));
    // An event that moves takes nobody's time from itself.
    let own = people::Own { uid: "x".into(), from: at(&hour(7, 9)), to: at(&hour(7, 9)) + 12600, with: vec!["lena@example.net".into()] };
    assert_eq!(people::ask(&[&d.dav(FASTMAIL_KEY)], &who, within, Some(&own)).unwrap()[0].busy.len(), 3);
    assert_eq!((d.writes(), d.told().len()), (vec!["POST ".to_owned(); 2], 0));
    // Only one that can't be asked: nobody can be seen, and that is no error.
    assert_eq!(people::ask(&[&d.dav(CLOUD_KEY)], &who, within, None).unwrap()[0].sees, Sees::Nothing);
}

/// Someone types while the same text changes elsewhere, and the copy has that
/// before they are done. They began with the old one, so they are asked.
#[test]
fn what_the_person_began_with_counts() {
    let d = Away::synced("fastmail");
    let there = |title: &str| odd_text("shared", title, &hour(8, 9), &hour(8, 10), "LOCATION:Here\r\n");
    for (began, held) in [("Shared", 1), ("Shared by Lena", 0)] {
        d.elsewhere(&personal(), "shared.ics", &there("Shared by Lena"));
        d.round(FASTMAIL_KEY).unwrap();
        let mut act = change::alter(&d.store, &d.spot("Shared by Lena"), to("summary", "Mine"), Which::This, None).unwrap();
        change::began_with(&mut act, &Parts::from_iter([("summary".to_owned(), json!(began)), ("location".to_owned(), json!("There"))]), &Value::Null);
        d.store.put(&act).unwrap();
        d.go(FASTMAIL_KEY);
        let asked: Vec<_> = d.held().into_iter().map(|h| h.0).collect();
        assert_eq!(asked, vec![Held::Clash; held]);
        assert_eq!(d.text(&personal(), "shared.ics").unwrap().contains(":Mine\r\n"), held == 0);
        d.mine();
        d.goes(FASTMAIL_KEY);
        assert!(d.text(&personal(), "shared.ics").unwrap().contains(":Mine\r\n"));
    }
}

/// The same for a time, also when the change is of a whole series: that begins
/// on another day than the one that was open.
#[test]
fn a_time_that_someone_moved_meanwhile_is_asked_about() {
    let d = Away::synced("fastmail");
    let span = |day: i64, h: i8| change::span(&hour(day, h), &hour(day, h + 1));
    // (On three weekdays: summer time begins on a Sunday.)
    let text = |h: i8| odd_text("times", "Times", &hour(7, h), &hour(7, h + 1), "RRULE:FREQ=DAILY;COUNT=3\r\n");
    let starts = |d: &Away| d.find("Times").iter().map(|h| h.start.hour()).collect::<Vec<_>>();
    for (theirs, which, held) in [(9, Which::All, 0), (11, Which::All, 1), (9, Which::This, 0), (13, Which::This, 1)] {
        d.elsewhere(&personal(), "times.ics", &text(theirs));
        d.round(FASTMAIL_KEY).unwrap();
        assert_eq!(starts(&d), [theirs; 3]);
        // The third day was open at 9, and is to be at 15.
        let to = Parts::from_iter([("when".to_owned(), span(9, 15))]);
        let mut act = change::alter(&d.store, &d.at("Times", 2), to, which, None).unwrap();
        change::began_with(&mut act, &Parts::from_iter([("when".to_owned(), span(9, 9))]), &span(9, theirs));
        d.store.put(&act).unwrap();
        d.go(FASTMAIL_KEY);
        assert_eq!(d.held().iter().filter(|h| h.0 == Held::Clash).count(), held, "{theirs} {which:?}");
        assert_eq!(d.held().len(), held, "{:?}", d.held());
        d.mine();
        d.goes(FASTMAIL_KEY);
        assert_eq!(starts(&d), if which == Which::All { [15; 3] } else { [theirs, theirs, 15] }, "{theirs} {which:?}");
        d.is_level(FASTMAIL_KEY);
    }
}

/// A series and its days are one file there, so a guest on one day makes a
/// meeting of them all. And no such series leaves its account.
#[test]
fn a_guest_on_one_day_is_a_meeting() {
    let b = Both::new();
    let series = odd_text("tea", "Tea", &hour(7, 9), &hour(7, 10), "RRULE:FREQ=DAILY;COUNT=5\r\n");
    let day = |guest: &str| format!("BEGIN:VEVENT\r\nUID:tea\r\nDTSTAMP:20270101T000000Z\r\n{}\r\n{}\r\n{}\r\nSUMMARY:Tea for two\r\n{guest}END:VEVENT\r\n", utc("RECURRENCE-ID", &hour(9, 9)), utc("DTSTART", &hour(9, 11)), utc("DTEND", &hour(9, 12)));
    let meets = |b: &Both| ["Tea", "Tea for two", "Compost delivery"].map(|t| b.book().meets(&b.find(t)[0].event));
    for (guest, met) in [("", false), ("ORGANIZER:mailto:sam@example.org\r\nATTENDEE:mailto:eva@example.net\r\n", true)] {
        b.d.elsewhere(&garden(), "tea.ics", &series.replace("END:VCALENDAR", &format!("{}END:VCALENDAR", day(guest))));
        b.d.round(CLOUD_KEY).unwrap();
        assert_eq!(meets(&b), [met, met, false]);
        let act = change::transfer(&b.d.store, &Spot::of(&b.find("Tea")[0]), &private(), None);
        assert_eq!(matches!(act, Err(No::Meeting)), met, "{act:?}");
    }
}

/// Someone who holds an event alone is no guest list, and it can be changed.
#[test]
fn a_host_without_guests_is_no_meeting() {
    let d = Away::synced("fastmail");
    d.elsewhere(&personal(), "alone.ics", &odd_text("alone", "Alone", &hour(8, 9), &hour(8, 10), "ORGANIZER:mailto:sam@example.org\r\n"));
    d.round(FASTMAIL_KEY).unwrap();
    d.alter("Alone", to("summary", "All alone"));
    assert_eq!((d.go(FASTMAIL_KEY), d.server.mail().len()), (1, 0));
    assert!(d.text(&personal(), "alone.ics").unwrap().contains("ORGANIZER:mailto:sam@example.org\r\n"));
    d.is_level(FASTMAIL_KEY);
}

/// A change follows no redirect: neither the password nor the event goes to
/// an address that the person never gave.
#[test]
fn a_change_goes_nowhere_else() {
    let d = Away::synced("cloud");
    let other = away("cloud");
    for status in [301, 302, 307, 308] {
        d.alter("Compost delivery", to("summary", format!("Compost {status}")));
        d.fault(json!({ "status": status, "reason": format!("{}remote.php/dav/calendars/sam/garden/compost.ics", other.server.url()), "path": "PUT" }));
        d.server.forget_asked();
        d.go(CLOUD_KEY);
        assert_eq!((d.writes(), other.server.asked().len()), (vec!["PUT compost.ics".to_owned()], 0));
        assert_eq!(d.held().len(), 1, "it stays, and the person is told");
        d.let_go();
    }
}

#[test]
fn what_the_server_refuses_stays_to_be_seen() {
    let d = Away::synced("fastmail");
    // A calendar that is only for reading: the server says no.
    d.alter("Half term", to("summary", "Holidays"));
    d.go(FASTMAIL_KEY);
    assert_eq!((d.held().iter().map(|h| h.0).collect::<Vec<_>>(), d.find("Holidays").len()), (vec![Held::Refused], 1));
    d.let_go();
    // The event is gone meanwhile.
    d.alter("Physio", to("summary", "Physio, again"));
    d.server.tell(&json!({ "remove": { "account": FASTMAIL, "calendar": PERSONAL, "file": "physio2.ics" } }));
    d.go(FASTMAIL_KEY);
    assert_eq!(d.held(), [(Held::Refused, "Fastmail doesn’t have this event any more.".to_owned())]);
    assert_eq!(d.find("Physio, again").len(), 1, "never dropped silently");
    d.let_go();
    assert_eq!(d.find("Physio, again").len(), 0);
    // A full account, and one that is too busy: later.
    for (status, waits) in [(507, true), (503, true), (500, true)] {
        d.alter("Day off", to("summary", format!("Day off {status}")));
        d.fault(json!({ "status": status, "path": "PUT" }));
        _ = d.try_with(&d.dav(FASTMAIL_KEY));
        assert_eq!((d.held().iter().all(|h| h.0 == Held::Waits), d.held().len()), (waits, 1), "{status}");
        assert_eq!(d.go(FASTMAIL_KEY), 1);
        d.is_level(FASTMAIL_KEY);
        d.alter(&format!("Day off {status}"), to("summary", "Day off"));
        d.go(FASTMAIL_KEY);
    }
    // A password that isn't taken any more ends it after one question.
    d.alter("Day off", to("summary", "Free"));
    d.fault(json!({ "status": 401, "path": "PUT", "always": true }));
    let server = d.dav(FASTMAIL_KEY);
    d.server.forget_asked();
    assert!(d.try_with(&server).is_err());
    assert_eq!((d.writes().len(), d.held().len()), (1, 1));
}

/// Its name, its colour and the standard reminder are kept here.
#[test]
fn a_calendars_own_settings_stay_on_this_computer() {
    let d = Away::synced("both");
    let c = garden();
    let entry = |d: &Away, to: Parts| d.put(change::list_entry(&d.store, &c, to));
    let of = |d: &Away| d.book().calendar(&c).map(|c| (c.name.clone(), c.colour, c.reminders.clone())).unwrap();
    let first = of(&d);
    assert_eq!((first.0.as_str(), &first.2), ("Garden", &vec![10]));
    let named = entry(&d, to("summaryOverride", "Allotment"));
    let coloured = entry(&d, to("backgroundColor", "#112233"));
    let minutes = |m: &[i64]| to("defaultReminders", m.iter().map(|m| json!({ "method": "popup", "minutes": m })).collect::<Vec<_>>());
    entry(&d, minutes(&[30]));
    assert_eq!(of(&d), ("Allotment".into(), [0x11, 0x22, 0x33], vec![30]));
    assert!(d.store.waiting().unwrap().is_empty(), "nothing waits for the server");
    d.go(CLOUD_KEY);
    datebook_core::sync::round(&d.store, &d.dav(CLOUD_KEY), clock::seconds(), true, &|| false).unwrap();
    assert!(d.writes().is_empty());
    assert_eq!(of(&d).0, "Allotment");
    // A new event has that reminder, and a whole day has none.
    let new = |d: &Away, title: &str, a: When, b: When| {
        let act = Draft { title: title.into(), ..Draft::new(c.clone(), a, b) }.act(None);
        d.store.put(&act).unwrap();
        d.go(CLOUD_KEY);
        format!("{}.ics", act[0].event)
    };
    let hours = new(&d, "Sow", hour(8, 9), hour(8, 10));
    assert!(d.text(&c, &hours).unwrap().contains("TRIGGER:-PT30M\r\n"));
    let whole = new(&d, "Fair", When::Date(monday().saturating_add(9.days())), When::Date(monday().saturating_add(10.days())));
    assert!(!d.text(&c, &whole).unwrap().contains("VALARM"));
    // It comes and goes when an event becomes a whole day.
    let day = change::span(&When::Date(monday().saturating_add(8.days())), &When::Date(monday().saturating_add(9.days())));
    let done = d.alter("Sow", to("when", day));
    d.go(CLOUD_KEY);
    assert!(!d.text(&c, &hours).unwrap().contains("VALARM"));
    d.store.take_back(&done).unwrap();
    d.go(CLOUD_KEY);
    assert!(d.text(&c, &hours).unwrap().contains("TRIGGER:-PT30M\r\n"));
    d.is_level(CLOUD_KEY);
    // None at all.
    entry(&d, minutes(&[]));
    let quiet = new(&d, "Weed", hour(8, 11), hour(8, 12));
    assert!(!d.text(&c, &quiet).unwrap().contains("VALARM"));
    // Undo, one by one.
    let again = d.store.take_back(&named).unwrap();
    assert_eq!(of(&d).0, "Garden");
    d.store.put(&again.act).unwrap();
    assert_eq!(of(&d).0, "Allotment");
    d.store.take_back(&coloured).unwrap();
    assert_eq!(of(&d).1, first.1);
}

#[test]
fn a_copy_is_an_event_of_its_own() {
    let d = Away::synced("both");
    d.elsewhere(&garden(), "odd.ics", &odd_text("odd", "Prune the roses", &hour(8, 9), &hour(8, 10), "URL:https://example.org/roses\r\n"));
    d.round(CLOUD_KEY).unwrap();
    for into in [garden(), personal()] {
        let done = d.put(change::copy(&d.store, &d.spot("Prune the roses"), Some(change::span(&hour(10, 9), &hour(10, 10))), &into));
        let id = done.act[0].event.clone();
        for key in [CLOUD_KEY, FASTMAIL_KEY] {
            d.goes(key);
        }
        for key in [CLOUD_KEY, FASTMAIL_KEY] {
            d.is_level(key);
        }
        let there = d.text(&into, &format!("{id}.ics")).unwrap();
        assert!(there.contains(&format!("UID:{id}\r\n")) && there.contains("X-SOMEONE;X-A=\"b;c\":kept \\, as it\r\n  is\r\n") && there.contains("URL:https://example.org/roses\r\n"), "{there}");
        d.store.take_back(&done).unwrap();
        d.go(&into.account);
        assert_eq!(d.find("Prune the roses").len(), 1);
    }
    // One day of a series.
    let done = d.put(change::copy(&d.store, &d.at("Water the beds", 1), None, &personal()));
    d.go(FASTMAIL_KEY);
    let there = d.text(&personal(), &format!("{}.ics", done.act[0].event)).unwrap();
    assert!(!there.contains("RRULE:FREQ=WEEKLY") && there.contains("SUMMARY:Water the beds\r\n"));
    d.is_level(FASTMAIL_KEY);
}

/// A calendar file: its events keep their names, and one that is there
/// already is made once more when the person wants it.
#[test]
fn from_a_calendar_file() {
    let d = Away::synced("both");
    let file = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:from-a-file@example.net\r\nDTSTAMP:20270101T000000Z\r\n{}\r\n{}\r\nRRULE:FREQ=DAILY;COUNT=4\r\nSUMMARY:Course\r\nORGANIZER:mailto:eva@example.net\r\nATTENDEE:mailto:sam@example.org\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:from-a-file@example.net\r\nDTSTAMP:20270101T000000Z\r\n{}\r\n{}\r\n{}\r\nSUMMARY:Course, in the garden\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        utc("DTSTART", &hour(8, 9)),
        utc("DTEND", &hour(8, 10)),
        utc("RECURRENCE-ID", &hour(9, 9)),
        utc("DTSTART", &hour(9, 11)),
        utc("DTEND", &hour(9, 12)),
    );
    let found = files::read(&[file], clock::now().time_zone()).unwrap();
    let act = |c: &CalId| files::act(found.iter().map(|f| (&f.event, f.days.as_slice())), c, None);
    for c in [personal(), garden()] {
        let first = act(&c);
        d.store.put(&first).unwrap();
        d.goes(&c.account);
        let there = d.text(&c, &format!("{}.ics", first[0].event)).unwrap();
        assert!(there.contains("UID:from-a-file@example.net\r\n") && !there.contains("METHOD") && !there.contains("eva@") && there.contains("Course\\, in the garden"), "{there}");
        assert_eq!((d.find("Course").len(), d.find("Course, in the garden").len()), (3, 1));
        d.is_level(&c.account);
        // Once more.
        let twice = act(&c);
        d.store.put(&twice).unwrap();
        d.goes(&c.account);
        assert!(d.text(&c, &format!("{}.ics", twice[0].event)).unwrap().contains(&format!("UID:{}\r\n", twice[0].event)));
        d.is_level(&c.account);
        for id in [&first[0].event, &twice[0].event] {
            let spot = d.find("Course").iter().map(Spot::of).find(|s| s.day.as_ref().is_some_and(|x| *x.0 == **id)).unwrap();
            d.put(change::delete(&d.store, &spot, Which::All, None, clock::seconds()));
        }
        d.goes(&c.account);
        assert_eq!(d.find("Course").len(), 0);
    }
    assert!(d.server.mail().is_empty());
}

/// Google's stand-in beside the CalDAV one, in one copy.
struct Both {
    d: Away,
    google: std::sync::Arc<Standin>,
}

impl Both {
    fn new() -> Both {
        let b = Both { d: Away::synced("both"), google: std::sync::Arc::new(Standin::start("one")) };
        b.google();
        b.google.forget_asked();
        b
    }

    /// A round at Google.
    fn google(&self) -> usize {
        let google = self.google.clone();
        let api = datebook_core::net::Api::at(&self.google.url(), PRIVATE, Box::new(move |_| Ok(Token::new(&google.token(PRIVATE)))));
        datebook_core::sync::round(&self.d.store, &api, clock::seconds() + 60, false, &|| false).unwrap().sent
    }

    fn all_go(&self) {
        for _ in 0..3 {
            self.google();
            self.d.goes(FASTMAIL_KEY);
            self.d.goes(CLOUD_KEY);
        }
        assert!(self.d.store.waiting().unwrap().is_empty(), "{:?}", self.d.held());
    }

    fn book(&self) -> Book {
        let connected = [PRIVATE, FASTMAIL_KEY, CLOUD_KEY].map(|k| Account { address: k.into(), allowed: true, ticked: true }).into();
        let mut b = Book::default();
        b.refresh(&self.d.store, connected).unwrap();
        b
    }

    fn find(&self, title: &str) -> Vec<Happening> {
        all(&self.book(), title)
    }
}

fn private() -> CalId {
    CalId::new(PRIVATE, PRIVATE)
}

/// Between Google and another server, in both directions: what the other
/// can't have in the same way comes along in another.
#[test]
fn between_google_and_another_server() {
    let b = Both::new();
    // A series at Google with a day that moved, a day left out, notes in
    // HTML, a colour and a mail as a reminder.
    let mut event = Draft { title: "Sculling".into(), notes: "x".into(), repeat: Some("FREQ=WEEKLY;COUNT=6".into()), ..Draft::new(private(), hour(7, 9), hour(7, 10)) }.event();
    event["description"] = json!("<b>Bring</b> water<br>and a towel");
    event["colorId"] = json!("4");
    event["reminders"] = json!({ "useDefault": false, "overrides": [{ "method": "email", "minutes": 60 }, { "method": "popup", "minutes": 25 }] });
    b.d.store.put(&change::make(&private(), event, None)).unwrap();
    b.all_go();
    let days = b.find("Sculling");
    assert_eq!(days.len(), 6);
    let nth = |n: usize| Spot::of(&days[n]);
    b.d.put(change::alter(&b.d.store, &nth(1), to("when", change::span(&later(&days[1].start, 3), &later(&days[1].start, 4))), Which::This, None));
    b.d.put(change::alter(&b.d.store, &nth(2), to("summary", "Sculling, far"), Which::This, None));
    b.d.put(change::delete(&b.d.store, &nth(3), Which::This, None, clock::seconds()));
    b.all_go();
    let times = |b: &Both| {
        let mut all: Vec<_> = ["Sculling", "Sculling, far"].iter().flat_map(|t| b.find(t)).map(|h| (h.start.timestamp(), h.end.timestamp(), h.event.title.clone())).collect();
        all.sort();
        all
    };
    let (before, there) = (times(&b), b.d.files(&garden()).len());
    assert_eq!(before.len(), 5);
    let done = b.d.put(change::transfer(&b.d.store, &nth(0), &garden(), None));
    assert_eq!(times(&b), before, "at once");
    b.all_go();
    assert_eq!((times(&b), b.d.files(&garden()).len()), (before.clone(), there + 1));
    let h = &b.find("Sculling")[0];
    assert_eq!((h.event.calendar.clone(), h.event.notes.as_str(), h.event.reminders.clone()), (garden(), "Bring water\nand a towel", Some(vec![25])));
    let text = b.d.text(&garden(), &format!("{}.ics", Spot::of(h).day.unwrap().0)).unwrap();
    assert_eq!((text.matches("BEGIN:VEVENT").count(), text.matches("EXDATE").count(), text.matches("BEGIN:VTIMEZONE").count()), (3, 1, 1), "{text}");
    b.d.is_level(CLOUD_KEY);
    // And home again, by undo, and then by hand.
    let again = b.d.store.take_back(&done).unwrap();
    b.all_go();
    assert_eq!((times(&b), b.d.files(&garden()).len(), b.find("Sculling")[0].event.calendar.clone()), (before.clone(), there, private()));
    b.d.store.put(&again.act).unwrap();
    b.all_go();
    assert_eq!((times(&b), b.find("Sculling")[0].event.calendar.clone()), (before.clone(), garden()));
    b.d.put(change::transfer(&b.d.store, &Spot::of(&b.find("Sculling")[0]), &private(), None));
    b.all_go();
    assert_eq!((times(&b), b.d.files(&garden()).len(), b.find("Sculling")[0].event.calendar.clone()), (before, there, private()));
    // Links and files that Google has no field for.
    let more = "CONFERENCE;VALUE=URI;FEATURE=VIDEO:https://meet.jit.si/Roses\r\nATTACH;FILENAME=Plan:https://example.org/plan.pdf\r\nDESCRIPTION:See the plan.\r\n";
    b.d.elsewhere(&garden(), "odd.ics", &odd_text("odd", "Prune the roses", &hour(8, 9), &hour(8, 10), more));
    b.d.round(CLOUD_KEY).unwrap();
    let done = b.d.put(change::transfer(&b.d.store, &Spot::of(&b.find("Prune the roses")[0]), &private(), None));
    b.all_go();
    let v = b.google.event(PRIVATE, PRIVATE, &done.act[0].event).unwrap();
    assert_eq!((text_of(&v, "location"), text_of(&v, "description"), v.get("attachments"), v.get("from")), ("https://meet.jit.si/Roses", "See the plan.\nPlan: https://example.org/plan.pdf", None, None));
    assert_eq!(b.find("Prune the roses")[0].event.video.as_ref().map(|v| v.name.as_str()), Some("Jitsi"));
    assert!(b.google.asked().iter().filter(|a| a.method != "GET").all(|a| a.path.contains("sendUpdates=none")));
}

fn text_of<'a>(v: &'a Value, k: &str) -> &'a str {
    text(v, k)
}

/// “Busy” blocks go in both directions, follow their event and go with it.
#[test]
fn blocks_go_both_ways() {
    let b = Both::new();
    for (from, title, into) in [(private(), "Dentist", garden()), (garden(), "Compost delivery", private()), (personal(), "Physio", garden())] {
        let spot = Spot::of(&b.find(title)[0]);
        let today = clock::now().date();
        let done = b.d.put(busy::make(&b.d.store, &spot, &into, "Busy", today));
        b.all_go();
        let blocks = |b: &Both| {
            let book = b.book();
            let h = all(&book, title).remove(0);
            (h.event.calendar.clone(), busy::blocks(&book, &h.event), busy::astray(&book, &h).len())
        };
        let (at, found, astray) = blocks(&b);
        assert_eq!((at, found.len(), astray), (from.clone(), 1, 0), "{title}");
        if into == garden() {
            let t = b.d.text(&garden(), &format!("{}.ics", done.act[0].event)).unwrap();
            assert!(t.contains("X-DATEBOOK-BUSY:") && t.contains("CLASS:PRIVATE\r\n") && !t.contains("VALARM") && !t.contains(title), "{t}");
        }
        // It follows.
        let start = b.find(title)[0].start.clone();
        let parts = to("when", change::span(&later(&start, 1), &later(&start, 2)));
        let act = change::alter(&b.d.store, &spot, parts.clone(), Which::This, None).unwrap();
        b.d.put(busy::follow(&b.d.store, act, &spot, &found, &parts, Which::This));
        b.all_go();
        // (It isn't drawn beside its event.)
        let block = b.book().events(&found[0].calendar).unwrap().all[&found[0].id].start.moment(&TimeZone::UTC);
        assert_eq!((block.timestamp(), blocks(&b).2), (start.saturating_add(1.hour()).timestamp(), 0));
        // The event goes to a calendar elsewhere, and its block knows it.
        let act = change::transfer(&b.d.store, &spot, &choir(), None).unwrap();
        b.d.put(busy::moved(&b.d.store, act, &found, &choir(), clock::seconds()));
        b.all_go();
        let (at, found, astray) = blocks(&b);
        assert_eq!((at, found.len(), astray), (choir(), 1, 0), "{title}");
        // And it goes along.
        let spot = Spot::of(&b.find(title)[0]);
        let act = change::delete(&b.d.store, &spot, Which::All, None, clock::seconds()).unwrap();
        b.d.put(busy::away(&b.d.store, act, &spot, &found, Which::All, clock::seconds()));
        b.all_go();
        let left = [garden(), private(), personal(), choir()].iter().flat_map(|c| b.book().events(c).unwrap().all.values().map(|e| e.title.clone()).collect::<Vec<_>>()).filter(|t| t == title || t == "Busy").count();
        assert_eq!(left, 0, "{title}");
    }
}

/// Changes are off, or on for one calendar alone.
#[test]
fn the_modes_hold_for_these_too() {
    let d = Away::synced("both");
    d.store.set_meta(READ_ONLY, "yes").unwrap();
    d.alter("Compost delivery", to("summary", "Compost"));
    _ = d.try_with(&d.dav(CLOUD_KEY));
    assert!(d.writes().is_empty());
    assert_eq!(d.find("Compost").len(), 1);
}
