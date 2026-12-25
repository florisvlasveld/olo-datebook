//! The commands without a window.

use std::{
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, account, change,
    clock::{now, seconds},
    days::{self, Happening, Pick, between},
    model::{Calendar, Reply},
    net::Api,
    people::{self, Busy, Sees},
    sets::Sets,
    store::Store,
    sync::{self, Failure},
    typed, when,
};
use serde_json::{Value, json};

use crate::{
    acts,
    hub::{SOON, hub},
    plan,
    quick::Known,
    win::Settings,
    words::{plus, read_day},
};

pub const HELP: &str = "Datebook for Google Calendar

  datebook                    opens the window
  datebook --show WHAT        opens a day (today, 2027-01-14, 14 jan) or an
                              event, by the key that --print gives
  datebook --print [DAY [DAY]]
                              prints the events of a day, or from one day
                              until another, as JSON. Without a day: today's
  datebook --new [TEXT]       opens New Event alone
  datebook --add TEXT         adds an event, as New Event reads it: “Dentist
                              thu 14:30 at Kade 12”. It invites nobody
  datebook --free LENGTH [ADDRESS...]
                              prints when you, and those people, have that
                              much time in the next two weeks, as JSON:
                              “--free 1h mona@example.com”. Only reads
  datebook --sync             sends your changes, gets Google’s once and
                              says what happened
  datebook --service          rings reminders and syncs without a window

Neither Google nor the makers of Olo made this app.
";

fn fail(why: impl std::fmt::Display) -> ExitCode {
    eprintln!("datebook: {why}");
    ExitCode::FAILURE
}

/// The copy as it is on the disk. None, said, when it can't be used.
fn book() -> Option<Book> {
    hub().start_quietly();
    let book = hub().wait(Book::open).map_err(|e| fail(format!("the copy on this computer can’t be used: {e}"))).ok()?;
    if book.accounts.is_empty() {
        _ = fail("there is no Google account: sign in under Integrations in Olo’s Preferences");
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
    let Some(b) = book() else { return ExitCode::FAILURE };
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
        "account": &*e.calendar.account,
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

/// `--free LENGTH [ADDRESS…]`: the times that suit everyone, as Find a Time
/// has them.
pub fn free(long: &str, who: &[String]) -> ExitCode {
    let Some(long) = when::minutes(&long.replace(' ', "")).filter(|n| (1..=24 * 60).contains(n)) else {
        return fail(format!("“{long}” isn’t a length: “1h”, “90m”, “1h30”"));
    };
    if let Some(odd) = who.iter().find(|a| !typed::is_address(a)) {
        return fail(format!("“{odd}” isn’t an address"));
    }
    let Some(b) = book() else { return ExitCode::FAILURE };
    let (z, sets, hours) = (now(), Sets::read(&b), b.hours());
    let (first, last) = (z.date(), plus(z.date(), plan::DAYS));
    let (from, to) = (days::midnight(first, z.time_zone()), days::midnight(last, z.time_zone()));
    let within = (z.timestamp().as_second(), to.timestamp().as_second());
    let mine: Vec<Busy> = plan::own_time(&b, &|c| sets.shows(c), &from, &to).iter().filter(|h| plan::takes(h)).map(plan::as_busy).collect();
    let mut taken = vec![people::taken(&mine, &hours.spans(first, last, z.time_zone()), within)];
    let mut unseen = Vec::new();
    if !who.is_empty() {
        let apis: Vec<Api> = b.accounts.iter().filter(|a| a.account.allowed).map(|a| Api::new(&a.account.address)).collect();
        match people::ask(&apis, who, (from.timestamp().as_second(), within.1), None) {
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
            Err(e) => return fail(format!("Google didn’t say when they are busy: {e}")),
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
        return fail("there is no Google account: sign in under Integrations in Olo’s Preferences");
    }
    let mut bad = false;
    for a in all {
        if !a.allowed {
            println!("{}: Calendar isn’t allowed. Sign in again under Integrations.", a.address);
            bad = true;
            continue;
        }
        let (api, until) = (Api::new(&a.address), Instant::now() + Duration::from_secs(60));
        loop {
            match sync::round(&store, &api, seconds(), true, &|| false) {
                Ok(r) => println!("{}: {} calendars, {} changed events", a.address, r.calendars, r.events),
                // (Another Datebook is at it, and sends them.)
                Err(Failure::Busy) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                Err(e) => {
                    println!("{}: {e}", a.address);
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
