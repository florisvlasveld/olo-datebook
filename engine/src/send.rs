//! Sends the waiting changes of one account, in their order. A change
//! leaves the queue only when Google has it, and an answer that got lost
//! never makes anything twice.

use serde_json::{Value, json};

use crate::{
    Store,
    change::{self, Change, Do, Mail, Parts, clashes, has_guests, is_done, is_private, lay},
    model::text,
    net::{Api, Fault, Mode, To, Write, escape},
    queue::{Held, Waiting},
    store::Trouble,
};

/// How often an event is read anew when it changes under our hands.
const AGAIN: usize = 5;

pub(crate) enum Failure {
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

/// How sending a change ended, when the connection and the account were
/// fine.
enum End {
    /// Google has it, and this is its answer.
    Done(Value),
    Held(Held, String),
}

pub(crate) struct Sender<'a> {
    pub store: &'a Store,
    pub api: &'a Api,
    pub now: i64,
    pub stop: &'a dyn Fn() -> bool,
}

/// Everything whose turn it is. How many changes went.
pub(crate) fn all(s: &Sender) -> Result<usize, Failure> {
    let mut sent = 0;
    loop {
        if Mode::of(s.store)? == Mode::ReadOnly {
            return Ok(sent);
        }
        let turn = s.store.turn(&s.api.address, s.now)?;
        if turn.is_empty() {
            return Ok(sent);
        }
        if (s.stop)() {
            return Err(Fault::Stopped.into());
        }
        let ns: Vec<i64> = turn.iter().map(|w| w.n).collect();
        if !s.store.sending(&ns)? {
            continue;
        }
        match s.send(&turn) {
            Ok(End::Done(answer)) => {
                s.store.sent(&turn, Some(&answer).filter(|v| v.is_object()))?;
                sent += ns.len();
            }
            Ok(End::Held(held, why)) => s.store.hold(&ns, held, &why)?,
            // (Someone else keeps changing it: a little later again.)
            Err(Failure::Net(Fault::Changed)) => s.store.put_off(&ns, s.now + 30)?,
            Err(Failure::Net(Fault::Unknown | Fault::Expired)) => s.store.hold(&ns, Held::Refused, "Google doesn’t have this event any more.")?,
            Err(Failure::Net(f @ (Fault::Refused(..) | Fault::Exists | Fault::Guarded(_)))) => {
                let why = match f {
                    Fault::Refused(_, words) if !words.is_empty() => words,
                    other => other.to_string(),
                };
                s.store.hold(&ns, Held::Refused, &why)?;
            }
            // The network, the sign-in or Google itself: all of it stays,
            // and nothing after it is tried.
            Err(e) => return Err(e),
        }
    }
}

fn place(calendar: &str, event: &str) -> String {
    format!("calendars/{}/events/{}", escape(calendar), escape(event))
}

impl Sender<'_> {
    fn write(&self, w: &Write) -> Result<Value, Failure> {
        // (Asked each time: the person can turn changes off meanwhile.)
        Ok(self.api.write(&Mode::of(self.store)?, w)?)
    }

    /// An event as Google has it now. None: it doesn't know it.
    fn look(&self, calendar: &str, event: &str) -> Result<Option<Value>, Failure> {
        match self.api.get(&place(calendar, event)) {
            Ok(v) => Ok(Some(v)),
            Err(Fault::Unknown | Fault::Expired) => Ok(None),
            Err(e) => Err(e.into()),
        }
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
                    && let Some(v) = self.look(to, &c.event)?.filter(|v| text(v, "status") != "cancelled")
                {
                    return Ok(End::Done(v));
                }
                let Some(now) = self.look(&c.calendar.id, &c.event)? else { return Err(Fault::Unknown.into()) };
                if has_guests(&now) && c.mail.is_none() {
                    return Ok(End::Held(Held::Asks, String::new()));
                }
                let w = Write { to: To::Move { calendar: &c.calendar.id, event: &c.event, to }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: None };
                Ok(End::Done(self.write(&w)?))
            }
            Do::List { to, .. } => {
                let w = Write { to: To::List { calendar: &c.calendar.id }, mail: Mail::Nobody, etag: None, body: Some(Value::Object(to.clone())) };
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
        if has_guests(&event) && c.mail.is_none() {
            return Ok(End::Held(Held::Asks, String::new()));
        }
        // Sent before, and the answer never came: it may be there.
        if first.tries > 0
            && let Some(v) = self.look(&c.calendar.id, &c.event)?
        {
            return Ok(End::Done(v));
        }
        let w = Write { to: To::Make { calendar: &c.calendar.id }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: Some(event) };
        match self.write(&w) {
            Err(Failure::Net(Fault::Exists)) => match self.look(&c.calendar.id, &c.event)? {
                Some(v) => Ok(End::Done(v)),
                None => Err(Fault::Exists.into()),
            },
            other => Ok(End::Done(other?)),
        }
    }

    /// The day of a series that this change is about, by the name Google
    /// has for it.
    fn day(&self, c: &Change) -> Result<Option<Value>, Failure> {
        if let Some(v) = self.look(&c.calendar.id, &c.event)? {
            return Ok(Some(v));
        }
        let Do::Edit { day: Some(day), .. } = &c.what else { return Ok(None) };
        let at = ["dateTime", "date"].iter().map(|k| text(&day.original, k)).find(|s| !s.is_empty()).unwrap_or("");
        let found = match self.api.get(&format!("{}/instances?originalStart={}&showDeleted=true&maxResults=1", place(&c.calendar.id, &day.series), escape(at))) {
            Err(Fault::Unknown | Fault::Expired) => return Ok(None),
            other => other?,
        };
        Ok(found.pointer("/items/0").cloned())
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
        for _ in 0..AGAIN {
            let Some(now) = self.day(c)? else { return self.revive(c, &to) };
            self.store.saw(&c.calendar, &now)?;
            if text(&now, "status") == "cancelled" && !to.contains_key("status") {
                return Ok(End::Held(Held::Refused, "This event was deleted meanwhile.".into()));
            }
            // Someone else's event comes back by an answer, and only by Yes
            // or Maybe. Any other is given after that.
            if text(&now, "status") == "cancelled" && to.get("status") == Some(&json!("confirmed")) && change::is_theirs(&now) {
                let Some(mail) = c.mail else { return Ok(End::Held(Held::Asks, String::new())) };
                let own = to.get("reply").filter(|r| matches!(text(r, "responseStatus"), "accepted" | "tentative"));
                let (reply, mail) = own.map_or_else(|| (json!({ "responseStatus": "tentative" }), Mail::Nobody), |r| (r.clone(), mail));
                let mut new = now.clone();
                lay(&mut new, "reply", &reply);
                new["attendeesOmitted"] = json!(true);
                let w = Write { to: To::Patch { calendar: &c.calendar.id, event: text(&now, "id") }, mail, etag: None, body: Some(change::body(&new, &Parts::from_iter([("reply".to_owned(), reply)]))) };
                let v = self.write(&w)?;
                if text(&v, "status") == "cancelled" {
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
                return Ok(End::Done(now));
            }
            let mut new = now.clone();
            for (name, v) in &left {
                lay(&mut new, name, v);
            }
            let private = left.keys().all(|k| is_private(k));
            let mail = match c.mail {
                _ if private => Mail::Nobody,
                Some(m) => m,
                None if has_guests(&now) || has_guests(&new) => return Ok(End::Held(Held::Asks, String::new())),
                None => Mail::Nobody,
            };
            let w = Write {
                to: To::Patch { calendar: &c.calendar.id, event: text(&now, "id") },
                mail,
                etag: Some(text(&now, "etag").to_owned()).filter(|e| !e.is_empty()),
                body: Some(change::body(&new, &left)),
            };
            match self.write(&w) {
                Err(Failure::Net(Fault::Changed)) => {}
                Err(Failure::Net(Fault::Refused(..) | Fault::Expired)) if to.contains_key("status") && text(&now, "status") == "cancelled" => return self.revive(c, &to),
                other => return Ok(End::Done(other?)),
            }
        }
        Err(Fault::Changed.into())
    }

    /// Undoing a deletion of an event that Google has forgotten: it is made
    /// anew from our own copy. Not one with guests, who would be invited to
    /// something that looks new to them.
    fn revive(&self, c: &Change, to: &Parts) -> Result<End, Failure> {
        let back = to.get("status") == Some(&json!("confirmed"));
        let Some(old) = self.store.said(&c.calendar, &c.event)?.filter(|v| back && c.series().is_none() && v.get("start").is_some() && !has_guests(v)) else { return Err(Fault::Unknown.into()) };
        let mut new = change::anew(&old);
        // (The ID follows from the old one, so that a lost answer doesn't
        // make a second.)
        new["id"] = json!(format!("{}again", c.event.split('_').next().unwrap_or(&c.event)));
        let w = Write { to: To::Make { calendar: &c.calendar.id }, mail: Mail::Nobody, etag: None, body: Some(new.clone()) };
        match self.write(&w) {
            Err(Failure::Net(Fault::Exists)) => Ok(End::Done(self.look(&c.calendar.id, text(&new, "id"))?.unwrap_or(new))),
            other => Ok(End::Done(other?)),
        }
    }

    fn delete(&self, c: &Change) -> Result<End, Failure> {
        let Some(now) = self.look(&c.calendar.id, &c.event)?.filter(|v| text(v, "status") != "cancelled") else { return Ok(End::Done(Value::Null)) };
        if has_guests(&now) && c.mail.is_none() {
            return Ok(End::Held(Held::Asks, String::new()));
        }
        let w = Write { to: To::Delete { calendar: &c.calendar.id, event: &c.event }, mail: c.mail.unwrap_or(Mail::Nobody), etag: None, body: None };
        match self.write(&w) {
            // (Someone was first.)
            Err(Failure::Net(Fault::Expired | Fault::Unknown)) => Ok(End::Done(Value::Null)),
            other => other.map(|_| End::Done(Value::Null)),
        }
    }
}
