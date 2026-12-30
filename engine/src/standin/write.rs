//! What the stand-in does with a change: the parts of Google's API that
//! write. It keeps a list of the mail Google would have sent, and brings
//! an invitation to the other accounts it has.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use olo_calendar::{
    event::{self, When},
    ical::Line,
    rrule::Rule,
};
use serde_json::{Value, json};

use super::{Cal, State, refusal};
use crate::{
    book::as_google,
    change::{day_of, guest, has_day, written},
    model::{text, when, yes},
};

/// Mail that Google would have sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub to: String,
    /// "invitation", "change", "cancellation" or "answer".
    pub kind: String,
    pub title: String,
    /// The request left the choice to Google.
    pub unasked: bool,
}

/// Fields only the organiser of an event may change.
const SHARED: [&str; 8] = ["summary", "location", "description", "start", "end", "recurrence", "conferenceData", "attachments"];

fn is_id(id: &str) -> bool {
    (5..=1024).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'a'..=b'v' | b'0'..=b'9'))
}

/// `null` takes a field away, and an object is changed in its parts.
fn merge(into: &mut Value, patch: &Value) {
    for (k, v) in patch.as_object().into_iter().flatten() {
        match v {
            Value::Null => _ = into.as_object_mut().map(|o| o.remove(k)),
            Value::Object(_) if into[k].is_object() && k != "conferenceData" => merge(&mut into[k], v),
            Value::Object(o) => into[k] = o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => into[k] = v.clone(),
        }
    }
}

/// All that Google lets anybody change about an event it made from an email.
const FROM_EMAIL: [&str; 5] = ["reminders", "colorId", "visibility", "status", "extendedProperties"];

/// Why Google doesn't take focus time, an absence or where someone works
/// as it is written here, in its own words of 2026-12-25 (its pages don't
/// say it). `was`: the event before a change. The private account has none
/// of them.
fn refused(v: &Value, was: Option<&Value>, whose: &str, calendar: &str) -> Option<&'static str> {
    let props = |k: &str| v.get(k).is_some_and(Value::is_object);
    let has = |k: &str| v.get(k).is_some_and(|x| !x.is_null() && x.as_str() != Some("") && !x.as_array().is_some_and(Vec::is_empty));
    let day = |v: &Value, k: &str| text(&v[k], "date").parse::<jiff::civil::Date>().ok();
    let timed = v["start"].get("dateTime").is_some();
    let is = |k: &str, w: &str| text(v, k) == w || w == "opaque" && v.get(k).is_none();
    let (kind, part) = match text(v, "eventType") {
        "focusTime" => ("focus", "focusTimeProperties"),
        "outOfOffice" => ("away", "outOfOfficeProperties"),
        "workingLocation" => ("place", "workingLocationProperties"),
        _ => return None,
    };
    let at = |k: &str| when(v.get(k), None);
    let another = was.is_some_and(|w| w["start"].get("dateTime").is_some() != timed);
    match kind {
        _ if !props(part) || calendar != whose || !whose.ends_with("@harbour.example") => Some("invalid"),
        "focus" if has("attendees") || has("conferenceData") => Some("Attempt made to modify a focus time event in a way that is not valid for this event type."),
        "away" if has("attendees") || has("conferenceData") => Some("Attempt made to modify an out of office event in a way that is not valid for this event type."),
        "focus" | "away" if !timed => Some("Invalid start time."),
        "focus" if text(&v[part], "chatStatus") == "doNotDisturb" && at("start").zip(at("end")).is_some_and(|(a, b)| crate::status::is_long(&a, &b)) => {
            Some("Invalid value for chatStatus. A long focus time event must have a chatStatus of available.")
        }
        "away" if has("description") => Some("An out of office event must not have a description."),
        "away" if has("location") => Some("An out of office event must not have a location."),
        "away" if !is("transparency", "opaque") => Some("An out of office event must have a transparency setting of opaque."),
        "focus" | "away" => None,
        _ if was.is_some_and(|w| w.get("recurringEventId").is_some() && crate::status::is_whole_place(w)) => Some("Attempt made to modify a working location event in a way that is not valid for this event type."),
        _ if has("attendees") || has("conferenceData") => Some("Attempt made to modify a working location event in a way that is not valid for this event type."),
        _ if another => Some("Conversion between timed and all-day working location events is not allowed."),
        _ if has("description") => Some("A working location event must not have a description."),
        _ if has("location") => Some("A working location event must not have a location."),
        _ if !is("visibility", "public") => Some("A working location event must have a visibility setting of public."),
        _ if !is("transparency", "transparent") => Some("A working location event must have a transparency setting of transparent."),
        _ if timed => None,
        _ if day(v, "start").and_then(|d| d.tomorrow().ok()) != day(v, "end") => {
            Some("Invalid end time or duration for a working location event. An all-day working location event must be exactly one day long. A timed working location event must have a valid end time.")
        }
        _ if has("recurrence") && strays(v) => Some("All occurrences of a recurring all-day working location must fall on the same day of week."),
        _ => None,
    }
}

/// Whether a series comes to more than one day of the week.
fn strays(v: &Value) -> bool {
    let Some(first) = when(v.get("start"), None) else { return false };
    let rule = v["recurrence"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(|l| l.strip_prefix("RRULE:")).find_map(olo_calendar::rrule::Rule::parse);
    rule.is_some_and(|r| r.starts(first.local(), |_| false).take(40).any(|d| d.date().weekday() != first.local().date().weekday()))
}

/// Who removes someone else's event isn't coming.
fn says_no(v: &mut Value) {
    for g in v["attendees"].as_array_mut().into_iter().flatten().filter(|g| yes(g, "self")) {
        merge(g, &json!({ "responseStatus": "declined", "comment": null }));
    }
}

pub(super) fn mail_of(v: &Value) -> String {
    text(v, "email").to_lowercase()
}

fn plain(v: &Value) -> Option<event::Event> {
    Some(event::Event::new(text(v, "id"), "", when(v.get("start"), None)?, when(v.get("end"), None)?))
}

/// An event as its days are worked out from.
fn repeating(v: &Value) -> Option<event::Event> {
    let mut e = plain(v)?;
    let lines = v.get("recurrence").and_then(Value::as_array);
    e.repeats = lines.is_some();
    for l in lines.into_iter().flatten().filter_map(|l| Line::parse(l.as_str()?)) {
        match &*l.name {
            "RRULE" => e.rule = Rule::parse(&l.value).map(|r| as_google(r, &e.start)),
            "EXDATE" => e.exdates.extend(When::read(&l)),
            _ => {}
        }
    }
    Some(e)
}

impl Cal {
    /// An event, or a day of a series that never was one by itself. Google
    /// doesn't know a day that its series doesn't have (2026-12-29).
    pub(super) fn find(&self, id: &str) -> Option<Value> {
        if let Some((v, _)) = self.events.get(id) {
            return Some(v.clone());
        }
        let (series, stamp) = id.rsplit_once('_')?;
        let (of, _) = self.events.get(series).filter(|(v, _)| v.get("recurrence").is_some() && text(v, "status") != "cancelled")?;
        let start = when(of.get("start"), None)?;
        let at = olo_calendar::rrule::civil(stamp)?;
        let original = if stamp.contains('T') { at.to_zoned(TimeZone::UTC).ok()?.with_time_zone(start.moment(&TimeZone::UTC).time_zone().clone()) } else { at.to_zoned(TimeZone::UTC).ok()? };
        let original = match &start {
            olo_calendar::event::When::Date(_) => olo_calendar::event::When::Date(at.date()),
            olo_calendar::event::When::Zoned(z) => olo_calendar::event::When::Zoned(original.with_time_zone(z.time_zone().clone())),
            other => other.at(at),
        };
        let first = original.moment(&TimeZone::UTC).timestamp().as_second();
        let (utc, at) = (TimeZone::UTC, |s: i64| jiff::Timestamp::from_second(s).unwrap_or_default().to_zoned(TimeZone::UTC));
        let same = |w: &event::When| w.moment(&utc).timestamp().as_second() == first;
        if !event::occurrences(&repeating(of)?, &[], &at(first - 1), &at(first + 1), &utc).iter().any(|o| o.id.as_ref().is_some_and(same)) {
            return None;
        }
        let mut v = day_of(of, &written(&original));
        v["id"] = json!(id);
        v["etag"] = of["etag"].clone();
        Some(v)
    }

    /// Every event in this time, a series as its days (`singleEvents`).
    pub(super) fn each_day(&self, min: i64, max: i64) -> Vec<Value> {
        let utc = TimeZone::UTC;
        let at = |s: i64| jiff::Timestamp::from_second(s).unwrap_or_default().to_zoned(utc.clone());
        let mut out = Vec::new();
        for (v, _) in self.events.values().filter(|(v, _)| text(v, "status") != "cancelled") {
            let Some(e) = repeating(v) else { continue };
            if v.get("recurrence").and_then(Value::as_array).is_none() {
                if e.start.moment(&utc).timestamp().as_second() < max && e.end.moment(&utc).timestamp().as_second() > min {
                    out.push(v.clone());
                }
                continue;
            }
            let own: Vec<event::Event> = self
                .events
                .values()
                .filter(|(d, _)| text(d, "recurringEventId") == text(v, "id"))
                .filter_map(|(d, _)| {
                    let mut o = plain(d).or_else(|| plain(v))?;
                    o.recurrence_id = when(d.get("originalStartTime"), None);
                    Some(o)
                })
                .collect();
            let days = event::occurrences(&e, &own, &at(min), &at(max), &utc).into_iter().filter(|o| o.changed.is_none());
            out.extend(days.filter_map(|o| Some(day_of(v, &written(&o.id?)))));
        }
        out
    }

    fn writable(&self) -> bool {
        matches!(text(&self.item, "accessRole"), "owner" | "writer")
    }
}

impl State {
    /// The first event of a series that `originalStart` names.
    pub(super) fn instances(c: &Cal, series: &str, q: &HashMap<String, String>) -> (u16, Value) {
        let Some((of, _)) = c.events.get(series) else { return (404, refusal(404, "notFound")) };
        let at = q.get("originalStart").map(String::as_str).unwrap_or("");
        let original = if at.contains('T') { json!({ "dateTime": at, "timeZone": of["start"]["timeZone"] }) } else { json!({ "date": at }) };
        let id = text(&day_of(of, &original), "id").to_owned();
        (200, json!({ "items": c.find(&id).into_iter().collect::<Vec<_>>() }))
    }

    pub(super) fn change(&mut self, whose: &str, method: &str, path: &str, q: &HashMap<String, String>, body: &Value, etag: Option<&str>) -> (u16, Value) {
        self.change += 1;
        let change = self.change;
        let parts: Vec<String> = path.split('/').map(super::unescape).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let no = |status: u16, reason: &str| (status, refusal(status, reason));
        if self.accounts.get(whose).is_none_or(|a| a.off) {
            return no(403, "SERVICE_DISABLED");
        }
        match (method, parts.as_slice()) {
            ("POST", ["calendars"]) => {
                let id = format!("made{change}@group.calendar.google.com");
                let of = self.accounts.get_mut(whose).expect("just looked");
                let item = json!({ "kind": "calendar#calendarListEntry", "id": id, "summary": text(body, "summary"), "timeZone": body.get("timeZone").cloned().unwrap_or(json!("Europe/Amsterdam")), "backgroundColor": "#33b679", "accessRole": "owner", "selected": true, "defaultReminders": [] });
                of.calendars.push(Cal { item, changed: change, ..Cal::default() });
                (200, json!({ "kind": "calendar#calendar", "id": id, "summary": text(body, "summary") }))
            }
            ("PATCH", ["users", "me", "calendarList", id]) => {
                let of = self.accounts.get_mut(whose).expect("just looked");
                let Some(c) = of.calendars.iter_mut().find(|c| text(&c.item, "id") == *id) else { return no(404, "notFound") };
                merge(&mut c.item, body);
                c.changed = change;
                (200, c.item.clone())
            }
            ("POST", ["calendars", c, "events"]) => self.insert(whose, c, q, body),
            ("PATCH", ["calendars", c, "events", id]) => self.patch(whose, c, id, q, body, etag),
            ("DELETE", ["calendars", c, "events", id]) => {
                let Some(cal) = self.of(whose, c) else { return no(404, "notFound") };
                if !cal.writable() {
                    return no(403, "requiredAccessLevel");
                }
                let Some(mut v) = cal.find(id) else { return no(404, "notFound") };
                if text(&v, "status") == "cancelled" {
                    return no(410, "deleted");
                }
                let organiser = yes(&v["organizer"], "self");
                self.post(&v, whose, if organiser { "cancellation" } else { "answer" }, q);
                v["status"] = json!("cancelled");
                if !organiser {
                    says_no(&mut v);
                }
                self.keep(whose, c, &v);
                self.settle(whose, c, &v);
                if organiser {
                    self.spread(whose, &v);
                } else {
                    self.answered(&v, whose);
                }
                (204, Value::Null)
            }
            ("POST", ["calendars", c, "events", id, "move"]) => {
                let to = q.get("destination").cloned().unwrap_or_default();
                if !self.of(whose, &to).is_some_and(|c| c.writable()) || !self.of(whose, c).is_some_and(|c| c.writable()) {
                    return no(403, "requiredAccessLevel");
                }
                let Some((v, _)) = self.of(whose, c).and_then(|c| c.events.get(*id)).cloned().filter(|(v, _)| text(v, "status") != "cancelled") else { return no(404, "notFound") };
                if !yes(&v["organizer"], "self") || !matches!(text(&v, "eventType"), "" | "default") || v.get("recurringEventId").is_some() {
                    return no(400, "cannotChangeOrganizer");
                }
                self.post(&v, whose, "change", q);
                let mut moved = v.clone();
                moved["organizer"] = json!({ "email": to, "self": true });
                self.keep(whose, c, &json!({ "id": id, "status": "cancelled" }));
                (200, self.keep(whose, &to, &moved))
            }
            _ => no(404, "notFound"),
        }
    }

    fn of(&mut self, whose: &str, calendar: &str) -> Option<&mut Cal> {
        self.accounts.get_mut(whose)?.calendars.iter_mut().find(|c| text(&c.item, "id") == calendar)
    }

    /// Stores an event with a new version.
    pub(super) fn keep(&mut self, whose: &str, calendar: &str, v: &Value) -> Value {
        let change = self.change;
        let mut v = v.clone();
        v["etag"] = json!(format!("\"{change}\""));
        // (Google has the days left out before the rule.)
        if let Some(lines) = v.get_mut("recurrence").and_then(Value::as_array_mut) {
            lines.sort_by_key(|l| l.as_str().is_some_and(|l| l.starts_with("RRULE")));
        }
        // (And it leaves an empty list out.)
        if v.pointer("/reminders/overrides").and_then(Value::as_array).is_some_and(Vec::is_empty) {
            _ = v["reminders"].as_object_mut().map(|r| r.remove("overrides"));
        }
        if let Some(c) = self.of(whose, calendar) {
            c.events.insert(text(&v, "id").to_owned(), (v.clone(), change));
        }
        v
    }

    fn meet(&self, v: &mut Value, q: &HashMap<String, String>) {
        if q.get("conferenceDataVersion").map(String::as_str) != Some("1") {
            return;
        }
        if v.pointer("/conferenceData/createRequest").is_some() {
            let code = format!("new-meet-{:03}", self.change);
            v["conferenceData"] = json!({ "conferenceId": code, "conferenceSolution": { "name": "Google Meet", "key": { "type": "hangoutsMeet" } }, "createRequest": { "requestId": v["conferenceData"]["createRequest"]["requestId"], "status": { "statusCode": "success" } },
                "entryPoints": [{ "entryPointType": "video", "uri": format!("https://meet.google.com/{code}") }] });
            v["hangoutLink"] = json!(format!("https://meet.google.com/{code}"));
        } else if v.get("conferenceData").is_none() {
            v.as_object_mut().map(|o| o.remove("hangoutLink"));
        }
    }

    fn insert(&mut self, whose: &str, calendar: &str, q: &HashMap<String, String>, body: &Value) -> (u16, Value) {
        let (change, no) = (self.change, |status: u16, reason: &str| (status, refusal(status, reason)));
        let Some(cal) = self.of(whose, calendar) else { return no(404, "notFound") };
        if !cal.writable() {
            return no(403, "requiredAccessLevel");
        }
        let id = Some(text(body, "id")).filter(|s| !s.is_empty()).map_or_else(|| format!("made{change}"), str::to_owned);
        if !is_id(&id) || when(body.get("start"), None).is_none() || when(body.get("end"), None).is_none() || body.get("recurringEventId").is_some() {
            return no(400, "invalid");
        }
        if cal.events.contains_key(&id) {
            return no(409, "duplicate");
        }
        let primary = yes(&cal.item, "primary");
        let mut v = json!({ "kind": "calendar#event", "status": "confirmed", "eventType": "default", "iCalUID": format!("{id}@google.com"), "htmlLink": format!("https://www.google.com/calendar/event?eid={id}") });
        merge(&mut v, body);
        v["id"] = json!(id);
        v["organizer"] = json!({ "email": calendar, "self": true });
        v["creator"] = json!({ "email": whose });
        for g in v["attendees"].as_array_mut().into_iter().flatten() {
            let me = primary && mail_of(g) == whose;
            if let Some(g) = g.as_object_mut() {
                g.remove("self");
                g.remove("organizer");
                if me {
                    g.insert("self".into(), json!(true));
                    g.insert("organizer".into(), json!(true));
                }
            }
        }
        if v["attendees"].is_null() {
            v.as_object_mut().map(|o| o.remove("attendees"));
        }
        if let Some(why) = refused(&v, None, whose, calendar) {
            return no(400, why);
        }
        if text(&v, "eventType") == crate::change::FROM_EMAIL {
            return no(400, "invalid");
        }
        self.meet(&mut v, q);
        self.ask_rooms(&mut v, None, true);
        let v = self.keep(whose, calendar, &v);
        self.waits(whose, calendar, &v);
        self.post(&v, whose, "invitation", q);
        self.spread(whose, &v);
        (200, v)
    }

    fn patch(&mut self, whose: &str, calendar: &str, id: &str, q: &HashMap<String, String>, body: &Value, etag: Option<&str>) -> (u16, Value) {
        let no = |status: u16, reason: &str| (status, refusal(status, reason));
        let Some(cal) = self.of(whose, calendar) else { return no(404, "notFound") };
        if !cal.writable() {
            return no(403, "requiredAccessLevel");
        }
        let Some(now) = cal.find(id) else { return no(404, "notFound") };
        if etag.is_some_and(|e| e != text(&now, "etag")) {
            return no(412, "conditionNotMet");
        }
        let organiser = yes(&now["organizer"], "self");
        // (Google keeps the series as it was, and says nothing of it.)
        let mut body = body.clone();
        if !organiser && !yes(&now, "guestsCanModify") {
            _ = body.as_object_mut().map(|b| b.remove("recurrence"));
        }
        let body = &body;
        if !organiser && !yes(&now, "guestsCanModify") && SHARED.iter().any(|k| body.get(k).is_some_and(|v| v != &now[*k])) {
            return no(403, "forbiddenForNonOrganizer");
        }
        if text(&now, "eventType") == crate::change::FROM_EMAIL && body.as_object().into_iter().flatten().any(|(k, _)| !FROM_EMAIL.contains(&k.as_str())) {
            return no(400, "invalid");
        }
        let mut v = now.clone();
        if yes(body, "attendeesOmitted") {
            // Only the person's own answer.
            for mine in body["attendees"].as_array().into_iter().flatten() {
                for g in v["attendees"].as_array_mut().into_iter().flatten().filter(|g| mail_of(g) == mail_of(mine)) {
                    merge(g, mine);
                }
            }
        } else {
            merge(&mut v, body);
        }
        if !organiser && let Some(mine) = v["attendees"].as_array().and_then(|a| a.iter().find(|g| yes(g, "self"))) {
            // What a guest removed comes back by Yes or Maybe, and by
            // nothing else.
            let comes = body.get("attendees").is_some() && matches!(text(mine, "responseStatus"), "accepted" | "tentative");
            match (text(&now, "status"), text(&v, "status")) {
                ("cancelled", _) => v["status"] = json!(if comes { "confirmed" } else { "cancelled" }),
                (_, "cancelled") => says_no(&mut v),
                _ => {}
            }
        }
        // At another time every guest is asked again.
        let at = |v: &Value, k: &str| when(v.get(k), None).map(|w| w.moment(&TimeZone::UTC).timestamp());
        let moved = ["start", "end"].iter().any(|k| at(&v, k) != at(&now, k));
        if organiser && moved {
            for g in v["attendees"].as_array_mut().into_iter().flatten().filter(|g| !yes(g, "self") && !yes(g, "resource")) {
                g["responseStatus"] = json!("needsAction");
            }
        }
        if when(v.get("start"), None).is_none() || when(v.get("start"), None).is_some_and(|s| when(v.get("end"), None).is_none_or(|e| e.is_date() != s.is_date())) {
            return no(400, "invalid");
        }
        if text(&v, "eventType") != text(&now, "eventType") {
            return no(400, "invalid");
        }
        if let Some(why) = refused(&v, Some(&now), whose, calendar) {
            return no(400, why);
        }
        self.meet(&mut v, q);
        if organiser {
            let back = text(&now, "status") == "cancelled" && text(&v, "status") != "cancelled";
            let again = back || moved || v["recurrence"] != now["recurrence"];
            self.ask_rooms(&mut v, Some(&now), again);
        }
        let v = self.keep(whose, calendar, &v);
        if organiser {
            self.waits(whose, calendar, &v);
        }
        if v.get("recurrence").is_some() {
            self.settle(whose, calendar, &v);
        }
        let kind = match (organiser, text(&now, "status"), text(&v, "status")) {
            (false, ..) => "answer",
            (_, _, "cancelled") => "cancellation",
            (_, "cancelled", _) => "invitation",
            _ => "change",
        };
        self.post(&v, whose, kind, q);
        // Someone who came on the list or went off it hears that.
        let list = |v: &Value| -> Vec<Value> { v["attendees"].as_array().cloned().unwrap_or_default() };
        for gone in list(&now).iter().filter(|g| !list(&v).iter().any(|x| mail_of(x) == mail_of(g))) {
            let mut one = v.clone();
            one["attendees"] = json!([gone]);
            self.post(&one, whose, "cancellation", q);
        }
        if organiser {
            self.spread(whose, &v);
        } else {
            self.answered(&v, whose);
        }
        (200, v)
    }

    /// What becomes of the days of a series that aren't as the series has
    /// them, as Google did it on 2026-12-25. Each stays for as long as its
    /// own time is a day of the series. A deleted series takes them all
    /// along. When it comes back, so do the changed ones, and those that
    /// were taken out are ordinary days again.
    fn settle(&mut self, whose: &str, calendar: &str, series: &Value) {
        let (id, change, live) = (text(series, "id").to_owned(), self.change, text(series, "status") != "cancelled");
        let Some(Cal { events, asleep, .. }) = self.of(whose, calendar) else { return };
        for (v, n) in events.values_mut().filter(|(v, _)| text(v, "recurringEventId") == id) {
            let (key, Some(original)) = (text(v, "id").to_owned(), when(v.get("originalStartTime"), None)) else { continue };
            let new = match (live && has_day(series, &original, true), asleep.remove(&key)) {
                (true, None) => continue,
                (true, Some(Value::Null)) => day_of(series, &v["originalStartTime"]),
                (true, Some(own)) => own,
                (false, Some(own)) => {
                    asleep.insert(key, if live { Value::Null } else { own });
                    continue;
                }
                (false, None) => {
                    asleep.insert(key.clone(), if live || text(v, "status") == "cancelled" { Value::Null } else { v.clone() });
                    json!({ "id": key, "status": "cancelled", "recurringEventId": id, "originalStartTime": v["originalStartTime"] })
                }
            };
            *v = new;
            v["etag"] = json!(format!("\"{change}\""));
            *n = change;
        }
    }

    /// The mail that goes out for a change.
    fn post(&mut self, v: &Value, whose: &str, kind: &str, q: &HashMap<String, String>) {
        let asked = q.get("sendUpdates").map(String::as_str);
        if asked == Some("none") {
            return;
        }
        let to: Vec<String> = if kind == "answer" {
            vec![mail_of(&v["organizer"])]
        } else {
            v["attendees"].as_array().into_iter().flatten().filter(|g| !yes(g, "self") && !yes(g, "resource")).map(mail_of).collect()
        };
        for to in to.into_iter().filter(|t| t != whose) {
            self.mail.push(Sent { to, kind: kind.into(), title: text(v, "summary").into(), unasked: asked != Some("all") });
        }
    }

    /// An organiser's event in the calendars of its other guests, as far as
    /// they are here.
    pub(super) fn spread(&mut self, whose: &str, v: &Value) {
        let guests: Vec<String> = v["attendees"].as_array().into_iter().flatten().map(mail_of).filter(|a| a != whose).collect();
        for a in guests.iter().filter(|a| self.accounts.contains_key(*a)).cloned().collect::<Vec<_>>() {
            let mut copy = v.clone();
            copy["organizer"].as_object_mut().map(|o| o.remove("self"));
            for g in copy["attendees"].as_array_mut().into_iter().flatten() {
                let me = mail_of(g) == a;
                if let Some(g) = g.as_object_mut() {
                    g.remove("self");
                    if me {
                        g.insert("self".into(), json!(true));
                    }
                }
            }
            for own in ["reminders", "colorId"] {
                copy.as_object_mut().map(|o| o.remove(own));
            }
            // (What a program noted in private stays with whose copy it is.)
            copy["extendedProperties"].as_object_mut().map(|o| o.remove("private"));
            self.keep(&a, &a.clone(), &copy);
            if copy.get("recurrence").is_some() {
                self.settle(&a, &a.clone(), &copy);
            }
        }
    }

    /// A guest's answer in every copy of the event. One for a series
    /// replaces those of its days.
    fn answered(&mut self, v: &Value, whose: &str) {
        let Some(mine) = v["attendees"].as_array().into_iter().flatten().find(|g| yes(g, "self")).cloned() else { return };
        let (id, change) = (text(v, "id"), self.change);
        for (address, of) in &mut self.accounts {
            // (A day that was like the others is by itself from now on.)
            for c in of.calendars.iter_mut().filter(|c| address != whose && !c.events.contains_key(id)) {
                if let Some(day) = c.find(id) {
                    c.events.insert(id.to_owned(), (day, change));
                }
            }
            let of_it = |e: &Value| (address != whose && text(e, "id") == id) || (text(e, "recurringEventId") == id && text(e, "status") != "cancelled");
            for (e, n) in of.calendars.iter_mut().flat_map(|c| c.events.values_mut()).filter(|(e, _)| of_it(e)) {
                for g in e["attendees"].as_array_mut().into_iter().flatten().filter(|g| mail_of(g) == mail_of(&mine)) {
                    g["responseStatus"] = mine["responseStatus"].clone();
                    g["comment"] = mine.get("comment").cloned().unwrap_or(json!(""));
                }
                e["etag"] = json!(format!("\"{change}\""));
                *n = change;
            }
        }
    }

    /// An invitation from outside: `{"invite": {"account", "event", "from",
    /// "name"}}`.
    pub(super) fn invited(&mut self, p: &Value) {
        let whose = text(p, "account").to_owned();
        let mut v = json!({ "kind": "calendar#event", "status": "confirmed", "eventType": "default", "reminders": { "useDefault": true } });
        merge(&mut v, &p["event"]);
        let id = text(&v, "id").to_owned();
        // (One from elsewhere has the ID of the program it was made in.)
        if v.get("iCalUID").is_none() {
            v["iCalUID"] = json!(format!("{id}@google.com"));
        }
        v["organizer"] = json!({ "email": p["from"], "displayName": p["name"] });
        let mut me = guest(&whose, "Sam");
        me["self"] = json!(true);
        let mut them = guest(text(p, "from"), text(p, "name"));
        them["organizer"] = json!(true);
        them["responseStatus"] = json!("accepted");
        v["attendees"] = json!([them, me]);
        self.keep(&whose, &whose.clone(), &v);
    }
}
