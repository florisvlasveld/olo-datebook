//! The other people of the stand-in, and when they are busy.

use std::collections::HashMap;

use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Cal, State, moment, refusal, write};
use crate::model::{text, yes};

/// Someone whose time an account may see.
pub(super) struct Other {
    /// Which account is let in.
    pub account: String,
    pub address: String,
    /// "details", "busy" or "nothing".
    pub shares: String,
    pub hours: Value,
    pub calendar: Cal,
}

/// Whether an event takes the time of whoever has it.
pub(super) fn counts(v: &Value) -> bool {
    let no = |g: &Value| yes(g, "self") && text(g, "responseStatus") == "declined";
    text(v, "transparency") != "transparent" && text(v, "status") != "cancelled" && !v["attendees"].as_array().into_iter().flatten().any(no)
}

impl State {
    pub(super) fn free_busy(&mut self, whose: &str, asked: &Value) -> (u16, Value) {
        if self.accounts.get(whose).is_none_or(|a| a.off) {
            return (403, refusal(403, "SERVICE_DISABLED"));
        }
        let at = |k: &str| text(asked, k).parse::<Timestamp>().ok().map(|t| t.as_second());
        let (Some(from), Some(to)) = (at("timeMin"), at("timeMax")) else { return (400, refusal(400, "required")) };
        let items: Vec<String> = asked["items"].as_array().into_iter().flatten().map(|i| text(i, "id").to_owned()).collect();
        let mut out = json!({});
        for id in &items {
            out[id] = match self.times(whose, id, from, to) {
                _ if items.len() > 50 => json!({ "errors": [{ "domain": "global", "reason": "tooManyCalendarsRequested" }], "busy": [] }),
                None => json!({ "errors": [{ "domain": "global", "reason": "notFound" }], "busy": [] }),
                Some(all) => {
                    let spans = all.iter().filter(|v| counts(v)).filter_map(|v| Some((moment(&v["start"])?.max(from), moment(&v["end"])?.min(to)))).collect();
                    let stamp = |t: i64| Timestamp::from_second(t).unwrap_or_default().to_string();
                    json!({ "busy": crate::people::together(spans).into_iter().map(|(a, b)| json!({ "start": stamp(a), "end": stamp(b) })).collect::<Vec<_>>() })
                }
            };
        }
        (200, json!({ "kind": "calendar#freeBusy", "timeMin": asked["timeMin"], "timeMax": asked["timeMax"], "calendars": out }))
    }

    /// What someone has in this time. None: this account can't see them.
    fn times(&self, whose: &str, id: &str, from: i64, to: i64) -> Option<Vec<Value>> {
        if let Some(r) = self.rooms.iter().find(|r| r.address == id) {
            return (r.account == whose && r.shares).then(|| self.in_room(r, from, to));
        }
        if let Some(c) = self.accounts.get(whose)?.calendars.iter().find(|c| text(&c.item, "id") == id) {
            return Some(c.each_day(from, to));
        }
        let o = self.people.iter().find(|o| o.account == whose && o.address == id && o.shares != "nothing")?;
        let mut all = o.calendar.each_day(from, to);
        // What an account here invited them to, or they it.
        for mut v in self.accounts.values().flat_map(|a| &a.calendars).flat_map(|c| c.each_day(from, to)) {
            let mut theirs = false;
            for g in v["attendees"].as_array_mut().into_iter().flatten() {
                let me = write::mail_of(g) == o.address;
                g["self"] = json!(me);
                theirs |= me;
            }
            if theirs && !all.iter().any(|x| (text(x, "iCalUID"), &x["start"]) == (text(&v, "iCalUID"), &v["start"])) {
                all.push(v);
            }
        }
        all.sort_by_key(|v| moment(&v["start"]));
        Some(all)
    }

    /// Someone else's calendar: only for who may see all of it.
    pub(super) fn of_another(&self, whose: &str, id: &str, rest: &[&str], q: &HashMap<String, String>) -> (u16, Value) {
        let o = self.people.iter().find(|o| o.account == whose && o.address == id && o.shares == "details");
        let at = |k: &str| q.get(k).and_then(|t| t.parse::<Timestamp>().ok()).map(|t| t.as_second());
        match (o, rest) {
            (Some(o), []) => (200, json!({ "kind": "calendar#calendar", "id": id, "timeZone": o.calendar.item["timeZone"], "workingHours": o.hours })),
            (Some(_), ["events"]) => {
                let mut all = self.times(whose, id, at("timeMin").unwrap_or(0), at("timeMax").unwrap_or(i64::MAX / 4)).unwrap_or_default();
                for v in all.iter_mut().filter(|v| text(v, "visibility") == "private") {
                    let kept = ["id", "iCalUID", "status", "start", "end", "visibility", "transparency", "eventType"].map(|k| (k.to_owned(), v[k].clone()));
                    *v = kept.into_iter().filter(|(_, v)| !v.is_null()).collect();
                }
                (200, json!({ "accessRole": "reader", "timeZone": "UTC", "items": all }))
            }
            _ => (404, refusal(404, "notFound")),
        }
    }

    pub(super) fn other(&mut self, p: &Value) {
        let (account, address) = (text(p, "account"), text(p, "address"));
        let at = self.people.iter().position(|o| o.account == account && o.address == address).unwrap_or_else(|| {
            self.people.push(Other { account: account.into(), address: address.into(), shares: "busy".into(), hours: Value::Null, calendar: Cal { item: json!({ "id": address, "timeZone": "UTC" }), ..Cal::default() } });
            self.people.len() - 1
        });
        let o = &mut self.people[at];
        if !text(p, "shares").is_empty() {
            o.shares = text(p, "shares").into();
        }
        if let Some(e) = p.get("event") {
            let id = text(e, "id").to_owned();
            let mut e = e.clone();
            e["iCalUID"] = json!(format!("{id}@google.com"));
            o.calendar.events.insert(id, (e, self.change));
        }
    }
}
