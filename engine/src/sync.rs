//! One round with whoever keeps an account's calendars: the person's own
//! changes go first, then its calendars are read, then what changed in
//! each. A crash anywhere in it loses nothing, because each answer is
//! stored together with the token for the next one.
//!
//! When Google forgets a token, its guide says to empty the copy and read
//! everything again. Here everything is read again beside the copy, and the
//! server is asked about each thing that is missing. Only its word removes
//! something.

use std::collections::{HashMap, HashSet};

use jiff::{Timestamp, ToSpan as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    model::CalId,
    net::Fault,
    send::{self, Sender},
    server::{Ask, MAILS, Server},
    store::{Store, Trouble},
};

/// Events asked about one by one in one round.
const MOST_ASKED: usize = 100;

/// Google's settings of an account are read this often.
const SETTINGS_EVERY: i64 = 24 * 3600;
/// Google's own calendars, such as holidays, and how often they are read
/// as a whole. (It never says what changed in them: each token is refused
/// at once.)
const GOOGLES: &str = "@group.v.calendar.google.com";
const GOOGLES_EVERY: i64 = 6 * 3600;
/// A calendar that a server names and won't give is asked for this often.
const CLOSED_EVERY: i64 = 3600;

/// Without Google's word on how long to wait: this, then twice as long
/// each time.
const FIRST_WAIT: i64 = 30;
const MOST_WAIT: i64 = 3600;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub calendars: usize,
    /// Events Google sent.
    pub events: usize,
    /// Calendars that were read as a whole.
    pub whole: usize,
    /// Changes of the person that Google got.
    pub sent: usize,
    /// One of them asked a room, which answers in a moment.
    pub asked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Another program of ours is at it: its result arrives through the
    /// store.
    Busy,
    Net(Fault),
    Store(Trouble),
}

impl From<Trouble> for Failure {
    fn from(t: Trouble) -> Failure {
        Failure::Store(t)
    }
}

impl From<Fault> for Failure {
    fn from(f: Fault) -> Failure {
        Failure::Net(f)
    }
}

impl Failure {
    /// The same in words. `who` keeps the calendars.
    pub fn by(&self, who: &str) -> String {
        match self {
            Failure::Busy => "another sync is running".into(),
            Failure::Net(e) => e.by(who),
            Failure::Store(e) => e.to_string(),
        }
    }
}

/// For whoever doesn't know which server it was.
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.by("the server"))
    }
}

/// What keeps an account from being in step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    Unreachable,
    Wait,
    SignIn,
    ApiOff,
    NotAllowed,
    /// The server has no calendars for this account.
    NoCalendars,
    /// Its address has no `https`.
    NoHttps,
    Refused,
}

/// How an account's last round went, as every program of ours sees it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The last round that went well.
    pub synced: Option<i64>,
    pub why: Option<Why>,
    /// The server's words, or the network's.
    pub words: String,
    /// What [`Server::mark`] was when the password was refused. Nothing is
    /// asked while it still is that.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mark: String,
    /// Nothing is asked before then.
    pub until: Option<i64>,
    /// The project of the account in Google's Cloud Console, while the API
    /// is off there.
    pub project: String,
}

impl State {
    pub fn read(v: &Value) -> State {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }
}

/// A round for the account that `server` is for, and its result written
/// down. With `thorough`, calendars that were refused before are asked for
/// again. `stop` is asked between requests.
pub fn round(store: &Store, server: &dyn Server, now: i64, thorough: bool, stop: &dyn Fn() -> bool) -> Result<Report, Failure> {
    let address = server.account();
    let Some(_lock) = store.sync_lock(address)? else { return Err(Failure::Busy) };
    let (until, tries) = store.waits(address)?;
    if let Some(until) = until.filter(|u| *u > now) {
        return Err(Fault::Wait(Some(until - now)).into());
    }
    let was = store.news(i64::MAX)?.accounts.into_iter().find(|a| a.address == address).map(|a| State::read(&a.state)).unwrap_or_default();
    if !thorough && !was.mark.is_empty() && was.mark == server.mark() {
        return Err(if was.why == Some(Why::NotAllowed) { Fault::NotAllowed } else { Fault::SignIn }.into());
    }
    // (From before the question: what the person does meanwhile counts.)
    let mark = server.mark();
    let done = Round { server, address, ask: Ask { store, now, stop } }.run(thorough);
    let state = match &done {
        Ok(_) => State { synced: Some(now), ..State::default() },
        // (Neither says anything about the account.)
        Err(Failure::Net(Fault::Stopped) | Failure::Busy | Failure::Store(_)) => return done,
        Err(Failure::Net(f)) => {
            let why = match f {
                Fault::SignIn => Why::SignIn,
                Fault::ApiOff(_) => Why::ApiOff,
                Fault::NotAllowed => Why::NotAllowed,
                Fault::NoCalendars => Why::NoCalendars,
                Fault::NoHttps => Why::NoHttps,
                Fault::Wait(_) => Why::Wait,
                Fault::Unreachable(_) | Fault::Server(_) => Why::Unreachable,
                _ => Why::Refused,
            };
            let until = match f {
                Fault::Wait(Some(s)) => Some(now + (*s).clamp(1, MOST_WAIT)),
                Fault::Wait(None) => Some(now + (FIRST_WAIT << tries.clamp(0, 8)).min(MOST_WAIT)),
                _ => None,
            };
            let project = if let Fault::ApiOff(p) = f { p.clone() } else { String::new() };
            let mark = if matches!(why, Why::SignIn | Why::NotAllowed) { mark } else { String::new() };
            State { synced: was.synced, why: Some(why), words: f.by(server.name()), until, project, mark }
        }
    };
    store.set_waits(address, state.until, if state.why == Some(Why::Wait) { tries + 1 } else { 0 })?;
    store.set_state(address, &serde_json::to_value(&state).unwrap_or_default())?;
    done
}

struct Round<'a> {
    server: &'a dyn Server,
    address: &'a str,
    ask: Ask<'a>,
}

impl Round<'_> {
    fn run(&self, thorough: bool) -> Result<Report, Failure> {
        let store = self.ask.store;
        let (sent, asked) = send::all(&Sender { server: self.server, ask: Ask { stop: &|| false, ..self.ask }, stop: self.ask.stop })?;
        let mut report = Report { sent, asked, ..Report::default() };
        let (listed, signs) = self.list()?;
        self.settings()?;
        let all = store.calendars(self.address)?;
        report.calendars = all.len();
        let mut read = Vec::new();
        for c in all {
            let theirs = signs.get(&*c.id.id);
            let news = match theirs {
                // (A list without a word on what is in each brings nothing new
                // about a calendar that is closed.)
                _ if thorough => true,
                Some(_) if c.closed => self.again(&format!("closed {}", c.id.key()), CLOSED_EVERY)?,
                Some(s) => c.token.as_ref().is_none_or(|t| !s.contains(t)),
                None => !c.closed || listed,
            };
            if news {
                read.push(c);
            }
        }
        // The first time, these weeks come before the years around them.
        if read.iter().any(|c| c.token.is_none()) {
            let mut open = Vec::new();
            for c in read {
                if c.token.is_some() || self.guarded(&c.id, self.near(&c.id, &mut report))? {
                    open.push(c);
                }
            }
            read = open;
        }
        for c in &read {
            self.guarded(&c.id, self.events(&c.id, c.token.as_deref(), &mut report))?;
        }
        self.confirm()?;
        Ok(report)
    }

    /// False: this calendar can't be read, and that is written down. Any
    /// other failure ends the round.
    fn guarded(&self, id: &CalId, done: Result<(), Failure>) -> Result<bool, Failure> {
        match done {
            Ok(()) => {
                self.ask.store.set_closed(id, None)?;
                Ok(true)
            }
            Err(Failure::Net(f)) if f.of_one() => {
                tracing::info!("a calendar can't be read: {f}");
                self.ask.store.set_closed(id, Some(&f.by(self.server.name())))?;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Whether something was last done longer ago than this. It is written
    /// down as done now then.
    fn again(&self, key: &str, every: i64) -> Result<bool, Failure> {
        let (store, now) = (self.ask.store, self.ask.now);
        let soon = store.meta(key)?.and_then(|s| s.parse::<i64>().ok()).is_some_and(|t| (0..every).contains(&(now - t)));
        if !soon {
            store.set_meta(key, &now.to_string())?;
        }
        Ok(!soon)
    }

    /// The account's calendars: whether they were read as a whole, and the
    /// signs of what is in each.
    fn list(&self) -> Result<(bool, HashMap<String, Vec<String>>), Failure> {
        let store = self.ask.store;
        let token = store.list_token(self.address)?;
        let all = match self.server.list(&self.ask, token.as_deref()) {
            Err(Failure::Net(Fault::Expired)) if token.is_some() => self.server.list(&self.ask, None)?,
            other => other?,
        };
        if let Some(m) = all.mails {
            store.set_meta(&format!("{MAILS}{}", self.address), m.word())?;
        }
        store.keep_calendars(self.address, &all.items, all.token.as_deref(), all.whole)?;
        for id in store.unconfirmed_calendars(self.address)? {
            match self.server.calendar(&self.ask, &id) {
                Ok(v) => store.calendar_answered(&id, Some(&v))?,
                Err(Failure::Net(Fault::Unknown)) => store.calendar_answered(&id, None)?,
                Err(e) => return Err(e),
            }
        }
        Ok((all.whole, all.signs))
    }

    /// The first day of the week, 24 hours, the hours someone works and the
    /// like, once a day.
    fn settings(&self) -> Result<(), Failure> {
        let (store, now) = (self.ask.store, self.ask.now);
        let key = format!("settings {}", self.address);
        let old: Value = store.meta(&key)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if old.get("read").and_then(Value::as_i64).is_some_and(|r| (0..SETTINGS_EVERY).contains(&(now - r))) {
            return Ok(());
        }
        if let Some(mut said) = self.server.settings(&self.ask)? {
            said.insert("read".into(), now.into());
            store.set_meta(&key, &Value::Object(said).to_string())?;
        }
        Ok(())
    }

    fn near(&self, id: &CalId, report: &mut Report) -> Result<(), Failure> {
        let at = |days: i64| Timestamp::from_second(self.ask.now).unwrap_or_default().checked_add((days * 24).hours()).unwrap_or_default();
        let part = self.server.between(&self.ask, id, at(-14), at(28))?;
        // (Google sends these once more with all the others. What has a text
        // of its own is here for good.)
        report.events += part.texts.len();
        Ok(self.ask.store.keep_part(id, &part, None)?)
    }

    /// What changed in a calendar, or all of it.
    fn events(&self, id: &CalId, token: Option<&str>, report: &mut Report) -> Result<(), Failure> {
        match self.read(id, token, report) {
            Err(Failure::Net(Fault::Expired)) if token.is_some() => {
                if id.id.ends_with(GOOGLES) && !self.again(&format!("whole {}", id.key()), GOOGLES_EVERY)? {
                    return Ok(());
                }
                self.ask.store.forget_token(id)?;
                self.read(id, None, report)
            }
            other => other,
        }
    }

    fn read(&self, id: &CalId, token: Option<&str>, report: &mut Report) -> Result<(), Failure> {
        let store = self.ask.store;
        let full = match token.filter(|t| self.server.follows(t)) {
            None => Some(store.begin(id)?),
            Some(_) => None,
        };
        self.server.changes(&self.ask, id, token, &mut |part| {
            report.events += part.news();
            report.whole += usize::from(full.is_some() && part.token.is_some());
            Ok(store.keep_part(id, &part, full)?)
        })
    }

    /// What a full read left out is asked for, one by one.
    fn confirm(&self) -> Result<(), Failure> {
        let store = self.ask.store;
        let mut answers: HashMap<CalId, bool> = HashMap::new();
        let mut done: HashSet<(CalId, String)> = HashSet::new();
        for (calendar, id) in store.unconfirmed(self.address, MOST_ASKED)? {
            // (A series and its changed days are one text there, and one
            // question.)
            let of = (calendar.clone(), id.split('_').next().unwrap_or(&id).to_owned());
            if self.server.says_gone() && !done.insert(of) {
                continue;
            }
            match self.server.event(&self.ask, &calendar, &id) {
                Ok(p) if p.texts.is_empty() => store.answered(&calendar, &id, p.the(&id).as_ref())?,
                Ok(p) => store.keep_part(&calendar, &p, None)?,
                Err(Failure::Net(Fault::Unknown | Fault::Expired)) if self.server.says_gone() => {
                    // (A server that is being repaired can say this to
                    // everything. It counts once the calendar itself is there.)
                    let there = match answers.get(&calendar) {
                        Some(a) => *a,
                        None => match self.server.calendar(&self.ask, &calendar) {
                            Ok(_) => true,
                            Err(Failure::Net(f)) if f.of_one() => false,
                            Err(e) => return Err(e),
                        },
                    };
                    answers.insert(calendar.clone(), there);
                    if there {
                        store.removed(&calendar, &id)?;
                    }
                }
                Err(Failure::Net(Fault::Unknown | Fault::Expired)) => store.answered(&calendar, &id, None)?,
                // (Not an answer to the question: asked again next round.)
                Err(Failure::Net(Fault::Refused(n, why))) => tracing::warn!("asking for a missing event: {n} {why}"),
                Err(Failure::Net(Fault::Server(n))) if self.server.says_gone() => tracing::warn!("asking for a missing event: {n}"),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
