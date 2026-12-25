//! The sync against the stand-in Google, going right and going wrong.

use datebook_core::{
    CalId, Store, clock,
    net::Fault,
    standin::{
        self,
        accounts::{PRIVATE, SHARED, STUDIO},
    },
    sync::{self, Failure, Report, State, Why},
};
use serde_json::json;

mod desk;
use desk::{Desk, desk};

impl Desk {
    fn titles(&self, calendar: &CalId) -> Vec<String> {
        let mut t: Vec<String> = self.book().events(calendar).map(|e| e.all.values().map(|e| e.title.clone()).collect()).unwrap_or_default();
        t.sort();
        t
    }

    fn state(&self, address: &str) -> State {
        self.book().account(address).unwrap().state.clone()
    }
}

fn studio() -> CalId {
    CalId::new(STUDIO, SHARED)
}

#[test]
fn everything_comes_and_then_only_what_changed() {
    let d = desk("ordinary");
    d.google.page(3);
    let first = d.round(STUDIO).unwrap();
    assert_eq!((first.calendars, first.whole), (3, 3));
    let book = d.book();
    assert!(book.read(STUDIO) && !book.read(PRIVATE), "only the account that was read is");
    assert_eq!(book.of(STUDIO).len(), 3);
    assert_eq!(d.titles(&studio()).len(), 8);

    d.google.forget_asked();
    assert_eq!(d.round(STUDIO).unwrap(), Report { calendars: 3, ..Report::default() });
    let asked = d.google.asked();
    assert!(asked.iter().all(|a| a.path.contains("syncToken=")), "{asked:?}");

    d.google.tell(&json!({ "put": { "account": STUDIO, "calendar": SHARED, "event": { "id": "drinks4", "summary": "Drinks at Mona’s" } } }));
    d.google.tell(&json!({ "cancel": { "account": STUDIO, "calendar": SHARED, "id": "neearlunch06" } }));
    assert_eq!(d.round(STUDIO).unwrap().events, 2);
    let titles = d.titles(&studio());
    assert!(titles.contains(&"Drinks at Mona’s".to_owned()) && !titles.contains(&"New year lunch".to_owned()), "{titles:?}");
}

/// The window, the service and `--sync` can all be the first.
#[test]
fn a_new_copy_opens_for_all_who_come_at_once() {
    for _ in 0..20 {
        let folder = tempfile::tempdir_in("/var/tmp").unwrap();
        let start = std::sync::Barrier::new(12);
        let failed: Vec<String> = std::thread::scope(|s| {
            let all: Vec<_> = (0..12)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        Store::open(&folder.path().join("datebook")).err().map(|e| e.to_string())
                    })
                })
                .collect();
            all.into_iter().filter_map(|t| t.join().unwrap()).collect()
        });
        assert!(failed.is_empty(), "{failed:?}");
    }
}

#[test]
fn an_expired_token_loses_nothing() {
    let d = desk("ordinary");
    d.round(STUDIO).unwrap();
    let before = d.titles(&studio());
    d.google.page(3);
    d.google.tell(&json!({ "forget": { "account": STUDIO, "calendar": SHARED } }));
    d.google.tell(&json!({ "vanish": { "account": STUDIO, "calendar": SHARED, "id": "drinks4" } }));
    d.google.tell(&json!({ "cancel": { "account": STUDIO, "calendar": SHARED, "id": "neearlunch06" } }));

    // The new read breaks off after its first page. All is still there.
    let api = d.api(STUDIO);
    d.google.forget_asked();
    let stop = || d.google.asked().iter().any(|a| a.path.contains("studio%40group") && !a.path.contains("syncToken="));
    assert_eq!(sync::round(&d.store, &api, clock::seconds(), false, &stop), Err(Failure::Net(Fault::Stopped)));
    assert_eq!(d.titles(&studio()), before, "half a new read took something away");

    // The whole read left two out. Google says that one was cancelled. The
    // other it doesn't know, and that one is kept apart.
    assert_eq!(d.round(STUDIO).unwrap().whole, 1);
    let after = d.titles(&studio());
    assert!(!after.contains(&"New year lunch".to_owned()) && !after.contains(&"Drinks".to_owned()));
    assert_eq!(after.len(), before.len() - 2);
    let book = d.book();
    let missing: Vec<&str> = book.events(&studio()).unwrap().missing.values().map(|e| e.title.as_str()).collect();
    assert_eq!(missing, ["Drinks"]);

    // It turns up again, and is back in the week.
    let e = d.store.said(&studio(), "drinks4").unwrap().unwrap();
    d.google.tell(&json!({ "put": { "account": STUDIO, "calendar": SHARED, "event": e } }));
    d.round(STUDIO).unwrap();
    assert!(d.titles(&studio()).contains(&"Drinks".to_owned()));
    assert!(d.book().events(&studio()).unwrap().missing.is_empty());
}

#[test]
fn a_calendar_that_a_new_list_leaves_out_is_asked_about() {
    let d = desk("ordinary");
    d.round(STUDIO).unwrap();
    d.google.tell(&json!({ "calendar": { "account": STUDIO, "item": { "id": SHARED, "deleted": true } } }));
    d.google.tell(&json!({ "forget": { "account": STUDIO } }));
    d.round(STUDIO).unwrap();
    assert!(d.book().calendar(&studio()).is_none());
    // It comes back with all its events, read or not.
    d.google.tell(&json!({ "calendar": { "account": STUDIO, "item": { "id": SHARED, "deleted": false } } }));
    d.round(STUDIO).unwrap();
    assert!(d.book().calendar(&studio()).is_some());
    assert_eq!(d.titles(&studio()).len(), 8);
}

#[test]
fn one_account_never_stops_another() {
    let d = desk("off");
    assert_eq!(d.round(STUDIO), Err(Failure::Net(Fault::ApiOff("1".into()))));
    d.round(PRIVATE).unwrap();
    assert_eq!(d.state(STUDIO).why, Some(Why::ApiOff));
    assert_eq!(d.state(PRIVATE).why, None);
    assert!(d.book().read(PRIVATE));
    // Turned on in the browser: the next round reads it.
    d.google.tell(&json!({ "api": { "account": STUDIO, "on": true } }));
    d.round(STUDIO).unwrap();
    assert_eq!(d.state(STUDIO).why, None);
    assert!(d.book().read(STUDIO));
}

#[test]
fn a_calendar_that_is_refused_doesnt_stop_the_others() {
    let d = desk("ordinary");
    d.google.always(STUDIO, "rooms", standin::Fault::Status(403, "forbidden".into()));
    d.round(STUDIO).unwrap();
    let book = d.book();
    let closed: Vec<&str> = book.of(STUDIO).iter().filter(|c| c.closed).map(|c| c.name.as_str()).collect();
    assert_eq!(closed, ["Meeting rooms"]);
    assert!(book.read(STUDIO) && d.titles(&studio()).len() == 8);
    // It isn't asked for every minute, only when the person says Sync Now.
    d.google.clear_faults();
    d.google.forget_asked();
    d.round(STUDIO).unwrap();
    assert!(d.google.asked().iter().all(|a| !a.path.contains("rooms")));
    sync::round(&d.store, &d.api(STUDIO), clock::seconds(), true, &|| false).unwrap();
    assert!(d.book().of(STUDIO).iter().all(|c| !c.closed));
}

#[test]
fn asked_too_often_waits_longer_each_time() {
    let d = desk("one");
    let now = clock::seconds();
    let wait = |at: i64| match d.at(PRIVATE, at) {
        Err(Failure::Net(Fault::Wait(_))) => d.state(PRIVATE).until.unwrap() - at,
        other => panic!("{other:?}"),
    };
    d.google.always(PRIVATE, "", standin::Fault::Status(403, "rateLimitExceeded".into()));
    assert_eq!(wait(now), 30);
    assert_eq!(wait(now + 30), 60);
    assert_eq!(wait(now + 90), 120);
    // Before that time nothing is asked at all.
    let asked = d.google.asked().len();
    assert_eq!(d.at(PRIVATE, now + 91), Err(Failure::Net(Fault::Wait(Some(119)))));
    assert_eq!(d.google.asked().len(), asked);
    d.google.clear_faults();
    d.at(PRIVATE, now + 210).unwrap();
    d.google.always(PRIVATE, "", standin::Fault::Status(429, String::new()));
    assert_eq!(wait(now + 211), 30, "a round that went well starts the count again");
}

#[test]
fn an_answer_that_breaks_off_changes_nothing() {
    let d = desk("one");
    for fault in [standin::Fault::Cut, standin::Fault::Drop, standin::Fault::Status(503, String::new())] {
        d.google.fault(fault);
        assert!(matches!(d.round(PRIVATE), Err(Failure::Net(Fault::Unreachable(_) | Fault::Server(503)))));
        assert_eq!(d.state(PRIVATE).why, Some(Why::Unreachable));
    }
    d.round(PRIVATE).unwrap();
    assert!(d.state(PRIVATE).synced.is_some());
}

/// Access tokens last an hour. And none of them is anywhere but in the
/// header of a request.
#[test]
fn tokens_are_renewed_and_never_written_down() {
    let d = desk("one");
    let api = d.api(PRIVATE);
    let go = || sync::round(&d.store, &api, clock::seconds(), false, &|| false);
    go().unwrap();
    d.google.end_tokens();
    go().unwrap();
    let asked = d.google.asked();
    assert!(asked.iter().all(|a| a.clean && a.method == "GET"), "{asked:?}");
    drop(api);
    for f in std::fs::read_dir(d.folder.path().join("datebook")).unwrap() {
        let bytes = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!bytes.windows(15).any(|w| w == b"standin-access-"), "a token is in the copy");
    }
}

#[test]
fn a_second_program_leaves_the_first_alone() {
    let d = desk("one");
    let held = d.store.sync_lock(PRIVATE).unwrap();
    assert!(held.is_some());
    assert_eq!(d.round(PRIVATE), Err(Failure::Busy));
    drop(held);
    d.round(PRIVATE).unwrap();
}

/// Google never says what changed in its calendars of holidays.
#[test]
fn a_calendar_of_googles_own_is_read_a_few_times_a_day() {
    let d = desk("ordinary");
    let began = clock::seconds();
    let whole = |later: i64| [PRIVATE, STUDIO].iter().map(|a| d.at(a, began + later).unwrap().whole).sum::<usize>();
    assert!(whole(0) > 1);
    assert_eq!([whole(60), whole(120), whole(5 * 3600), whole(7 * 3600), whole(7 * 3600 + 60)], [2, 0, 0, 2, 0], "both accounts have one");
}
