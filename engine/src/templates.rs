//! Events to make again on another day: everything about them but their
//! day. The list is Datebook's alone, as Google has no templates.

use jiff::{
    ToSpan as _,
    civil::{Date, Time},
    tz::TimeZone,
};
use olo_calendar::event::When;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    change::{anew, lay, new_id, span},
    days::Happening,
    model::{Kind, text, yes},
    status,
};

/// Where the list is in the store.
pub const KEY: &str = "templates";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub name: String,
    /// The key of the calendar it came from.
    pub calendar: String,
    /// The time of the day it starts, as jiff writes it, and how many
    /// minutes it lasts.
    at: String,
    minutes: i64,
    /// More than none: it takes this many whole days.
    #[serde(default)]
    days: i64,
    /// With a Meet of its own each time.
    #[serde(default)]
    meet: bool,
    event: Value,
}

impl Template {
    /// Of an event as Google has it.
    pub fn of(name: &str, h: &Happening, event: &Value) -> Template {
        let mut v = anew(event);
        let meet = v.pointer("/conferenceData/conferenceSolution/key/type").and_then(Value::as_str) == Some("hangoutsMeet") || v.get("hangoutLink").is_some();
        if let Some(o) = v.as_object_mut() {
            for k in ["id", "start", "end", "recurrence", "extendedProperties", "attachments", "conferenceData", "hangoutLink"] {
                o.remove(k);
            }
            // (Nobody has answered the next one.)
            let guests: Vec<Value> = o.remove("attendees").and_then(|a| a.as_array().cloned()).unwrap_or_default();
            let guests: Vec<Value> = guests
                .iter()
                .filter(|g| !yes(g, "self"))
                .map(|g| {
                    let mut new = crate::change::guest(text(g, "email"), text(g, "displayName"));
                    for k in ["resource", "optional"].into_iter().filter(|k| yes(g, k)) {
                        new[k] = json!(true);
                    }
                    new
                })
                .collect();
            if !guests.is_empty() {
                o.insert("attendees".into(), json!(guests));
            }
        }
        let days = if h.all_day { h.start.date().until(h.end.date()).map_or(1, |s| i64::from(s.get_days())).max(1) } else { 0 };
        let minutes = (h.end.timestamp().as_second() - h.start.timestamp().as_second()) / 60;
        Template { name: name.trim().to_owned(), calendar: h.event.calendar.key(), at: h.start.time().to_string(), minutes, days, meet, event: v }
    }

    pub fn kind(&self) -> Kind {
        [Kind::Focus, Kind::OutOfOffice, Kind::Place].into_iter().find(|k| status::part(*k).is_some_and(|p| self.event.get(p).is_some())).unwrap_or(Kind::Ordinary)
    }

    /// A new event of it on a day.
    pub fn event(&self, day: Date, zone: &TimeZone) -> Value {
        let mut v = self.event.clone();
        v["id"] = json!(new_id());
        let on = |d: Date, t: Time| d.to_datetime(t).to_zoned(zone.clone()).map(When::Zoned).unwrap_or(When::Date(d));
        let last = day.saturating_add(self.days.days());
        let (start, end) = match () {
            // (Google has those in hours: midnight to midnight.)
            () if self.days > 0 && status::guards(self.kind()) => (on(day, Time::midnight()), on(last, Time::midnight())),
            () if self.days > 0 => (When::Date(day), When::Date(last)),
            () => {
                let start = on(day, self.at.parse().unwrap_or(Time::midnight()));
                let end = start.at(start.local().saturating_add(self.minutes.minutes()));
                (start, end)
            }
        };
        lay(&mut v, "when", &span(&start, &end));
        if self.meet {
            lay(&mut v, "meet", &json!({ "new": new_id() }));
        }
        v
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Templates(Vec<Template>);

impl Templates {
    pub fn read(text: Option<&str>) -> Templates {
        text.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }

    pub fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|t| t.name.as_str())
    }

    pub fn get(&self, name: &str) -> Option<&Template> {
        self.0.iter().find(|t| t.name == name)
    }

    /// One more, or another one under a name that is there.
    pub fn put(&mut self, t: Template) {
        self.remove(&t.name);
        self.0.push(t);
        self.0.sort_by_key(|t| t.name.to_lowercase());
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|t| t.name.to_lowercase() != name.to_lowercase());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CalId, Event};

    #[test]
    fn a_template_is_the_event_without_its_day() {
        let zone = TimeZone::get("Europe/Amsterdam").unwrap();
        let event = json!({
            "id": "a", "iCalUID": "a@google.com", "etag": "\"1\"", "status": "confirmed", "summary": "Design review", "location": "Room 2", "hangoutLink": "https://meet.google.com/abc",
            "start": { "dateTime": "2027-01-13T14:00:00+01:00", "timeZone": "Europe/Amsterdam" }, "end": { "dateTime": "2027-01-13T15:30:00+01:00", "timeZone": "Europe/Amsterdam" },
            "recurrence": ["RRULE:FREQ=WEEKLY"], "extendedProperties": { "private": { "datebookBusy": "1" } },
            "attendees": [{ "email": "sam@harbour.example", "self": true, "responseStatus": "accepted" }, { "email": "mona@harbour.example", "displayName": "Mona", "responseStatus": "declined", "comment": "Away" }],
        });
        let of = |v: &Value| Happening::of(Event::read(&CalId::new("a", "a"), v, Some(&zone)).unwrap(), [0; 3], &zone);
        let mut all = Templates::default();
        all.put(Template::of("Review", &of(&event), &event));
        let all = Templates::read(Some(&all.write()));
        // Through the night in which the clocks change it is as long.
        let new = all.get("Review").unwrap().event("2027-03-28".parse().unwrap(), &zone);
        assert_eq!((text(&new["start"], "dateTime"), text(&new["end"], "dateTime")), ("2027-03-28T14:00:00+02:00", "2027-03-28T15:30:00+02:00"));
        assert_eq!((text(&new, "summary"), text(&new, "location")), ("Design review", "Room 2"));
        assert_eq!(new["attendees"], json!([{ "email": "mona@harbour.example", "displayName": "Mona", "responseStatus": "needsAction" }]));
        for k in ["iCalUID", "etag", "recurrence", "extendedProperties", "hangoutLink"] {
            assert!(new.get(k).is_none(), "{k}");
        }
        assert!(text(&new, "id") != "a" && new.pointer("/conferenceData/createRequest").is_some());

        // Whole days, and an absence, which has hours at Google.
        let mut away = json!({ "id": "b", "summary": "Away", "eventType": "outOfOffice", "outOfOfficeProperties": { "autoDeclineMode": "declineNone" }, "start": { "dateTime": "2027-01-14T00:00:00+01:00" }, "end": { "dateTime": "2027-01-16T00:00:00+01:00" } });
        let t = Template::of("Away", &of(&away), &away);
        assert_eq!((t.kind(), text(&t.event("2027-03-27".parse().unwrap(), &zone)["end"], "dateTime")), (Kind::OutOfOffice, "2027-03-29T00:00:00+02:00"));
        away = json!({ "id": "c", "summary": "Fair", "start": { "date": "2027-01-14" }, "end": { "date": "2027-01-16" } });
        assert_eq!(Template::of("Fair", &of(&away), &away).event("2027-02-27".parse().unwrap(), &zone)["end"], json!({ "date": "2027-03-01" }));
    }
}
