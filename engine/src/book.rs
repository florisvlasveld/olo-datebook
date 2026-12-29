//! What a program holds in memory: the accounts, their calendars and all
//! events, brought up to date from the store, whichever program changed
//! that.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use jiff::{
    Zoned,
    civil::{Date, DateTime, Time, Weekday},
    tz::TimeZone,
};
use olo_calendar::{
    event::{self, When},
    ical::Line,
    rrule::{Freq, Rule, Until},
};
use serde_json::Value;

use crate::{
    account::{self, Account},
    change,
    days::Happening,
    many,
    model::{Access, CalId, Calendar, Event, Id, Status, text},
    people::Hours,
    queue::{Held, Waiting},
    server::{MAILS, Mails},
    store::{News, SHORT, Standing, Store, Told, Trouble},
    sync::State,
};

/// An account as the windows show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub account: Account,
    /// The person's own name for it, else what they sign in with.
    pub name: String,
    pub state: State,
}

/// A repeating event, with the days that were changed by themselves.
#[derive(Debug)]
pub struct Series {
    pub of: Arc<Event>,
    /// The same as Olo's calendar engine reads it.
    pub rule: event::Event,
    pub changed: Vec<event::Event>,
    /// The events `changed` was made from, in the same order.
    pub days: Vec<Arc<Event>>,
    /// About when its first day begins and its last one ends, wherever
    /// its changed days went. None: it goes on.
    pub span: (i64, Option<i64>),
}

/// A moment's seconds, near enough to pass over what can't matter without
/// asking any time zone: less than a day from the truth.
fn rough(w: &When) -> i64 {
    match w {
        When::Zoned(z) => z.timestamp().as_second(),
        other => utc(other.local()),
    }
}

impl Event {
    /// How many seconds it takes, near enough.
    pub(crate) fn lasts(&self) -> i64 {
        rough(&self.end) - rough(&self.start)
    }
}

fn utc(t: DateTime) -> i64 {
    t.to_zoned(TimeZone::UTC).map_or(0, |z| z.timestamp().as_second())
}

/// What lasts longer than this is looked at by itself.
const LONG: i64 = 2 * 24 * 3600;

/// One calendar's events.
#[derive(Debug, Default, Clone)]
pub struct Events {
    /// All, a series and its changed days too.
    pub all: HashMap<Id, Arc<Event>>,
    /// Those with a time of their own by when they begin, and the few that
    /// last long. (An account can have a hundred thousand, of which a week
    /// has forty.)
    short: BTreeMap<(i64, Id), Arc<Event>>,
    long: BTreeMap<Id, Arc<Event>>,
    pub series: HashMap<Id, Arc<Series>>,
    /// The changed days of each series, also when the series itself isn't
    /// here: someone can be invited to one day of it.
    days: HashMap<Id, BTreeSet<Id>>,
    /// Blocks that stand for an event elsewhere, by its number.
    blocks: HashMap<u64, BTreeSet<Id>>,
    /// Series that were deleted: their changed days went with them.
    ended: BTreeSet<Id>,
    /// Google doesn't know them any more and never said they were
    /// cancelled.
    pub missing: HashMap<Id, Arc<Event>>,
    /// Read to the end at least once.
    pub read: bool,
}

impl Events {
    /// Events that stand for themselves: no series, and no changed day of
    /// a series that is here.
    pub fn single(&self) -> impl Iterator<Item = &Arc<Event>> {
        self.short.values().chain(self.long.values()).filter(|e| self.alone(e))
    }

    /// Those of them that can touch the time between.
    pub fn single_between(&self, from: i64, to: i64) -> impl Iterator<Item = &Arc<Event>> {
        let day = 24 * 3600;
        let at = |t: i64| (t, Id::from(""));
        let near = self.short.range(at(from - day - LONG)..at(to + day)).map(|e| e.1);
        let long = self.long.values().filter(move |e| rough(&e.end) >= from - day && rough(&e.start) <= to + day);
        near.chain(long).filter(|e| self.alone(e))
    }

    /// The series that have a day between, or may have.
    pub fn series_between(&self, from: i64, to: i64) -> impl Iterator<Item = &Arc<Series>> {
        let day = 24 * 3600;
        self.series.values().filter(move |s| s.span.0 <= to + day && s.span.1.is_none_or(|end| end >= from - day))
    }

    /// It is no day of a series that is here, or was deleted.
    pub(crate) fn alone(&self, e: &Event) -> bool {
        e.series.as_ref().is_none_or(|s| !self.series.contains_key(s) && !self.ended.contains(s))
    }

    /// Whether an event has its place by time, and which.
    fn place(e: &Event) -> Option<(i64, bool)> {
        let (from, to) = (rough(&e.start), rough(&e.end));
        (e.repeat.is_empty() && e.status != Status::Cancelled).then_some((from, to - from > LONG))
    }

    fn put(&mut self, e: Arc<Event>) {
        match Events::place(&e) {
            Some((_, true)) => _ = self.long.insert(e.id.clone(), e.clone()),
            Some((at, false)) => _ = self.short.insert((at, e.id.clone()), e.clone()),
            None => {}
        }
        self.all.insert(e.id.clone(), e);
    }

    fn pull(&mut self, id: &Id) -> Option<Arc<Event>> {
        let e = self.all.remove(id)?;
        match Events::place(&e) {
            Some((_, true)) => _ = self.long.remove(id),
            Some((at, false)) => _ = self.short.remove(&(at, id.clone())),
            None => {}
        }
        Some(e)
    }

    /// Only this event, or the series it is a day of.
    pub fn only(&self, e: &Arc<Event>) -> Events {
        let mut one = Events::default();
        match self.series.get(e.series.as_ref().unwrap_or(&e.id)) {
            Some(s) => _ = one.series.insert(s.of.id.clone(), s.clone()),
            None => one.put(e.clone()),
        }
        one
    }

    /// The changed days of a series.
    pub fn days_of(&self, series: &Id) -> impl Iterator<Item = &Arc<Event>> {
        self.days.get(series).into_iter().flatten().filter_map(|id| self.all.get(id))
    }

    /// The blocks with this number.
    pub fn blocks(&self, n: u64) -> impl Iterator<Item = &Id> {
        self.blocks.get(&n).into_iter().flatten()
    }

    /// Those that matter at this moment or later: what isn't over, series
    /// that go on, their days that were moved from or to later, and the
    /// series of such a day also when it is over.
    fn matter(&self, from: i64) -> BTreeSet<Id> {
        let mut ids = BTreeSet::new();
        for e in self.all.values() {
            if let Some(s) = self.series.get(&e.id) {
                if s.span.1.is_none_or(|end| end >= from) {
                    ids.insert(e.id.clone());
                    // (One that lasts for weeks shows long after the day it
                    // was cancelled on.)
                    if e.lasts() > SHORT {
                        ids.extend(self.days.get(&e.id).into_iter().flatten().cloned());
                    }
                }
            } else if [Some(&e.end), Some(&e.start), e.original.as_ref()].into_iter().flatten().any(|w| rough(w) >= from) {
                ids.insert(e.id.clone());
                ids.extend(e.series.clone());
            }
        }
        ids
    }

    /// How many there are, a series being one.
    pub fn len(&self) -> usize {
        self.single().count() + self.series.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

/// A copy costs little: what is in it is shared.
#[derive(Debug, Default, Clone)]
pub struct Book {
    /// In Olo's order. Only those that are connected to Olo now.
    pub accounts: Vec<Shown>,
    calendars: BTreeMap<CalId, Arc<Calendar>>,
    events: BTreeMap<CalId, Arc<Events>>,
    pub meta: HashMap<String, String>,
    /// Changes that Google doesn't have yet, in their order.
    pub waiting: Vec<Waiting>,
    change: i64,
    since: Option<Date>,
}

/// Whether people can be invited to an event in a calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invites {
    Yes,
    /// Its server sends nothing.
    Never,
    /// Only to those in the person's own calendars.
    NotOwn,
    /// The server didn't say.
    Unknown,
}

impl Book {
    pub fn open(store: &Store) -> Result<Book, Trouble> {
        let mut b = Book::default();
        b.refresh(store, account::all())?;
        Ok(b)
    }

    /// What was kept together of it, which is read in a moment: see
    /// [`Store::near`]. None: there is no such thing. The next
    /// [`Book::refresh`] reads everything.
    pub fn near(store: &Store, connected: Vec<Account>) -> Result<Option<Book>, Trouble> {
        let Some(news) = store.near()? else { return Ok(None) };
        let mut b = Book { since: news.since, ..Book::default() };
        b.take(news, connected);
        Ok(Some(b))
    }

    /// The events that what shows on this day or later is made of.
    pub(crate) fn matters(&self, from: Date) -> impl Iterator<Item = (&CalId, BTreeSet<Id>)> {
        // (Zones, and days that begin before the first and last into it.)
        let from = utc(from.to_datetime(Time::midnight())) - 2 * SHORT;
        self.events.iter().map(move |(c, events)| (c, events.matter(from)))
    }

    /// From which day on everything is here. What was before may miss
    /// events. None: all is here.
    pub fn since(&self) -> Option<Date> {
        self.since
    }

    /// Reads what changed since last time. `connected` are the accounts
    /// Olo has now.
    pub fn refresh(&mut self, store: &Store, connected: Vec<Account>) -> Result<(), Trouble> {
        if self.since.is_some() {
            let mut all = Book::default();
            all.refresh(store, connected)?;
            *self = all;
            return Ok(());
        }
        let news = store.news(self.change)?;
        self.take(news, connected);
        Ok(())
    }

    /// How far this has read: what [`Store::news`] is asked from.
    pub fn read_to(&self) -> i64 {
        self.change
    }

    pub fn take(&mut self, news: News, connected: Vec<Account>) {
        let logins: Vec<String> = connected.iter().map(|a| account::login(&a.address).to_owned()).collect();
        self.accounts = connected
            .into_iter()
            .map(|account| {
                let row = news.accounts.iter().find(|r| r.address == account.address);
                let login = account::login(&account.address);
                // (One address can be an account at two of them.)
                let twice = logins.iter().filter(|l| *l == login).count() > 1;
                let own = row.map(|r| r.name.clone()).filter(|n| !n.is_empty());
                let name = own.unwrap_or_else(|| if twice { account::title(&account.address) } else { login.to_owned() });
                Shown { name, state: row.map(|r| State::read(&r.state)).unwrap_or_default(), account }
            })
            .collect();
        self.meta = news.meta;
        self.waiting = news.waiting;
        self.change = news.change;
        for r in news.calendars {
            let own = r.standing.shows().then(|| Calendar::read(&r.id.account, &r.json, &r.own, r.closed.is_some())).flatten();
            if let Some(c) = own {
                Arc::make_mut(self.events.entry(r.id.clone()).or_default()).read = r.read;
                self.calendars.insert(r.id, Arc::new(c));
            } else {
                // (Its events stay, for when it is back.)
                self.calendars.remove(&r.id);
            }
        }
        let mut touched: BTreeMap<CalId, HashSet<Id>> = BTreeMap::new();
        for Told { calendar, id, standing, event: new } in news.events {
            let events = Arc::make_mut(self.events.entry(calendar.clone()).or_default());
            let series = |e: &Event| e.series.clone().unwrap_or_else(|| e.id.clone());
            let again = touched.entry(calendar).or_default();
            if let Some(old) = events.pull(&id) {
                again.insert(series(&old));
                if let Some(all) = old.block.and_then(|n| events.blocks.get_mut(&n)) {
                    all.remove(&id);
                }
                if let Some(days) = old.series.as_ref().and_then(|s| events.days.get_mut(s)) {
                    days.remove(&id);
                }
            }
            events.missing.remove(&id);
            if standing == Standing::Gone { events.ended.insert(id.clone()) } else { events.ended.remove(&id) };
            let Some(new) = new else { continue };
            match standing {
                Standing::Known | Standing::Unconfirmed => {
                    again.insert(series(&new));
                    if let Some(s) = &new.series {
                        events.days.entry(s.clone()).or_default().insert(id.clone());
                    }
                    if let Some(n) = new.block.filter(|_| new.series.is_none() && new.status != Status::Cancelled) {
                        events.blocks.entry(n).or_default().insert(id.clone());
                    }
                    events.put(new);
                }
                Standing::Missing => _ = events.missing.insert(id, new),
                Standing::Gone => {}
            }
        }
        for (calendar, ids) in touched {
            let events = Arc::make_mut(self.events.get_mut(&calendar).expect("just touched"));
            let mut again = Vec::new();
            for id in ids {
                match events.all.get(&id).filter(|e| !e.repeat.is_empty() && e.status != Status::Cancelled) {
                    Some(of) => again.push((of.clone(), events.days.get(&id).into_iter().flatten().filter_map(|d| events.all.get(d).cloned()).collect::<Vec<_>>())),
                    None => _ = events.series.remove(&id),
                }
            }
            // (Where Google ends one that goes on takes a while to work out.)
            for s in many::each_slow(again, |(of, days)| Arc::new(series(of, days))) {
                events.series.insert(s.of.id.clone(), s);
            }
        }
    }

    /// How an event's own changes stand, if some wait: the one that needs
    /// the person comes first.
    pub fn waits(&self, e: &Event) -> Option<&Waiting> {
        let of = |w: &&Waiting| w.change.calendar == e.calendar && (*w.change.event == *e.id || e.series.as_deref() == Some(&w.change.event));
        self.waiting.iter().filter(of).find(|w| w.held != Held::Waits).or_else(|| self.waiting.iter().find(of))
    }

    /// When the next change of an account can go to Google.
    pub fn next_due(&self, address: &str) -> Option<i64> {
        self.waiting.iter().filter(|w| *w.change.calendar.account == *address && w.held == Held::Waits).map(|w| w.change.after).min()
    }

    /// The accounts' calendars, each account's main one first and then by
    /// name.
    pub fn calendars(&self) -> impl Iterator<Item = &Arc<Calendar>> {
        self.accounts.iter().flat_map(|a| self.of(&a.account.address))
    }

    pub fn of(&self, address: &str) -> Vec<&Arc<Calendar>> {
        let mut of: Vec<_> = self.calendars.values().filter(|c| &*c.id.account == address && !c.hidden).collect();
        of.sort_by_key(|c| (!c.primary, c.access < crate::model::Access::Write, c.name.to_lowercase()));
        of
    }

    pub fn calendar(&self, id: &CalId) -> Option<&Arc<Calendar>> {
        self.calendars.get(id)
    }

    pub fn account(&self, address: &str) -> Option<&Shown> {
        self.accounts.iter().find(|a| a.account.address == address)
    }

    pub fn events(&self, id: &CalId) -> Option<&Arc<Events>> {
        self.events.get(id)
    }

    pub fn event(&self, calendar: &CalId, id: &str) -> Option<&Arc<Event>> {
        self.events.get(calendar)?.all.get(id)
    }

    /// Whether an event has guests, or another day of its series does. (A
    /// server keeps a series and all its days in one file.)
    pub fn meets(&self, e: &Event) -> bool {
        let series = e.series.as_ref().unwrap_or(&e.id);
        let of = |x: &Event| x.id == *series || x.series.as_ref() == Some(series);
        !e.guests.is_empty() || (e.series.is_some() || !e.repeat.is_empty()) && self.events(&e.calendar).is_some_and(|all| all.all.values().any(|x| !x.guests.is_empty() && of(x)))
    }

    /// Whether people can be invited to an event in a calendar.
    pub fn invites(&self, c: &CalId) -> Invites {
        if change::is_google(c) {
            return Invites::Yes;
        }
        match (Mails::read(self.meta.get(&format!("{MAILS}{}", c.account)).map(String::as_str)), self.calendar(c)) {
            (Mails::Never, _) => Invites::Never,
            (Mails::Itself, Some(c)) if c.access == Access::Own => Invites::Yes,
            (Mails::Itself, Some(_)) => Invites::NotOwn,
            _ => Invites::Unknown,
        }
    }

    /// How many others hear of a change to an event, or can: its guests. At
    /// a server that mails by itself also rooms, a host, and who comes on
    /// another day of the series, because it looks at them all together.
    pub fn told(&self, e: &Event) -> usize {
        if change::is_google(&e.calendar) {
            return e.others().count();
        }
        if self.invites(&e.calendar) == Invites::Never {
            return 0;
        }
        let series = e.series.as_ref().unwrap_or(&e.id);
        let days = self.events(&e.calendar).filter(|_| e.repeats()).into_iter().flat_map(|all| all.all.values()).filter(|x| x.id == *series || x.series.as_ref() == Some(series));
        let who = |e: &Event| e.guests.iter().chain(&e.organiser).filter(|g| !g.me).map(|g| g.address.to_lowercase()).collect::<Vec<_>>();
        days.flat_map(|x| who(x)).chain(who(e)).collect::<HashSet<_>>().len()
    }

    /// The accounts that can be asked when others are busy. At a server that
    /// mails guests by itself that goes the same way as the mail. (Not where
    /// the password was refused: each try could be the one that locks it.)
    pub fn askable(&self) -> Vec<String> {
        let mails = |key: &str| Mails::read(self.meta.get(&format!("{MAILS}{key}")).map(String::as_str));
        let can = |a: &&Shown| a.account.allowed && (account::keeper(&a.account.address) == account::Keeper::Google || a.state.mark.is_empty() && mails(&a.account.address) == Mails::Itself);
        self.accounts.iter().filter(can).map(|a| a.account.address.clone()).collect()
    }

    /// Whether an account's calendars have all been read once.
    pub fn read(&self, address: &str) -> bool {
        let of = self.of(address);
        !of.is_empty() && of.iter().all(|c| c.closed || self.events(&c.id).is_some_and(|e| e.read))
    }

    /// One of Google's own settings, from the first account that has it.
    pub fn setting(&self, key: &str) -> Option<String> {
        self.accounts.iter().find_map(|a| {
            let all: Value = serde_json::from_str(self.meta.get(&format!("settings {}", a.account.address))?).ok()?;
            Some(text(&all, key).to_owned()).filter(|s| !s.is_empty())
        })
    }

    /// The hours the person works, from the first account that has them.
    pub fn hours(&self) -> Hours {
        let of = |a: &Shown| Hours::read(serde_json::from_str::<Value>(self.meta.get(&format!("settings {}", a.account.address))?).ok()?.get("main")?);
        self.accounts.iter().find_map(of).unwrap_or_default()
    }

    pub fn week_start(&self) -> Weekday {
        match self.setting("weekStart").as_deref() {
            Some("0") => Weekday::Sunday,
            Some("6") => Weekday::Saturday,
            _ => Weekday::Monday,
        }
    }
}

/// Google gives no more days of a series than this, also when it has no
/// end: a daily one stops after two years.
const MOST_DAYS: usize = 730;
/// A series that says how often it is has its end worked out up to this.
pub(crate) const MOST_COUNTED: u32 = 20_000;

/// A rule as Google works it out, where that isn't as the standard says.
pub(crate) fn as_google(mut r: Rule, start: &When) -> Rule {
    let start = start.local();
    // “Every year on the 14th” without a month is once a year, in the
    // month it began. By the standard it is every month.
    if r.freq == Freq::Yearly && r.by_month.is_empty() && !r.by_month_day.is_empty() {
        r.by_month.push(start.month());
    }
    // The last day is worked out once, here. (A count would be counted
    // from the first day each time a week is shown.)
    let short = match r.until {
        Some(Until::Date(d)) => Some(d),
        Some(Until::Local(t)) => Some(t.date()),
        Some(Until::Instant(s)) => jiff::Timestamp::from_second(s).ok().map(|t| t.to_zoned(jiff::tz::TimeZone::UTC).date()),
        None => None,
    }
    .and_then(|d| start.date().until(d).ok())
    .is_some_and(|s| s.get_days() < MOST_DAYS as i32 - 2);
    if !short && r.count.is_none_or(|n| n as usize > MOST_DAYS) {
        let last = r.starts(start, |_| false).nth(MOST_DAYS - 1);
        let sooner = |l: &jiff::civil::DateTime| match r.until {
            Some(Until::Date(d)) => l.date() < d,
            Some(Until::Local(t)) => *l < t,
            // (A day's difference between two clocks at most.)
            Some(Until::Instant(s)) => l.to_zoned(jiff::tz::TimeZone::UTC).is_ok_and(|z| z.timestamp().as_second() < s - 24 * 3600),
            None => true,
        };
        if let Some(last) = last.filter(sooner) {
            r.until = Some(Until::Local(last));
        }
    }
    r
}

/// Whether a day is after the end of its series.
pub(crate) fn is_past(r: &Rule, day: &When) -> bool {
    match r.until {
        Some(Until::Date(d)) => day.local().date() > d,
        Some(Until::Local(t)) => day.local() > t,
        Some(Until::Instant(s)) => day.moment(&jiff::tz::TimeZone::UTC).timestamp().as_second() > s,
        None => false,
    }
}

/// The lines of a series, read by Olo's calendar engine. A rule that
/// can't be worked out shows the event once, on its first day.
pub(crate) fn series(of: Arc<Event>, days: Vec<Arc<Event>>) -> Series {
    let mut rule = event::Event::new(&of.uid, &of.title, of.start.clone(), of.end.clone());
    rule.repeats = true;
    let google = account::keeper(&of.calendar.account) == account::Keeper::Google;
    for l in of.repeat.iter().filter_map(|l| Line::parse(l)) {
        let times = |l: &Line| -> Vec<When> { l.value.split(',').filter_map(|v| When::read(&Line { value: v.trim().to_owned(), ..l.clone() })).collect() };
        match l.name.to_ascii_uppercase().as_str() {
            "RRULE" => {
                rule.rule = Rule::parse(&l.value).map(|r| if google { as_google(r, &of.start) } else { r });
                if rule.rule.is_none() {
                    tracing::info!("a rule that isn't worked out: {}", l.value);
                }
            }
            "EXDATE" => rule.exdates.extend(times(&l)),
            "RDATE" => rule.rdates.extend(times(&l)),
            _ => {}
        }
    }
    // (A changed day after the last one of a series went with the rest.)
    let past = |o: &When| rule.rule.as_ref().is_some_and(|r| is_past(r, o));
    let (changed, days): (_, Vec<_>) = days
        .into_iter()
        .filter(|d| d.original.as_ref().is_some_and(|o| !past(o)))
        .filter_map(|d| {
            let mut e = event::Event::new(&d.uid, &d.title, d.start.clone(), d.end.clone());
            e.recurrence_id = Some(d.original.clone()?);
            if d.status == Status::Cancelled {
                e.status = event::Status::Cancelled;
            }
            Some((e, d))
        })
        .unzip();
    let span = span(&of, &rule, &days);
    Series { of, rule, changed, days, span }
}

/// One series by itself, between two moments: its days in their order.
pub(crate) fn of_series(of: &Arc<Event>, days: &[Arc<Event>], from: &Zoned, to: &Zoned) -> Vec<Happening> {
    let s = series(of.clone(), days.to_vec());
    let all = event::occurrences(&s.rule, &s.changed, from, to, from.time_zone());
    all.into_iter().map(|o| Happening { event: o.changed.map_or(&s.of, |i| &s.days[i]).clone(), also: Vec::new(), start: o.start, end: o.end, all_day: o.all_day, colours: Vec::new() }).collect()
}

/// About when a series begins and ends, with the days that went elsewhere.
fn span(of: &Event, rule: &event::Event, days: &[Arc<Event>]) -> (i64, Option<i64>) {
    let day = 24 * 3600;
    let (start, lasts) = (rough(&of.start), (rough(&of.end) - rough(&of.start)).max(0));
    let last = match &rule.rule {
        None => Some(start),
        Some(r) => match (r.until, r.count) {
            (Some(Until::Date(d)), _) => Some(utc(d.to_datetime(Time::midnight())) + day),
            (Some(Until::Local(t)), _) => Some(utc(t)),
            (Some(Until::Instant(s)), _) => Some(s),
            // (Google has no more than MOST_DAYS of them. Elsewhere there can be
            // more than anyone wants to count.)
            (None, Some(n)) if n > MOST_COUNTED => None,
            (None, Some(_)) => Some(r.starts(of.start.local(), |_| false).last().map_or(start, |t| utc(t).max(start) + day)),
            (None, None) => None,
        },
    };
    let last = last.map(|l| rule.rdates.iter().map(rough).fold(l.max(start), i64::max) + lasts);
    let first = rule.rdates.iter().map(rough).chain(days.iter().map(|d| rough(&d.start))).fold(start, i64::min);
    (first, last.map(|l| days.iter().map(|d| rough(&d.end)).fold(l, i64::max)))
}
