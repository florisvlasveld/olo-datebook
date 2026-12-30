//! The meeting rooms of the stand-in. A room answers a moment after it was
//! asked, by the rules that Google gives on its pages.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Cal, State, moment, people::counts, write::mail_of};
use crate::{
    change::day_of,
    model::{text, yes},
    rooms,
};

pub(super) struct Room {
    /// Which account can ask for it.
    pub account: String,
    pub address: String,
    pub name: String,
    /// Whether that account sees when it is taken.
    pub shares: bool,
    pub kind: Kind,
    /// What people who aren't here have in it.
    pub calendar: Cal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Ordinary,
    /// It says no to everyone.
    Nobody,
    /// When it is taken Google puts another room in its place.
    Replaced,
}

/// An event with a room that hasn't answered.
pub(super) struct Waits {
    from: Instant,
    whose: String,
    calendar: String,
    id: String,
}

const YEAR: i64 = 365 * 24 * 3600;

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v["attendees"].as_array().into_iter().flatten()
}

/// What the event has a room for, in seconds.
fn span(v: &Value) -> Option<(i64, i64)> {
    Some((moment(&v["start"])?, moment(&v["end"])?))
}

impl State {
    fn room(&self, address: &str) -> Option<&Room> {
        self.rooms.iter().find(|r| r.address.eq_ignore_ascii_case(address))
    }

    /// What is in a room between two moments: of others, and what an account
    /// here has booked it for. A room that said no to it doesn't have it.
    pub(super) fn in_room(&self, r: &Room, from: i64, to: i64) -> Vec<Value> {
        let mut all = r.calendar.each_day(from, to);
        for v in self.accounts.values().flat_map(|a| &a.calendars).flat_map(|c| c.each_day(from, to)) {
            let has = list(&v).any(|g| mail_of(g) == r.address && text(g, "responseStatus") == "accepted");
            if has && !all.iter().any(|x| (text(x, "iCalUID"), &x["start"]) == (text(&v, "iCalUID"), &v["start"])) {
                all.push(v);
            }
        }
        all
    }

    /// What of an event has a room, as Google takes it from a program: its
    /// name is Google's to give, and it hasn't answered when it is new or is
    /// asked again.
    pub(super) fn ask_rooms(&self, v: &mut Value, was: Option<&Value>, again: bool) {
        let mut there: Vec<String> = Vec::new();
        for g in v.get_mut("attendees").and_then(Value::as_array_mut).into_iter().flatten().filter(|g| rooms::is_room(text(g, "email"))) {
            let address = mail_of(g);
            let before = was.and_then(|w| list(w).find(|b| mail_of(b) == address)).filter(|_| !again);
            g["responseStatus"] = before.map_or(json!("needsAction"), |b| b["responseStatus"].clone());
            if let Some(r) = self.room(&address) {
                g["displayName"] = json!(r.name);
            }
            there.push(address);
        }
        // (One that went off the list goes out of the place too. One that is
        // new is in it at once, before it answers.)
        let had = |a: &String| was.is_some_and(|w| list(w).any(|g| mail_of(g) == *a));
        let gone: Vec<&str> = was.into_iter().flat_map(list).filter(|g| rooms::is_room(text(g, "email")) && !there.contains(&mail_of(g))).map(|g| text(g, "displayName")).collect();
        let new: Vec<&str> = there.iter().filter(|a| !had(a)).filter_map(|a| self.room(a)).map(|r| r.name.as_str()).collect();
        self.place(v, &gone, &new);
    }

    /// Names go in the place behind what is there, but for one that it has.
    fn place(&self, v: &mut Value, out: &[&str], put: &[&str]) {
        let now = text(v, "location").to_owned();
        let mut new = rooms::without(&now, out);
        for name in put.iter().filter(|p| !p.is_empty()) {
            if rooms::without(&new, &[name]) == new {
                new = if new.is_empty() { (*name).to_owned() } else { format!("{new}, {name}") };
            }
        }
        if new.is_empty() {
            _ = v.as_object_mut().map(|o| o.remove("location"));
        } else if new != now {
            v["location"] = json!(new);
        }
    }

    /// An event that was saved: its rooms answer in a moment.
    pub(super) fn waits(&mut self, whose: &str, calendar: &str, v: &Value) {
        if text(v, "status") != "cancelled" && list(v).any(|g| rooms::is_room(text(g, "email")) && text(g, "responseStatus") == "needsAction") {
            self.waiting.push(Waits { from: Instant::now(), whose: whose.into(), calendar: calendar.into(), id: text(v, "id").into() });
        }
    }

    /// The answers of rooms that were asked long enough ago. Every request
    /// looks here first.
    pub(super) fn rooms_answer(&mut self, all: bool) {
        let ready = |w: &Waits, after: Duration| all || w.from.elapsed() >= after;
        let after = self.room_wait;
        let (now, later): (Vec<Waits>, Vec<Waits>) = std::mem::take(&mut self.waiting).into_iter().partition(|w| ready(w, after));
        self.waiting = later;
        for w in now {
            self.answer_one(&w);
        }
    }

    fn answer_one(&mut self, w: &Waits) {
        let Some(mut v) = self.accounts.get(&w.whose).and_then(|a| a.calendars.iter().find(|c| text(&c.item, "id") == w.calendar)).and_then(|c| c.find(&w.id)).filter(|v| text(v, "status") != "cancelled") else { return };
        let asked: Vec<String> = list(&v).filter(|g| rooms::is_room(text(g, "email")) && text(g, "responseStatus") == "needsAction").map(mail_of).collect();
        let Some((from, to)) = span(&v) else { return };
        // The days of a series, for a year on.
        let days: Vec<Value> = if v.get("recurrence").is_some_and(|r| r.as_array().is_some_and(|r| !r.is_empty())) {
            let mut one = Cal::default();
            one.events.insert(w.id.clone(), (v.clone(), 0));
            one.each_day(from, from + YEAR)
        } else {
            vec![v.clone()]
        };
        self.change += 1;
        let mut apart: Vec<Value> = Vec::new();
        for address in asked {
            let Some(r) = self.room(&address) else { continue };
            let taken = |v: &&Value| {
                let Some((a, b)) = span(v) else { return false };
                self.in_room(r, a, b).iter().any(|x| counts(x) && text(x, "iCalUID") != text(v, "iCalUID") && span(x).is_some_and(|(c, d)| c < b && a < d))
            };
            let not: Vec<Value> = if r.kind == Kind::Nobody { days.clone() } else { days.iter().filter(taken).cloned().collect() };
            let whole = not.len() > 8 || not.len() * 2 > days.len();
            let other = self.rooms.iter().find(|o| o.kind == Kind::Ordinary && o.shares && o.account == r.account && !self.in_room(o, from, to).iter().any(counts)).filter(|_| r.kind == Kind::Replaced && whole);
            let (name, other) = (r.name.clone(), other.map(|o| (o.address.clone(), o.name.clone())));
            for g in v["attendees"].as_array_mut().into_iter().flatten().filter(|g| mail_of(g) == address) {
                match &other {
                    Some((address, name)) => (g["email"], g["displayName"], g["responseStatus"]) = (json!(address), json!(name), json!("accepted")),
                    None => g["responseStatus"] = json!(if whole { "declined" } else { "accepted" }),
                }
            }
            match other {
                Some((_, new)) => self.place(&mut v, &[&name], &[&new]),
                None if whole => self.place(&mut v, &[&name], &[]),
                None => self.place(&mut v, &[], &[&name]),
            }
            // (The days on which it is taken are by themselves.)
            if !whole && days.len() > 1 {
                for d in &not {
                    let mut day = day_of(&v, &d["originalStartTime"]);
                    for g in day["attendees"].as_array_mut().into_iter().flatten().filter(|g| mail_of(g) == address) {
                        g["responseStatus"] = json!("declined");
                    }
                    self.place(&mut day, &[&name], &[]);
                    apart.push(day);
                }
            }
        }
        for v in [v].iter().chain(&apart) {
            let v = self.keep(&w.whose, &w.calendar, v);
            if yes(&v["organizer"], "self") {
                self.spread(&w.whose, &v);
            }
        }
    }

    /// What a script tells about rooms: `{"rooms": {"wait": SECONDS}}`, and
    /// `{"rooms": {"now": true}}`, `{"rooms": {"take": ADDRESS, "event": {…}}}`.
    pub(super) fn told_rooms(&mut self, p: &Value) -> Option<()> {
        if let Some(s) = p["wait"].as_f64() {
            self.room_wait = Duration::from_secs_f64(s);
        }
        if yes(p, "now") {
            self.rooms_answer(true);
        }
        if let Some(e) = p.get("event") {
            let change = self.change;
            let r = self.rooms.iter_mut().find(|r| r.address == text(p, "take"))?;
            r.calendar.events.insert(text(e, "id").to_owned(), (e.clone(), change));
        }
        Some(())
    }
}
