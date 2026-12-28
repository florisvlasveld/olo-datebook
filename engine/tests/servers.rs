//! A real CalDAV server is read and changed. `tools/caldav-servers` starts one
//! without a network, and says where it is:
//!
//!     tools/caldav-servers test
//!
//! What is there is put there with requests of this file's own, so that it
//! isn't Datebook that says what Datebook should find.

use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    net::TcpStream,
};

use base64::Engine as _;
use datebook_core::{
    Book, CalId, Store,
    account::Account,
    book::Invites,
    change::{self, Act, Draft, No, Parts, Spot, Which},
    clock,
    dav::{Dav, Login, Password},
    change::Mail,
    model::{Access, Reply},
    people::{self, Sees},
    queue::Held,
    net::Fault,
    server::{Ask, Server as _},
    standin::dav::PASSWORD,
    sync::{self, Failure, Report, Why},
};
use olo_calendar::event::When;

const WHO: &str = "sam@example.org";
const KEY: &str = "fastmail:sam@example.org";

fn set(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} isn't set: run tools/caldav-servers test"))
}

/// A request without any of Datebook's code. The status, and what it said.
fn ask(method: &str, path: &str, kind: &str, body: &str) -> (u16, String) {
    let server = set("DATEBOOK_DAV_SERVER");
    let host = server.trim_start_matches("http://").trim_end_matches('/');
    let signed = base64::engine::general_purpose::STANDARD.encode(format!("{WHO}:{PASSWORD}"));
    let mut s = TcpStream::connect(host).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic {signed}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut said = Vec::new();
    s.read_to_end(&mut said).unwrap();
    let said = String::from_utf8_lossy(&said).into_owned();
    let status = said.split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    (status, said)
}

fn put(folder: &str, file: &str, event: &str) {
    let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Somebody//Else//EN\r\n{}\r\nEND:VCALENDAR\r\n", event.trim().replace('\n', "\r\n"));
    let (status, said) = ask("PUT", &format!("{folder}{file}"), "text/calendar; charset=utf-8", &text);
    assert!(matches!(status, 200..=204), "{file}: {said}");
}

/// A new calendar.
fn make(folder: &str, name: &str) {
    let make = format!("<?xml version=\"1.0\"?><C:mkcalendar xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><set><prop><displayname>{name}</displayname><C:supported-calendar-component-set><C:comp name=\"VEVENT\"/></C:supported-calendar-component-set></prop></set></C:mkcalendar>");
    // (The account's own folder can take a moment to be there.)
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let (status, said) = ask("MKCALENDAR", folder, "application/xml", &make);
        if status == 201 {
            break;
        }
        assert!(std::time::Instant::now() < until, "{said}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

const ZONE: &str = "BEGIN:VTIMEZONE\nTZID:Europe/Amsterdam\nBEGIN:STANDARD\nDTSTART:19701025T030000\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0100\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:19700329T020000\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0200\nEND:DAYLIGHT\nEND:VTIMEZONE\n";

fn event(uid: &str, title: &str, lines: &str) -> String {
    format!("BEGIN:VEVENT\nUID:{uid}\nDTSTAMP:20270101T000000Z\nSUMMARY:{title}\n{}\nEND:VEVENT", lines.trim())
}

fn dav(password: &'static str) -> Dav {
    Dav::new(Login { key: KEY.into(), name: "the server".into(), start: set("DATEBOOK_DAV_SERVER"), user: WHO.into(), password: Box::new(|| Some(Password::new(password))), mark: Box::new(|| "1".into()) })
}

fn round(store: &Store, server: &Dav) -> Result<Report, Failure> {
    sync::round(store, server, clock::seconds(), false, &|| false)
}

fn book(store: &Store) -> Book {
    let mut b = Book::default();
    b.refresh(store, vec![Account { address: KEY.into(), allowed: true, ticked: true }]).unwrap();
    b
}

/// Each event of a calendar: its ID, and how it stands there.
fn all(store: &Store, id: &CalId) -> BTreeMap<String, String> {
    book(store).events(id).map(|e| e.all.values().map(|e| (e.id.to_string(), format!("{} {:?} {:?}", e.title, e.start, e.reminders))).collect()).unwrap_or_default()
}

#[test]
#[ignore = "needs a server: tools/caldav-servers test"]
fn a_real_server_is_read() {
    let home = set("DATEBOOK_DAV_HOME");
    let folder = format!("{home}trial/");
    make(&folder, "Trial &amp; error");
    let zone = ZONE;
    let alarm = "BEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:Soon\nTRIGGER:-PT15M\nEND:VALARM";
    put(&folder, "single1.ics", &format!("{zone}{}", event("single1", "Dentist\\, at last", &format!("DTSTART;TZID=Europe/Amsterdam:20270113T143000\nDTEND;TZID=Europe/Amsterdam:20270113T153000\nLOCATION:Kade 12\n{alarm}"))));
    put(&folder, "9C1E-Odd%20Name.ics", &event("9C1E-Odd", "Fair", "DTSTART;VALUE=DATE:20270114\nDTEND;VALUE=DATE:20270116"));
    let weekly = event("weekly", "Rehearsal", "DTSTART;TZID=Europe/Amsterdam:20270106T204500\nDTEND;TZID=Europe/Amsterdam:20270106T220000\nRRULE:FREQ=WEEKLY;BYDAY=WE\nEXDATE;TZID=Europe/Amsterdam:20270120T204500");
    let moved = event("weekly", "Rehearsal, elsewhere", "RECURRENCE-ID;TZID=Europe/Amsterdam:20270113T204500\nDTSTART;TZID=Europe/Amsterdam:20270114T200000\nDTEND;TZID=Europe/Amsterdam:20270114T220000");
    put(&folder, "weekly.ics", &format!("{zone}{weekly}\n{moved}"));
    put(&folder, "dinner.ics", &event("dinner", "Dinner", "DTSTART:20270115T183000Z\nDTEND:20270115T210000Z\nORGANIZER;CN=Lena Smit:mailto:lena@example.net\nATTENDEE;CN=Lena Smit;PARTSTAT=ACCEPTED:mailto:lena@example.net\nATTENDEE;CN=Sam;PARTSTAT=NEEDS-ACTION:mailto:sam@example.org"));
    for n in 0..120 {
        put(&folder, &format!("many{n:03}.ics"), &event(&format!("many{n}"), &format!("One of many {n}"), &format!("DTSTART:202702{:02}T{:02}0000Z\nDURATION:PT30M", n % 28 + 1, n / 28 + 8)));
    }

    let folder_of = tempfile::tempdir_in("/var/tmp").unwrap();
    let store = Store::open(&folder_of.path().join("datebook")).unwrap();
    let server = dav(PASSWORD);
    let first = round(&store, &server).unwrap();
    let b = book(&store);
    let names: Vec<_> = b.of(KEY).iter().map(|c| c.name.clone()).collect();
    println!("  calendars: {names:?}");
    let trial = b.of(KEY).into_iter().find(|c| c.name == "Trial & error").unwrap_or_else(|| panic!("it isn't among {names:?}")).clone();
    let id = trial.id.clone();
    assert!(trial.access >= Access::Write, "its own calendar can be written in: {:?}", trial.access);
    let here = all(&store, &id);
    // (The series and its changed day are two.)
    assert_eq!(here.len(), 125, "{:?}", here.keys());
    assert_eq!(first.events, 124);
    println!("  events: {} the first time", first.events);

    let of = |title: &str| b.events(&id).unwrap().all.values().find(|e| e.title == title).unwrap_or_else(|| panic!("no {title}")).clone();
    let home_zone = jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap();
    assert_eq!((of("Dentist, at last").place.as_str(), of("Dentist, at last").reminders.clone()), ("Kade 12", Some(vec![15])));
    assert_eq!(of("Dentist, at last").start.moment(&home_zone).timestamp().to_string(), "2027-01-13T13:30:00Z");
    assert!(of("Fair").all_day());
    assert_eq!((of("Dinner").reply, of("Dinner").guests.len()), (Some(Reply::Waiting), 2));
    // The days: the one that was moved, and not the one that was taken out.
    let (from, to) = ("2027-01-11T00:00[Europe/Amsterdam]".parse().unwrap(), "2027-01-28T00:00[Europe/Amsterdam]".parse().unwrap());
    let days: Vec<_> = datebook_core::days::between(&b, &from, &to, &datebook_core::days::Pick { calendar: &|_| true, declined: true }).iter().filter(|h| h.event.title.starts_with("Rehearsal")).map(|h| h.start.date().to_string()).collect();
    assert_eq!(days, ["2027-01-14", "2027-01-27"]);

    // Nothing new, then something of each kind.
    assert_eq!(round(&store, &server).unwrap().events, 0);
    put(&folder, "single1.ics", &event("single1", "Dentist, later", "DTSTART:20270113T153000Z\nDTEND:20270113T163000Z\nSEQUENCE:1"));
    put(&folder, "new.ics", &event("new", "New there", "DTSTART:20270113T173000Z\nDTEND:20270113T183000Z"));
    // (Without its changed day.)
    put(&folder, "weekly.ics", &format!("{zone}{weekly}"));
    assert!(matches!(ask("DELETE", &format!("{folder}many007.ics"), "text/plain", "").0, 200..=204));
    let next = round(&store, &server).unwrap();
    println!("  events: {} after four changes", next.events);
    let here = all(&store, &id);
    let has = |title: &str| here.values().any(|t| t.starts_with(title));
    assert!(has("Dentist, later") && has("New there") && !has("Dentist, at last") && !has("One of many 7 ") && !has("Rehearsal, elsewhere"));
    assert_eq!(here.len(), 124);

    // A copy that begins anew has the same.
    let other = Store::open(&folder_of.path().join("other")).unwrap();
    round(&other, &server).unwrap();
    assert_eq!(all(&other, &id), here);

    // Tokens the server doesn't know lead to the same, and take nothing away.
    let db = std::fs::read_dir(folder_of.path().join("datebook")).unwrap().map(|f| f.unwrap().path()).find(|p| p.extension().is_some_and(|e| e == "db")).unwrap();
    let raw = rusqlite::Connection::open(db).unwrap();
    println!("  its tokens: {}", raw.query_row("SELECT substr(token, 1, 60) FROM calendars WHERE id=?1", [&*id.id], |r| r.get::<_, String>(0)).unwrap());
    assert_eq!(raw.execute("UPDATE calendars SET token='sync:http://example.org/ns/sync/none' WHERE id=?1", [&*id.id]).unwrap(), 1);
    round(&store, &server).unwrap();
    assert_eq!(all(&store, &id), here);

    // One event by itself, and one that isn't there.
    let ask_ = Ask { store: &store, now: clock::seconds(), stop: &|| false };
    let one = here.iter().find(|e| e.1.starts_with("New there")).unwrap().0;
    assert!(server.event(&ask_, &id, one).unwrap().the(one).is_some());
    let calendar = server.calendar(&ask_, &id).unwrap();
    assert_eq!(calendar["id"].as_str(), Some(&*id.id));

    // A password it doesn't take is said as that.
    assert!(matches!(round(&store, &dav("not this one")), Err(Failure::Net(Fault::SignIn))));
    assert_eq!(book(&store).account(KEY).unwrap().state.why, Some(Why::SignIn));
    assert_eq!(all(&store, &id), here);
}

/// Datebook's own changes there, each checked in the text that the server
/// has then, and in the end with a copy that begins anew.
#[test]
#[ignore = "needs a server: tools/caldav-servers test"]
fn a_real_server_is_changed() {
    let home = set("DATEBOOK_DAV_HOME");
    let (folder, second) = (format!("{home}changed/"), format!("{home}second/"));
    make(&folder, "Changed");
    make(&second, "Second");
    let weekly = event("weekly", "Rehearsal", "DTSTART;TZID=Europe/Amsterdam:20270106T204500\nDTEND;TZID=Europe/Amsterdam:20270106T220000\nRRULE:FREQ=WEEKLY;BYDAY=WE\nX-SOMEONE:keeps this");
    put(&folder, "weekly.ics", &format!("{ZONE}{weekly}"));
    put(&folder, "9C1E-Odd%20Name.ics", &event("9C1E-Odd", "Fair", "DTSTART;VALUE=DATE:20270114\nDTEND;VALUE=DATE:20270116\nX-SEATS;X-BY=bus:12\nCATEGORIES:Away,Work"));
    let folder_of = tempfile::tempdir_in("/var/tmp").unwrap();
    let store = Store::open(&folder_of.path().join("datebook")).unwrap();
    let server = dav(PASSWORD);
    round(&store, &server).unwrap();
    let named = |name: &str| book(&store).of(KEY).into_iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no {name}")).id.clone();
    let (id, other) = (named("Changed"), named("Second"));
    let zone = jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap();
    let find = |title: &str| {
        let (from, to) = ("2027-01-04T00:00[Europe/Amsterdam]".parse().unwrap(), "2027-02-15T00:00[Europe/Amsterdam]".parse().unwrap());
        datebook_core::days::between(&book(&store), &from, &to, &datebook_core::days::Pick { calendar: &|_| true, declined: true }).into_iter().filter(|h| h.event.title == title).collect::<Vec<_>>()
    };
    let nth = |title: &str, n: usize| Spot::of(find(title).get(n).unwrap_or_else(|| panic!("no {title} {n}")));
    // (Later than a deletion waits, and all of it is taken.)
    let goes = || {
        sync::round(&store, &server, clock::seconds() + 60, false, &|| false).unwrap();
        let waits: Vec<_> = store.waiting().unwrap().into_iter().map(|w| (w.held, w.why)).collect();
        assert!(waits.is_empty(), "{waits:?}");
    };
    let go = |act: Result<Act, No>| {
        let done = store.put(&act.unwrap()).unwrap();
        goes();
        done
    };
    let to = |k: &str, v: serde_json::Value| Parts::from_iter([(k.to_owned(), v)]);
    let at = |time: &str| When::Zoned(time.parse::<jiff::civil::DateTime>().unwrap().to_zoned(zone.clone()).unwrap());
    let text = |path: &str| {
        let (status, said) = ask("GET", path, "text/plain", "");
        (status == 200).then(|| said.replace("\r\n ", "").replace("\r\n\t", ""))
    };
    let level = || {
        let fresh = tempfile::tempdir_in("/var/tmp").unwrap();
        let fresh = Store::open(&fresh.path().join("datebook")).unwrap();
        round(&fresh, &server).unwrap();
        let shown = |s: &Store| {
            let b = book(s);
            let mut all: Vec<_> = [&id, &other].iter().flat_map(|c| b.events(c).unwrap().all.values().map(|e| format!("{e:?}")).collect::<Vec<_>>()).collect();
            all.sort();
            all
        };
        assert_eq!(shown(&store), shown(&fresh));
    };

    // A new one, with everything that a text can go wrong on.
    let odd = "Tea, scones; and \\ a “very” long line that has to be folded somewhere, with é, 日本 and 🎻 in it";
    let draft = Draft { title: odd.into(), place: "Kade 12; back door".into(), notes: "One\nTwo, three".into(), reminders: Some(vec![15]), ..Draft::new(id.clone(), at("2027-01-13T14:30"), at("2027-01-13T15:30")) };
    let made = go(Ok(draft.act(None)));
    let file = format!("{folder}{}.ics", made.act[0].event);
    let there = text(&file).expect("the new one is there");
    assert!(there.contains("TRIGGER:-PT15M") && there.contains("🎻") && !there.contains("ATTENDEE"), "{there}");
    level();
    go(change::alter(&store, &nth(odd, 0), to("when", change::span(&at("2027-01-14T09:00"), &at("2027-01-14T10:00"))), Which::This, None));
    assert_eq!(find(odd)[0].start.to_string(), "2027-01-14T09:00:00+01:00[Europe/Amsterdam]");
    println!("  a new one, and moved");

    // What another program wrote stays.
    go(change::alter(&store, &nth("Fair", 0), to("summary", "Fair, both days".into()), Which::This, None));
    let there = text(&format!("{folder}9C1E-Odd%20Name.ics")).unwrap();
    // (Cyrus makes a line of each of its categories.)
    let there = there.replace("CATEGORIES:Away\r\nCATEGORIES:Work", "CATEGORIES:Away,Work");
    assert!(there.contains("X-SEATS;X-BY=bus:12") && there.contains("CATEGORIES:Away,Work") && there.contains("SUMMARY:Fair\\, both days"), "{there}");
    level();
    println!("  one of another program");

    // A series: a day, the days from one on, a day that goes, and back.
    go(change::alter(&store, &nth("Rehearsal", 1), to("when", change::span(&at("2027-01-14T20:00"), &at("2027-01-14T21:00"))), Which::This, None));
    go(change::delete(&store, &nth("Rehearsal", 2), Which::This, None, clock::seconds()));
    let starts = |title: &str| find(title).iter().map(|h| h.start.strftime("%d %H:%M").to_string()).collect::<Vec<_>>();
    assert_eq!(starts("Rehearsal"), ["06 20:45", "14 20:00", "27 20:45", "03 20:45", "10 20:45"]);
    level();
    let there = text(&format!("{folder}weekly.ics")).unwrap();
    assert!(there.contains("X-SOMEONE:keeps this") && there.contains("RECURRENCE-ID") && there.contains("EXDATE"), "{there}");
    let split = go(change::alter(&store, &nth("Rehearsal", 2), to("location", "Old church".into()), Which::Following, None));
    assert_eq!((starts("Rehearsal").len(), find("Rehearsal")[2].event.place.as_str(), find("Rehearsal")[1].event.place.as_str()), (5, "Old church", ""));
    level();
    store.take_back(&split).unwrap();
    goes();
    assert_eq!((starts("Rehearsal"), find("Rehearsal")[2].event.place.as_str()), (["06 20:45", "14 20:00", "27 20:45", "03 20:45", "10 20:45"].map(str::to_owned).to_vec(), ""));
    level();
    println!("  days of a series, and undo");

    // To the other calendar with its days, and away, and back.
    let count = |f: &str| text(&format!("{f}weekly.ics")).is_some();
    go(change::transfer(&store, &nth("Rehearsal", 0), &other, None));
    assert_eq!((starts("Rehearsal"), count(&folder)), (["06 20:45", "14 20:00", "27 20:45", "03 20:45", "10 20:45"].map(str::to_owned).to_vec(), false));
    assert!(find("Rehearsal").iter().all(|h| h.event.calendar == other));
    level();
    let gone = go(change::delete(&store, &nth("Rehearsal", 0), Which::All, None, clock::seconds()));
    assert!(find("Rehearsal").is_empty());
    level();
    store.take_back(&gone).unwrap();
    goes();
    assert_eq!(starts("Rehearsal").len(), 5);
    level();
    println!("  to another calendar, deleted, and undo");

    // Changed there meanwhile: the person is asked, and nothing is written.
    let there = text(&file).unwrap();
    let there = there.split_once("\r\n\r\n").unwrap().1.replace("SUMMARY:Tea", "SUMMARY:Coffee").replace("SEQUENCE:", "X-WAS:");
    let (status, said) = ask("PUT", &file, "text/calendar; charset=utf-8", &there);
    assert!(matches!(status, 200..=204), "{said}");
    store.put(&change::alter(&store, &nth(odd, 0), to("summary", "Tea".into()), Which::This, None).unwrap()).unwrap();
    sync::round(&store, &server, clock::seconds() + 60, false, &|| false).unwrap();
    let waits = store.waiting().unwrap();
    assert_eq!((waits.len(), waits[0].held), (1, datebook_core::queue::Held::Clash));
    assert!(text(&file).unwrap().contains("SUMMARY:Coffee"));
    store.retry(waits[0].n, None).unwrap();
    goes();
    assert!(text(&file).unwrap().contains("SUMMARY:Tea\r\n"));
    level();
    println!("  changed in both places");
}

/// Who gets mail from a server that somebody else wrote. What it would send
/// is in a file. Whether something is quiet shows in what comes next: only
/// that is in there.
#[test]
#[ignore = "needs a server: tools/caldav-servers test"]
fn a_real_server_and_its_guests() {
    let home = set("DATEBOOK_DAV_HOME");
    let folder = format!("{home}guests/");
    make(&folder, "Guests");
    let meeting = |uid: &str, title: &str, host: &str, guest: &str| event(uid, title, &format!("DTSTART:20270113T190000Z\nDTEND:20270113T200000Z\nORGANIZER:mailto:{host}\nATTENDEE;PARTSTAT=ACCEPTED:mailto:{host}\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{guest}"));
    put(&folder, "dinner.ics", &meeting("dinner", "Dinner", "lena@example.net", WHO));
    let folder_of = tempfile::tempdir_in("/var/tmp").unwrap();
    let store = Store::open(&folder_of.path().join("datebook")).unwrap();
    let server = dav(PASSWORD);
    let go = || {
        sync::round(&store, &server, clock::seconds() + 60, false, &|| false).unwrap();
        store.waiting().unwrap().into_iter().map(|w| w.held).collect::<Vec<_>>()
    };
    go();
    let id = book(&store).of(KEY).into_iter().find(|c| c.name == "Guests").unwrap().id.clone();
    let find = |title: &str| {
        let (from, to) = ("2027-01-04T00:00[Europe/Amsterdam]".parse().unwrap(), "2027-02-15T00:00[Europe/Amsterdam]".parse().unwrap());
        datebook_core::days::between(&book(&store), &from, &to, &datebook_core::days::Pick { calendar: &|_| true, declined: true }).into_iter().filter(|h| h.event.title == title).collect::<Vec<_>>()
    };
    let nth = |title: &str, n: usize| Spot::of(find(title).get(n).unwrap_or_else(|| panic!("no {title} {n}")));
    let to = |k: &str, v: serde_json::Value| Parts::from_iter([(k.to_owned(), v)]);
    let at = |time: &str| When::Zoned(time.parse::<jiff::civil::DateTime>().unwrap().to_zoned(jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap()).unwrap());
    let alter = |title: &str, n: usize, parts: Parts, which: Which, mail: Option<Mail>| store.put(&change::alter(&store, &nth(title, n), parts, which, mail).unwrap()).unwrap();
    let away = |title: &str, n: usize, which: Which, mail: Option<Mail>| store.put(&change::delete(&store, &nth(title, n), which, mail, clock::seconds()).unwrap()).unwrap();
    let guest = |a: &str| (a.to_owned(), String::new());
    let rings = || to("reminders", change::reminders(Some(&[5])));
    let drinks = Draft { title: "Drinks".into(), guests: vec![guest("eva@example.net"), guest("tom@example.net")], ..Draft::new(id.clone(), at("2027-01-14T17:00"), at("2027-01-14T18:00")) };

    let file = set("DATEBOOK_DAV_MAIL");
    if file.is_empty() {
        // This one sends nothing. So nobody is invited, and what is there can
        // ring, and go.
        assert_eq!(book(&store).invites(&id), Invites::Never);
        put(&folder, "talk.ics", &meeting("talk", "Talk", WHO, "eva@example.net"));
        go();
        let made = store.put(&drinks.act(Some(Mail::All))).unwrap();
        assert_eq!(go(), [Held::Refused]);
        store.take_back(&made).unwrap();
        alter("Talk", 0, rings(), Which::This, None);
        assert_eq!((go(), find("Talk")[0].event.reminders.clone()), (vec![], Some(vec![5])));
        for title in ["Talk", "Dinner"] {
            away(title, 0, Which::This, None);
            assert_eq!((go(), find(title).len()), (vec![], 0));
        }
        println!("  a server that sends nothing");
        return;
    }

    assert_eq!(book(&store).invites(&id), Invites::Yes);
    let seen = std::cell::Cell::new(0);
    // Just these, in any order, and nothing before them.
    let mailed = |wanted: &[&str]| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let all: Vec<String> = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_owned).collect();
            if all.len() >= seen.get() + wanted.len() {
                let mut new = all[seen.get()..].to_vec();
                seen.set(all.len());
                new.sort();
                assert_eq!(new, wanted);
                return;
            }
            assert!(std::time::Instant::now() < until, "{:?} and not {wanted:?}", &all[seen.get()..]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let went = |wanted: &[&str]| {
        assert_eq!(go(), []);
        mailed(wanted);
    };
    let quietly = || assert_eq!(go(), []);

    store.put(&drinks.act(Some(Mail::All))).unwrap();
    went(&["eva@example.net REQUEST", "tom@example.net REQUEST"]);
    assert_eq!(find("Drinks")[0].event.guests.iter().map(|g| (g.me, g.unreached.clone())).collect::<Vec<_>>(), [(true, None), (false, None), (false, None)]);
    alter("Drinks", 0, rings(), Which::This, None);
    quietly();
    alter("Drinks", 0, to("when", change::span(&at("2027-01-14T18:00"), &at("2027-01-14T19:00"))), Which::This, Some(Mail::All));
    went(&["eva@example.net REQUEST", "tom@example.net REQUEST"]);
    alter("Drinks", 0, to("guests", serde_json::json!({ "add": [], "remove": [change::guest("tom@example.net", "")] })), Which::This, Some(Mail::All));
    // (Who stays hears nothing of that.)
    went(&["tom@example.net CANCEL"]);
    println!("  a meeting of one's own, and its reminder");

    // A series, with guests on one day, and then on all.
    store.put(&Draft { title: "Tea".into(), repeat: Some("FREQ=WEEKLY;COUNT=4".into()), ..Draft::new(id.clone(), at("2027-01-07T10:00"), at("2027-01-07T11:00")) }.act(None)).unwrap();
    quietly();
    let add = |a: &str| to("guests", serde_json::json!({ "add": [change::guest(a, "")], "remove": [] }));
    alter("Tea", 1, add("eva@example.net"), Which::This, Some(Mail::All));
    went(&["eva@example.net REQUEST"]);
    alter("Tea", 2, rings(), Which::This, None);
    quietly();
    alter("Tea", 0, add("tom@example.net"), Which::All, Some(Mail::All));
    went(&["tom@example.net REQUEST"]);
    assert_eq!(find("Tea").iter().map(|h| h.event.others().count()).collect::<Vec<_>>(), [1, 2, 1, 1]);
    println!("  guests of a series, and of one day");

    // Someone else's.
    let answer = |r| store.put(&change::reply(&store, &nth("Dinner", 0), r, "", Which::This).unwrap()).unwrap();
    answer(Reply::Yes);
    went(&["lena@example.net REPLY ACCEPTED"]);
    alter("Dinner", 0, rings(), Which::This, None);
    alter("Dinner", 0, to("transparency", "transparent".into()), Which::This, Some(Mail::Nobody));
    quietly();
    let mut gone = away("Dinner", 0, Which::This, Some(Mail::Nobody));
    quietly();
    assert!(find("Dinner").is_empty());
    gone.act[0].mail = Some(Mail::All);
    store.take_back(&gone).unwrap();
    went(&["lena@example.net REPLY ACCEPTED"]);
    away("Dinner", 0, Which::This, Some(Mail::All));
    went(&["lena@example.net REPLY DECLINED"]);
    println!("  an answer, and someone else's event that goes with and without a word");

    // Unasked nothing goes.
    alter("Drinks", 0, to("summary", "Beer".into()), Which::This, None);
    away("Tea", 0, Which::All, Some(Mail::Nobody));
    assert_eq!(go(), [Held::Asks, Held::Refused]);
    store.waiting().unwrap().iter().for_each(|w| store.discard(w.n).unwrap());
    away("Drinks", 0, Which::This, Some(Mail::All));
    went(&["eva@example.net CANCEL"]);
    println!("  nothing goes unasked");

    // When people are busy: those whom the server knows.
    let span = |a: &str| at(a).moment(&jiff::tz::TimeZone::UTC).timestamp().as_second();
    let all = people::ask(&[&dav(PASSWORD)], &[WHO.to_owned(), "eva@example.net".to_owned()], (span("2027-01-07T00:00"), span("2027-01-08T00:00")), None).unwrap();
    assert_eq!((all[0].sees, all[0].busy.iter().map(|b| (b.from, b.to)).collect::<Vec<_>>(), all[1].sees), (Sees::Busy, vec![(span("2027-01-07T10:00"), span("2027-01-07T11:00"))], Sees::Nothing));
    println!("  when people are busy");
}
