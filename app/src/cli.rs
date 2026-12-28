//! The commands without a window.

use std::{
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use datebook_core::{
    Book,
    account::{self, Keeper, keeper, keeper_name, login},
    busy,
    change::{self, Mail},
    clock::{now, seconds},
    days::{self, Happening, Pick, between},
    invited::{self, Miss},
    model::{Calendar, Reply},
    net::Mode,
    people::{self, Busy, Sees},
    sets::Sets,
    store::{Store, Trouble},
    sync::{self, Failure},
    typed, when,
};
use jiff::{civil::Date, tz::TimeZone};
use olo_calendar::event::When;
use serde_json::{Value, json};

use crate::{
    acts,
    hub::{SOON, hub},
    plan,
    quick::Known,
    win::Settings,
    words::{plus, read_day},
};

pub const HELP: &str = "Datebook: a calendar for Google, Fastmail and other CalDAV accounts

  datebook                    opens the window
  datebook FILE...            opens calendar files (.ics). One event is a New
                              Event to look at, and several are a list to
                              choose from. Nothing is added before you say
                              so, and nobody in a file is invited
  datebook --show WHAT        opens a day (today, 2027-01-14, 14 jan) or an
                              event, by the key that --print gives
  datebook --print [DAY [DAY]]
                              prints the events of a day, or from one day
                              until another, as JSON. Without a day: today's
  datebook --new [TEXT]       opens New Event alone
  datebook --new --title TITLE [--at START] [--account ADDRESS] [--guest PERSON]...
                              the same for another program: nothing in TITLE
                              is read as a time or a place. START is
                              2027-01-14T09:00:00+01:00, or 2027-01-14 for
                              the whole day. It goes in a calendar of the
                              account ADDRESS. Each PERSON, “Eva de Wit
                              <eva@example.com>”, is offered as a guest, and
                              isn’t invited by it
  datebook --add TEXT         adds an event, as New Event reads it: “Dentist
                              thu 14:30 at Kade 12”. It invites nobody
  datebook --answer yes|maybe|no UID [--account ADDRESS] [--note TEXT] [--at START]
                              keeps your answer to an invitation that you
                              answered by mail. UID is the one in the mail,
                              ADDRESS is who was invited and START is which
                              day of a series, by its own time:
                              2027-01-14T09:00:00+01:00, or 2027-01-14 for
                              whole days. It sends no mail. It ends with 3
                              when the event isn’t in your calendar, or not
                              yet, and with 4 when it isn’t at Google: such
                              a server would mail your answer once more
  datebook --free LENGTH [ADDRESS...]
                              prints when you, and those people, have that
                              much time in the next two weeks, as JSON:
                              “--free 1h mona@example.com”. Only reads
  datebook --sync             sends your changes, gets what is new once and
                              says what happened
  datebook --check-update     asks GitHub which Datebook is the newest for
                              your Olo, and prints what it found, as JSON
  datebook --update           the same, and installs it. A window that is
                              open goes on as the new version
  datebook --service          rings reminders and syncs without a window

None of them, nor the makers of Olo, made this app.
";

const NO_ACCOUNT: &str = "Olo has no accounts with calendars yet: add one under Integrations in its Preferences";

fn fail(why: impl std::fmt::Display) -> ExitCode {
    eprintln!("datebook: {why}");
    ExitCode::FAILURE
}

/// The copy as it is on the disk, for a command that changes something.
/// None, said, when it can't be used.
fn book() -> Option<Book> {
    hub().start_quietly();
    usable(hub().wait(|_| Ok(())).map(|()| Book::clone(&hub().book())))
}

/// The copy from this day on, for a command that only reads. (Other
/// programs ask for a day again and again.)
fn book_from(day: Date) -> Option<Book> {
    usable(Store::open(&account::data()).and_then(|s| match Book::near(&s, account::all())? {
        Some(b) if b.since().is_none_or(|d| d <= day) => Ok(b),
        _ => Book::open(&s),
    }))
}

fn usable(book: Result<Book, Trouble>) -> Option<Book> {
    let book = book.map_err(|e| fail(format!("the copy on this computer can’t be used: {e}"))).ok()?;
    if book.accounts.is_empty() {
        _ = fail(NO_ACCOUNT);
        return None;
    }
    Some(book)
}

fn reply(r: Reply) -> &'static str {
    match r {
        Reply::Waiting => "waiting",
        Reply::Yes => "yes",
        Reply::Maybe => "maybe",
        Reply::No => "no",
    }
}

/// `--print [DAY [DAY]]`.
pub fn print(from: Option<&str>, to: Option<&str>) -> ExitCode {
    let z = now();
    let day = |t: Option<&str>| t.map(|t| read_day(t, z.date()).ok_or(t.to_owned())).transpose();
    let (from, to) = match (day(from), day(to)) {
        (Ok(a), Ok(b)) => {
            let a = a.unwrap_or(z.date());
            (a, b.unwrap_or(a))
        }
        (Err(t), _) | (_, Err(t)) => return fail(format!("“{t}” isn’t a day")),
    };
    if to < from {
        return fail("the second day comes before the first");
    }
    let Some(b) = book_from(from) else { return ExitCode::FAILURE };
    let sets = Sets::read(&b);
    let shows = |c: &Calendar| sets.shows(c);
    let all = between(&b, &days::midnight(from, z.time_zone()), &days::midnight(plus(to, 1), z.time_zone()), &Pick { calendar: &shows, declined: false });
    let out: Vec<Value> = all.iter().map(|h| told(&b, h)).collect();
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    ExitCode::SUCCESS
}

fn told(b: &Book, h: &Happening) -> Value {
    let e = &h.event;
    let mut v = json!({
        "key": h.key(),
        "title": e.title,
        "account": login(&e.calendar.account),
        "calendar": b.calendar(&e.calendar).map(|c| c.name.clone()),
        "start": if h.all_day { h.first_day().to_string() } else { h.start.to_string() },
        "end": if h.all_day { h.last_day().to_string() } else { h.end.to_string() },
        "all_day": h.all_day,
    });
    let mut put = |k: &str, x: Value| v[k] = x;
    if !e.place.is_empty() {
        put("place", json!(e.place));
    }
    if let Some(r) = e.reply {
        put("reply", json!(reply(r)));
    }
    if let Some(video) = &e.video {
        put("video", json!(video.url));
    }
    if !e.guests.is_empty() {
        put("guests", e.guests.iter().map(|g| json!({ "address": g.address, "name": g.name, "reply": reply(g.reply) })).collect());
    }
    if !h.also.is_empty() {
        put("also_in", h.also.iter().filter_map(|e| Some(b.calendar(&e.calendar)?.name.clone())).collect());
    }
    if !e.link.is_empty() {
        put("url", json!(e.link));
    }
    v
}

/// `--add TEXT`: what New Event makes of it, without its guests.
pub fn add(text: &str) -> ExitCode {
    let Some(b) = book() else { return ExitCode::FAILURE };
    let known = Known::new(Arc::new(b), Settings::load());
    let read = known.read(text, &[]);
    if read.title.is_empty() {
        return fail("an event needs a title besides its time and place");
    }
    if !read.guests.is_empty() {
        eprintln!("datebook: nobody was invited: {}", read.guests.join(", "));
    }
    let from = typed::next_half(&now());
    if typed::span(&read, &known.context(), from, known.usual()).is_none() {
        return fail("an event needs a time: “thu 14:30”, or “fri” for the whole day");
    }
    let Some(mut d) = known.draft(&read, from) else {
        return fail(if known.calendar().is_none() { "changes are off, or none of your calendars takes new events" } else { "that isn’t a time Datebook knows" });
    };
    d.guests.clear();
    let (to, answer) = std::sync::mpsc::channel();
    let event = d.event();
    let made = known.happening(&d.calendar, &event);
    let act = change::make(&d.calendar, event, None);
    hub().act(move |_| Ok(act), move |done| _ = to.send(done.map(|_| ()).map_err(|no| acts::why(&no))));
    if let Ok(Err(why)) = answer.recv() {
        return fail(why);
    }
    if let Some(h) = made {
        println!("{}", serde_json::to_string_pretty(&told(known.book(), &h)).unwrap_or_default());
    }
    hub().finish();
    ExitCode::SUCCESS
}

/// What `--answer` was asked.
#[derive(Debug, PartialEq)]
struct Answer<'a> {
    answer: Reply,
    uid: &'a str,
    account: Option<&'a str>,
    note: Option<&'a str>,
    at: Option<When>,
}

impl Answer<'_> {
    fn read(args: &[String]) -> Result<Answer<'_>, String> {
        let [answer, uid, rest @ ..] = args else { return Err("--answer needs yes, maybe or no, and the event’s UID".into()) };
        let answer = match answer.as_str() {
            "yes" => Reply::Yes,
            "maybe" => Reply::Maybe,
            "no" => Reply::No,
            other => return Err(format!("“{other}” isn’t an answer: yes, maybe or no")),
        };
        let uid = uid.trim();
        if uid.is_empty() {
            return Err("the UID is empty".into());
        }
        let mut a = Answer { answer, uid, account: None, note: None, at: None };
        for pair in rest.chunks(2) {
            let [name, value] = pair else { return Err(format!("{} needs something after it", pair[0])) };
            match name.as_str() {
                "--account" => a.account = Some(value.trim()),
                "--note" => a.note = Some(value),
                "--at" => a.at = Some(start(value.trim()).ok_or_else(|| format!("“{value}” isn’t a start: 2027-01-14T09:00:00+01:00, or 2027-01-14"))?),
                other => return Err(format!("--answer doesn’t know “{other}”")),
            }
        }
        Ok(a)
    }
}

/// A moment with its offset, or a day.
pub fn start(t: &str) -> Option<When> {
    if t.len() == "2027-01-14".len() {
        return t.parse().ok().map(When::Date);
    }
    t.parse::<jiff::Timestamp>().ok().map(|t| When::Zoned(t.to_zoned(TimeZone::UTC)))
}

/// The event isn’t in the calendar, or not yet: whoever asks can try again.
const NOT_YET: u8 = 3;

/// The event is at a server that would mail the answer by itself, after the
/// mail program did.
const TWICE: u8 = 4;

/// `--answer`: the person answered an invitation in another program, which
/// mailed it. Their own calendar says so too, and nobody hears of it twice.
pub fn answer(args: &[String]) -> ExitCode {
    let a = match Answer::read(args) {
        Ok(a) => a,
        Err(why) => return fail(why),
    };
    let Some(mut b) = book() else { return ExitCode::FAILURE };
    let find = |b: &Book| invited::find(b, a.uid, a.account, a.at.as_ref(), &TimeZone::system());
    let mut found = find(&b);
    let mut unsure = None;
    if matches!(found, Err(Miss::Nowhere)) {
        // The server may have it by now.
        unsure = look(&b, a.account).err();
        b = match hub().wait(Book::open) {
            Ok(b) => b,
            Err(e) => return fail(format!("the copy on this computer can’t be used: {e}")),
        };
        found = find(&b);
    }
    let found = match found {
        Ok(f) => f,
        Err(Miss::Nowhere) => {
            match unsure {
                Some(e) => eprintln!("datebook: this event isn’t in the copy on this computer, and whether it is elsewhere isn’t known: {e}"),
                None => eprintln!("datebook: this event isn’t in your calendar"),
            }
            return ExitCode::from(NOT_YET);
        }
        Err(Miss::Uninvited) => return fail("nobody asks for your answer to this event"),
        Err(Miss::Several(all)) => return fail(format!("{} accounts are invited: name one with --account", all.len())),
        Err(Miss::Days) => return fail("you are invited to some days of this event: name one with --at"),
    };
    if keeper(&found.spot.calendar.account) != Keeper::Google {
        eprintln!("datebook: {} would mail this answer once more, so nothing was changed", keeper_name(&found.spot.calendar.account));
        return ExitCode::from(TWICE);
    }
    let mode = Mode::read(b.meta.get(datebook_core::net::READ_ONLY).map(String::as_str));
    let takes = |id: &datebook_core::CalId| b.calendar(id).is_some_and(|c| acts::takes(&mode, c));
    if !takes(&found.spot.calendar) {
        return fail(if mode == Mode::ReadOnly { "changes are off" } else { "changes are off for this calendar" });
    }
    // (Who doesn't come isn't busy, as in the window.)
    let mut blocks = if a.answer == Reply::No { busy::blocks(&b, &found.event) } else { Vec::new() };
    blocks.retain(|b| takes(&b.calendar));
    let (answer, note, spot, which) = (a.answer, a.note.map(str::to_owned), found.spot, found.which);
    let (to, said) = std::sync::mpsc::channel();
    hub().act(
        move |s| busy::away(s, change::reply_as(s, &spot, answer, note.as_deref(), which, Mail::Nobody)?, &spot, &blocks, which, seconds()),
        move |done| _ = to.send(done.map(|_| ()).map_err(|no| acts::why(&no))),
    );
    if let Ok(Err(why)) = said.recv() {
        return fail(why);
    }
    hub().finish();
    ExitCode::SUCCESS
}

/// One round for the account that was invited, or for all when
/// the address isn't an account's own.
fn look(b: &Book, invited: Option<&str>) -> Result<(), String> {
    let is = |a: &str| invited.is_some_and(|i| i.eq_ignore_ascii_case(a));
    let known = b.accounts.iter().any(|a| is(login(&a.account.address)));
    let store = Store::open(&account::data()).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(60);
    let mut said = Ok(());
    for a in b.accounts.iter().filter(|a| !known || is(login(&a.account.address))) {
        if !a.account.allowed {
            said = Err("Calendar isn’t allowed. Sign in again under Integrations".into());
            continue;
        }
        let server = account::connect(&a.account.address);
        while let Err(e) = sync::round(&store, &*server, seconds(), false, &|| false) {
            // (Another Datebook is at it.)
            if !matches!(e, Failure::Busy) || Instant::now() >= until {
                said = Err(e.by(server.name()));
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    said
}

/// `--free LENGTH [ADDRESS…]`: the times that suit everyone, as Find a Time
/// has them.
pub fn free(long: &str, who: &[String]) -> ExitCode {
    let Some(long) = when::minutes(&long.replace(' ', "")).filter(|n| (1..=24 * 60).contains(n)) else {
        return fail(format!("“{long}” isn’t a length: “1h”, “90m”, “1h30”"));
    };
    if let Some(odd) = who.iter().find(|a| !typed::is_address(a)) {
        return fail(format!("“{odd}” isn’t an address"));
    }
    let z = now();
    let Some(b) = book_from(z.date()) else { return ExitCode::FAILURE };
    let (sets, hours) = (Sets::read(&b), b.hours());
    let (first, last) = (z.date(), plus(z.date(), plan::DAYS));
    let (from, to) = (days::midnight(first, z.time_zone()), days::midnight(last, z.time_zone()));
    let within = (z.timestamp().as_second(), to.timestamp().as_second());
    let mine: Vec<Busy> = plan::own_time(&b, &|c| sets.shows(c), &from, &to).iter().filter(|h| plan::takes(h)).map(plan::as_busy).collect();
    let mut taken = vec![people::taken(&mine, &hours.spans(first, last, z.time_zone()), within)];
    let mut unseen = Vec::new();
    if !who.is_empty() {
        match people::ask_from(&b.askable(), who, (from.timestamp().as_second(), within.1), None) {
            Ok(all) => {
                for p in all {
                    if p.sees == Sees::Nothing {
                        unseen.push(p.address);
                        continue;
                    }
                    let hours = p.hours.as_ref().unwrap_or(&hours);
                    taken.push(people::taken(&p.busy, &hours.spans(first, last, z.time_zone()), within));
                }
            }
            Err((of, e)) => return fail(format!("{of} didn’t say when they are busy: {e}")),
        }
    }
    let at = |t: i64| jiff::Timestamp::from_second(t).unwrap_or_default().to_zoned(z.time_zone().clone()).to_string();
    let times: Vec<Value> = people::suits(&taken, i64::from(long) * 60, within).0.iter().map(|s| json!({ "from": at(s.from), "to": at(s.to) })).collect();
    println!("{}", serde_json::to_string_pretty(&json!({ "times": times, "not_shared": unseen })).unwrap_or_default());
    ExitCode::SUCCESS
}

/// `--sync`: one round for each account, and more while a change is to go
/// in a moment.
pub fn sync() -> ExitCode {
    let store = match Store::open(&account::data()) {
        Ok(s) => s,
        Err(e) => return fail(format!("the copy on this computer can’t be used: {e}")),
    };
    let all = account::all();
    if all.is_empty() {
        return fail(NO_ACCOUNT);
    }
    let mut bad = false;
    for a in all {
        let name = account::title(&a.address);
        if !a.allowed {
            println!("{name}: Calendar isn’t allowed. Sign in again under Integrations.");
            bad = true;
            continue;
        }
        let (server, until) = (account::connect(&a.address), Instant::now() + Duration::from_secs(60));
        loop {
            match sync::round(&store, &*server, seconds(), true, &|| false) {
                Ok(r) => println!("{name}: {} calendars, {} changed events", r.calendars, r.events),
                // (Another Datebook is at it, and sends them.)
                Err(Failure::Busy) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                Err(e) => {
                    println!("{name}: {}", e.by(server.name()));
                    bad = true;
                    break;
                }
            }
            let left = store.next_due(&a.address).ok().flatten().map(|t| t - seconds());
            let Some(left) = left.filter(|n| *n <= SOON && Instant::now() < until) else { break };
            std::thread::sleep(Duration::from_secs(left.clamp(1, SOON) as u64));
        }
    }
    if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_from_its_words() {
        let read = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            Answer::read(&args).map(|a| (a.answer, a.uid.to_owned(), a.account.map(str::to_owned), a.note.map(str::to_owned), a.at.map(|w| match w {
                When::Zoned(z) => z.timestamp().to_string(),
                other => other.local().date().to_string(),
            })))
        };
        assert_eq!(read(&["yes", " a@b "]), Ok((Reply::Yes, "a@b".into(), None, None, None)));
        // (What follows an option is its value, whatever it looks like.)
        assert_eq!(
            read(&["no", "a", "--at", "2027-01-14T09:00:00+01:00", "--note", "--at", "--account", "sam@example.com"]),
            Ok((Reply::No, "a".into(), Some("sam@example.com".into()), Some("--at".into()), Some("2027-01-14T08:00:00Z".into())))
        );
        assert_eq!(read(&["maybe", "a", "--at", "2027-01-14"]).unwrap().4.as_deref(), Some("2027-01-14"));
        for wrong in [&["yes"][..], &["perhaps", "a"], &["yes", ""], &["yes", "a", "--note"], &["yes", "a", "--mail", "b"], &["yes", "a", "--at", "2027-01-14T09:00:00"], &["yes", "a", "--at", "20270114"]] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }
}
