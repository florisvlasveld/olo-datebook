//! Google Calendar behind [`Server`]: which address each question goes to,
//! and what of the answer counts.

use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Map, Value};

use crate::{
    change::Day,
    model::{CalId, Event, text},
    net::{Api, Fault, GOOGLE, Mode, Write, escape},
    people::{self, Hours, Own, Person, Sees, Span},
    server::{Ask, Keep, Listed, Part, Seen, Server},
    sync::Failure,
};

/// What follows a page.
enum Next {
    Page(String),
    End(String),
}

/// One of the two is always there: without either, what was read may not be
/// all there is.
fn next(v: &Value) -> Result<Next, Fault> {
    let some = |k: &str| Some(text(v, k)).filter(|s| !s.is_empty()).map(str::to_owned);
    some("nextPageToken").map(Next::Page).or_else(|| some("nextSyncToken").map(Next::End)).ok_or_else(|| Fault::Unreachable("an answer without its end".into()))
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

fn items(v: &mut Value) -> Vec<Value> {
    v.get_mut("items").and_then(Value::as_array_mut).map(std::mem::take).unwrap_or_default()
}

fn place(id: &CalId, event: &str) -> String {
    format!("calendars/{}/events/{}", escape(&id.id), escape(event))
}

impl Api {
    fn asked(&self, ask: &Ask, path: &str) -> Result<Value, Fault> {
        ask.goes_on()?;
        self.get(path)
    }
}

impl Server for Api {
    fn account(&self) -> &str {
        &self.address
    }

    fn name(&self) -> &str {
        GOOGLE
    }

    fn list(&self, ask: &Ask, token: Option<&str>) -> Result<Listed, Failure> {
        let mut all = Listed { whole: token.is_none(), ..Listed::default() };
        let mut page = None::<String>;
        loop {
            let mut v = self.asked(ask, &with("users/me/calendarList?maxResults=250&showHidden=true", token, page.as_deref()))?;
            all.items.extend(items(&mut v));
            match next(&v)? {
                Next::Page(p) => page = Some(p),
                Next::End(t) => {
                    all.token = Some(t);
                    return Ok(all);
                }
            }
        }
    }

    fn calendar(&self, ask: &Ask, id: &CalId) -> Result<Value, Failure> {
        Ok(self.asked(ask, &format!("users/me/calendarList/{}", escape(&id.id)))?)
    }

    /// The first day of the week, 24 hours, and as "main" the hours someone
    /// works.
    fn settings(&self, ask: &Ask) -> Result<Option<Map<String, Value>>, Failure> {
        let v = self.asked(ask, "users/me/settings?maxResults=250")?;
        let mut said: Map<String, Value> =
            v.get("items").and_then(Value::as_array).into_iter().flatten().map(|s| (text(s, "id").to_owned(), s.get("value").cloned().unwrap_or_default())).collect();
        match self.asked(ask, &format!("calendars/{}?fields=timeZone,workingHours", escape(&self.address))) {
            Ok(v) => _ = said.insert("main".into(), v),
            Err(f) if f.of_one() => {}
            Err(f) => return Err(f.into()),
        }
        Ok(Some(said))
    }

    fn between(&self, ask: &Ask, id: &CalId, from: Timestamp, to: Timestamp) -> Result<Part, Failure> {
        let at = |t: Timestamp| escape(&t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
        let mut v = self.asked(ask, &format!("calendars/{}/events?maxResults=2500&timeMin={}&timeMax={}", escape(&id.id), at(from), at(to)))?;
        Ok(Part { events: items(&mut v), ..Part::default() })
    }

    fn changes(&self, ask: &Ask, id: &CalId, token: Option<&str>, keep: Keep) -> Result<(), Failure> {
        let path = format!("calendars/{}/events?maxResults=2500", escape(&id.id));
        let mut page = None::<String>;
        loop {
            let mut v = self.asked(ask, &with(&path, token, page.as_deref()))?;
            let events = items(&mut v);
            match next(&v)? {
                Next::Page(p) => {
                    keep(Part { events, ..Part::default() })?;
                    page = Some(p);
                }
                Next::End(t) => return keep(Part { events, token: Some(t), ..Part::default() }),
            }
        }
    }

    fn event(&self, ask: &Ask, id: &CalId, event: &str) -> Result<Part, Failure> {
        Ok(Part { events: vec![self.asked(ask, &place(id, event))?], ..Part::default() })
    }

    fn seen(&self, ask: &Ask, id: &CalId, event: &str, day: Option<&Day>) -> Result<Option<Seen>, Failure> {
        let seen = |event: Value| Some(Seen { event, text: None });
        match (self.asked(ask, &place(id, event)), day) {
            (Err(Fault::Unknown | Fault::Expired), None) => return Ok(None),
            (Err(Fault::Unknown | Fault::Expired), Some(_)) => {}
            (Ok(v), None) => return Ok(Some(v).filter(|v| text(v, "id") == event).and_then(seen)),
            (Ok(v), Some(_)) if text(&v, "id") == event => return Ok(seen(v)),
            (Ok(_), Some(_)) => {}
            (Err(f), _) => return Err(f.into()),
        }
        // (By the name that Google has for it.)
        let Some(day) = day else { return Ok(None) };
        let at = ["dateTime", "date"].iter().map(|k| text(&day.original, k)).find(|s| !s.is_empty()).unwrap_or("");
        let mut found = match self.asked(ask, &format!("{}/instances?originalStart={}&showDeleted=true&maxResults=1", place(id, &day.series), escape(at))) {
            Err(Fault::Unknown | Fault::Expired) => return Ok(None),
            other => other?,
        };
        Ok(items(&mut found).into_iter().next().and_then(seen))
    }

    fn write(&self, _: &Ask, mode: &Mode, w: &Write) -> Result<Part, Failure> {
        let v = Api::write(self, mode, w)?;
        Ok(Part { events: Some(v).filter(Value::is_object).into_iter().collect(), ..Part::default() })
    }

    fn busy(&self, who: &[&str], within: Span) -> Result<Option<Vec<Option<Vec<Span>>>>, Fault> {
        let said = self.free(within.0, within.1, who)?;
        Ok(Some(who.iter().map(|w| times_of(&said, w)).collect()))
    }

    fn closer(&self, p: &mut Person, times: &[Span], (from, to): Span, own: Option<&Own>) {
        let calendar = format!("calendars/{}", escape(&p.address));
        p.hours = self.get(&format!("{calendar}?fields=timeZone,workingHours")).ok().as_ref().and_then(Hours::read);
        let stamp = |t: i64| escape(&Timestamp::from_second(t).unwrap_or_default().to_string());
        // (Two hundred and fifty are weeks of anyone's time. What isn't among
        // them is there as busy.)
        let said = self.get(&format!("{calendar}/events?singleEvents=true&orderBy=startTime&maxResults=250&timeMin={}&timeMax={}", stamp(from), stamp(to)));
        let id = CalId::new(&self.address, &p.address);
        let events: Vec<Event> = said.as_ref().ok().and_then(|v| v.get("items")).and_then(Value::as_array).into_iter().flatten().filter_map(|v| Event::read(&id, v, None)).collect();
        let details = events.iter().any(|e| !e.title.is_empty());
        let home = said.as_ref().ok().and_then(|v| olo_calendar::event::zone(text(v, "timeZone")).filter(|_| !text(v, "timeZone").is_empty()));
        p.sees = if details { Sees::Details } else { Sees::Busy };
        let own = own.filter(|o| o.with.iter().any(|a| a.eq_ignore_ascii_case(&p.address)));
        p.busy = people::lay_over(times, &events, home.as_ref().unwrap_or(&TimeZone::UTC), own);
    }
}

/// What Google's answer has about one person. None: they can't be seen.
fn times_of(said: &Value, address: &str) -> Option<Vec<Span>> {
    // (Google may write an address in small letters.)
    let of = said.get("calendars")?.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(address))?.1;
    if of.get("errors").and_then(Value::as_array).is_some_and(|e| !e.is_empty()) {
        return None;
    }
    let at = |v: &Value, k: &str| text(v, k).parse::<Timestamp>().ok().map(|t| t.as_second());
    Some(people::together(of.get("busy")?.as_array()?.iter().filter_map(|b| Some((at(b, "start")?, at(b, "end")?))).collect()))
}
