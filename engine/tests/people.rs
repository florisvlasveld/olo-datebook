//! When other people are busy, asked of the stand-in Google.

use datebook_core::{
    clock,
    days::midnight,
    net::{Api, Fault},
    people::{self, Own, Person, Sees, Span, suits, taken},
    server::Server,
    standin::{
        self,
        accounts::{PRIVATE, STUDIO},
    },
};
use jiff::{ToSpan as _, civil::Date};
use serde_json::json;

mod desk;
use desk::{Desk, desk};

const H: i64 = 3600;

/// A day of this week, Monday being 0.
fn day(n: i64) -> Date {
    let today = clock::now().date();
    today.checked_add((n - i64::from(today.weekday().to_monday_zero_offset())).days()).unwrap()
}

fn at(n: i64, hour: f64) -> i64 {
    midnight(day(n), clock::now().time_zone()).timestamp().as_second() + (hour * H as f64) as i64
}

fn week() -> Span {
    (at(0, 0.0), at(12, 0.0))
}

fn names(of: &[&str]) -> Vec<String> {
    of.iter().map(|s| s.to_string()).collect()
}

/// Someone's day, in hours from midnight.
fn shown(p: &Person, n: i64) -> Vec<(f64, f64, &str)> {
    let hour = |t: i64| (t - at(n, 0.0)) as f64 / H as f64;
    p.busy.iter().filter(|b| b.from >= at(n, 0.0) && b.from < at(n + 1, 0.0)).map(|b| (hour(b.from), hour(b.to), b.title.as_str())).collect()
}

/// Asks as the accounts do.
fn ask(apis: &[Api], who: &[String], within: Span, own: Option<&Own>) -> Result<Vec<Person>, (String, Fault)> {
    people::ask(&apis.iter().map(|a| a as &dyn Server).collect::<Vec<_>>(), who, within, own)
}

fn both(d: &Desk) -> [Api; 2] {
    [d.api(STUDIO), d.api(PRIVATE)]
}

#[test]
fn each_account_is_asked_for_those_the_others_cant_see() {
    let d = desk("ordinary");
    let who = names(&["mona@harbour.example", "eva@example.com", "joost@harbour.example", "stranger@example.org"]);
    let got = ask(&both(&d), &who, week(), None).unwrap();
    assert_eq!(got.iter().map(|p| p.sees).collect::<Vec<_>>(), [Sees::Details, Sees::Details, Sees::Busy, Sees::Nothing]);
    // A private event of someone who shares the rest has no title, and one
    // that takes no time isn't there.
    assert_eq!(shown(&got[0], 3), [(9.5, 9.75, "Stand-up"), (11.0, 12.0, "Printer, on site"), (12.5, 13.5, ""), (15.0, 16.0, "Plan the spring fair"), (16.0, 17.0, "Printer demo")]);
    assert_eq!(shown(&got[1], 3), [(9.0, 13.0, "Teaching")]);
    assert_eq!(shown(&got[2], 3), [(10.0, 10.75, ""), (13.0, 14.0, ""), (15.0, 16.0, "")]);
    assert!(got[3].busy.is_empty() && got[0].hours.is_some() && got[2].hours.is_none());

    // Each address went to the first account, and only those it couldn't
    // see to the next. Nothing was changed.
    let asked = d.google.asked();
    let free: Vec<_> = asked.iter().filter(|a| a.path.ends_with("freeBusy")).map(|a| (a.account.as_str(), a.body["items"].as_array().unwrap().len())).collect();
    assert_eq!(free, [(STUDIO, 4), (PRIVATE, 2)]);
    assert!(asked.iter().all(|a| a.clean && (a.method == "GET" || a.path.ends_with("freeBusy"))), "{asked:?}");
}

/// An event that is moved doesn't stand in its own way, but someone who is
/// added to it may have something else then.
#[test]
fn an_event_takes_no_time_from_itself() {
    let d = desk("ordinary");
    d.google.tell(&json!({ "other": { "account": STUDIO, "address": "karim@harbour.example", "event": { "id": "karimthen", "start": { "dateTime": jiff::Timestamp::from_second(at(3, 15.0)).unwrap().to_string() }, "end": { "dateTime": jiff::Timestamp::from_second(at(3, 16.0)).unwrap().to_string() } } } }));
    let who = names(&["mona@harbour.example", "joost@harbour.example", "karim@harbour.example"]);
    let fair = d.google.events(STUDIO, standin::accounts::SHARED).into_iter().find(|e| e["summary"] == "Plan the spring fair").unwrap();
    let own = Own { uid: fair["iCalUID"].as_str().unwrap().into(), from: at(3, 15.0), to: at(3, 16.0), with: names(&["Mona@harbour.example", "joost@harbour.example"]) };
    let got = ask(&[d.api(STUDIO)], &who, week(), Some(&own)).unwrap();
    let then = |p: &Person| shown(p, 3).iter().any(|b| b.0 == 15.0);
    assert_eq!(got.iter().map(then).collect::<Vec<_>>(), [false, false, true]);
}

#[test]
fn an_account_that_cant_be_asked_leaves_the_others() {
    let d = desk("ordinary");
    let who = names(&["mona@harbour.example", "eva@example.com"]);
    d.google.always(STUDIO, "freeBusy", standin::Fault::Status(503, String::new()));
    let got = ask(&both(&d), &who, week(), None).unwrap();
    assert_eq!(got.iter().map(|p| p.sees).collect::<Vec<_>>(), [Sees::Nothing, Sees::Details]);
    d.google.always(PRIVATE, "freeBusy", standin::Fault::Drop);
    assert_eq!(ask(&both(&d), &who, week(), None), Err(("Google".to_owned(), Fault::Server(503))));
    // Without the calendars themselves the times are still there.
    d.google.clear_faults();
    d.google.always(STUDIO, "calendars/", standin::Fault::Status(403, "forbidden".into()));
    let got = ask(&both(&d), &who, week(), None).unwrap();
    assert_eq!((got[0].sees, shown(&got[0], 3).len()), (Sees::Busy, 4));
}

/// More than fifty people are asked about in parts.
#[test]
fn a_crowd_is_asked_in_parts() {
    let d = desk("ordinary");
    let who: Vec<String> = (0..70).map(|n| format!("crowd{n}@harbour.example")).collect();
    for a in &who {
        d.google.tell(&json!({ "other": { "account": STUDIO, "address": a } }));
    }
    let got = ask(&[d.api(STUDIO)], &who, week(), None).unwrap();
    assert!(got.iter().all(|p| p.sees == Sees::Busy));
}

/// The whole way: the person's hours from Google, their own events, and
/// three colleagues.
#[test]
fn the_times_that_suit_a_meeting() {
    let d = desk("ordinary");
    d.round(STUDIO).unwrap();
    let book = d.book();
    let zone = clock::now().time_zone().clone();
    let mine = book.hours();
    assert_eq!(mine.of_day(day(3), &zone), [(540, 1080)]);
    let who = names(&["mona@harbour.example", "joost@harbour.example", "karim@harbour.example"]);
    let got = ask(&[d.api(STUDIO)], &who, week(), None).unwrap();
    let within = (at(3, 9.0), at(5, 0.0));
    let all: Vec<Vec<Span>> = got.iter().map(|p| taken(&p.busy, &p.hours.as_ref().unwrap_or(&mine).spans(day(3), day(4), &zone), within)).collect();
    let (everyone, most) = suits(&all, H, within);
    let hour = |s: &people::Slot| ((s.from - at(3, 0.0)) as f64 / H as f64, (s.to - at(3, 0.0)) as f64 / H as f64);
    // (Mona goes home at five. Friday at half past twelve suits the three of
    // them; Sam has lunch then.)
    assert_eq!(everyone.iter().map(hour).collect::<Vec<_>>(), [(14.0, 15.0), (36.5, 37.5), (39.0, 40.5)]);
    let mona: Vec<_> = most.iter().filter(|s| s.but == Some(0)).map(hour).collect();
    assert_eq!(mona[..2], [(11.0, 12.0), (12.0, 13.0)]);
}

/// The hours someone works come with the settings, and an account without
/// them is no reason to stop.
#[test]
fn hours_come_with_the_settings() {
    let d = desk("ordinary");
    d.google.always(PRIVATE, &format!("calendars/{}", PRIVATE.replace('@', "%40")), standin::Fault::Status(403, "forbidden".into()));
    d.round(PRIVATE).unwrap();
    assert_eq!(d.book().hours(), people::Hours::default());
}
