//! Sends the waiting changes of one account, in their order. A change
//! leaves the queue only when its server has it, and an answer that got lost
//! never makes anything twice.

use serde_json::{Value, json};

use crate::{
    busy,
    change::{self, Change, Do, Mail, Parts, clashes, has_guests, is_done, is_google, is_private, lay},
    model::{CalId, text},
    net::{Fault, Mode, To, Write},
    queue::{Held, Waiting},
    server::{Ask, MAILS, Mails, Part, Seen, Server},
    sync::Failure,
};

/// How often an event is read anew when it changes under our hands.
const AGAIN: usize = 5;

/// How sending a change ended, when the connection and the account were
/// fine.
enum End {
    /// The server has it, and this is its answer.
    Done(Part),
    Held(Held, String),
}

pub(crate) struct Sender<'a> {
    pub server: &'a dyn Server,
    /// (A change that is under way isn't stopped.)
    pub ask: Ask<'a>,
    /// Asked before each change.
    pub stop: &'a dyn Fn() -> bool,
}

/// Everything whose turn it is. How many changes went, and whether one of
/// them asked a room.
pub(crate) fn all(s: &Sender) -> Result<(usize, bool), Failure> {
    let (store, now) = (s.ask.store, s.ask.now);
    let (mut sent, mut asked) = (0, false);
    loop {
        if Mode::of(store)? == Mode::ReadOnly {
            return Ok((sent, asked));
        }
        let turn = store.turn(s.server.account(), now)?;
        if turn.is_empty() {
            return Ok((sent, asked));
        }
        if (s.stop)() {
            return Err(Fault::Stopped.into());
        }
        let ns: Vec<i64> = turn.iter().map(|w| w.n).collect();
        if !store.sending(&ns)? {
            continue;
        }
        match s.send(&turn) {
            Ok(End::Done(answer)) => {
                asked |= turn.iter().any(|w| asks(&w.change)) && answer.events.iter().any(change::has_rooms);
                store.sent(&turn, &answer)?;
                sent += ns.len();
            }
            Ok(End::Held(held, why)) => store.hold(&ns, held, &why)?,
            // (Someone else keeps changing it: a little later again.)
            Err(Failure::Net(Fault::Changed)) => store.put_off(&ns, now + 30)?,
            Err(Failure::Net(Fault::Unknown | Fault::Expired)) => store.hold(&ns, Held::Refused, &format!("{} doesn’t have this event any more.", s.server.name()))?,
            Err(Failure::Net(f @ (Fault::Refused(..) | Fault::Exists | Fault::Guarded(_)))) => {
                let why = match f {
                    Fault::Refused(_, words) if !words.is_empty() => words,
                    other => other.by(s.server.name()),
                };
                store.hold(&ns, Held::Refused, &why)?;
            }
            // The network, the sign-in or Google itself: all of it stays,
            // and nothing after it is tried.
            Err(e) => return Err(e),
        }
    }
}

/// Whether a change makes a room answer, when the event has one.
fn asks(c: &Change) -> bool {
    match &c.what {
        Do::Make { .. } => true,
        Do::Edit { to, .. } => ["guests", "when", "recurrence", "status"].iter().any(|k| to.contains_key(*k)),
        _ => false,
    }
}

impl Sender<'_> {
    fn write(&self, w: &Write) -> Result<Part, Failure> {
        // (Asked each time: the person can turn changes off meanwhile.)
        self.server.write(&self.ask, &Mode::of(self.ask.store)?, w)
    }

    /// An event as the server has it now. None: it doesn't know it.
    fn look(&self, calendar: &CalId, event: &str) -> Result<Option<Seen>, Failure> {
        self.server.seen(&self.ask, calendar, event, None)
    }

    /// Whether anyone would hear of a change to an event, so that the person
    /// has to have said that they may. A server that mails by itself looks at
    /// a series and all its days together.
    fn tells(&self, seen: &Seen) -> Result<bool, Failure> {
        match &seen.text {
            None => Ok(has_guests(&seen.event)),
            Some(t) => Ok(self.mails()? && (change::has_others(&seen.event) || t.events.iter().flatten().any(change::has_others))),
        }
    }

    /// Whether the server mails guests by itself, as far as is known. (One
    /// that doesn't has nobody hear of anything.)
    fn mails(&self) -> Result<bool, Failure> {
        Ok(Mails::read(self.ask.store.meta(&format!("{MAILS}{}", self.server.account()))?.as_deref()) != Mails::Never)
    }

    fn send(&self, turn: &[Waiting]) -> Result<End, Failure> {
        let first = &turn[0];
        let c = &first.change;
        match &c.what {
            Do::Make { event } => self.make(first, event, &turn[1..]),
            Do::Edit { .. } => self.edit(c, turn),
            Do::Delete { .. } => self.delete(c),
            Do::Move { to, .. } => {
                // (Its answer may have been lost.)
                if first.tries > 0
                    && let Some(v) = self.look(&CalId::new(&c.calendar.account, to), &c.event)?.filter(|v| text(&v.event, "status") != "cancelled")
                {
                    return Ok(End::Done(v.part()));
                }
                let Some(now) = self.look(&c.calendar, &c.event)? else { return Err(Fault::Unknown.into()) };
                if has_guests(&now.event) && c.mail.is_none() {
                    return Ok(End::Held(Held::Asks, String::new()));
                }
                let w = Write { to: To::Move { calendar: &c.calendar.id, event: &c.event, to }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: None, on: None };
                Ok(End::Done(self.write(&w)?))
            }
            Do::List { to, .. } => {
                let w = Write { to: To::List { calendar: &c.calendar.id }, mail: Mail::Nobody, etag: None, body: Some(Value::Object(to.clone())), on: None };
                Ok(End::Done(self.write(&w)?))
            }
        }
    }

    fn make(&self, first: &Waiting, event: &Value, edits: &[Waiting]) -> Result<End, Failure> {
        let c = &first.change;
        let mut event = event.clone();
        for w in edits {
            if let Do::Edit { to, .. } = &w.change.what {
                for (name, v) in to {
                    lay(&mut event, name, v);
                }
            }
        }
        let tells = if is_google(&c.calendar) { has_guests(&event) } else { change::has_others(&event) && self.mails()? };
        if tells && c.mail.is_none() {
            return Ok(End::Held(Held::Asks, String::new()));
        }
        // Sent before, and the answer never came: it may be there.
        if first.tries > 0
            && let Some(v) = self.look(&c.calendar, &c.event)?
        {
            return Ok(End::Done(v.part()));
        }
        let w = Write { to: To::Make { calendar: &c.calendar.id }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: Some(event.clone()), on: None };
        match self.write(&w) {
            Err(Failure::Net(Fault::Exists)) => match self.look(&c.calendar, &c.event)? {
                // (The block of an event always has the same ID, and it was
                // taken away before.)
                Some(v) if text(&v.event, "status") == "cancelled" && v.text.is_none() && busy::is_whole(&event) => {
                    let all = ["status", "when", "recurrence", "summary", "visibility", "transparency", "reminders", "extendedProperties"];
                    let body = change::body(&event, &all.map(|k| (k.to_owned(), Value::Null)).into_iter().collect());
                    Ok(End::Done(self.write(&Write { to: To::Patch { calendar: &c.calendar.id, event: &c.event }, mail: Mail::Nobody, etag: None, body: Some(body), on: None })?))
                }
                Some(v) => Ok(End::Done(v.part())),
                None => Err(Fault::Exists.into()),
            },
            other => Ok(End::Done(other?)),
        }
    }

    fn edit(&self, c: &Change, turn: &[Waiting]) -> Result<End, Failure> {
        // One change out of several: the last word on each part, and the
        // first on what it was.
        let (mut to, mut was) = (Parts::new(), Parts::new());
        for w in turn {
            if let Do::Edit { to: t, was: before, .. } = &w.change.what {
                for (name, v) in t {
                    let v = match (name.as_str(), to.get("guests")) {
                        ("guests", Some(old)) => change::joined(old, v),
                        _ => v.clone(),
                    };
                    to.insert(name.clone(), v);
                }
                for (name, v) in before {
                    was.entry(name.clone()).or_insert_with(|| v.clone());
                }
            }
        }
        let day = if let Do::Edit { day, .. } = &c.what { day.as_ref() } else { None };
        for _ in 0..AGAIN {
            let Some(seen) = self.server.seen(&self.ask, &c.calendar, &c.event, day)? else {
                if let Some(end) = self.revive(c, &to)? {
                    return Ok(end);
                }
                continue;
            };
            self.ask.store.saw(&c.calendar, &seen)?;
            let now = seen.event.clone();
            if text(&now, "status") == "cancelled" && !to.contains_key("status") {
                return Ok(End::Held(Held::Refused, "This event was deleted meanwhile.".into()));
            }
            // Someone else's event comes back by an answer, and only by Yes
            // or Maybe. Any other is given after that.
            if text(&now, "status") == "cancelled" && to.get("status") == Some(&json!("confirmed")) && change::is_theirs(&now) && seen.text.is_none() {
                let Some(mail) = c.mail else { return Ok(End::Held(Held::Asks, String::new())) };
                let own = to.get("reply").filter(|r| matches!(text(r, "responseStatus"), "accepted" | "tentative"));
                let (reply, mail) = own.map_or_else(|| (json!({ "responseStatus": "tentative" }), Mail::Nobody), |r| (r.clone(), mail));
                let mut new = now.clone();
                lay(&mut new, "reply", &reply);
                new["attendeesOmitted"] = json!(true);
                let w = Write { to: To::Patch { calendar: &c.calendar.id, event: text(&now, "id") }, mail, etag: None, body: Some(change::body(&new, &Parts::from_iter([("reply".to_owned(), reply)]))), on: seen.text.as_ref() };
                let v = self.write(&w)?;
                if v.events.first().is_some_and(|v| text(v, "status") == "cancelled") {
                    return Err(Fault::Unknown.into());
                }
                continue;
            }
            // (A deleted event that comes back has no edit of anyone else's.)
            if text(&now, "status") != "cancelled" {
                let theirs: Parts = to.iter().filter(|(name, v)| was.get(*name).is_some_and(|w| clashes(&now, name, w, v))).map(|(name, _)| (name.clone(), change::part(&now, name))).collect();
                if !theirs.is_empty() {
                    return Ok(End::Held(Held::Clash, serde_json::to_string(&theirs).unwrap_or_default()));
                }
            }
            let left: Parts = to.iter().filter(|(name, v)| !is_done(&now, name, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
            if left.is_empty() {
                return Ok(End::Done(seen.part()));
            }
            let mut new = now.clone();
            for (name, v) in &left {
                lay(&mut new, name, v);
            }
            let private = left.keys().all(|k| is_private(k));
            let mail = match c.mail {
                _ if private => Mail::Nobody,
                Some(m) => m,
                None if self.tells(&seen)? || (if seen.text.is_some() { change::has_others(&new) && self.mails()? } else { has_guests(&new) }) => return Ok(End::Held(Held::Asks, String::new())),
                None => Mail::Nobody,
            };
            let w = Write {
                to: To::Patch { calendar: &c.calendar.id, event: text(&now, "id") },
                mail,
                etag: Some(text(&now, "etag").to_owned()).filter(|e| !e.is_empty()),
                body: Some(change::body(&new, &left)),
                on: seen.text.as_ref(),
            };
            match self.write(&w) {
                Err(Failure::Net(Fault::Changed)) => {}
                Err(Failure::Net(Fault::Refused(..) | Fault::Expired)) if to.contains_key("status") && text(&now, "status") == "cancelled" && seen.text.is_none() => {
                    if let Some(end) = self.revive(c, &to)? {
                        return Ok(end);
                    }
                }
                other => return Ok(End::Done(other?)),
            }
        }
        Err(Fault::Changed.into())
    }

    /// Undoing a deletion of an event that the server doesn't have any more:
    /// its text is put back, or it is made anew from our own copy. Not one
    /// with guests, who would be invited to something that looks new to them.
    /// None: it is there again, and what else changes can go on.
    fn revive(&self, c: &Change, to: &Parts) -> Result<Option<End>, Failure> {
        let back = to.get("status") == Some(&json!("confirmed"));
        if let Some(old) = self.ask.store.text(&c.calendar, &c.event)?.filter(|_| back && c.series().is_none()) {
            let tells = old.events.iter().flatten().any(change::has_others) && self.mails()?;
            // (It went without a word, and can't come back like that.)
            if tells && c.mail != Some(Mail::All) {
                return Ok(Some(End::Held(Held::Asks, String::new())));
            }
            let w = Write { to: To::Back { calendar: &c.calendar.id, event: &c.event }, mail: if tells { Mail::All } else { Mail::Nobody }, etag: None, body: None, on: Some(&old) };
            return match self.write(&w) {
                Ok(_) | Err(Failure::Net(Fault::Exists)) => Ok(None),
                Err(e) => Err(e),
            };
        }
        let Some(old) = self.ask.store.said(&c.calendar, &c.event)?.filter(|v| back && c.series().is_none() && v.get("start").is_some() && !has_guests(v)) else { return Err(Fault::Unknown.into()) };
        let mut new = change::anew(&old);
        // (The ID follows from the old one, so that a lost answer doesn't
        // make a second.)
        new["id"] = json!(format!("{}again", c.event.split('_').next().unwrap_or(&c.event)));
        // (What was changed about it since goes along.)
        to.iter().filter(|(k, _)| *k != "status").for_each(|(k, v)| lay(&mut new, k, v));
        let w = Write { to: To::Make { calendar: &c.calendar.id }, mail: Mail::Nobody, etag: None, body: Some(new.clone()), on: None };
        Ok(Some(End::Done(match self.write(&w) {
            Err(Failure::Net(Fault::Exists)) => self.look(&c.calendar, text(&new, "id"))?.map_or_else(|| Part { events: vec![new], ..Part::default() }, Seen::part),
            other => other?,
        })))
    }

    fn delete(&self, c: &Change) -> Result<End, Failure> {
        for _ in 0..AGAIN {
            let Some(now) = self.look(&c.calendar, &c.event)?.filter(|v| text(&v.event, "status") != "cancelled") else { return Ok(End::Done(Part::default())) };
            if self.tells(&now)? && c.mail.is_none() {
                return Ok(End::Held(Held::Asks, String::new()));
            }
            if now.text.is_some() {
                // (Undo puts back what was there last.)
                self.ask.store.saw(&c.calendar, &now)?;
            }
            let w = Write { to: To::Delete { calendar: &c.calendar.id, event: &c.event }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: None, on: now.text.as_ref() };
            match self.write(&w) {
                // (Someone was first.)
                Err(Failure::Net(Fault::Expired | Fault::Unknown)) => return Ok(End::Done(Part::default())),
                Err(Failure::Net(Fault::Changed)) => {}
                other => return other.map(End::Done),
            }
        }
        Err(Fault::Changed.into())
    }
}
