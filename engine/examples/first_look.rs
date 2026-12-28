//! Reads real accounts once and says how they differ from what Datebook
//! expects. It changes nothing there.
//!
//!     first_look FOLDER [--elsewhere]
//!
//! It reads Google's accounts. With --elsewhere it reads those at Fastmail
//! and other CalDAV servers instead: each owner agrees to that apart.
//! FOLDER is empty and private; tools/first-look makes it and removes it.
//! What is printed is counts, names of fields and kinds, repeat rules
//! without their dates, and times it took. No name, title, address or note.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Instant,
};

use datebook_core::{
    Book,
    account::{self, Keeper, keeper},
    clock::{now, seconds},
    days::{Happening, Pick, between, midnight, of_calendar},
    find,
    model::{CalId, text, yes},
    net::{Api, Fault, escape},
    notes,
    store::{EventRow, Store},
    sync::{self, Failure},
};
use jiff::{ToSpan as _, Zoned};
use serde_json::Value;

/// How often each word was counted.
type Tally = BTreeMap<String, usize>;

fn add(t: &mut Tally, what: impl Into<String>) {
    *t.entry(what.into()).or_default() += 1;
}

fn show(name: &str, t: &Tally) {
    if !t.is_empty() {
        let mut all: Vec<_> = t.iter().collect();
        all.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        println!("  {name}: {}", all.iter().take(40).map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", "));
    }
}

/// A fault without Google's words, which can name a calendar.
fn plain(f: &Fault) -> String {
    match f {
        Fault::Refused(n, _) => format!("refused ({n})"),
        other => other.to_string(),
    }
}

/// `FREQ=WEEKLY;UNTIL=20270101T000000Z` without the date.
fn rule(line: &str) -> String {
    let (name, rest) = line.split_once(':').unwrap_or((line, ""));
    let name = name.split(';').next().unwrap_or("");
    if name != "RRULE" {
        return name.to_owned();
    }
    rest.split(';').map(|p| p.split_once('=').map_or(p.to_owned(), |(k, v)| if matches!(k, "UNTIL" | "COUNT") { k.to_owned() } else { format!("{k}={v}") })).collect::<Vec<_>>().join(";")
}

/// The fields of what Google sent, two levels deep.
fn fields(v: &Value, t: &mut Tally) {
    for (k, v) in v.as_object().into_iter().flatten() {
        add(t, k);
        if matches!(&**k, "conferenceData" | "reminders" | "organizer" | "extendedProperties" | "source") {
            for k2 in v.as_object().into_iter().flatten().map(|x| x.0) {
                add(t, format!("{k}.{k2}"));
            }
        }
    }
}

fn kinds(rows: &[EventRow]) {
    let (mut kind, mut field, mut rules, mut odd) = (Tally::new(), Tally::new(), Tally::new(), Tally::new());
    let (mut videos, mut reminders, mut tags) = (Tally::new(), Tally::new(), Tally::new());
    let series: BTreeSet<(&CalId, &str)> = rows.iter().filter(|r| r.json.read().get("recurrence").is_some()).map(|r| (&r.calendar, r.id.as_str())).collect();
    for r in rows {
        let v = &*r.json.read();
        fields(v, &mut field);
        let or = |k: &str, d: &str| Some(text(v, k)).filter(|s| !s.is_empty()).unwrap_or(d).to_owned();
        add(&mut kind, format!("type={}", or("eventType", "none")));
        add(&mut kind, format!("status={}", or("status", "none")));
        add(&mut kind, format!("visibility={}", or("visibility", "default")));
        for line in v.get("recurrence").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            add(&mut rules, rule(line));
        }
        if let Some(c) = v.pointer("/conferenceData/conferenceSolution/key/type").and_then(Value::as_str) {
            add(&mut videos, c);
        }
        if let Some(x) = v.get("reminders") {
            for o in x.get("overrides").and_then(Value::as_array).into_iter().flatten() {
                add(&mut reminders, format!("own {}", text(o, "method")));
            }
            add(&mut reminders, if yes(x, "useDefault") { "the calendar's" } else { "its own or none" });
        }
        for t in text(v, "description").split('<').skip(1) {
            let name: String = t.trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect();
            if !name.is_empty() && name.len() <= 10 && t.contains('>') {
                add(&mut tags, name.to_lowercase());
            }
        }
        let live = text(v, "status") != "cancelled";
        let mut is = |what: &str, so: bool| {
            if so {
                add(&mut odd, what);
            }
        };
        is("no title", live && text(v, "summary").is_empty());
        is("no start", live && v.get("start").is_none());
        is("no end, or an end Google made up", live && (v.get("end").is_none() || yes(v, "endTimeUnspecified")));
        is("start and end the same", live && v.get("start").is_some() && v.get("start") == v.get("end"));
        is("a time without a zone", live && v.pointer("/start/dateTime").is_some() && v.pointer("/start/timeZone").is_none());
        is("not all guests sent", yes(v, "attendeesOmitted"));
        is("an ID with other letters", !r.id.chars().all(|c| matches!(c, 'a'..='v' | '0'..='9' | '_')));
        is("a day of a series that isn't here", !text(v, "recurringEventId").is_empty() && !series.contains(&(&r.calendar, text(v, "recurringEventId"))));
        for zone in ["/start/timeZone", "/end/timeZone"].iter().filter_map(|p| v.pointer(p)?.as_str()) {
            is("a time zone that isn't known here", jiff::tz::TimeZone::get(zone).is_err());
        }
    }
    show("kinds", &kind);
    show("rules", &rules);
    show("video calls", &videos);
    show("reminders", &reminders);
    show("tags in notes", &tags);
    show("remarkable", &odd);
    show("fields", &field);
}

/// An event's ID at Google, its start, its end, and whether it is of days.
type Mark = (String, i64, i64, bool);

fn ours(h: &Happening) -> Mark {
    (h.event.uid.to_string(), h.start.timestamp().as_second(), h.end.timestamp().as_second(), h.all_day)
}

/// How many days Google gives a series in all, and how long it goes on.
fn whole(api: &Api, id: &CalId, series: &str) -> Result<String, Fault> {
    let base = format!("calendars/{}/events/{}/instances?maxResults=2500&showDeleted=true", escape(&id.id), escape(series));
    let (mut path, mut days) = (base.clone(), Vec::new());
    loop {
        let v = api.get(&path)?;
        for e in v.get("items").and_then(Value::as_array).into_iter().flatten() {
            let at = ["/originalStartTime/date", "/originalStartTime/dateTime"].iter().find_map(|p| e.pointer(p)?.as_str());
            days.extend(at.and_then(|s| s.get(..10)?.parse::<jiff::civil::Date>().ok()));
        }
        match text(&v, "nextPageToken") {
            "" => break,
            t => path = format!("{base}&pageToken={}", escape(t)),
        }
    }
    days.sort_unstable();
    let long = days.first().zip(days.last()).and_then(|(a, b)| a.until(*b).ok()).map_or(0, |s| s.get_days());
    Ok(format!("{} days given, the last one {long} days after the first", days.len()))
}

/// The same days as Google works them out itself, compared one by one.
fn compare(api: &Api, book: &Book, id: &CalId, from: &Zoned, to: &Zoned, out: &mut (Tally, Tally)) -> Result<(usize, usize), Fault> {
    let Some(events) = book.events(id) else { return Ok((0, 0)) };
    let at = |z: &Zoned| escape(&z.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
    let mut path = format!("calendars/{}/events?singleEvents=true&maxResults=2500&timeMin={}&timeMax={}", escape(&id.id), at(from), at(to));
    let (base, mut google) = (path.clone(), HashMap::<Mark, usize>::new());
    loop {
        let v = api.get(&path)?;
        for e in v.get("items").and_then(Value::as_array).into_iter().flatten().filter(|e| text(e, "status") != "cancelled") {
            let read = |k: &str| {
                let w = e.get(k)?;
                match w.get("date").and_then(Value::as_str) {
                    Some(d) => Some((midnight(d.parse().ok()?, from.time_zone()).timestamp().as_second(), true)),
                    None => Some((w.get("dateTime")?.as_str()?.parse::<jiff::Timestamp>().ok()?.as_second(), false)),
                }
            };
            // (A calendar on another clock has its whole days a little
            // earlier or later: the one before the first isn't asked for.)
            if let (Some((a, day)), Some((b, _))) = (read("start"), read("end"))
                && b.max(a + 1) > from.timestamp().as_second()
                && a < to.timestamp().as_second()
            {
                *google.entry((text(e, "iCalUID").to_owned(), a, b, day)).or_default() += 1;
            }
        }
        match text(&v, "nextPageToken") {
            "" => break,
            t => path = format!("{base}&pageToken={}", escape(t)),
        }
    }
    let mut here = Vec::new();
    of_calendar(events, [0; 3], from, to, &|_| true, &mut here);
    let (total, n) = (google.values().sum(), here.len());
    let rules = |uid: &str| {
        let of = events.all.values().find(|e| &*e.uid == uid && !e.repeat.is_empty());
        of.map_or("no series".to_owned(), |e| e.repeat.iter().map(|l| rule(l)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" + "))
    };
    let mut more = BTreeSet::new();
    for h in &here {
        let m = ours(h);
        match google.get_mut(&m) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                add(&mut out.1, rules(&m.0));
                more.insert(m.0);
            }
        }
    }
    for uid in more.iter().take(4) {
        if let Some(e) = events.all.values().find(|e| &*e.uid == uid && !e.repeat.is_empty()) {
            println!("  a series Google ends sooner: {}, {}", rules(uid), whole(api, id, &e.id)?);
        }
    }
    for (m, n) in google.into_iter().filter(|x| x.1 > 0) {
        // (What is odd about it, without saying what or when it is.)
        let of = events.all.values().filter(|e| *e.uid == *m.0).collect::<Vec<_>>();
        let day = |e: &&&std::sync::Arc<datebook_core::Event>| e.start.moment(from.time_zone()).timestamp().as_second() == m.1;
        let first = of.iter().find(|e| !e.repeat.is_empty());
        let odd = [
            ("isn't here at all", of.is_empty()),
            ("a changed day", of.iter().find(day).is_some_and(|e| e.series.is_some())),
            ("before its series begins", first.is_some_and(|e| e.start.moment(from.time_zone()).timestamp().as_second() > m.1)),
            ("a series of 29 February", first.is_some_and(|e| e.start.local().date().month() == 2 && e.start.local().date().day() == 29)),
            ("the series was cancelled", first.is_some_and(|e| e.status == datebook_core::model::Status::Cancelled)),
        ];
        for _ in 0..n {
            add(&mut out.0, format!("{} ({})", rules(&m.0), odd.iter().filter(|o| o.1).map(|o| o.0).collect::<Vec<_>>().join(", ")));
        }
    }
    Ok((total, n))
}

fn main() -> std::process::ExitCode {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: first_look FOLDER");
        return 2.into();
    };
    if let Err(e) = account::check() {
        eprintln!("first_look: {e}");
        return 2.into();
    }
    let store = Store::open(folder.as_ref()).expect("the folder can be used");
    let google = std::env::args().nth(2).as_deref() != Some("--elsewhere");
    let accounts: Vec<_> = account::all().into_iter().filter(|a| (keeper(&a.address) == Keeper::Google) == google).collect();
    println!("{} accounts in Integrations", accounts.len());
    let mut bad = false;
    for (n, a) in accounts.iter().enumerate() {
        println!("\nAccount {}: Calendar allowed {}, ticked for Olo's Calendar {}", n + 1, a.allowed, a.ticked);
        if !a.allowed {
            continue;
        }
        let server = account::connect(&a.address);
        let t = Instant::now();
        match sync::round(&store, &*server, seconds(), true, &|| false) {
            Ok(r) => println!("  first round: {} calendars, {} events sent, {} read whole, {} ms", r.calendars, r.events, r.whole, t.elapsed().as_millis()),
            Err(e) => {
                println!("  first round: {}", if let Failure::Net(f) = &e { plain(f) } else { e.to_string() });
                if let Failure::Net(Fault::ApiOff(p)) = &e {
                    println!("  its project at Google: {p}");
                }
                bad = true;
                continue;
            }
        }
        let t = Instant::now();
        match sync::round(&store, &*server, seconds(), false, &|| false) {
            Ok(r) => println!("  second round: {} events sent, {} read whole, {} ms", r.events, r.whole, t.elapsed().as_millis()),
            Err(e) => println!("  second round: {}", if let Failure::Net(f) = &e { plain(f) } else { e.to_string() }),
        }
        if !google {
            continue;
        }
        let api = Api::new(&a.address);
        // Calendars whose changes Google won't tell, however soon it is
        // asked: they are read as a whole each time.
        let mut never = Tally::new();
        for c in store.calendars(&a.address).unwrap_or_default() {
            let Some(token) = &c.token else { continue };
            if let Err(Fault::Expired) = api.get(&format!("calendars/{}/events?maxResults=2500&syncToken={}", escape(&c.id.id), escape(token))) {
                add(&mut never, c.id.id.split_once('@').map_or("another kind", |(name, at)| if name.contains('#') { name.rsplit('#').next().unwrap_or("") } else if at.ends_with("calendar.google.com") { at } else { "a person's" }));
            }
        }
        show("no changes told for", &never);
    }
    let news = store.news(0).expect("the copy can be read");
    for (n, a) in accounts.iter().enumerate() {
        println!("\nWhat account {} has", n + 1);
        let (mut access, mut own, mut field) = (Tally::new(), Tally::new(), Tally::new());
        for c in news.calendars.iter().filter(|c| c.id.account == a.address.as_str().into()) {
            add(&mut access, format!("{}{}", text(&c.json, "accessRole"), if yes(&c.json, "selected") { ", ticked" } else { "" }));
            fields(&c.json, &mut field);
            for (what, so) in [("primary", yes(&c.json, "primary")), ("hidden", yes(&c.json, "hidden")), ("can't be read", c.closed.is_some()), ("has standard reminders", c.json.get("defaultReminders").and_then(Value::as_array).is_some_and(|x| !x.is_empty()))] {
                if so {
                    add(&mut own, what);
                }
            }
        }
        show("calendars", &access);
        show("of those", &own);
        show("fields of a calendar", &field);
        let mut rows: Vec<EventRow> = Vec::new();
        store.every_event(&mut |some| rows.extend(some.into_iter().filter(|e| *e.calendar.account == *a.address))).expect("the copy can be read");
        println!("  {} events, a series being one", rows.len());
        kinds(&rows);
    }

    let t = Instant::now();
    let book = Book::open(&store).expect("the copy can be read");
    println!("\nThe copy was read in {} ms", t.elapsed().as_millis());
    let size = std::mem::size_of::<datebook_core::Event>();
    println!("  an event takes {size} bytes and what is written in it");
    let z = now();
    let day = |by: i64| midnight(z.date().checked_add(by.days()).unwrap_or(z.date()), z.time_zone());
    let all = Pick { calendar: &|_| true, declined: true };
    for (what, from, to) in [("a week", -3, 4), ("six weeks", -21, 21), ("a year", -180, 185)] {
        let t = Instant::now();
        let n = between(&book, &day(from), &day(to), &all).len();
        println!("  {what}: {n} events, worked out in {} µs", t.elapsed().as_micros());
    }
    let t = Instant::now();
    let found = find::find(&book, "e", &z, 200).to_come.len();
    println!("  a search with many answers ({found} to come): {} ms", t.elapsed().as_millis());
    let t = Instant::now();
    let runs: usize = news.events.iter().filter_map(|e| e.event.as_ref()).map(|e| notes::read(&e.notes).len()).sum();
    println!("  all notes read ({runs} parts): {} ms", t.elapsed().as_millis());

    if !google {
        return if bad { 1.into() } else { 0.into() };
    }
    println!("\nHalf a year of every calendar, against Google's own days");
    let mut out = (Tally::new(), Tally::new());
    let (mut total, mut here, mut unread) = (0, 0, 0);
    for a in accounts.iter().filter(|a| a.allowed) {
        let api = Api::new(&a.address);
        for c in book.of(&a.address) {
            match compare(&api, &book, &c.id, &day(-60), &day(120), &mut out) {
                Ok((g, o)) => (total, here) = (total + g, here + o),
                Err(_) => unread += 1,
            }
        }
    }
    println!("  Google has {total}, Datebook {here}, calendars that couldn't be compared {unread}");
    show("only Google has", &out.0);
    show("only Datebook has", &out.1);
    if bad { 1.into() } else { 0.into() }
}
