//! The queue of changes that Google doesn't have yet, and the overlay:
//! what a person sees is what Google last said, with their waiting
//! changes laid over it. The two are kept apart, so that no answer of
//! Google's can undo an edit.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::{Value, json};

use crate::{
    change::{Act, Change, Do, Mail, day_of, found_again, is_done, is_google, lay, lost as change_lost, reminders, stays_here},
    files,
    model::{CalId, Calendar, text, yes},
    server::{Part, Seen},
    store::{EventRow, Standing, Store, Trouble, Words, drop_event, keep_calendar, keep_event, keep_taken, keep_texts},
    whole::{self, Turn},
};

type Result<T> = std::result::Result<T, Trouble>;

/// How a change that waits stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// It goes when its time comes.
    Waits,
    /// Google won't have it. `why` has its words.
    Refused,
    /// Someone changed the same part meanwhile.
    Clash,
    /// The event has guests, and nobody said who of them may hear of it.
    Asks,
}

impl Held {
    const ALL: [Held; 4] = [Held::Waits, Held::Refused, Held::Clash, Held::Asks];
}

#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub n: i64,
    pub change: Change,
    /// How often it was sent. From the first time on it can't be taken
    /// back any more, only undone: its answer may have been lost.
    pub tries: i64,
    pub held: Held,
    /// Google's words for a refusal. For a clash, the parts as Google has
    /// them, in JSON.
    pub why: String,
}

/// An act that was put in the queue.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub act: Act,
    ns: Vec<i64>,
    /// That a whole calendar shows as busy from now on, or no longer. It has
    /// no changes of its own then.
    pub turn: Option<Turn>,
}

impl Done {
    pub(crate) fn turned(turn: Turn) -> Done {
        Done { act: Vec::new(), ns: Vec::new(), turn: Some(turn) }
    }

    /// The changes of it that went out: what takes them back goes out too.
    pub fn went<'a>(&'a self, waiting: &'a [Waiting]) -> impl Iterator<Item = &'a Change> {
        let waits = |n: i64| waiting.iter().any(|w| w.n == n && (w.tries == 0 || w.held != Held::Waits));
        self.act.iter().zip(&self.ns).filter(move |(_, n)| !waits(**n)).map(|(c, _)| c)
    }
}

fn all(t: &Transaction) -> Result<Vec<Waiting>> {
    let mut rows = t.prepare_cached("SELECT n, json, tries, held, why, needs FROM changes ORDER BY n")?;
    let found = rows.query_map([], |r| {
        let json: String = r.get(1)?;
        Ok((r.get::<_, i64>(0)?, json, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?))
    })?;
    let mut out = Vec::new();
    for r in found {
        let (n, json, tries, held, why) = r?;
        match serde_json::from_str(&json) {
            Ok(change) => out.push(Waiting { n, change, tries, held: Held::ALL.get(held as usize).copied().unwrap_or(Held::Refused), why }),
            // (It stays in the file.)
            Err(e) => tracing::error!("a waiting change can't be read: {e}"),
        }
    }
    Ok(out)
}

/// Marks an event as changed for every window, without a change of what
/// Google said.
fn touch(t: &Transaction, change: i64, calendar: &CalId, event: &str) -> Result<()> {
    if event.is_empty() {
        t.execute("UPDATE calendars SET change=?3 WHERE account=?1 AND id=?2", params![&*calendar.account, &*calendar.id, change])?;
    } else {
        t.prepare_cached("INSERT INTO touched(account, calendar, event, change) VALUES(?1, ?2, ?3, ?4) ON CONFLICT DO UPDATE SET change=?4")?
            .execute(params![&*calendar.account, &*calendar.id, event, change])?;
    }
    Ok(())
}

/// The events a change shows in.
fn keys(c: &Change) -> Vec<(CalId, String)> {
    let mut out = vec![(c.calendar.clone(), c.event.clone())];
    if let Do::Move { to, .. } = &c.what {
        out.push((CalId::new(&c.calendar.account, to), c.event.clone()));
    }
    out.extend(change_lost(c).iter().map(|v| (c.calendar.clone(), text(v, "id").to_owned())));
    out
}

fn row(t: &Transaction, calendar: &CalId, id: &str) -> Result<Option<(Value, Standing)>> {
    let found: Option<(String, i64)> = t
        .prepare_cached("SELECT json, standing FROM events WHERE account=?1 AND calendar=?2 AND id=?3")?
        .query_row(params![&*calendar.account, &*calendar.id, id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(found.map(|(j, s)| (serde_json::from_str(&j).unwrap_or(Value::Null), Standing::from_code(s))))
}

/// An event with its waiting changes laid over it.
fn compose(t: &Transaction, waiting: &[Waiting], calendar: &CalId, id: &str) -> Result<Option<(Value, Standing)>> {
    let mut now = row(t, calendar, id)?;
    for (i, w) in waiting.iter().enumerate() {
        let c = &w.change;
        if let Do::Move { to, .. } = &c.what
            && c.event == id
            && *c.calendar.account == *calendar.account
            && *to == *calendar.id
        {
            now = compose(t, &waiting[..i], &c.calendar, id)?;
            continue;
        }
        if c.calendar != *calendar {
            continue;
        }
        // (It goes with what happens to its series.)
        if change_lost(c).iter().any(|v| text(v, "id") == id) {
            now = None;
        }
        if c.event != id {
            continue;
        }
        match &c.what {
            Do::Make { event } => now = Some((event.clone(), Standing::Known)),
            Do::Edit { to, day, .. } => {
                let base = match (now.take(), day) {
                    // (An edit of an event that went away meanwhile stays to
                    // be seen until the person lets it go.)
                    (Some((v, _)), _) => Some(v),
                    (None, Some(d)) => compose(t, &waiting[..i], calendar, &d.series)?.filter(|s| s.1.shows()).map(|(s, _)| day_of(&s, &d.original)),
                    (None, None) => None,
                };
                now = base.map(|mut v| {
                    if text(&v, "status") == "cancelled" && !to.contains_key("status") {
                        v["status"] = json!("confirmed");
                    }
                    for (name, value) in to {
                        lay(&mut v, name, value);
                    }
                    (v, Standing::Known)
                });
            }
            Do::Delete { .. } | Do::Move { .. } => now = now.map(|(v, _)| (v, Standing::Gone)),
            Do::List { .. } => {}
        }
    }
    Ok(now)
}

/// The days of a series that were changed by themselves.
fn days_of(t: &Transaction, waiting: &[Waiting], calendar: &CalId, series: &str) -> Result<Vec<Value>> {
    let mut rows = t.prepare_cached("SELECT id FROM events WHERE account=?1 AND calendar=?2 AND json->>'recurringEventId'=?3")?;
    let ids: Vec<String> = rows.query_map(params![&*calendar.account, &*calendar.id, series], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
    let new = waiting.iter().filter(|w| w.change.calendar == *calendar && w.change.series() == Some(series)).map(|w| w.change.event.clone());
    let ids: BTreeSet<String> = ids.into_iter().chain(new).collect();
    let mut out = Vec::new();
    for id in ids {
        out.extend(compose(t, waiting, calendar, &id)?.filter(|(_, s)| s.shows()).map(|(v, _)| v));
    }
    Ok(out)
}

/// Every event whose look may have changed after `since`.
pub(crate) fn news(t: &Transaction, since: i64) -> Result<(Vec<EventRow>, Vec<Waiting>)> {
    let waiting = all(t)?;
    let mut again: BTreeSet<(CalId, String)> = waiting.iter().flat_map(|w| keys(&w.change)).filter(|k| !k.1.is_empty()).collect();
    let mut rows = t.prepare_cached("SELECT account, calendar, event FROM touched WHERE change > ?1")?;
    for r in rows.query_map([since], |r| Ok((CalId::new(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?), r.get::<_, String>(2)?)))? {
        again.insert(r?);
    }
    let mut out = Vec::new();
    for (calendar, id) in again {
        let (json, standing) = compose(t, &waiting, &calendar, &id)?.unwrap_or((json!({ "id": id }), Standing::Gone));
        out.push(EventRow { calendar, id, json: Words::Read(json), standing });
    }
    Ok((out, waiting))
}

/// Datebook's own settings of a calendar, and what its server says of it.
fn calendar_of(t: &Transaction, id: &CalId) -> Result<Option<(Value, Value)>> {
    let found: Option<(String, String)> = t.query_row("SELECT json, own FROM calendars WHERE account=?1 AND id=?2", [&*id.account, &*id.id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let read = |s: &str| serde_json::from_str(s).unwrap_or_else(|_| json!({}));
    Ok(found.map(|(j, o)| (read(&j), read(&o))))
}

/// A change as it is for a calendar at another server than Google's. Such a
/// server has no standard reminder, so an event gets the one that Datebook
/// has for its calendar when it is made. As at Google that isn't for whole
/// days, and it comes and goes when an event becomes one.
fn settle(t: &Transaction, c: &mut Change) -> Result<()> {
    let whole = |v: &Value| v.pointer("/start/date").is_some_and(Value::is_string);
    let Some(standard) = calendar_of(t, &c.calendar)?.and_then(|(json, own)| Calendar::read(&c.calendar.account, &json, &own, false)).map(|c| c.reminders) else { return Ok(()) };
    let usual = |all_day: bool| reminders(Some(if all_day { &[] } else { &standard }));
    let open = |r: &Value| r.is_null() || yes(r, "useDefault");
    match &mut c.what {
        Do::Make { event } if open(&event["reminders"]) => event["reminders"] = usual(whole(event)),
        Do::Edit { to, was, .. } => {
            let (old, new) = (was.get("when").map(whole), to.get("when").map(whole));
            if let Some(r) = to.get_mut("reminders") {
                if open(r) {
                    let all_day = match new {
                        Some(w) => w,
                        None => compose(t, &all(t)?, &c.calendar, &c.event)?.is_some_and(|(v, _)| whole(&v)),
                    };
                    *r = usual(all_day);
                }
            } else if let (Some(old), Some(new)) = (old, new)
                && old != new
                && let Some((v, _)) = compose(t, &all(t)?, &c.calendar, &c.event)?
                && is_done(&v, "reminders", &usual(old))
            {
                was.insert("reminders".into(), usual(old));
                to.insert("reminders".into(), usual(new));
            }
        }
        _ => {}
    }
    Ok(())
}

/// A calendar's name or colour is changed here alone, at a server where it
/// would change for everyone who has that calendar.
fn change_own(t: &Transaction, change: i64, c: &Change) -> Result<()> {
    let (Do::List { to, .. }, Some((_, mut own))) = (&c.what, calendar_of(t, &c.calendar)?) else { return Ok(()) };
    if !own["list"].is_object() {
        own["list"] = json!({});
    }
    for (k, v) in to {
        lay(&mut own["list"], k, v);
    }
    t.execute("UPDATE calendars SET own=?3, change=?4 WHERE account=?1 AND id=?2", params![&*c.calendar.account, &*c.calendar.id, own.to_string(), change])?;
    Ok(())
}

impl Store {
    /// An event as the person sees it.
    pub fn event(&self, calendar: &CalId, id: &str) -> Result<Option<Value>> {
        self.read(|t| Ok(compose(t, &all(t)?, calendar, id)?.filter(|(_, s)| s.shows()).map(|(v, _)| v)))
    }

    /// Google's own last word on an event, whatever waits.
    pub fn said(&self, calendar: &CalId, id: &str) -> Result<Option<Value>> {
        self.read(|t| Ok(row(t, calendar, id)?.map(|(v, _)| v)))
    }

    /// The days of a series that were changed by themselves.
    pub(crate) fn days_of(&self, calendar: &CalId, series: &str) -> Result<Vec<Value>> {
        self.read(|t| days_of(t, &all(t)?, calendar, series))
    }

    /// The events with one of these UIDs, Google's or the one of the file
    /// they came from, as the person sees them. A series comes with the
    /// days that were changed by themselves.
    pub(crate) fn with_uids(&self, uids: &HashSet<String>) -> Result<Vec<(CalId, Value)>> {
        self.read(|t| {
            let waiting = all(t)?;
            let is = |u: Option<&str>| u.is_some_and(|u| uids.contains(u));
            let mut found: BTreeSet<(CalId, String)> = BTreeSet::new();
            let mut rows = t.prepare_cached(&format!("SELECT account, calendar, id, json->>'iCalUID', json->>'$.extendedProperties.private.{}' FROM events", files::NAME))?;
            let mut all = rows.query([])?;
            while let Some(r) = all.next()? {
                let word = |n: usize| r.get_ref(n).ok().and_then(|v| v.as_str().ok());
                if is(word(3)) || is(word(4)) {
                    found.insert((CalId::new(word(0).unwrap_or(""), word(1).unwrap_or("")), r.get(2)?));
                }
            }
            for c in waiting.iter().map(|w| &w.change) {
                let new = matches!(&c.what, Do::Make { event } if files::uids(event).any(|u| uids.contains(u)));
                if new || found.contains(&(c.calendar.clone(), c.event.clone())) {
                    found.extend(keys(c));
                }
            }
            let mut out: BTreeMap<(CalId, String), Value> = BTreeMap::new();
            for (calendar, id) in found {
                let Some((v, _)) = compose(t, &waiting, &calendar, &id)?.filter(|(_, s)| s.shows()) else { continue };
                if v.get("recurrence").is_some() {
                    out.extend(days_of(t, &waiting, &calendar, &id)?.into_iter().map(|d| ((calendar.clone(), text(&d, "id").to_owned()), d)));
                }
                out.insert((calendar, id), v);
            }
            Ok(out.into_iter().map(|((c, _), v)| (c, v)).collect())
        })
    }

    /// A calendar as its server has it, or, at another than Google's, what
    /// was changed about it here.
    pub fn calendar_json(&self, id: &CalId) -> Result<Option<Value>> {
        self.read(|t| {
            if !is_google(id) {
                return Ok(calendar_of(t, id)?.map(|(_, own)| own.get("list").cloned().unwrap_or_else(|| json!({}))));
            }
            let json: Option<String> = t.query_row("SELECT json FROM calendars WHERE account=?1 AND id=?2", [&*id.account, &*id.id], |r| r.get(0)).optional()?;
            let mut v = json.and_then(|j| serde_json::from_str(&j).ok());
            if let Some(v) = &mut v {
                lay_list(&all(t)?, id, v);
            }
            Ok(v)
        })
    }

    pub fn waiting(&self) -> Result<Vec<Waiting>> {
        self.read(all)
    }

    /// Puts an act in the queue, on the disk before anything shows it.
    pub fn put(&self, act: &Act) -> Result<Done> {
        let mut act = act.clone();
        self.write(|t, change| {
            let mut ns: Vec<i64> = Vec::new();
            for c in &mut act {
                if !is_google(&c.calendar) {
                    settle(t, c)?;
                    if stays_here(c) {
                        // (Nothing goes out for it. It has no place in the
                        // queue, and is done at once.)
                        change_own(t, change, c)?;
                        ns.push(0);
                        continue;
                    }
                }
                t.prepare_cached("INSERT INTO changes(account, json, needs) VALUES(?1, ?2, ?3)")?.execute(params![
                    &*c.calendar.account,
                    serde_json::to_string(c).unwrap_or_default(),
                    c.needs.and_then(|i| ns.get(i)).copied()
                ])?;
                ns.push(t.last_insert_rowid());
                for (calendar, event) in keys(c) {
                    touch(t, change, &calendar, &event)?;
                }
            }
            let told = !ns.is_empty();
            Ok((Done { act, ns, turn: None }, told))
        })
    }

    /// Takes an act back. What Google never got goes without a trace, and
    /// for the rest its opposite is queued. The answer is what does it all
    /// again.
    pub fn take_back(&self, done: &Done) -> Result<Done> {
        if let Some(t) = &done.turn {
            whole::turn(self, &t.inverse())?;
            return Ok(done.clone());
        }
        // What takes the step back, and what repeats it.
        let mut back: Act = Vec::new();
        let mut kept: Vec<(usize, usize)> = Vec::new();
        // The last goes first. But an answer for a whole series replaces
        // those of its days, so there the series is before them again.
        let mut order: Vec<usize> = (0..done.act.len().min(done.ns.len())).rev().collect();
        order.sort_by_key(|i| !(done.act[*i].answers() && done.act[*i].series().is_none()));
        self.write(|t, change| {
            for i in order {
                let (c, n) = (&done.act[i], &done.ns[i]);
                // (With the series' answer Google changed that of the day.)
                let all = kept.iter().find(|k| c.answers() && c.needs == Some(k.0)).map(|k| k.1);
                let tries: Option<(i64, i64)> = t.query_row("SELECT tries, held FROM changes WHERE n=?1", [n], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                match tries {
                    Some((tries, held)) if tries == 0 || held != 0 => {
                        t.execute("DELETE FROM changes WHERE n=?1", [n])?;
                        for (calendar, event) in keys(c) {
                            touch(t, change, &calendar, &event)?;
                        }
                        if all.is_none() {
                            continue;
                        }
                    }
                    _ => {}
                }
                kept.push((i, back.len()));
                back.push(Change { needs: all, ..c.inverse() });
                back.extend(found_again(c));
            }
            Ok(((), true))
        })?;
        let again = self.put(&back)?;
        // To repeat the step: what was removed as it was, and the opposite
        // of what was sent.
        let mut act = done.act.clone();
        for (i, b) in &kept {
            // (Only Google keeps what was deleted and says that it is
            // cancelled. Elsewhere it is deleted once more.)
            if matches!(act[*i].what, Do::Delete { .. }) && !is_google(&act[*i].calendar) {
                continue;
            }
            let mut again = back[*b].inverse();
            // (It takes the same days along once more.)
            if let (Do::Edit { lost, .. } | Do::Delete { lost, .. }, of) = (&mut again.what, change_lost(&act[*i])) {
                *lost = of.to_vec();
            }
            act[*i] = Change { needs: act[*i].needs, ..again };
        }
        Ok(Done { act, ns: again.ns, turn: None })
    }

    /// The first change of an account whose turn it is, with those that
    /// can go with it: more edits of the same event.
    pub(crate) fn turn(&self, address: &str, now: i64) -> Result<Vec<Waiting>> {
        self.read(|t| {
            let all = all(t)?;
            let needs = needs(t)?;
            let Some(i) = (0..all.len()).find(|i| *all[*i].change.calendar.account == *address && all[*i].change.after <= now && open(&all, *i, &needs)) else { return Ok(Vec::new()) };
            let first = &all[i];
            let mut out = vec![first.clone()];
            // (A new event that was sent before went as it was then.)
            let more = first.change.is_edit() || (matches!(first.change.what, Do::Make { .. }) && first.tries == 0);
            for w in all[i + 1..].iter().filter(|_| more) {
                let same = w.change.calendar == first.change.calendar && w.change.event == first.change.event;
                if same {
                    if !w.change.is_edit() || w.held != Held::Waits || w.change.after > now || w.change.mail != first.change.mail || needs.contains_key(&w.n) {
                        break;
                    }
                    out.push(w.clone());
                }
            }
            Ok(out)
        })
    }

    /// When the next change of an account can go. None: nothing waits, or
    /// what does needs the person.
    pub fn next_due(&self, address: &str) -> Result<Option<i64>> {
        self.read(|t| {
            let (all, needs) = (all(t)?, needs(t)?);
            Ok((0..all.len()).filter(|i| *all[*i].change.calendar.account == *address && open(&all, *i, &needs)).map(|i| all[i].change.after).min())
        })
    }

    /// Marks changes as on their way, before they are. False: one of them
    /// was taken back just now.
    pub(crate) fn sending(&self, ns: &[i64]) -> Result<bool> {
        self.write(|t, _| {
            let mut there = 0;
            for n in ns {
                there += t.execute("UPDATE changes SET tries=tries+1 WHERE n=?1", [n])?;
            }
            if there < ns.len() {
                for n in ns {
                    t.execute("UPDATE changes SET tries=tries-1 WHERE n=?1", [n])?;
                }
            }
            Ok((there == ns.len(), false))
        })
    }

    /// The server has these changes, and this is its event now. Both in one
    /// write, so that nothing shows in between.
    pub(crate) fn sent(&self, waiting: &[Waiting], said: &Part) -> Result<()> {
        let answer = said.events.first();
        self.write(|t, change| {
            for w in waiting {
                let c = &w.change;
                t.execute("DELETE FROM changes WHERE n=?1", [w.n])?;
                for (calendar, event) in keys(c) {
                    touch(t, change, &calendar, &event)?;
                }
                let gone = |t: &Transaction| t.execute("UPDATE events SET standing=3 WHERE account=?1 AND calendar=?2 AND id=?3", params![&*c.calendar.account, &*c.calendar.id, c.event]);
                match (&c.what, answer) {
                    (Do::Delete { .. }, _) if said.texts.is_empty() => {
                        gone(t)?;
                        if !is_google(&c.calendar) {
                            drop_event(t, change, &c.calendar, &c.event)?;
                        }
                    }
                    (Do::Move { to, .. }, Some(v)) => {
                        gone(t)?;
                        keep_event(t, change, &CalId::new(&c.calendar.account, to), v, None)?;
                    }
                    (Do::List { .. }, Some(v)) => _ = keep_calendar(t, change, &c.calendar.account, &c.calendar.id, v)?,
                    (_, Some(v)) => {
                        keep_event(t, change, &c.calendar, v, None)?;
                        // (Google can call a day of a series otherwise.)
                        touch(t, change, &c.calendar, text(v, "id"))?;
                    }
                    (_, None) => {}
                }
                // The days Google drops with this change, as it is about to
                // say so itself. (It is asked, should the sync not have it.)
                for v in change_lost(c).iter().filter(|_| is_google(&c.calendar)) {
                    let gone = json!({ "id": v["id"], "status": "cancelled", "recurringEventId": v["recurringEventId"], "originalStartTime": v["originalStartTime"] });
                    t.execute(
                        "UPDATE events SET json=?4, standing=1, change=?5 WHERE account=?1 AND calendar=?2 AND id=?3",
                        params![&*c.calendar.account, &*c.calendar.id, text(v, "id"), gone.to_string(), change],
                    )?;
                }
            }
            if let Some(w) = waiting.first() {
                keep_texts(t, change, &w.change.calendar, &said.texts, None)?;
                keep_taken(t, &w.change.calendar, &said.taken)?;
            }
            Ok(((), true))
        })
    }

    /// The server's version of an event, read on the way to changing it.
    pub(crate) fn saw(&self, calendar: &CalId, seen: &Seen) -> Result<()> {
        self.write(|t, change| {
            Ok(((), match &seen.text {
                Some(text) => keep_texts(t, change, calendar, std::slice::from_ref(text), None)?,
                None => keep_event(t, change, calendar, &seen.event, None)?,
            }))
        })
    }

    pub(crate) fn hold(&self, ns: &[i64], held: Held, why: &str) -> Result<()> {
        self.write(|t, change| {
            let code = Held::ALL.iter().position(|h| *h == held).unwrap_or(1) as i64;
            for n in ns {
                t.execute("UPDATE changes SET held=?2, why=?3 WHERE n=?1", params![n, code, why])?;
            }
            touch_all(t, change, ns)?;
            Ok(((), true))
        })
    }

    /// Not before then.
    pub(crate) fn put_off(&self, ns: &[i64], until: i64) -> Result<()> {
        self.write(|t, _| {
            for n in ns {
                let json: Option<String> = t.query_row("SELECT json FROM changes WHERE n=?1", [n], |r| r.get(0)).optional()?;
                if let Some(mut c) = json.and_then(|j| serde_json::from_str::<Change>(&j).ok()) {
                    c.after = until;
                    t.execute("UPDATE changes SET json=?2 WHERE n=?1", params![n, serde_json::to_string(&c).unwrap_or_default()])?;
                }
            }
            Ok(((), true))
        })
    }

    /// Sends a change that was held once more. With `mail`, that is who
    /// hears of it. After a clash the person's version wins: what Google
    /// has now is what theirs was changed from.
    pub fn retry(&self, n: i64, mail: Option<Mail>) -> Result<()> {
        self.write(|t, change| {
            let Some(w) = all(t)?.into_iter().find(|w| w.n == n) else { return Ok(((), false)) };
            let mut c = w.change;
            c.mail = mail.or(c.mail);
            if let Do::Edit { was, day, .. } = &mut c.what {
                // (A day that is as its series has it is nowhere by itself.)
                let said = match (row(t, &c.calendar, &c.event)?, day) {
                    (Some((v, s)), d) if s.shows() || d.is_none() => Some(v),
                    (_, Some(d)) => row(t, &c.calendar, &d.series)?.map(|(s, _)| day_of(&s, &d.original)),
                    _ => None,
                };
                if let Some(said) = said {
                    for (name, v) in was.iter_mut() {
                        *v = crate::change::part(&said, name);
                    }
                }
            }
            t.execute("UPDATE changes SET held=0, why='', json=?2 WHERE n=?1", params![n, serde_json::to_string(&c).unwrap_or_default()])?;
            touch_all(t, change, &[n])?;
            Ok(((), true))
        })
    }

    /// Lets some changes go that never went out, or that the server refused:
    /// all of them or none. False: one is on its way.
    pub(crate) fn let_go(&self, ns: &[i64]) -> Result<bool> {
        self.write(|t, change| {
            for n in ns {
                let of: Option<(i64, i64)> = t.query_row("SELECT tries, held FROM changes WHERE n=?1", [n], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                if !of.is_some_and(|(tries, held)| tries == 0 || held != 0) {
                    return Ok((false, false));
                }
            }
            touch_all(t, change, ns)?;
            for n in ns {
                t.execute("DELETE FROM changes WHERE n=?1", [n])?;
            }
            Ok((true, true))
        })
    }

    /// How sure an event is that isn't in the window. None: it was never here.
    pub(crate) fn standing(&self, calendar: &CalId, id: &str) -> Result<Option<Standing>> {
        self.read(|t| Ok(row(t, calendar, id)?.map(|r| r.1)))
    }

    /// Lets a change go: the person said so. With a new event that never
    /// came to be, its edits go too.
    pub fn discard(&self, n: i64) -> Result<()> {
        self.write(|t, change| {
            let all = all(t)?;
            let Some(w) = all.iter().find(|w| w.n == n) else { return Ok(((), false)) };
            let made = matches!(w.change.what, Do::Make { .. });
            let mut ns = vec![n];
            if made {
                ns.extend(all.iter().filter(|x| x.n > n && x.change.calendar.account == w.change.calendar.account && (x.change.event == w.change.event || x.change.series() == Some(&w.change.event))).map(|x| x.n));
            }
            // What had to wait for this one goes as well: the rest of a step
            // makes no sense without its first half.
            let needs = needs(t)?;
            ns.extend(all.iter().filter(|x| needs.get(&x.n) == Some(&n)).map(|x| x.n));
            touch_all(t, change, &ns)?;
            for n in &ns {
                t.execute("DELETE FROM changes WHERE n=?1", [n])?;
            }
            Ok(((), true))
        })
    }
}

fn touch_all(t: &Transaction, change: i64, ns: &[i64]) -> Result<()> {
    for w in all(t)?.iter().filter(|w| ns.contains(&w.n)) {
        for (calendar, event) in keys(&w.change) {
            touch(t, change, &calendar, &event)?;
        }
    }
    Ok(())
}

/// Which change waits for which other.
fn needs(t: &Transaction) -> Result<std::collections::HashMap<i64, i64>> {
    let mut rows = t.prepare_cached("SELECT n, needs FROM changes WHERE needs IS NOT NULL")?;
    let found = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(found.collect::<std::result::Result<_, _>>()?)
}

/// Whether nothing stands before a change: no earlier one of the same
/// event or its series, and not the one it needs.
fn open(all: &[Waiting], i: usize, needs: &std::collections::HashMap<i64, i64>) -> bool {
    let w = &all[i];
    let (event, series) = (&*w.change.event, w.change.series());
    w.held == Held::Waits
        && needs.get(&w.n).is_none_or(|n| !all.iter().any(|x| x.n == *n))
        && !all[..i].iter().any(|x| {
            x.change.calendar.account == w.change.calendar.account
                && match event {
                    "" => x.change.event.is_empty() && x.change.calendar == w.change.calendar,
                    _ => x.change.event == event || Some(&*x.change.event) == series || x.change.series() == Some(event),
                }
        })
}

/// A calendar's own name and colour, as far as they wait.
pub(crate) fn lay_list(waiting: &[Waiting], id: &CalId, v: &mut Value) {
    for w in waiting.iter().filter(|w| w.change.calendar == *id) {
        if let Do::List { to, .. } = &w.change.what {
            for (k, x) in to {
                lay(v, k, x);
            }
        }
    }
}
