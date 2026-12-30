//! `datebook --service`: rings reminders and keeps the copy in step while
//! no window is open. The session starts it at login, and a window starts
//! it when it isn't there.
//!
//! It sleeps until the next reminder or the next round, on the wall's
//! clock, and is woken when the copy or a setting changes and by a
//! notification's button.

use std::{
    collections::HashMap,
    fs::{File, OpenOptions, TryLockError},
    os::unix::process::CommandExt as _,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use datebook_core::{
    Book,
    account::{self, Keeper},
    book::Invites,
    change::{self, Spot, Which},
    clock::{now, seconds},
    days::{Happening, Pick, between},
    model::{Access, Event, Reply, Status},
    net::{Mode, READ_ONLY},
    remind::{self, Ring},
    rooms::{self, Refused},
    video,
};
use jiff::{Timestamp, Zoned};
use olo_kit::{
    clock::Alarm,
    notify::{Note, NoteEvent, NoteId, NoteKind, Notifier},
};
use olo_sync::Mutex;

use crate::{
    APP_ID, acts,
    hub::{Told, hub},
    keys::{self, Keys},
    say,
    update,
    win::{Settings, settings_path},
    words::{self, w},
};

/// The background sync runs this often.
const EVERY: i64 = 3 * 60;
/// A reminder the notifications didn't take rings again after this long.
const AGAIN: i64 = 30;
/// More than this many missed reminders are one notification.
const FEW: usize = 2;
/// A reminder this much too late was missed.
const LATE: i64 = 120;
/// From when on this copy reminds.
const SINCE: &str = "reminds-since";
/// The rooms of an account that had said no at first have been written down.
const ROOMS: &str = "rooms-since";
/// Google may find another room by itself in this time. (A test doesn't
/// have it.)
const PATIENCE: i64 = 3 * 60;
/// The invitations that were there at first have been written down.
const INVITED: &str = "invitations-since";

/// Beside the copy: there is one service for one copy.
fn lock_file() -> PathBuf {
    account::data().join("service.lock")
}

/// Holds the lock that says a service runs. None while another has it.
fn hold() -> Option<File> {
    _ = std::fs::create_dir_all(account::data());
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(lock_file()).ok()?;
    f.try_lock().ok().map(|()| f)
}

pub fn running() -> bool {
    let Ok(f) = File::open(lock_file()) else { return false };
    matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock))
}

pub fn program() -> Option<PathBuf> {
    // (An update replaced the file: the new one has its old name.)
    let exe = std::env::current_exe().ok()?;
    Some(PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)")))
}

fn login_item() -> Option<PathBuf> {
    Some(olo_xdg::user_config_home()?.join("autostart").join(format!("{APP_ID}.Service.desktop")))
}

/// Makes sure the service runs now and after each login, when the person
/// wants it. Not for a window's own thread.
pub fn keep_running() {
    if !Settings::load().background || account::all().is_empty() {
        return;
    }
    let (Some(exe), Some(item)) = (program(), login_item()) else { return };
    let text = format!("[Desktop Entry]\nType=Application\nName=Datebook reminders\nExec=\"{}\" --service\nNoDisplay=true\nOnlyShowIn=Olo;\nX-GNOME-Autostart-enabled=true\n", exe.display());
    if std::fs::read_to_string(&item).ok().as_deref() != Some(&text) {
        if let Some(dir) = item.parent() {
            _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = olo_xdg::replace_file(&item, text.as_bytes()) {
            tracing::warn!("the login item: {e}");
        }
    }
    if running() {
        return;
    }
    let started = Command::new(exe).arg("--service").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    match started {
        Ok(child) => _ = olo_xdg::reap_child(child),
        Err(e) => {
            tracing::warn!("starting the service: {e}");
            return;
        }
    }
    let until = Instant::now() + Duration::from_secs(3);
    while !running() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// What a notification is about.
#[derive(Clone)]
enum Shown {
    /// Several that were missed: opens on today.
    Several,
    Ring(Ring),
    Invite(Box<Happening>),
    /// A room said no.
    Room(Box<Refused>),
}

type Showing = Mutex<HashMap<NoteId, Shown>>;

pub fn run() -> ExitCode {
    let Some(held) = hold() else { return ExitCode::SUCCESS };
    let alarm = match Alarm::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("datebook: no timer to remind with: {e}");
            return ExitCode::FAILURE;
        }
    };
    let showing: Arc<Showing> = Arc::default();
    let asked: Arc<Mutex<Vec<(NoteId, String, Shown)>>> = Arc::default();
    let notes = {
        let (showing, asked, waker) = (showing.clone(), asked.clone(), alarm.waker());
        Notifier::with_events("Datebook", APP_ID, move |e| match e {
            NoteEvent::Action { id, key, token } => {
                let Some(shown) = showing.lock().unwrap().get(&id).cloned() else { return };
                match (&shown, key.as_str()) {
                    (Shown::Several, _) => show("today", token),
                    (Shown::Ring(Ring { of, .. }), "show" | "default") => show(&of.key(), token),
                    (Shown::Invite(of), "show" | "default") => show(&of.key(), token),
                    (Shown::Room(r), "show" | "default") => show(&r.of.key(), token),
                    (Shown::Room(r), _) => start(&["--show", &r.of.key(), "--another-room", &r.room.address], token),
                    _ => {
                        asked.lock().unwrap().push((id, key, shown));
                        waker.wake();
                    }
                }
            }
            NoteEvent::Closed { id } => _ = showing.lock().unwrap().remove(&id),
            _ => {}
        })
    };
    let waker = alarm.waker();
    let _ear = hub().listen(move |t| {
        if !matches!(t, Told::Sync) {
            waker.wake();
        }
    });
    let waker = alarm.waker();
    let folder = program().and_then(|p| p.parent().map(PathBuf::from));
    let _watch = olo_kit::watch::watch(folder.into_iter().chain([settings_path()]), move |_| waker.wake());
    hub().stay_behind();
    hub().start(None);
    let mut held_keys: Option<Keys> = None;
    // Answers that couldn't be written down.
    let failed: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let mut tried = seconds();
    // When each room was first seen to say no.
    let mut no: HashMap<String, i64> = HashMap::new();
    loop {
        if replaced() {
            let Some(exe) = program().filter(|p| p.is_file()) else { return ExitCode::SUCCESS };
            drop(held);
            let e = Command::new(exe).arg("--service").exec();
            eprintln!("datebook: starting the new version: {e}");
            return ExitCode::FAILURE;
        }
        let settings = Settings::load();
        let loaded = hub().loaded();
        let book = hub().book();
        if !settings.background || loaded && (book.accounts.is_empty() || hub().trouble().is_some()) {
            if let Some(item) = login_item().filter(|_| !settings.background || book.accounts.is_empty()) {
                _ = std::fs::remove_file(item);
            }
            return ExitCode::SUCCESS;
        }
        olo_kit::words::choose();
        for (id, key, shown) in std::mem::take(&mut *asked.lock().unwrap()) {
            match shown {
                Shown::Ring(ring) => answer(&notes, &showing, id, &key, &ring),
                Shown::Invite(h) => {
                    showing.lock().unwrap().remove(&id);
                    notes.close(id);
                    let (failed, waker) = (failed.clone(), alarm.waker());
                    reply(&h, if key == "yes" { Reply::Yes } else { Reply::No }, move |title, why| {
                        failed.lock().unwrap().push((title, why));
                        waker.wake();
                    });
                }
                Shown::Several | Shown::Room(_) => {}
            }
        }
        for (title, why) in std::mem::take(&mut *failed.lock().unwrap()) {
            notes.show(None, Note::new(title).body(why).icon(APP_ID));
        }
        if loaded {
            // (Not again after a no.)
            let refused = book.meta.get(keys::STATE).is_some_and(|s| *s == format!("{} {}", settings.new_key, keys::NO));
            let said = |k: &str, s: &'static str| {
                let line = format!("{k} {s}");
                hub().write(move |s| s.set_meta(keys::STATE, &line));
            };
            keys::hold(&mut held_keys, if refused { "" } else { &settings.new_key }, said, || start(&["--new"], None));
        }
        let at = seconds();
        let mut next: Option<i64> = None;
        let mut by = |t: i64| next = Some(next.map_or(t, |n| n.min(t)));
        // What was moved, deleted or is over needs no reminder any more.
        let shown: Vec<(NoteId, Ring)> = showing.lock().unwrap().iter().filter_map(|(id, s)| if let Shown::Ring(r) = s { Some((*id, r.clone())) } else { None }).collect();
        // An invitation that was answered needs none either.
        let asks: Vec<(NoteId, Box<Happening>)> = showing.lock().unwrap().iter().filter_map(|(id, s)| if let Shown::Invite(h) = s { Some((*id, h.clone())) } else { None }).collect();
        for (id, h) in asks.into_iter().filter(|_| loaded) {
            let open = h.copies().any(|e| book.event(&e.calendar, &e.id).is_some_and(|e| e.status != Status::Cancelled && e.reply == Some(Reply::Waiting)));
            if !open || h.end.timestamp().as_second() <= at && h.event.repeat.is_empty() {
                showing.lock().unwrap().remove(&id);
                notes.close(id);
            }
        }
        for (id, r) in shown {
            let end = r.of.end.timestamp().as_second();
            if end <= at || loaded && !still(&book, &r.of) {
                showing.lock().unwrap().remove(&id);
                notes.close(id);
            } else {
                by(end);
            }
        }
        if loaded {
            invitations(&notes, &showing, &book, settings.invitations);
            said_no(&notes, &showing, &book, &mut no).into_iter().for_each(&mut by);
        }
        if loaded && settings.reminders {
            ring(&notes, &showing, &book).into_iter().for_each(&mut by);
        }
        if olo_net::online() {
            if at - tried >= EVERY {
                tried = at;
                hub().sync_quietly();
                // (A window that opens then has the answer. Nothing is said
                // from here.)
                if let (true, Some(u)) = (settings.updates, update::updates()) {
                    std::thread::spawn(|| _ = u.wake(true));
                }
            }
            by(tried + EVERY);
        }
        // (The clock may be a test's: the alarm goes by the real one.)
        let real = Timestamp::now().as_second() - seconds();
        alarm.wait(next.map(|n| n.max(at + 1) + real));
    }
}

/// An update put another file in this one's place, or it was removed.
fn replaced() -> bool {
    std::fs::read_link("/proc/self/exe").is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

/// Whether an event is still where it was.
fn still(book: &Book, h: &Happening) -> bool {
    let after = h.start.saturating_add(jiff::Span::new().seconds(1));
    let all = between(book, &h.start, &after, &Pick { calendar: &|c| c.reminds, declined: false });
    all.iter().any(|o| o.start == h.start && o.event.uid == h.event.uid)
}

/// Opens the window on an event or a day.
pub fn show(what: &str, token: Option<String>) {
    start(&["--show", what], token);
}

/// Starts this program, on its own.
pub fn start(args: &[&str], token: Option<String>) {
    let Some(exe) = program() else { return };
    let mut c = Command::new(exe);
    c.args(args);
    if let Some(t) = token {
        c.env("XDG_ACTIVATION_TOKEN", t);
    }
    if let Ok(child) = c.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0).spawn() {
        olo_xdg::reap_child(child);
    }
}

fn accent(h: &Happening) -> [u8; 3] {
    h.colours.first().copied().unwrap_or([128; 3])
}

fn answer(notes: &Notifier, showing: &Showing, id: NoteId, key: &str, ring: &Ring) {
    let start = ring.of.start.timestamp().as_second();
    let gone = |id: NoteId| {
        showing.lock().unwrap().remove(&id);
        notes.close(id);
    };
    let later = |until: i64| {
        put(std::slice::from_ref(&ring.key), Some(until));
        gone(id);
    };
    match key {
        "join" => {
            if let Some(url) = video::join(&hub().book(), &ring.of) {
                olo_kit::links::open_with_policy(&url, olo_kit::links::Policy::WebOnly);
            }
            gone(id);
        }
        "snooze" => {
            let left = start - seconds();
            let mut note = Note::new(words::title(&ring.of.event)).body(w("Remind again:")).icon(APP_ID).kind(NoteKind::Important).accent(accent(&ring.of)).action("5", w("In 5 Minutes"));
            if !ring.of.all_day && left > 120 {
                note = note.action("before", w("1 Minute Before"));
            }
            if !ring.of.all_day && left > 30 {
                note = note.action("start", w("At the Start"));
            }
            // (With a number of its own. The first one's end can be heard
            // after this one shows, and would end it too.)
            let next = notes.new_id();
            showing.lock().unwrap().insert(next, Shown::Ring(ring.clone()));
            notes.show(Some(next), note.answers().sticky(true));
            gone(id);
        }
        "before" => later(start - 60),
        "start" => later(start),
        m => {
            if let Ok(m) = m.parse::<i64>() {
                later(seconds() + m * 60);
            }
        }
    }
}

/// “14:00, in 10 minutes. Room 2”.
fn body(h: &Happening, now: &Zoned) -> String {
    let day = h.first_day();
    let when = if h.all_day {
        say!("{}, all day", words::day(day, now.date()))
    } else {
        let time = words::time(h.start.time());
        let time = if day == now.date() { time } else { say!("{} at {}", words::day(day, now.date()), time) };
        match (h.start.timestamp().as_second() - now.timestamp().as_second() + 30).div_euclid(60) {
            m if m > 0 => say!("{}, in {}", time, words::long(m)),
            0 => say!("{}, now", time),
            _ => say!("{}, already begun", time),
        }
    };
    let place = h.event.place.lines().next().map(str::trim).unwrap_or_default();
    if place.is_empty() || place.starts_with("http") { when } else { format!("{when}. {place}") }
}

/// Rings what is due, and says when the next one is.
fn ring(notes: &Notifier, showing: &Showing, book: &Book) -> Option<i64> {
    let z = now();
    let at = z.timestamp().as_second();
    let since = match book.meta.get(SINCE).and_then(|s| s.parse().ok()) {
        Some(s) => s,
        None => {
            // (What should have rung before Datebook was here stays quiet.)
            hub().write(move |s| s.set_meta(SINCE, &at.to_string()));
            at
        }
    };
    let rang = match hub().wait(|s| s.rang()) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("reading the reminders: {e}");
            return Some(at + 60);
        }
    };
    let mut due = remind::due(book, &rang, since, &z);
    // (What was put off was Datebook's own.)
    let theirs: Vec<Ring> = due.ring.iter().filter(|r| !rang.contains_key(&r.key)).cloned().collect();
    let theirs = by_olo(theirs, &z);
    if !theirs.is_empty() {
        if !put(&theirs, None) {
            return Some(at + 60);
        }
        due.ring.retain(|r| !theirs.contains(&r.key));
    }
    if due.ring.is_empty() {
        return due.next;
    }
    let keys: Vec<String> = due.ring.iter().map(|r| r.key.clone()).collect();
    // Two reminders of one event at once are one.
    let mut ring: Vec<Ring> = Vec::new();
    for r in due.ring {
        if !ring.iter().any(|o| remind::event_of(&o.key) == remind::event_of(&r.key)) {
            ring.push(r);
        }
    }
    let again = at + AGAIN;
    // (They are put off first, and shown once the notifications have them:
    // right after login those may not be there yet.)
    if !put(&keys, Some(again)) {
        return Some(at + 60);
    }
    let mut ids = Vec::new();
    let missed = ring.iter().filter(|r| at - r.at > LATE).count();
    if missed > FEW {
        let titles: Vec<String> = ring.iter().map(|r| format!("{} {}", words::times(&r.of), words::title(&r.of.event))).take(4).collect();
        let note = Note::new(words::count(ring.len(), "1 reminder while you were away", "{n} reminders while you were away"))
            .body(titles.join("\n"))
            .icon(APP_ID)
            .kind(NoteKind::Important)
            .action("show", w("Show"))
            .shows(["--show".to_owned(), "today".to_owned()])
            .sticky(true);
        let id = notes.new_id();
        showing.lock().unwrap().insert(id, Shown::Several);
        notes.show(Some(id), note);
        ids.push(id);
    } else {
        for r in ring {
            // (An earlier reminder of the same event makes room.)
            let old: Vec<NoteId> = showing.lock().unwrap().iter().filter(|(_, s)| matches!(s, Shown::Ring(o) if remind::event_of(&o.key) == remind::event_of(&r.key))).map(|(id, _)| *id).collect();
            for id in old {
                showing.lock().unwrap().remove(&id);
                notes.close(id);
            }
            let note = Note::new(words::title(&r.of.event)).body(body(&r.of, &z)).icon(APP_ID).kind(NoteKind::Important).accent(accent(&r.of));
            let note = if r.of.event.video.is_some() { note.action("join", w("Join")) } else { note.action("show", w("Show")) };
            let id = notes.new_id();
            let note = note.action("snooze", w("Snooze…")).shows(["--show".to_owned(), r.of.key()]).sticky(true);
            showing.lock().unwrap().insert(id, Shown::Ring(r));
            notes.show(Some(id), note);
            ids.push(id);
        }
    }
    if notes.sync(Duration::from_secs(5)) && put(&keys, None) {
        return due.next;
    }
    for id in ids {
        showing.lock().unwrap().remove(&id);
    }
    Some(due.next.map_or(again, |n| n.min(again)))
}

/// The keys of those that Olo's own Calendar rings. Its file is read when a
/// reminder is due, and at no other time.
fn by_olo(due: Vec<Ring>, z: &Zoned) -> Vec<String> {
    if !due.iter().any(|r| r.of.copies().any(|e| account::keeper(&e.calendar.account) != Keeper::Google)) {
        return Vec::new();
    }
    let Some(coming) = olo_protocol::calendar::Coming::read() else { return Vec::new() };
    let z = z.clone();
    let found = hub().wait(move |s| {
        let address = |e: &Event| s.address(&e.calendar, &e.id).ok().flatten();
        Ok(due.into_iter().filter(|r| remind::elsewhere(&coming, r, address, &z)).map(|r| r.key).collect())
    });
    found.unwrap_or_default()
}

/// Tells of the invitations that came since the last time. Those that were
/// there before Datebook was stay quiet.
fn invitations(notes: &Notifier, showing: &Showing, book: &Book, tell: bool) {
    let z = now();
    let open = waiting(book, &z);
    let first = !book.meta.contains_key(INVITED);
    if first {
        // (Not before each account's calendars were read once.)
        if book.accounts.iter().any(|a| a.account.allowed && a.state.synced.is_none()) {
            return;
        }
        hub().write(|s| s.set_meta(INVITED, "1"));
    }
    if open.is_empty() {
        return;
    }
    let known = match hub().wait(|s| s.rang()) {
        Ok(r) => r,
        Err(e) => return tracing::warn!("reading the invitations: {e}"),
    };
    let new: Vec<(String, Happening)> = open.into_iter().filter(|(k, _)| !known.contains_key(k)).collect();
    // (Kept for as long as the event is ahead.)
    let keys: Vec<(String, Option<i64>)> = new.iter().map(|(k, h)| (k.clone(), Some(ahead(h)))).collect();
    // (A mail program reads here whether Datebook told of it: 0 is no.)
    let rings = tell && !first;
    if new.is_empty() || !written_down(&keys, if rings { seconds() } else { 0 }) || !rings {
        return;
    }
    let mode = Mode::read(book.meta.get(READ_ONLY).map(String::as_str));
    for (_, h) in new {
        let e = h.event.clone();
        let who = e.organiser.as_ref().map(|o| if o.name.is_empty() { o.address.clone() } else { o.name.clone() }).filter(|w| !w.is_empty());
        let title = match who {
            Some(who) => say!("{} invites you: {}", who, words::title(&e)),
            None => say!("You’re invited: {}", words::title(&e)),
        };
        let mut said = words::when(&h, z.date());
        let place = e.place.lines().next().map(str::trim).unwrap_or_default();
        if !place.is_empty() && !place.starts_with("http") {
            said = format!("{said}. {place}");
        }
        let mut note = Note::new(title).body(said).icon(APP_ID).accent(accent(&h)).shows(["--show".to_owned(), h.key()]);
        if mode.takes(&e.calendar) && book.invites(&e.calendar) == Invites::Yes {
            note = note.action("yes", w("Yes")).action("no", w("No"));
        }
        let id = notes.new_id();
        showing.lock().unwrap().insert(id, Shown::Invite(Box::new(h)));
        notes.show(Some(id), note.action("show", w("Show")));
    }
}

/// Until when it matters that something was told of an event. A series goes on
/// after its first time.
fn ahead(h: &Happening) -> i64 {
    let end = h.end.timestamp().as_second();
    if h.event.repeat.is_empty() { end } else { end.max(seconds()) + 366 * 24 * 3600 }
}

fn patience() -> i64 {
    std::env::var("DATEBOOK_PATIENCE").ok().and_then(|n| n.parse().ok()).unwrap_or(PATIENCE)
}

/// Tells of the rooms that said no to an event of the person's own, a while
/// after they did, and when to look again. Those that had said so before
/// Datebook knew the account stay quiet.
fn said_no(notes: &Notifier, showing: &Showing, book: &Book, no: &mut HashMap<String, i64>) -> Option<i64> {
    let z = now();
    let at = z.timestamp().as_second();
    let mut all: Vec<Refused> = Vec::new();
    for a in &book.accounts {
        let address = &*a.account.address;
        let mark = format!("{ROOMS} {address}");
        let those = rooms::refused(book, address, &z);
        if book.meta.contains_key(&mark) {
            all.extend(those);
        } else if !a.account.allowed || a.state.synced.is_some() {
            let keys: Vec<(String, Option<i64>)> = those.iter().map(|r| (r.key.clone(), Some(ahead(&r.of)))).collect();
            if keys.is_empty() || written_down(&keys, 0) {
                hub().write(move |s| s.set_meta(&mark, "1"));
            }
        }
    }
    // (One that got a room, or is over, needs no notification any more.)
    let gone: Vec<NoteId> = showing.lock().unwrap().iter().filter(|(_, s)| matches!(s, Shown::Room(r) if !all.iter().any(|a| a.key == r.key))).map(|(id, _)| *id).collect();
    for id in gone {
        showing.lock().unwrap().remove(&id);
        notes.close(id);
    }
    no.retain(|k, _| all.iter().any(|r| r.key == *k));
    if all.is_empty() {
        return None;
    }
    let known = match hub().wait(|s| s.rang()) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("reading what rooms said: {e}");
            return Some(at + 60);
        }
    };
    all.retain(|r| !known.contains_key(&r.key));
    let since: Vec<i64> = all.iter().map(|r| *no.entry(r.key.clone()).or_insert(at)).collect();
    let patience = patience();
    let next = since.iter().map(|s| s + patience).filter(|t| *t > at).min();
    let mut due: Vec<Refused> = all.into_iter().zip(since).filter(|(_, s)| at - s >= patience).map(|r| r.0).collect();
    let keys: Vec<(String, Option<i64>)> = due.iter().map(|r| (r.key.clone(), Some(ahead(&r.of)))).collect();
    if keys.is_empty() {
        return next;
    }
    if !written_down(&keys, at) {
        return Some(at + 60);
    }
    // Several days of one series are told of once, with the first of them.
    let mut told: Vec<Refused> = Vec::new();
    for r in due.drain(..) {
        match told.iter_mut().find(|t| t.of.event.uid == r.of.event.uid && t.room.address == r.room.address) {
            Some(t) => t.more += 1,
            None => told.push(r),
        }
    }
    let mode = Mode::read(book.meta.get(READ_ONLY).map(String::as_str));
    for r in told {
        let mut note = Note::new(say!("{} said no", rooms::parts(r.room.called()).0)).body(roomless(&r, &z)).icon(APP_ID).accent(accent(&r.of)).shows(["--show".to_owned(), r.of.key()]).action("show", w("Show"));
        if mode.takes(&r.of.event.calendar) {
            note = note.action("another", w("Choose Another"));
        }
        let id = notes.new_id();
        showing.lock().unwrap().insert(id, Shown::Room(Box::new(r)));
        notes.show(Some(id), note);
    }
    next
}

/// “Cover meeting, tomorrow at 14:00. It has no room now.”
fn roomless(r: &Refused, now: &Zoned) -> String {
    let (h, today) = (&r.of, now.date());
    let day = words::day_within(h.first_day(), today);
    let when = if h.all_day { day } else { say!("{} at {}", day, words::time(h.start.time())) };
    let of = say!("{}, {}", words::title(&h.event), when);
    match r.more {
        0 => say!("{}. It has no room now.", of),
        n => words::count(n, "{}, and 1 more day. They have no room now.", "{}, and {n} more days. They have no room now.").replace("{}", &of),
    }
}

/// The events that wait for the person's answer, a series once. The key is
/// another when it moved.
fn waiting(book: &Book, z: &Zoned) -> Vec<(String, Happening)> {
    let at = z.timestamp().as_second();
    let mut out: Vec<(String, Happening)> = Vec::new();
    for c in book.calendars().filter(|c| c.access >= Access::Write && !c.closed) {
        for e in book.events(&c.id).into_iter().flat_map(|e| e.all.values()) {
            let asks = e.status != Status::Cancelled && e.reply == Some(Reply::Waiting) && !e.organiser.as_ref().is_some_and(|o| o.me);
            // (A day of a series is asked about with the series.)
            let day = e.series.as_ref().is_some_and(|s| book.event(&c.id, s).is_some_and(|s| s.reply == Some(Reply::Waiting)));
            if !asks || day {
                continue;
            }
            let h = Happening::of(Event::clone(e), c.colour, z.time_zone());
            if h.end.timestamp().as_second() <= at && e.repeat.is_empty() {
                continue;
            }
            let key = format!("invite {} {}", e.uid, h.start.timestamp().as_second());
            if !out.iter().any(|(k, _)| *k == key) {
                out.push((key, h));
            }
        }
    }
    out.sort_by_key(|(_, h)| h.start.timestamp().as_second());
    out
}

/// The answer to an invitation, for all of its days.
fn reply(h: &Happening, answer: Reply, failed: impl FnOnce(String, String) + Send + 'static) {
    let spot = Spot::of(h);
    let title = words::title(&h.event);
    hub().act(
        move |s| change::reply(s, &spot, answer, "", Which::All),
        move |done| {
            if let Err(e) = done {
                failed(say!("{}: your answer wasn’t kept", title), acts::why(&e));
            }
        },
    );
}

/// Writes down that these were shown, or until when they are put off.
fn put(keys: &[String], until: Option<i64>) -> bool {
    written_down(&keys.iter().map(|k| (k.clone(), until)).collect::<Vec<_>>(), seconds())
}

fn written_down(keys: &[(String, Option<i64>)], shown: i64) -> bool {
    let keys = keys.to_vec();
    hub().wait(move |s| s.set_rang(&keys, shown)).inspect_err(|e| tracing::warn!("writing down a reminder: {e}")).is_ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use datebook_core::model::CalId;
    use jiff::civil::date;
    use serde_json::json;

    use super::*;

    /// What a notification says tells when to be where.
    #[test]
    fn a_reminder_says_when_and_where() {
        let zone = jiff::tz::TimeZone::UTC;
        let start = date(2027, 1, 13).at(14, 0, 0, 0).to_zoned(zone.clone()).unwrap();
        let end = date(2027, 1, 13).at(15, 0, 0, 0).to_zoned(zone).unwrap();
        let of = |place: &str| {
            let v = json!({ "id": "a", "summary": "Design review", "location": place, "start": { "dateTime": "2027-01-13T14:00:00Z" }, "end": { "dateTime": "2027-01-13T15:00:00Z" } });
            Happening { event: Arc::new(Event::read(&CalId::new("a", "a"), &v, None).unwrap()), also: Vec::new(), start: start.clone(), end: end.clone(), all_day: false, colours: Vec::new() }
        };
        let before = |m: i64| start.checked_sub(jiff::Span::new().minutes(m)).unwrap();
        let time = words::time(start.time());
        assert_eq!(body(&of("Room 2\nThird floor"), &before(10)), format!("{time}, in 10 minutes. Room 2"));
        assert_eq!(body(&of("https://meet.example/x"), &before(0)), format!("{time}, now"));
        assert_eq!(body(&of(""), &before(-6)), format!("{time}, already begun"));
        assert_eq!(body(&of(""), &before(24 * 60)), format!("Tomorrow at {time}, in 24 hours"));
    }
}
