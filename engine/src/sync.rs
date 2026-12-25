//! One round with Google for one account: the person's own changes go
//! first, then its calendars are read, then what changed in each. A crash anywhere in it loses nothing, because each
//! answer is stored together with the token for the next one.
//!
//! When Google forgets a token, its guide says to empty the copy and read
//! everything again. Here everything is read again beside the copy, and
//! Google is asked about each thing that is missing. Only its word
//! removes something.

use jiff::{Timestamp, ToSpan as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    model::{CalId, text},
    net::{Api, Fault, escape},
    send::{self, Sender},
    store::{Page, Store, Trouble},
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

impl From<send::Failure> for Failure {
    fn from(f: send::Failure) -> Failure {
        match f {
            send::Failure::Net(f) => Failure::Net(f),
            send::Failure::Store(t) => Failure::Store(t),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Busy => f.write_str("another sync is running"),
            Failure::Net(e) => e.fmt(f),
            Failure::Store(e) => e.fmt(f),
        }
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
    Refused,
}

/// How an account's last round went, as every program of ours sees it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The last round that went well.
    pub synced: Option<i64>,
    pub why: Option<Why>,
    /// Google's words, or the network's.
    pub words: String,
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

/// A round for the account `api` is for, and its result written down. With `thorough`,
/// calendars Google wouldn't give before are asked for again. `stop` is
/// asked between requests.
pub fn round(store: &Store, api: &Api, now: i64, thorough: bool, stop: &dyn Fn() -> bool) -> Result<Report, Failure> {
    let address = &*api.address;
    let Some(_lock) = store.sync_lock(address)? else { return Err(Failure::Busy) };
    let (until, tries) = store.waits(address)?;
    if let Some(until) = until.filter(|u| *u > now) {
        return Err(Fault::Wait(Some(until - now)).into());
    }
    let was = store.news(i64::MAX)?.accounts.into_iter().find(|a| a.address == address).map(|a| State::read(&a.state)).unwrap_or_default();
    let done = Round { store, api, address, now, stop }.run(thorough);
    let state = match &done {
        Ok(_) => State { synced: Some(now), ..State::default() },
        // (Neither says anything about the account.)
        Err(Failure::Net(Fault::Stopped) | Failure::Busy | Failure::Store(_)) => return done,
        Err(Failure::Net(f)) => {
            let why = match f {
                Fault::SignIn => Why::SignIn,
                Fault::ApiOff(_) => Why::ApiOff,
                Fault::NotAllowed => Why::NotAllowed,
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
            State { synced: was.synced, why: Some(why), words: f.to_string(), until, project }
        }
    };
    store.set_waits(address, state.until, if state.why == Some(Why::Wait) { tries + 1 } else { 0 })?;
    store.set_state(address, &serde_json::to_value(&state).unwrap_or_default())?;
    done
}

struct Round<'a> {
    store: &'a Store,
    api: &'a Api,
    address: &'a str,
    now: i64,
    stop: &'a dyn Fn() -> bool,
}

/// A calendar's own refusal: the account is fine without it.
fn own_refusal(f: &Fault) -> bool {
    matches!(f, Fault::Unknown | Fault::Refused(400 | 403, _))
}

impl Round<'_> {
    fn get(&self, path: &str) -> Result<Value, Fault> {
        if (self.stop)() { Err(Fault::Stopped) } else { self.api.get(path) }
    }

    fn run(&self, thorough: bool) -> Result<Report, Failure> {
        let mut report = Report { sent: send::all(&Sender { store: self.store, api: self.api, now: self.now, stop: self.stop })?, ..Report::default() };
        let listed = self.list()?;
        self.settings()?;
        let all = self.store.calendars(self.address)?;
        report.calendars = all.len();
        let mut read: Vec<_> = all.into_iter().filter(|c| !c.closed || thorough || listed).collect();
        // The first time, these weeks come before the years around them.
        if read.iter().any(|c| c.token.is_none()) {
            let mut open = Vec::new();
            for c in read {
                if c.token.is_some() || self.guarded(&c.id, self.near(&c.id))? {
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
                self.store.set_closed(id, None)?;
                Ok(true)
            }
            Err(Failure::Net(f)) if own_refusal(&f) => {
                tracing::info!("a calendar can't be read: {f}");
                self.store.set_closed(id, Some(&f.to_string()))?;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// The account's calendars. True when they were read as a whole.
    fn list(&self) -> Result<bool, Failure> {
        let mut token = self.store.list_token(self.address)?;
        let (items, next) = loop {
            match self.pages("users/me/calendarList?maxResults=250&showHidden=true", token.as_deref()) {
                Err(Failure::Net(Fault::Expired)) if token.is_some() => token = None,
                other => break other?,
            }
        };
        self.store.keep_calendars(self.address, &items, Some(&next), token.is_none())?;
        for id in self.store.unconfirmed_calendars(self.address)? {
            match self.get(&format!("users/me/calendarList/{}", escape(&id.id))) {
                Ok(v) => self.store.calendar_answered(&id, Some(&v))?,
                Err(Fault::Unknown) => self.store.calendar_answered(&id, None)?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(token.is_none())
    }

    /// Every page of a short list, and the token for the next time.
    fn pages(&self, path: &str, token: Option<&str>) -> Result<(Vec<Value>, String), Failure> {
        let (mut items, mut page) = (Vec::new(), None::<String>);
        loop {
            let v = self.get(&with(path, token, page.as_deref()))?;
            items.extend(v.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
            match next(&v)? {
                Next::Page(p) => page = Some(p),
                Next::End(t) => return Ok((items, t)),
            }
        }
    }

    /// The first day of the week, 24 hours, the hours someone works and the
    /// like, once a day.
    fn settings(&self) -> Result<(), Failure> {
        let key = format!("settings {}", self.address);
        let old: Value = self.store.meta(&key)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if old.get("read").and_then(Value::as_i64).is_some_and(|r| (0..SETTINGS_EVERY).contains(&(self.now - r))) {
            return Ok(());
        }
        let v = self.get("users/me/settings?maxResults=250")?;
        let mut said: serde_json::Map<String, Value> =
            v.get("items").and_then(Value::as_array).into_iter().flatten().map(|s| (text(s, "id").to_owned(), s.get("value").cloned().unwrap_or_default())).collect();
        match self.get(&format!("calendars/{}?fields=timeZone,workingHours", escape(self.address))) {
            Ok(v) => _ = said.insert("main".into(), v),
            Err(f) if own_refusal(&f) => {}
            Err(f) => return Err(f.into()),
        }
        said.insert("read".into(), self.now.into());
        Ok(self.store.set_meta(&key, &Value::Object(said).to_string())?)
    }

    fn near(&self, id: &CalId) -> Result<(), Failure> {
        let at = |days: i64| {
            let t = Timestamp::from_second(self.now).unwrap_or_default().checked_add((days * 24).hours()).unwrap_or_default();
            escape(&t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        };
        let v = self.get(&format!("calendars/{}/events?maxResults=2500&timeMin={}&timeMax={}", escape(&id.id), at(-14), at(28)))?;
        let events = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(self.store.keep_page(id, &Page { events: &events, full: None, token: None })?)
    }

    /// What changed in a calendar, or all of it.
    fn events(&self, id: &CalId, token: Option<&str>, report: &mut Report) -> Result<(), Failure> {
        match self.read(id, token, report) {
            Err(Failure::Net(Fault::Expired)) if token.is_some() => {
                if id.id.ends_with(GOOGLES) {
                    let key = format!("whole {}", id.key());
                    if self.store.meta(&key)?.and_then(|s| s.parse::<i64>().ok()).is_some_and(|t| (0..GOOGLES_EVERY).contains(&(self.now - t))) {
                        return Ok(());
                    }
                    self.store.set_meta(&key, &self.now.to_string())?;
                }
                self.store.forget_token(id)?;
                self.read(id, None, report)
            }
            other => other,
        }
    }

    fn read(&self, id: &CalId, token: Option<&str>, report: &mut Report) -> Result<(), Failure> {
        let full = match token {
            None => Some(self.store.begin(id)?),
            Some(_) => None,
        };
        let path = format!("calendars/{}/events?maxResults=2500", escape(&id.id));
        let mut page = None::<String>;
        loop {
            let v = self.get(&with(&path, token, page.as_deref()))?;
            let events = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
            report.events += events.len();
            match next(&v)? {
                Next::Page(p) => {
                    self.store.keep_page(id, &Page { events: &events, full, token: None })?;
                    page = Some(p);
                }
                Next::End(t) => {
                    self.store.keep_page(id, &Page { events: &events, full, token: Some(&t) })?;
                    report.whole += usize::from(full.is_some());
                    return Ok(());
                }
            }
        }
    }

    /// What a full read left out is asked for, one by one.
    fn confirm(&self) -> Result<(), Failure> {
        for (calendar, id) in self.store.unconfirmed(self.address, MOST_ASKED)? {
            match self.get(&format!("calendars/{}/events/{}", escape(&calendar.id), escape(&id))) {
                Ok(v) => self.store.answered(&calendar, &id, Some(&v))?,
                Err(Fault::Unknown | Fault::Expired) => self.store.answered(&calendar, &id, None)?,
                // (Not an answer to the question: asked again next round.)
                Err(Fault::Refused(n, why)) => tracing::warn!("asking for a missing event: {n} {why}"),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

fn with(path: &str, token: Option<&str>, page: Option<&str>) -> String {
    let mut path = path.to_owned();
    if let Some(t) = token {
        path.push_str(&format!("&syncToken={}", escape(t)));
    }
    if let Some(p) = page {
        path.push_str(&format!("&pageToken={}", escape(p)));
    }
    path
}

enum Next {
    Page(String),
    End(String),
}

/// What follows a page. One of the two is always there: without either,
/// what was read may not be all there is.
fn next(v: &Value) -> Result<Next, Fault> {
    let some = |k: &str| Some(text(v, k)).filter(|s| !s.is_empty()).map(str::to_owned);
    some("nextPageToken").map(Next::Page).or_else(|| some("nextSyncToken").map(Next::End)).ok_or_else(|| Fault::Unreachable("an answer without its end".into()))
}
