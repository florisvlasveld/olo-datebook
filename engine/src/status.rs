//! Focus time, being out of office, and where someone works: events of
//! Google's own kinds, with what Google asks of each. Only an account's
//! own calendar takes them, and only at organisations.

use jiff::{ToSpan, civil::Date, tz::TimeZone};
use olo_calendar::{
    event::When,
    ical::Line,
    rrule::{Freq, Rule, Until},
};
use serde_json::{Value, json};

use crate::{
    account::{Keeper, keeper},
    book::Book,
    change::{Parts, lay, new_id, written},
    model::{Access, CalId, Decline, Event, Guard, Kind, Work, text, when},
};

/// How a new one treats Google Chat and earlier invitations when the
/// person says nothing about it: nobody hears of it.
pub const USUAL: Guard = Guard { decline: Decline::Nothing, words: String::new(), quiet: true };

/// The part of an event with what is special about its kind.
pub fn part(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Focus => "focusTimeProperties",
        Kind::OutOfOffice => "outOfOfficeProperties",
        Kind::Place => "workingLocationProperties",
        Kind::Ordinary | Kind::Birthday | Kind::Task => return None,
    })
}

pub fn is_part(name: &str) -> bool {
    [Kind::Focus, Kind::OutOfOffice, Kind::Place].into_iter().any(|k| part(k) == Some(name))
}

/// Whether it is one of the three.
pub fn is(kind: Kind) -> bool {
    part(kind).is_some()
}

/// It takes the person's time, and Google keeps it in hours: whole days
/// of it run from midnight to midnight.
pub fn guards(kind: Kind) -> bool {
    matches!(kind, Kind::Focus | Kind::OutOfOffice)
}

/// Whether an event of a kind may have a part, by Google's name for it.
/// Its pages don't say: this is what it refused on 2026-12-25.
pub fn takes(kind: Kind, part: &str) -> bool {
    let not: &[&str] = match kind {
        Kind::Focus => &["attendees", "conferenceData"],
        Kind::OutOfOffice => &["attendees", "conferenceData", "location", "description", "transparency"],
        Kind::Place => &["attendees", "conferenceData", "location", "description", "transparency", "visibility"],
        _ => &[],
    };
    !not.contains(&part)
}

/// Over a day, focus time can't make Google Chat quiet.
pub fn is_long(start: &When, end: &When) -> bool {
    let at = |w: &When| w.moment(&TimeZone::UTC).timestamp().as_second();
    at(end) - at(start) > 24 * 3600
}

/// The calendar of an account that takes these events. An address of
/// Google Mail is a person's own, and those have none of them.
pub fn home(book: &Book, address: &str) -> Option<CalId> {
    // (No other server has them.)
    if keeper(address) != Keeper::Google {
        return None;
    }
    let host = address.rsplit_once('@').map(|(_, h)| h.to_lowercase())?;
    if matches!(&*host, "gmail.com" | "googlemail.com") {
        return None;
    }
    book.of(address).into_iter().find(|c| c.primary && c.access >= Access::Write && !c.closed).map(|c| c.id.clone())
}

/// Whether an account has shown that it has them: one is in its calendar.
pub fn known(book: &Book, home: &CalId) -> bool {
    book.events(home).is_some_and(|c| c.all.values().any(|e| is(e.kind)))
}

pub fn read_guard(v: &Value) -> Guard {
    Guard {
        decline: match text(v, "autoDeclineMode") {
            "declineAllConflictingInvitations" => Decline::All,
            "declineOnlyNewConflictingInvitations" => Decline::New,
            _ => Decline::Nothing,
        },
        words: text(v, "declineMessage").trim().to_owned(),
        quiet: text(v, "chatStatus") == "doNotDisturb",
    }
}

pub fn read_work(v: &Value) -> Option<Work> {
    let label = |k: &str| v.get(k).map(|o| text(o, "label").trim().to_owned()).unwrap_or_default();
    Some(match text(v, "type") {
        "homeOffice" => Work::Home,
        "officeLocation" => Work::Office(label("officeLocation")),
        "customLocation" => Work::Elsewhere(label("customLocation")),
        _ => return None,
    })
}

/// As Google has it. Only focus time says anything about Google Chat.
pub fn guard(kind: Kind, g: &Guard) -> Value {
    let mut v = json!({ "autoDeclineMode": match g.decline {
        Decline::Nothing => "declineNone",
        Decline::New => "declineOnlyNewConflictingInvitations",
        Decline::All => "declineAllConflictingInvitations",
    } });
    if g.decline != Decline::Nothing && !g.words.is_empty() {
        v["declineMessage"] = json!(g.words);
    }
    if kind == Kind::Focus {
        v["chatStatus"] = json!(if g.quiet { "doNotDisturb" } else { "available" });
    }
    v
}

pub fn work(w: &Work) -> Value {
    match w {
        Work::Home => json!({ "type": "homeOffice", "homeOffice": {} }),
        Work::Office(l) if l.is_empty() => json!({ "type": "officeLocation", "officeLocation": {} }),
        Work::Office(l) => json!({ "type": "officeLocation", "officeLocation": { "label": l } }),
        Work::Elsewhere(l) => json!({ "type": "customLocation", "customLocation": { "label": l } }),
    }
}

/// Such a part in one writing, so that two can be held against each
/// other: Google leaves out what says nothing.
pub fn plain(name: &str, v: &Value) -> Value {
    match name {
        "workingLocationProperties" => read_work(v).map_or(Value::Null, |w| work(&w)),
        "focusTimeProperties" => guard(Kind::Focus, &read_guard(v)),
        _ => guard(Kind::OutOfOffice, &read_guard(v)),
    }
}

/// A part as it is sent. What was there of another place goes.
pub fn sent(name: &str, v: &Value) -> Value {
    let mut out = v.clone();
    let all: &[&str] = if name == "workingLocationProperties" { &["homeOffice", "officeLocation", "customLocation"] } else { &["declineMessage"] };
    for k in all {
        if let Some(o) = out.as_object_mut()
            && !o.contains_key(*k)
        {
            o.insert((*k).to_owned(), Value::Null);
        }
    }
    out
}

/// Makes a new event one of these. Whole days become midnights where
/// Google wants hours.
pub fn shape(event: &mut Value, kind: Kind, g: &Guard, w: &Work, zone: &TimeZone) {
    let Some(name) = part(kind) else { return };
    let (start, end) = (when(event.get("start"), Some(zone)), when(event.get("end"), Some(zone)));
    if let (true, Some(When::Date(a)), Some(When::Date(b))) = (guards(kind), &start, &end)
        && let (Ok(a), Ok(b)) = (a.to_zoned(zone.clone()), b.to_zoned(zone.clone()))
    {
        event["start"] = written(&When::Zoned(a));
        event["end"] = written(&When::Zoned(b));
    }
    let free = kind == Kind::Place;
    event["transparency"] = json!(if free { "transparent" } else { "opaque" });
    if free {
        event["visibility"] = json!("public");
    }
    event["eventType"] = json!(match kind {
        Kind::Focus => "focusTime",
        Kind::OutOfOffice => "outOfOffice",
        _ => "workingLocation",
    });
    let quiet = g.quiet && !start.zip(end).is_some_and(|(a, b)| is_long(&a, &b));
    event[name] = if free { work(w) } else { guard(kind, &Guard { quiet, ..g.clone() }) };
    if let Some(o) = event.as_object_mut() {
        for k in ["attendees", "location", "description", "conferenceData"].into_iter().filter(|k| !takes(kind, k)) {
            o.remove(k);
        }
    }
}

/// What else has to change with an event of these, for Google to take it.
pub fn along(now: &Value, to: &mut Parts) {
    const FOCUS: &str = "focusTimeProperties";
    let Some(had) = now.get(FOCUS) else { return };
    let at = |k: &str| to.get("when").and_then(|w| when(w.get(k), None));
    if at("start").zip(at("end")).is_some_and(|(a, b)| is_long(&a, &b)) {
        let g = read_guard(to.get(FOCUS).unwrap_or(had));
        if g.quiet {
            to.insert(FOCUS.into(), guard(Kind::Focus, &Guard { quiet: false, ..g }));
        }
    }
}

/// Whether an event is where someone works on whole days. Google changes
/// nothing about one day of such a series, and doesn't cancel it either: a
/// line of the series leaves it out.
pub fn is_whole_place(event: &Value) -> bool {
    event.get("workingLocationProperties").is_some() && matches!(when(event.get("start"), None), Some(When::Date(_)))
}

/// Whether Google takes such a change only as another event: a place to
/// work doesn't go from whole days to hours or back, one day of its series
/// doesn't change, and more days of it are more events. None: it takes it
/// in no way.
pub fn is_another(now: &Value, to: &Parts, one_day: bool) -> Option<bool> {
    if now.get("workingLocationProperties").is_none() {
        return Some(false);
    }
    let mut new = now.clone();
    to.iter().for_each(|(k, v)| lay(&mut new, k, v));
    let more = apart(&new)?.len() > 1;
    let was = is_whole_place(now);
    Some(more || was != is_whole_place(&new) || one_day && was)
}

/// Whether Google can have an event as it is here.
pub fn fits(e: &Event) -> bool {
    let v = json!({ "start": written(&e.start), "end": written(&e.end), "recurrence": e.repeat, "workingLocationProperties": {} });
    e.kind != Kind::Place || apart(&v).is_some()
}

/// A new event as Google takes it. Where someone works on whole days is
/// one event for a day, and its series stay on one day of the week. So
/// more days of it are more events, the first one first. None: it repeats
/// in a way that can't be written like that.
pub fn apart(event: &Value) -> Option<Vec<Value>> {
    let whole = event.get("workingLocationProperties").and_then(|_| Some((when(event.get("start"), None)?, when(event.get("end"), None)?)));
    let Some((When::Date(first), When::Date(end))) = whole else { return Some(vec![event.clone()]) };
    let days = first.until(end).map_or(1, |s| s.get_days()).max(1);
    let (mut rule, mut rest) = (None, Vec::new());
    for l in event.get("recurrence").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        match Line::parse(l).filter(|l| l.name == "RRULE") {
            Some(l) => rule = Some(Rule::parse(&l.value)?),
            None => rest.push(l.to_owned()),
        }
    }
    let mut all: Vec<(Date, Option<Rule>)> = Vec::new();
    match rule {
        None => {
            for i in 0..days.min(7) {
                let times = (days - i + 6) / 7;
                all.push((first.saturating_add(i.days()), (times > 1).then(|| Rule { count: Some(times as u32), ..Rule::every(Freq::Weekly) })));
            }
        }
        Some(r) if days == 1 && matches!(r.freq, Freq::Monthly | Freq::Yearly) => match (r.by_day.as_slice(), r.by_month_day.is_empty(), r.by_set_pos.is_empty()) {
            ([(Some(_), _)], true, true) => return Some(vec![event.clone()]),
            _ => return None,
        },
        Some(r) => {
            let simple = r.by_month_day.is_empty() && r.by_month.is_empty() && r.by_set_pos.is_empty();
            let fits = match r.freq {
                Freq::Weekly => days == 1 || r.by_day.len() < 2 && days <= 7 * r.interval as i32,
                Freq::Daily => days == 1 && (r.by_day.is_empty() || r.interval == 1),
                _ => false,
            };
            if !simple || !fits {
                return None;
            }
            let ended = |d: jiff::civil::DateTime| match r.until {
                Some(Until::Date(u)) => d.date() > u,
                Some(Until::Local(u)) => d > u,
                Some(Until::Instant(s)) => jiff::Timestamp::from_second(s).is_ok_and(|u| d.date() > u.to_zoned(TimeZone::UTC).date()),
                None => false,
            };
            // (Every third day comes to a Monday every third week.)
            let every = if r.freq == Freq::Daily && r.interval.is_multiple_of(7) { r.interval / 7 } else { r.interval };
            let mut found: Vec<(Date, u32)> = Vec::new();
            // (Within so many times each day of the week has come by.)
            for d in r.starts(first.to_datetime(jiff::civil::Time::midnight()), ended).take(r.count.map_or(14, |c| c as usize)) {
                match found.iter_mut().find(|f| f.0.weekday() == d.date().weekday()) {
                    Some(f) => f.1 += 1,
                    None => found.push((d.date(), 1)),
                }
            }
            for i in 0..days {
                for (d, times) in &found {
                    let on = d.saturating_add(i.days());
                    let until = r.until.as_ref().map(|u| match u {
                        Until::Date(u) => Until::Date(u.saturating_add(i.days())),
                        Until::Local(u) => Until::Date(u.date().saturating_add(i.days())),
                        Until::Instant(s) => Until::Date(jiff::Timestamp::from_second(*s).unwrap_or_default().to_zoned(TimeZone::UTC).date().saturating_add(i.days())),
                    });
                    all.push((on, Some(Rule { interval: every, count: r.count.map(|_| *times), until, by_day: vec![(None, on.weekday())], ..Rule::every(Freq::Weekly) })));
                }
            }
        }
    }
    let one = |(n, (day, rule)): (usize, (Date, Option<Rule>))| {
        let mut v = event.clone();
        if n > 0 {
            v["id"] = json!(new_id());
        }
        v["start"] = written(&When::Date(day));
        v["end"] = written(&When::Date(day.tomorrow().unwrap_or(day)));
        match rule {
            Some(r) => v["recurrence"] = std::iter::once(format!("RRULE:{}", r.write())).chain(rest.iter().cloned()).collect(),
            None => _ = v.as_object_mut().map(|o| o.remove("recurrence")),
        }
        v
    };
    Some(all.into_iter().enumerate().map(one).collect())
}

const FOCUS: [&str; 7] = ["focus time", "focus", "focustijd", "deep work", "fokuszeit", "tiempo de concentración", "concentración"];
const AWAY: [&str; 7] = ["out of office", "ooo", "afwezig", "niet op kantoor", "abwesend", "nicht im büro", "fuera de la oficina"];
const AT_HOME: [&str; 10] = ["working from home", "work from home", "wfh", "thuiswerken", "thuis werken", "werken vanuit huis", "homeoffice", "home office", "teletrabajo", "trabajar desde casa"];
const AT_WORK: [&str; 7] = ["working from the office", "work from the office", "at the office", "in the office", "op kantoor", "im büro", "en la oficina"];
const HOME: [&str; 5] = ["home", "thuis", "zuhause", "zu hause", "casa"];
const OFFICE: [&str; 4] = ["office", "kantoor", "büro", "oficina"];

/// The kind a title is the usual name of.
pub fn called(title: &str) -> Option<Kind> {
    let t = title.trim().to_lowercase();
    let on = |l: &[&str]| l.contains(&&*t);
    match () {
        () if on(&FOCUS) => Some(Kind::Focus),
        () if on(&AWAY) => Some(Kind::OutOfOffice),
        () if on(&AT_HOME) || on(&AT_WORK) => Some(Kind::Place),
        () => None,
    }
}

/// The place that a title means, for where someone works.
pub fn place(title: &str) -> Work {
    let t = title.trim().to_lowercase();
    let on = |l: &[&str]| l.contains(&&*t);
    match () {
        () if t.is_empty() || on(&HOME) || on(&AT_HOME) => Work::Home,
        () if on(&OFFICE) || on(&AT_WORK) => Work::Office(String::new()),
        () => Work::Elsewhere(title.trim().to_owned()),
    }
}

/// Whether an event of these runs over whole days, though Google has it
/// in hours.
pub fn whole(e: &Event, start: &jiff::Zoned, end: &jiff::Zoned) -> bool {
    let midnight = jiff::civil::Time::midnight();
    e.all_day() || guards(e.kind) && start.time() == midnight && end.time() == midnight && start < end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    /// What Google's page asks of each kind.
    #[test]
    fn each_kind_has_what_google_asks() {
        let days = |a: &str, b: &str| json!({ "start": { "date": a }, "end": { "date": b }, "attendees": [], "location": "x" });
        let mut e = days("2027-01-14", "2027-01-16");
        shape(&mut e, Kind::OutOfOffice, &USUAL, &Work::Home, &zone());
        assert_eq!((&e["start"]["dateTime"], &e["end"]["dateTime"], &e["start"]["date"]), (&json!("2027-01-14T00:00:00+01:00"), &json!("2027-01-16T00:00:00+01:00"), &Value::Null));
        assert_eq!((&e["transparency"], &e["outOfOfficeProperties"], e.get("attendees"), e.get("location")), (&json!("opaque"), &json!({ "autoDeclineMode": "declineNone" }), None, None));
        let mut e = days("2027-01-18", "2027-01-21");
        shape(&mut e, Kind::Place, &USUAL, &place("kantoor"), &zone());
        assert_eq!((&e["visibility"], &e["transparency"], &e["workingLocationProperties"]), (&json!("public"), &json!("transparent"), &json!({ "type": "officeLocation", "officeLocation": {} })));
        assert_eq!((called("Focus Time"), called("Focus group"), place("De Kas")), (Some(Kind::Focus), None, Work::Elsewhere("De Kas".into())));
    }

    /// The first day and the rule of each event that a place becomes.
    #[test]
    fn a_place_is_one_event_for_each_day_of_the_week() {
        let of = |end: &str, rule: &str| {
            let mut e = json!({ "id": "a", "start": { "date": "2027-01-18" }, "end": { "date": end }, "workingLocationProperties": work(&Work::Home) });
            if !rule.is_empty() {
                e["recurrence"] = json!([format!("RRULE:{rule}")]);
            }
            let all = apart(&e)?;
            assert!(all[0]["id"] == "a" && all.iter().skip(1).all(|v| text(v, "id").len() > 9));
            let day = |v: &Value| (text(&v["start"], "date")[5..].to_owned(), v["recurrence"][0].as_str().unwrap_or("").trim_start_matches("RRULE:FREQ=WEEKLY").to_owned());
            Some(all.iter().map(|v| (day(v).0 + &day(v).1).to_string()).collect::<Vec<_>>().join(" "))
        };
        let said = |end: &str, rule: &str| of(end, rule).unwrap_or_else(|| "none".into());
        assert_eq!(said("2027-01-19", ""), "01-18");
        assert_eq!(said("2027-01-21", ""), "01-18 01-19 01-20");
        assert_eq!(said("2027-01-27", ""), "01-18;COUNT=2 01-19;COUNT=2 01-20 01-21 01-22 01-23 01-24");
        assert_eq!(said("2027-01-19", "FREQ=WEEKLY"), "01-18;BYDAY=MO");
        assert_eq!(said("2027-01-19", "FREQ=WEEKLY;BYDAY=MO,TH;COUNT=5"), "01-18;COUNT=3;BYDAY=MO 01-21;COUNT=2;BYDAY=TH");
        assert_eq!(said("2027-01-19", "FREQ=DAILY;UNTIL=20270119"), "01-18;UNTIL=20270119;BYDAY=MO 01-19;UNTIL=20270119;BYDAY=TU");
        assert_eq!(said("2027-01-19", "FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR").split(' ').count(), 5);
        assert_eq!(said("2027-01-19", "FREQ=DAILY;INTERVAL=3;COUNT=3"), "01-18;INTERVAL=3;COUNT=1;BYDAY=MO 01-21;INTERVAL=3;COUNT=1;BYDAY=TH 01-24;INTERVAL=3;COUNT=1;BYDAY=SU");
        assert_eq!(said("2027-01-20", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO"), "01-18;INTERVAL=2;BYDAY=MO 01-19;INTERVAL=2;BYDAY=TU");
        assert!(said("2027-01-19", "FREQ=MONTHLY;BYDAY=3MO").starts_with("01-18"));
        for no in ["FREQ=MONTHLY", "FREQ=YEARLY", "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1"] {
            assert_eq!(said("2027-01-19", no), "none", "{no}");
        }
    }

    /// Another place leaves nothing of the first one at Google.
    #[test]
    fn a_part_is_sent_as_a_whole() {
        assert_eq!(sent("workingLocationProperties", &work(&Work::Home)), json!({ "type": "homeOffice", "homeOffice": {}, "officeLocation": null, "customLocation": null }));
        let google = json!({ "autoDeclineMode": "declineNone", "chatStatus": "doNotDisturb", "declineMessage": "" });
        assert_eq!(plain("focusTimeProperties", &google), guard(Kind::Focus, &USUAL));
    }
}
