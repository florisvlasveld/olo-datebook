//! The copy of all accounts on this computer: one SQLite file, which the
//! window, the service and the command line all use.
//!
//! Every write is one transaction, flushed to the disk before it returns.
//! Nothing in here is removed because a server left it out of an answer:
//! only when it says that it was cancelled or deleted.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use jiff::{civil::Date, tz::TimeZone};
use olo_calendar::event::zone;
use olo_sync::Mutex;
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::{
    Book, clock, many,
    model::{CalId, Event, Id, text, yes},
    near,
    queue::{self, Waiting, lay_list},
    server::Part,
    texts::Text,
};

/// The version of this file's format.
const FORMAT: i64 = 2;

/// Why the copy couldn't be read or written.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// A newer version of the app wrote this file.
    Newer,
    DiskFull,
    Other(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Newer => f.write_str("a newer version of Datebook made this copy"),
            Trouble::DiskFull => f.write_str("the disk is full"),
            Trouble::Other(e) => f.write_str(e),
        }
    }
}

impl From<rusqlite::Error> for Trouble {
    fn from(e: rusqlite::Error) -> Trouble {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Trouble::DiskFull,
            _ => Trouble::Other(e.to_string()),
        }
    }
}

impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Trouble {
        if e.kind() == std::io::ErrorKind::StorageFull { Trouble::DiskFull } else { Trouble::Other(e.to_string()) }
    }
}

type Result<T> = std::result::Result<T, Trouble>;

/// How sure we are of a calendar or an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Known,
    /// A full answer left it out. It stays as it was while Google is
    /// asked about it.
    Unconfirmed,
    /// Google doesn't know it and never said it was cancelled. It is
    /// kept, out of the week.
    Missing,
    /// Google said it was cancelled or deleted. Its row stays, so that a
    /// window learns of it.
    Gone,
}

impl Standing {
    pub(crate) fn from_code(n: i64) -> Standing {
        [Standing::Known, Standing::Unconfirmed, Standing::Missing].get(n as usize).copied().unwrap_or(Standing::Gone)
    }

    /// Whether it belongs in the window.
    pub fn shows(self) -> bool {
        matches!(self, Standing::Known | Standing::Unconfirmed)
    }
}

#[derive(Debug, Clone)]
pub struct AccountRow {
    pub address: String,
    /// The person's own name for it.
    pub name: String,
    /// How the last round went: see [`crate::sync::State`].
    pub state: Value,
}

#[derive(Debug, Clone)]
pub struct CalendarRow {
    pub id: CalId,
    pub json: Value,
    /// Datebook's own settings for it.
    pub own: Value,
    pub standing: Standing,
    /// Google won't give its events, and this is why.
    pub closed: Option<String>,
    /// Its events have been read to the end at least once.
    pub read: bool,
}

/// Google's words about an event, as the file has them until someone
/// reads them.
#[derive(Debug, Clone)]
pub enum Words {
    Raw(Box<str>),
    Read(Value),
}

impl Words {
    pub fn read(&self) -> Cow<'_, Value> {
        match self {
            Words::Raw(s) => Cow::Owned(serde_json::from_str(s).unwrap_or(Value::Null)),
            Words::Read(v) => Cow::Borrowed(v),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EventRow {
    pub calendar: CalId,
    pub id: String,
    pub json: Words,
    pub standing: Standing,
}

/// What a window learns of an event.
#[derive(Debug, Clone)]
pub struct Told {
    pub calendar: CalId,
    pub id: Id,
    pub standing: Standing,
    /// None: what Google sent has no time.
    pub event: Option<Arc<Event>>,
}

impl EventRow {
    /// `home` is the zone of its calendar.
    pub fn told(&self, home: Option<&TimeZone>) -> Told {
        let event = Event::read(&self.calendar, &self.json.read(), home).map(Arc::new);
        Told { calendar: self.calendar.clone(), id: event.as_ref().map_or_else(|| self.id.as_str().into(), |e| e.id.clone()), standing: self.standing, event }
    }
}

/// The days of a series that last longer than this, in seconds, matter for
/// longer than they seem to.
pub(crate) const SHORT: i64 = 2 * 24 * 3600;

/// So many events are in memory as Google's words at a time. (An account
/// can have a hundred thousand, and those are four times as large.)
const AT_ONCE: usize = 4000;

/// What a window reads: what changed since it last looked.
#[derive(Debug, Default)]
pub struct News {
    pub change: i64,
    pub accounts: Vec<AccountRow>,
    pub calendars: Vec<CalendarRow>,
    pub events: Vec<Told>,
    /// Every change that Google doesn't have yet.
    pub waiting: Vec<Waiting>,
    pub meta: HashMap<String, String>,
    /// Of the events before this day some may lack. None: these are all.
    pub since: Option<Date>,
}

/// A calendar whose events are to be read.
#[derive(Debug, Clone, PartialEq)]
pub struct ToRead {
    pub id: CalId,
    /// None: it hasn't been read to the end yet.
    pub token: Option<String>,
    /// Google wouldn't give its events last time.
    pub closed: bool,
}

/// A page of a calendar's events, on its way into the store.
pub struct Page<'a> {
    pub events: &'a [Value],
    /// The number of the full read this is part of. None: only what
    /// changed.
    pub full: Option<i64>,
    /// On the last page: the token for the next time.
    pub token: Option<&'a str>,
}

pub struct Store {
    pub folder: PathBuf,
    db: Mutex<Connection>,
}

/// The events that changed after `since`, a calendar's together.
fn walk(t: &Transaction, since: i64, each: &mut dyn FnMut(Vec<EventRow>)) -> Result<()> {
    // (Left to itself SQLite goes through all of them for the order.)
    let by = if since > 0 { "INDEXED BY events_change" } else { "" };
    let mut rows = t.prepare_cached(&format!("SELECT account, calendar, id, json, standing FROM events {by} WHERE change > ?1 ORDER BY account, calendar"))?;
    // (One ID for a calendar's thousands of events.)
    let mut last: Option<CalId> = None;
    let mut some = Vec::new();
    let mut found = rows.query([since])?;
    while let Some(r) = found.next()? {
        let (account, id) = (r.get_ref(0)?.as_str().unwrap_or(""), r.get_ref(1)?.as_str().unwrap_or(""));
        let calendar = match &last {
            Some(c) if &*c.account == account && &*c.id == id => c.clone(),
            _ => last.insert(CalId::new(account, id)).clone(),
        };
        some.push(EventRow { calendar, id: r.get(2)?, json: Words::Raw(r.get_ref(3)?.as_str().unwrap_or("").into()), standing: Standing::from_code(r.get(4)?) });
        if some.len() == AT_ONCE {
            each(std::mem::take(&mut some));
        }
    }
    each(some);
    Ok(())
}

/// Everything that changed after `since`. `kept`: what was put together
/// before stands for the events until its own change.
fn look(t: &Transaction, since: i64, kept: Option<near::Kept>) -> Result<News> {
    let mut news = News::default();
    let mut rows = t.prepare_cached("SELECT key, value FROM meta")?;
    for r in rows.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (k, v) = r?;
        news.meta.insert(k, v);
    }
    news.change = news.meta.get("change").and_then(|c| c.parse().ok()).unwrap_or(0);
    let read = |s: String| serde_json::from_str(&s).unwrap_or(Value::Null);
    let mut rows = t.prepare_cached("SELECT address, name, state FROM accounts")?;
    for r in rows.query_map([], |r| Ok(AccountRow { address: r.get(0)?, name: r.get(1)?, state: read(r.get(2)?) }))? {
        news.accounts.push(r?);
    }
    let (changed, waiting) = queue::news(t, if news.change == since { i64::MAX } else { since })?;
    news.waiting = waiting;
    if news.change == since {
        return Ok(news);
    }
    let mut rows = t.prepare_cached("SELECT account, id, json, own, standing, closed, token IS NOT NULL FROM calendars WHERE change > ?1")?;
    let calendar = |r: &rusqlite::Row| {
        Ok(CalendarRow {
            id: CalId::new(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?),
            json: read(r.get(2)?),
            own: read(r.get(3)?),
            standing: Standing::from_code(r.get(4)?),
            closed: r.get(5)?,
            read: r.get(6)?,
        })
    };
    for r in rows.query_map([since], calendar)? {
        let mut r = r?;
        lay_list(&news.waiting, &r.id, &mut r.json);
        news.calendars.push(r);
    }
    let mut homes: HashMap<CalId, TimeZone> = HashMap::new();
    let mut rows = t.prepare_cached("SELECT account, id, json_extract(json, '$.timeZone') FROM calendars")?;
    for r in rows.query_map([], |r| Ok((CalId::new(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?), r.get::<_, Option<String>>(2)?)))? {
        let (id, name) = r?;
        homes.extend(name.and_then(|n| zone(&n)).map(|z| (id, z)));
    }
    let told = |r: EventRow| r.told(homes.get(&r.calendar));
    let changed: Vec<Told> = changed.into_iter().map(told).collect();
    if let Some(k) = kept {
        news.since = Some(k.since);
        news.events = many::each(k.events, told);
        let old = news.events.len();
        walk(t, k.change, &mut |some| news.events.extend(many::each(some, told)))?;
        let more = beside(t, &news.events, old, &changed)?;
        news.events.extend(more.into_iter().map(told));
    } else {
        walk(t, since, &mut |some| news.events.extend(many::each(some, told)))?;
    }
    // (After Google's own: the last word on an event is the one with
    // the person's changes in it.)
    news.events.extend(changed);
    Ok(news)
}

/// What events of which only some are read need from the others. The first
/// `old` were put together with all that they need.
fn beside(t: &Transaction, events: &[Told], old: usize, changed: &[Told]) -> Result<Vec<EventRow>> {
    let here: HashSet<(&CalId, &str)> = events.iter().map(|e| (&e.calendar, &*e.id)).collect();
    let new = || events[old..].iter().chain(changed);
    let mut out = Vec::new();
    // A day of a series that is over can be moved to a later one. Without
    // the series it would look like an event of its own, and show even
    // when the series was deleted.
    let of = |e: &Told| Some((e.calendar.clone(), e.event.as_ref()?.series.clone()?));
    let lacks: BTreeSet<_> = new().filter_map(of).filter(|(c, s)| !here.contains(&(c, &**s))).collect();
    let mut one = t.prepare_cached("SELECT id, json, standing FROM events WHERE account=?1 AND calendar=?2 AND id=?3")?;
    // A day of a series can last for weeks: one that was cancelled long ago
    // would still show. (All days have the ID of the series before their
    // own.)
    let long: BTreeSet<_> = new().filter(|e| e.event.as_ref().is_some_and(|e| !e.repeat.is_empty() && e.lasts() > SHORT)).map(|e| (e.calendar.clone(), e.id.clone())).collect();
    let mut days = t.prepare_cached("SELECT id, json, standing FROM events WHERE account=?1 AND calendar=?2 AND id>?3||'_' AND id<?3||'`'")?;
    for (rows, of) in [(&mut one, lacks), (&mut days, long)] {
        for (calendar, id) in of {
            let row = |r: &rusqlite::Row| Ok(EventRow { calendar: calendar.clone(), id: r.get(0)?, json: Words::Raw(r.get::<_, String>(1)?.into()), standing: Standing::from_code(r.get(2)?) });
            for r in rows.query_map(params![&*calendar.account, &*calendar.id, &*id], row)? {
                out.push(r?);
            }
        }
    }
    Ok(out)
}

impl Store {
    /// The copy in this folder, made when there is none. The folder is
    /// readable by this person alone.
    pub fn open(folder: &Path) -> Result<Store> {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        // One program at a time from here: SQLite waits for nobody when it
        // begins to share a file, so of the window and the service that
        // open a new one together, one would be told that it is locked.
        let turn = std::fs::File::create(folder.join("copy.lock"))?;
        turn.lock()?;
        let path = folder.join("copy.db");
        let db = Connection::open(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        db.busy_timeout(Duration::from_secs(10))?;
        let format: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if format > FORMAT {
            return Err(Trouble::Newer);
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        if format < FORMAT {
            let new = db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))? == 0;
            if !new {
                // The file as it was, next to it, before it is converted.
                db.execute("VACUUM INTO ?1", [folder.join(format!("copy-{format}.db")).to_string_lossy()])?;
            }
            db.execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS accounts(address TEXT PRIMARY KEY, name TEXT NOT NULL DEFAULT '', state TEXT NOT NULL DEFAULT '{{}}', token TEXT, wait_until INTEGER, tries INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS calendars(account TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, own TEXT NOT NULL DEFAULT '{{}}', standing INTEGER NOT NULL, closed TEXT, token TEXT, reading INTEGER NOT NULL DEFAULT 0, seen INTEGER NOT NULL DEFAULT 0, change INTEGER NOT NULL, PRIMARY KEY(account, id)) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS events(account TEXT NOT NULL, calendar TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, standing INTEGER NOT NULL, seen INTEGER NOT NULL DEFAULT 0, change INTEGER NOT NULL, PRIMARY KEY(account, calendar, id)) WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS events_change ON events(change);
                 CREATE TABLE IF NOT EXISTS rang(key TEXT PRIMARY KEY, shown INTEGER NOT NULL, until INTEGER) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS changes(n INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, json TEXT NOT NULL, needs INTEGER, tries INTEGER NOT NULL DEFAULT 0, held INTEGER NOT NULL DEFAULT 0, why TEXT NOT NULL DEFAULT '');
                 CREATE TABLE IF NOT EXISTS touched(account TEXT NOT NULL, calendar TEXT NOT NULL, event TEXT NOT NULL, change INTEGER NOT NULL, PRIMARY KEY(account, calendar, event)) WITHOUT ROWID;
                 PRAGMA user_version={FORMAT};
                 COMMIT;"
            ))?;
        }
        Ok(Store { folder: folder.to_owned(), db: Mutex::new(db) })
    }

    /// One write: all of it or none, and other programs told. `work` says
    /// whether it altered something a window shows.
    pub(crate) fn write<T>(&self, work: impl FnOnce(&Transaction, i64) -> Result<(T, bool)>) -> Result<T> {
        let (out, told) = {
            let mut db = self.db.lock().unwrap();
            let t = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let change = meta(&t, "change")?.and_then(|c| c.parse::<i64>().ok()).unwrap_or(0) + 1;
            let (out, told) = work(&t, change)?;
            if told {
                set_meta(&t, "change", &change.to_string())?;
            }
            t.commit()?;
            (out, told)
        };
        // (Who watches this file reads what changed. Failing to touch it
        // only makes them later.)
        if told && let Err(e) = std::fs::write(self.marker(), b"") {
            tracing::warn!("couldn't touch {}: {e}", self.marker().display());
        }
        Ok(out)
    }

    /// One look at the file, all of it from one moment.
    pub(crate) fn read<T>(&self, work: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut db = self.db.lock().unwrap();
        let t = db.transaction()?;
        work(&t)
    }

    /// The file that is touched after each write a window shows.
    pub fn marker(&self) -> PathBuf {
        self.folder.join("changed")
    }

    /// Only one program syncs an account at a time. None: another one is
    /// at it, and what it learns arrives through the file.
    pub fn sync_lock(&self, address: &str) -> Result<Option<File>> {
        let name: String = address.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '@') { c } else { '_' }).collect();
        let f = File::options().create(true).truncate(false).write(true).open(self.folder.join(format!("sync-{name}.lock")))?;
        match f.try_lock() {
            Ok(()) => Ok(Some(f)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        meta(&self.db.lock().unwrap().unchecked_transaction()?, key)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.write(|t, _| Ok(((), set_meta(t, key, value)?)))
    }

    /// Everything that changed after `since`, read at one moment.
    /// Accounts and settings are few and come whole.
    pub fn news(&self, since: i64) -> Result<News> {
        let mut db = self.db.lock().unwrap();
        look(&db.transaction()?, since, None)
    }

    /// What [`Store::keep_near`] put together, brought up to date: all
    /// accounts and calendars, and the events from a day on. It takes a
    /// moment, however many events there are. None: nothing was kept.
    pub fn near(&self) -> Result<Option<News>> {
        let mut db = self.db.lock().unwrap();
        let t = db.transaction()?;
        let Some(kept) = near::read(&t)? else { return Ok(None) };
        look(&t, 0, Some(kept)).map(Some)
    }

    /// Keeps what matters from this day on together, for the next program
    /// that has no time to read all of it. `book` has everything. Nothing
    /// happens while what was kept still does.
    pub fn keep_near(&self, book: &Book, from: Date) -> Result<()> {
        let rows = {
            let mut db = self.db.lock().unwrap();
            let t = db.transaction()?;
            if near::serves(&t, from)? {
                return Ok(());
            }
            near::pack(&t, book, from)?
        };
        self.write(|t, _| Ok((near::write(t, from, book.read_to(), &rows)?, false)))
    }

    /// Google's own words about every event, some thousands at a time.
    pub fn every_event(&self, each: &mut dyn FnMut(Vec<EventRow>)) -> Result<()> {
        self.read(|t| walk(t, 0, each))
    }

    // Accounts.

    fn account(t: &Transaction, address: &str) -> Result<()> {
        t.prepare_cached("INSERT INTO accounts(address) VALUES(?1) ON CONFLICT DO NOTHING")?.execute([address])?;
        Ok(())
    }

    pub fn name_account(&self, address: &str, name: &str) -> Result<()> {
        self.write(|t, _| {
            Self::account(t, address)?;
            Ok(((), t.execute("UPDATE accounts SET name=?2 WHERE address=?1 AND name<>?2", params![address, name.trim()])? > 0))
        })
    }

    pub fn set_state(&self, address: &str, state: &Value) -> Result<()> {
        self.write(|t, _| {
            Self::account(t, address)?;
            // (When it last went well changes every minute, and that alone
            // is nothing to wake a window for.)
            let seen = |v: &Value| {
                let mut v = v.clone();
                v.as_object_mut().map(|o| o.remove("synced"));
                v
            };
            let was: String = t.query_row("SELECT state FROM accounts WHERE address=?1", [address], |r| r.get(0))?;
            t.execute("UPDATE accounts SET state=?2 WHERE address=?1", params![address, state.to_string()])?;
            Ok(((), seen(&serde_json::from_str(&was).unwrap_or_default()) != seen(state)))
        })
    }

    /// Nothing is asked for this account before then, and how often in a
    /// row it went wrong.
    pub fn waits(&self, address: &str) -> Result<(Option<i64>, i64)> {
        let db = self.db.lock().unwrap();
        Ok(db.query_row("SELECT wait_until, tries FROM accounts WHERE address=?1", [address], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.unwrap_or((None, 0)))
    }

    pub fn set_waits(&self, address: &str, until: Option<i64>, tries: i64) -> Result<()> {
        self.write(|t, _| {
            Self::account(t, address)?;
            t.execute("UPDATE accounts SET wait_until=?2, tries=?3 WHERE address=?1", params![address, until, tries])?;
            Ok(((), false))
        })
    }

    // Calendars.

    pub fn list_token(&self, address: &str) -> Result<Option<String>> {
        let db = self.db.lock().unwrap();
        Ok(db.query_row("SELECT token FROM accounts WHERE address=?1", [address], |r| r.get(0)).optional()?.flatten())
    }

    /// What Google said of an account's calendars, and the token for the
    /// next time. With `whole`, these are all there are: one that isn't
    /// among them has to be asked about.
    pub fn keep_calendars(&self, address: &str, items: &[Value], token: Option<&str>, whole: bool) -> Result<()> {
        self.write(|t, change| {
            Self::account(t, address)?;
            let mut told = false;
            for v in items {
                told |= keep_calendar(t, change, address, text(v, "id"), v)?;
            }
            if whole {
                let there: Vec<&str> = items.iter().map(|v| text(v, "id")).collect();
                let mut rows = t.prepare("SELECT id FROM calendars WHERE account=?1 AND standing=0")?;
                let known: Vec<String> = rows.query_map([address], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
                for id in known.iter().filter(|id| !there.contains(&id.as_str())) {
                    told |= t.execute("UPDATE calendars SET standing=1, change=?3 WHERE account=?1 AND id=?2", params![address, id, change])? > 0;
                }
            }
            t.execute("UPDATE accounts SET token=?2 WHERE address=?1", params![address, token])?;
            Ok(((), told))
        })
    }

    /// Google's answer about one calendar that a full list left out. None:
    /// it doesn't know it.
    pub fn calendar_answered(&self, id: &CalId, said: Option<&Value>) -> Result<()> {
        self.write(|t, change| {
            Ok(match said {
                Some(v) => {
                    t.execute("UPDATE calendars SET standing=0 WHERE account=?1 AND id=?2", params![&*id.account, &*id.id])?;
                    keep_calendar(t, change, &id.account, &id.id, v)?;
                    ((), true)
                }
                None => ((), t.execute("UPDATE calendars SET standing=2, change=?3 WHERE account=?1 AND id=?2", params![&*id.account, &*id.id, change])? > 0),
            })
        })
    }

    pub fn unconfirmed_calendars(&self, address: &str) -> Result<Vec<CalId>> {
        let db = self.db.lock().unwrap();
        let mut rows = db.prepare_cached("SELECT id FROM calendars WHERE account=?1 AND standing=1")?;
        let found = rows.query_map([address], |r| Ok(CalId::new(address, &r.get::<_, String>(0)?)))?;
        Ok(found.collect::<std::result::Result<_, _>>()?)
    }

    /// An account's calendars whose events are read: the main one first,
    /// then those that are ticked. One that was taken out of the list on
    /// the web isn't read.
    pub fn calendars(&self, address: &str) -> Result<Vec<ToRead>> {
        let db = self.db.lock().unwrap();
        let mut rows = db.prepare_cached("SELECT id, token, json, closed IS NOT NULL FROM calendars WHERE account=?1 AND standing<=1")?;
        let mut found = Vec::new();
        for r in rows.query_map([address], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get::<_, String>(2)?, r.get(3)?)))? {
            let (id, token, json, closed) = r?;
            let v: Value = serde_json::from_str(&json).unwrap_or_default();
            if !yes(&v, "hidden") {
                found.push(((!yes(&v, "primary"), !yes(&v, "selected"), id.clone()), ToRead { id: CalId::new(address, &id), token, closed }));
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(found.into_iter().map(|(_, r)| r).collect())
    }

    /// One of Datebook's own settings for a calendar.
    pub fn set_own(&self, id: &CalId, key: &str, value: Value) -> Result<()> {
        self.write(|t, change| {
            let own: Option<String> = t.query_row("SELECT own FROM calendars WHERE account=?1 AND id=?2", [&*id.account, &*id.id], |r| r.get(0)).optional()?;
            let Some(own) = own else { return Ok(((), false)) };
            let mut own: Value = serde_json::from_str(&own).unwrap_or_else(|_| json!({}));
            own[key] = value;
            t.execute("UPDATE calendars SET own=?3, change=?4 WHERE account=?1 AND id=?2", params![&*id.account, &*id.id, own.to_string(), change])?;
            Ok(((), true))
        })
    }

    /// Google won't give this calendar's events (or does again).
    pub fn set_closed(&self, id: &CalId, why: Option<&str>) -> Result<()> {
        self.write(|t, change| Ok(((), t.execute("UPDATE calendars SET closed=?3, change=?4 WHERE account=?1 AND id=?2 AND closed IS NOT ?3", params![&*id.account, &*id.id, why, change])? > 0)))
    }

    // Events.

    /// A full read of a calendar begins. What it brings gets this number,
    /// and what doesn't have it at the end was left out.
    pub fn begin(&self, id: &CalId) -> Result<i64> {
        self.write(|t, _| {
            t.execute("UPDATE calendars SET reading=reading+1 WHERE account=?1 AND id=?2", [&*id.account, &*id.id])?;
            let n = t.query_row("SELECT reading FROM calendars WHERE account=?1 AND id=?2", [&*id.account, &*id.id], |r| r.get(0))?;
            Ok((n, false))
        })
    }

    /// Google no longer takes this calendar's token. Its events stay.
    pub fn forget_token(&self, id: &CalId) -> Result<()> {
        self.write(|t, _| {
            t.execute("UPDATE calendars SET token=NULL WHERE account=?1 AND id=?2", [&*id.account, &*id.id])?;
            Ok(((), false))
        })
    }

    pub fn keep_page(&self, id: &CalId, page: &Page) -> Result<()> {
        self.keep(id, page, &Part::default())
    }

    /// Part of an answer, in one write. `full` is the number of the full read
    /// that it belongs to. A text and all that is in it go together.
    pub fn keep_part(&self, id: &CalId, part: &Part, full: Option<i64>) -> Result<()> {
        self.keep(id, &Page { events: &part.events, full, token: part.token.as_deref() }, part)
    }

    fn keep(&self, id: &CalId, page: &Page, part: &Part) -> Result<()> {
        self.write(|t, change| {
            let mut told = false;
            for v in page.events {
                told |= keep_event(t, change, id, v, page.full)?;
            }
            told |= keep_texts(t, change, id, &part.texts, page.full)?;
            if has_texts(t)? {
                for address in &part.same {
                    confirm_text(t, id, address, page.full)?;
                }
                for address in &part.gone {
                    told |= drop_text(t, change, id, address)?;
                }
            }
            if let Some(token) = page.token {
                if let Some(n) = page.full {
                    told |= t.execute(
                        "UPDATE events SET standing=1, change=?4 WHERE account=?1 AND calendar=?2 AND standing=0 AND seen<?3",
                        params![&*id.account, &*id.id, n, change],
                    )? > 0;
                }
                let first = t.query_row("SELECT token IS NULL FROM calendars WHERE account=?1 AND id=?2", [&*id.account, &*id.id], |r| r.get::<_, bool>(0))?;
                t.execute("UPDATE calendars SET token=?3 WHERE account=?1 AND id=?2", params![&*id.account, &*id.id, token])?;
                if first {
                    // (The window says how far a first read is.)
                    t.execute("UPDATE calendars SET change=?3 WHERE account=?1 AND id=?2", params![&*id.account, &*id.id, change])?;
                    told = true;
                }
            }
            Ok(((), told))
        })
    }

    /// Events a full read left out, still to be asked about.
    pub fn unconfirmed(&self, address: &str, most: usize) -> Result<Vec<(CalId, String)>> {
        let db = self.db.lock().unwrap();
        let mut rows = db.prepare_cached("SELECT calendar, id FROM events WHERE account=?1 AND standing=1 LIMIT ?2")?;
        let found = rows.query_map(params![address, most as i64], |r| Ok((CalId::new(address, &r.get::<_, String>(0)?), r.get(1)?)))?;
        Ok(found.collect::<std::result::Result<_, _>>()?)
    }

    /// Google's answer about one event. None: it doesn't know it.
    pub fn answered(&self, calendar: &CalId, id: &str, said: Option<&Value>) -> Result<()> {
        self.write(|t, change| {
            Ok(match said {
                Some(v) => {
                    // (Known again, so that the same words count as news.)
                    t.execute("UPDATE events SET standing=0, change=?4 WHERE account=?1 AND calendar=?2 AND id=?3", params![&*calendar.account, &*calendar.id, id, change])?;
                    keep_event(t, change, calendar, v, None)?;
                    ((), true)
                }
                None => ((), t.execute("UPDATE events SET standing=2, change=?4 WHERE account=?1 AND calendar=?2 AND id=?3", params![&*calendar.account, &*calendar.id, id, change])? > 0),
            })
        })
    }

    /// The server's word that an event isn't there any more, with its changed
    /// days.
    pub fn removed(&self, calendar: &CalId, id: &str) -> Result<()> {
        self.write(|t, change| Ok(((), drop_event(t, change, calendar, id)?)))
    }

    // Texts, of servers that have each event as one.

    /// The addresses of a calendar's events, each with the sign of the version
    /// that is here.
    pub fn etags(&self, calendar: &CalId) -> Result<HashMap<String, String>> {
        self.read(|t| {
            if !has_texts(t)? {
                return Ok(HashMap::new());
            }
            let mut rows = t.prepare_cached("SELECT address, etag FROM texts WHERE account=?1 AND calendar=?2 AND etag<>''")?;
            let found = rows.query_map([&*calendar.account, &*calendar.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(found.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Where an event is, or the series that it is a day of.
    pub fn address(&self, calendar: &CalId, event: &str) -> Result<Option<String>> {
        self.read(|t| address_of(t, calendar, event))
    }

    /// The text of an event, or of the series that it is a day of. One that
    /// was removed is here as it was last.
    pub(crate) fn text(&self, calendar: &CalId, event: &str) -> Result<Option<Text>> {
        self.read(|t| {
            let Some(address) = address_of(t, calendar, event)? else { return Ok(None) };
            let row: Option<(String, String)> = t
                .prepare_cached("SELECT etag, text FROM texts WHERE account=?1 AND calendar=?2 AND address=?3")?
                .query_row([&*calendar.account, &*calendar.id, &address], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            Ok(row.map(|(etag, text)| Text::new(&address, &etag, text, &[], clock::now().time_zone())))
        })
    }

    /// What a day of a series said before Datebook took it out of the text.
    pub(crate) fn taken(&self, calendar: &CalId, event: &str) -> Result<Option<String>> {
        self.read(|t| {
            if !has_table(t, "taken")? {
                return Ok(None);
            }
            Ok(t.prepare_cached("SELECT text FROM taken WHERE account=?1 AND calendar=?2 AND id=?3")?.query_row([&*calendar.account, &*calendar.id, event], |r| r.get(0)).optional()?)
        })
    }

    // Reminders.

    /// What was shown, and until when it is put off, if it is.
    pub fn rang(&self) -> Result<HashMap<String, Option<i64>>> {
        let db = self.db.lock().unwrap();
        let mut rows = db.prepare_cached("SELECT key, until FROM rang")?;
        let found = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(found.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_rang(&self, keys: &[(String, Option<i64>)], now: i64) -> Result<()> {
        self.write(|t, _| {
            for (key, until) in keys {
                t.execute("INSERT INTO rang(key, shown, until) VALUES(?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET shown=?2, until=?3", params![key, now, until])?;
            }
            // (A reminder is four weeks before its event at most.)
            t.execute("DELETE FROM rang WHERE shown < ?1 AND (until IS NULL OR until < ?1)", [now - 60 * 24 * 3600])?;
            Ok(((), true))
        })
    }
}

fn meta(t: &Transaction, key: &str) -> Result<Option<String>> {
    Ok(t.prepare_cached("SELECT value FROM meta WHERE key=?1")?.query_row([key], |r| r.get(0)).optional()?)
}

/// Whether it was something else before.
fn set_meta(t: &Transaction, key: &str, value: &str) -> Result<bool> {
    Ok(t.prepare_cached("INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=?2 WHERE value<>?2")?.execute([key, value])? > 0)
}

pub(crate) fn keep_calendar(t: &Transaction, change: i64, address: &str, id: &str, v: &Value) -> Result<bool> {
    if id.is_empty() {
        return Ok(false);
    }
    if yes(v, "deleted") {
        return Ok(t.execute("UPDATE calendars SET standing=3, change=?3 WHERE account=?1 AND id=?2 AND standing<>3", params![address, id, change])? > 0);
    }
    let n = t.execute(
        "INSERT INTO calendars(account, id, json, standing, change) VALUES(?1, ?2, ?3, 0, ?4)
         ON CONFLICT(account, id) DO UPDATE SET json=?3, standing=0, change=?4 WHERE json<>?3 OR standing<>0",
        params![address, id, v.to_string(), change],
    )?;
    Ok(n > 0)
}

/// One event of Google's. A cancelled day of a series is kept, because
/// the series would show it. Another cancelled event is gone.
pub(crate) fn keep_event(t: &Transaction, change: i64, calendar: &CalId, v: &Value, seen: Option<i64>) -> Result<bool> {
    let id = text(v, "id");
    if id.is_empty() {
        return Ok(false);
    }
    let day = v.get("recurringEventId").is_some() && v.get("originalStartTime").is_some();
    let standing = if text(v, "status") == "cancelled" && !day { 3 } else { 0 };
    let json = v.to_string();
    let old: Option<(String, i64)> = t
        .prepare_cached("SELECT json, standing FROM events WHERE account=?1 AND calendar=?2 AND id=?3")?
        .query_row(params![&*calendar.account, &*calendar.id, id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    match old {
        // (An event cancelled before it was ever here.)
        None if standing == 3 => Ok(false),
        Some((was, s)) if s == standing && (was == json || standing == 3) => {
            if let Some(n) = seen {
                t.prepare_cached("UPDATE events SET seen=?4 WHERE account=?1 AND calendar=?2 AND id=?3")?.execute(params![&*calendar.account, &*calendar.id, id, n])?;
            }
            Ok(false)
        }
        _ => {
            t.prepare_cached(
                "INSERT INTO events(account, calendar, id, json, standing, seen, change) VALUES(?1, ?2, ?3, ?4, ?5, coalesce(?6, 0), ?7)
                 ON CONFLICT(account, calendar, id) DO UPDATE SET json=?4, standing=?5, seen=coalesce(?6, seen), change=?7",
            )?
            .execute(params![&*calendar.account, &*calendar.id, id, json, standing, seen, change])?;
            Ok(true)
        }
    }
}

fn has_table(t: &Transaction, name: &str) -> Result<bool> {
    Ok(t.prepare_cached("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1")?.query_row([name], |r| r.get::<_, i64>(0))? > 0)
}

fn has_texts(t: &Transaction) -> Result<bool> {
    has_table(t, "texts")
}

pub(crate) fn keep_texts(t: &Transaction, change: i64, calendar: &CalId, texts: &[Text], seen: Option<i64>) -> Result<bool> {
    if !texts.is_empty() {
        make_texts(t)?;
    }
    let mut told = false;
    for text in texts {
        told |= keep_text(t, change, calendar, text, seen)?;
    }
    Ok(told)
}

/// Keeps what days of a series said, for undo. After a month nobody undoes
/// that any more.
pub(crate) fn keep_taken(t: &Transaction, calendar: &CalId, days: &[(String, String)]) -> Result<()> {
    if days.is_empty() {
        return Ok(());
    }
    t.execute_batch("CREATE TABLE IF NOT EXISTS taken(account TEXT NOT NULL, calendar TEXT NOT NULL, id TEXT NOT NULL, text TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(account, calendar, id))")?;
    let now = clock::seconds();
    t.execute("DELETE FROM taken WHERE at < ?1", [now - 30 * 24 * 3600])?;
    for (id, text) in days {
        t.execute("INSERT OR REPLACE INTO taken(account, calendar, id, text, at) VALUES(?1, ?2, ?3, ?4, ?5)", params![&*calendar.account, &*calendar.id, id, text, now])?;
    }
    Ok(())
}

/// An event isn't there any more, with its changed days.
pub(crate) fn drop_event(t: &Transaction, change: i64, calendar: &CalId, id: &str) -> Result<bool> {
    match address_of(t, calendar, id)? {
        Some(address) => drop_text(t, change, calendar, &address),
        None => drop_events(t, change, calendar, id, &[]),
    }
}

/// Made when it is first needed, so that an older Datebook can still open the
/// copy. An event that was removed keeps its text, without an etag.
fn make_texts(t: &Transaction) -> Result<()> {
    Ok(t.execute_batch(
        "CREATE TABLE IF NOT EXISTS texts(n INTEGER PRIMARY KEY, account TEXT NOT NULL, calendar TEXT NOT NULL, address TEXT NOT NULL, etag TEXT NOT NULL, id TEXT NOT NULL, text TEXT NOT NULL);
         CREATE UNIQUE INDEX IF NOT EXISTS texts_address ON texts(account, calendar, address);
         CREATE INDEX IF NOT EXISTS texts_id ON texts(account, calendar, id);",
    )?)
}

fn address_of(t: &Transaction, calendar: &CalId, event: &str) -> Result<Option<String>> {
    if !has_texts(t)? {
        return Ok(None);
    }
    // (A day has the ID of its series before its own.)
    let id = event.split('_').next().unwrap_or(event);
    Ok(t.prepare_cached("SELECT address FROM texts WHERE account=?1 AND calendar=?2 AND id=?3")?.query_row([&*calendar.account, &*calendar.id, id], |r| r.get(0)).optional()?)
}

fn id_at(t: &Transaction, calendar: &CalId, address: &str) -> Result<Option<String>> {
    Ok(t.prepare_cached("SELECT id FROM texts WHERE account=?1 AND calendar=?2 AND address=?3")?.query_row([&*calendar.account, &*calendar.id, address], |r| r.get(0)).optional()?)
}

/// What a text has: the event and its changed days. Those that were in it
/// before and aren't now went with the new version.
fn keep_text(t: &Transaction, change: i64, calendar: &CalId, text: &Text, seen: Option<i64>) -> Result<bool> {
    // (Without its text the server couldn't give it. It keeps its old etag, so
    // that it is asked for again.)
    if text.events.is_some() || !text.text.is_empty() {
        t.prepare_cached(
            "INSERT INTO texts(account, calendar, address, etag, id, text) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(account, calendar, address) DO UPDATE SET etag=?4, id=?5, text=?6",
        )?
        .execute(params![&*calendar.account, &*calendar.id, text.address, text.etag, text.id, text.text])?;
    }
    let Some(events) = &text.events else {
        confirm_text(t, calendar, &text.address, seen)?;
        return Ok(false);
    };
    let mut told = false;
    for v in events {
        told |= keep_event(t, change, calendar, v, seen)?;
    }
    let there: Vec<&str> = events.iter().map(|v| crate::model::text(v, "id")).collect();
    Ok(drop_events(t, change, calendar, &text.id, &there)? || told)
}

/// Says that an event is gone, and each of its days, but for these.
fn drop_events(t: &Transaction, change: i64, calendar: &CalId, id: &str, but: &[&str]) -> Result<bool> {
    let known: Vec<String> = t
        .prepare_cached("SELECT id FROM events WHERE account=?1 AND calendar=?2 AND (id=?3 OR id>?3||'_' AND id<?3||'`') AND standing<>3")?
        .query_map([&*calendar.account, &*calendar.id, id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut told = false;
    for id in known.iter().filter(|id| !but.contains(&id.as_str())) {
        told |= t.prepare_cached("UPDATE events SET standing=3, change=?4 WHERE account=?1 AND calendar=?2 AND id=?3")?.execute(params![&*calendar.account, &*calendar.id, id, change])? > 0;
    }
    Ok(told)
}

/// The server has the text at an address as it is here.
fn confirm_text(t: &Transaction, calendar: &CalId, address: &str, seen: Option<i64>) -> Result<()> {
    if let Some(id) = id_at(t, calendar, address)? {
        t.prepare_cached("UPDATE events SET seen=coalesce(?4, seen), standing=0 WHERE account=?1 AND calendar=?2 AND (id=?3 OR id>?3||'_' AND id<?3||'`') AND standing<=1")?
            .execute(params![&*calendar.account, &*calendar.id, id, seen])?;
    }
    Ok(())
}

/// The server removed what was at an address.
fn drop_text(t: &Transaction, change: i64, calendar: &CalId, address: &str) -> Result<bool> {
    let Some(id) = id_at(t, calendar, address)? else { return Ok(false) };
    t.prepare_cached("UPDATE texts SET etag='' WHERE account=?1 AND calendar=?2 AND address=?3")?.execute([&*calendar.account, &*calendar.id, address])?;
    drop_events(t, change, calendar, &id, &[])
}
