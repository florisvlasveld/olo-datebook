//! When other people are busy, as far as they let it be seen, and which
//! times suit everyone.
//!
//! Google answers for up to fifty people at once with nothing but times.
//! What someone has then is read from their calendar, where they share
//! that. Both only read, so both also work while changes are off.

use jiff::{Timestamp, ToSpan as _, Zoned, civil::Date, tz::TimeZone};
use serde_json::{Value, json};

use crate::{
    account,
    model::{Event, Kind, Reply, Status, text, yes},
    net::Fault,
    rooms,
    server::Server,
};

/// From when to when, in seconds.
pub type Span = (i64, i64);

/// The most people in one question to Google.
const AT_ONCE: usize = 50;
/// How many people's calendars are read at the same time.
const SIDE_BY_SIDE: usize = 6;
const QUARTER: i64 = 15 * 60;

/// The hours someone works, for each day of the week, in minutes from
/// midnight.
#[derive(Debug, Clone, PartialEq)]
pub struct Hours {
    /// Whose clock they are on. None: that of whoever looks.
    zone: Option<TimeZone>,
    days: [Vec<(i32, i32)>; 7],
}

impl Default for Hours {
    /// Google has none for a private account.
    fn default() -> Hours {
        Hours { zone: None, days: std::array::from_fn(|d| if d < 5 { vec![(9 * 60, 18 * 60)] } else { Vec::new() }) }
    }
}

impl Hours {
    /// A room has no hours of its own.
    pub fn always() -> Hours {
        Hours { zone: None, days: std::array::from_fn(|_| vec![(0, 24 * 60)]) }
    }

    /// From Google's calendar, which has them for the main one of a
    /// Workspace account. None: not there, or turned off.
    pub fn read(calendar: &Value) -> Option<Hours> {
        const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
        let of = calendar.get("workingHours").filter(|h| yes(h, "workingHoursEnabled"))?;
        let mut days: [Vec<(i32, i32)>; 7] = Default::default();
        for t in of.get("availableTimes").and_then(Value::as_array)? {
            let at = |k: &str| t.get(k).and_then(Value::as_i64).map(|m| m.clamp(0, 24 * 60) as i32);
            if let (Some(day), Some(from), Some(to)) = (DAYS.iter().position(|d| d.eq_ignore_ascii_case(text(t, "dayOfWeek"))), at("periodStart"), at("periodEnd"))
                && from < to
            {
                days[day].push((from, to));
            }
        }
        for d in &mut days {
            d.sort_unstable();
        }
        days.iter().any(|d| !d.is_empty()).then(|| Hours { zone: olo_calendar::event::zone(text(calendar, "timeZone")).filter(|_| !text(calendar, "timeZone").is_empty()), days })
    }

    /// Those of each day of the week from Monday on, in minutes of the day.
    pub fn week(&self) -> &[Vec<(i32, i32)>; 7] {
        &self.days
    }

    /// Those from one day up to and with another, and a little around it.
    pub fn spans(&self, from: Date, to: Date, viewer: &TimeZone) -> Vec<Span> {
        let zone = self.zone.as_ref().unwrap_or(viewer);
        let mut out = Vec::new();
        // (Their day may begin in another one of ours.)
        let mut day = from.yesterday().unwrap_or(from);
        let last = to.tomorrow().unwrap_or(to);
        while day <= last {
            let at = |minute: i32| {
                let start = day.at(0, 0, 0, 0).checked_add(i64::from(minute).minutes()).ok()?;
                Some(start.to_zoned(zone.clone()).ok()?.timestamp().as_second())
            };
            out.extend(self.days[day.weekday().to_monday_zero_offset() as usize].iter().filter_map(|(a, b)| Some((at(*a)?, at(*b)?))));
            let Ok(next) = day.tomorrow() else { break };
            day = next;
        }
        together(out)
    }

    /// Those of one day, in minutes on the clock of whoever looks.
    pub fn of_day(&self, day: Date, viewer: &TimeZone) -> Vec<(i32, i32)> {
        let minute = |t: i64| {
            let z = at(t, viewer);
            match z.date().cmp(&day) {
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Equal => i32::from(z.hour()) * 60 + i32::from(z.minute()),
                std::cmp::Ordering::Greater => 24 * 60,
            }
        };
        self.spans(day, day, viewer).into_iter().map(|(a, b)| (minute(a), minute(b))).filter(|(a, b)| a < b).collect()
    }
}

fn at(t: i64, zone: &TimeZone) -> Zoned {
    Timestamp::from_second(t).unwrap_or_default().to_zoned(zone.clone())
}

/// Time that someone can't give.
#[derive(Debug, Clone, PartialEq)]
pub struct Busy {
    pub from: i64,
    pub to: i64,
    /// Empty: only that they are busy is shared.
    pub title: String,
    pub all_day: bool,
    /// They haven't said yes to it for certain.
    pub maybe: bool,
}

impl Busy {
    /// Only that it is taken.
    pub fn only(span: Span) -> Busy {
        Busy { from: span.0, to: span.1, title: String::new(), all_day: false, maybe: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sees {
    /// None of the accounts is let in.
    Nothing,
    Busy,
    Details,
}

/// Someone's time between two moments, as far as it can be seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub address: String,
    pub sees: Sees,
    pub busy: Vec<Busy>,
    pub hours: Option<Hours>,
}

/// An event that is there already and gets another time. It takes nobody's
/// time from itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Own {
    pub uid: String,
    pub from: i64,
    pub to: i64,
    /// Who has it among their times: those who were invited before and
    /// didn't say no.
    pub with: Vec<String>,
}

/// The same, with accounts by their keys.
pub fn ask_from(accounts: &[String], who: &[String], within: Span, own: Option<&Own>) -> Result<Vec<Person>, (String, Fault)> {
    let all: Vec<_> = accounts.iter().map(|a| account::connect(a)).collect();
    ask(&all.iter().map(|s| &**s).collect::<Vec<_>>(), who, within, own)
}

/// The same for an event of the account `home`: its rooms are asked by that
/// account alone, and only for their times.
pub fn ask_for(home: &str, accounts: &[String], who: &[String], within: Span, own: Option<&Own>) -> Result<Vec<Person>, (String, Fault)> {
    let (places, people): (Vec<String>, Vec<String>) = who.iter().cloned().partition(|a| rooms::is_room(a));
    let mut said = if people.is_empty() { Vec::new() } else { ask_from(accounts, &people, within, own)? }.into_iter();
    let times = if places.is_empty() {
        Vec::new()
    } else {
        let q = rooms::Question { who: places, times: vec![within], own: own.map(|o| (o.from, o.to)).into_iter().collect(), with: own.map(|o| o.with.clone()).unwrap_or_default() };
        rooms::ask_from(home, &q).map_err(|e| (account::keeper_name(home).to_owned(), e))?
    };
    let mut times = times.into_iter();
    let room = |address: &String, busy: Option<Vec<Span>>| Person {
        address: address.clone(),
        sees: if busy.is_some() { Sees::Busy } else { Sees::Nothing },
        busy: busy.unwrap_or_default().into_iter().map(Busy::only).collect(),
        hours: Some(Hours::always()),
    };
    Ok(who.iter().filter_map(|a| if rooms::is_room(a) { Some(room(a, times.next()?)) } else { said.next() }).collect())
}

/// Asks when people are busy. The first account asks for everyone, and each
/// next one for those that the ones before it can't see. An account that
/// can't be reached is passed over, unless that leaves nobody who can. Then
/// the answer is what went wrong, and at whose server.
pub fn ask(servers: &[&dyn Server], who: &[String], within: Span, own: Option<&Own>) -> Result<Vec<Person>, (String, Fault)> {
    let mut found: Vec<Option<(usize, Vec<Span>)>> = vec![None; who.len()];
    let mut fault = None;
    let mut answered = false;
    for (n, server) in servers.iter().enumerate() {
        let left: Vec<usize> = (0..who.len()).filter(|i| found[*i].is_none()).collect();
        for part in left.chunks(AT_ONCE) {
            let names: Vec<&str> = part.iter().map(|i| who[*i].as_str()).collect();
            match server.busy(&names, within) {
                Ok(None) => break,
                Ok(Some(said)) => {
                    answered = true;
                    for (i, times) in part.iter().zip(said) {
                        found[*i] = times.map(|t| (n, t));
                    }
                }
                Err(e) => {
                    tracing::info!("when people are busy: {e}");
                    fault = fault.or(Some((server.name().to_owned(), e)));
                }
            }
        }
    }
    if let Some(e) = fault.filter(|_| !answered && !who.is_empty()) {
        return Err(e);
    }
    let mut out: Vec<Person> = who.iter().map(|a| Person { address: a.clone(), sees: Sees::Nothing, busy: Vec::new(), hours: None }).collect();
    let mut work: Vec<(&mut Person, usize, Vec<Span>)> = out.iter_mut().zip(found).filter_map(|(p, f)| f.map(|(n, times)| (p, n, times))).collect();
    let each = work.len().div_ceil(SIDE_BY_SIDE).max(1);
    std::thread::scope(|s| {
        for part in work.chunks_mut(each) {
            s.spawn(move || {
                for (p, n, times) in part {
                    servers[*n].closer(p, times, within, own);
                }
            });
        }
    });
    Ok(out)
}

/// Someone's busy times with the names of what is in them. The times are
/// what counts: an event outside them takes no time, and time without an
/// event is busy all the same.
pub(crate) fn lay_over(times: &[Span], events: &[Event], home: &TimeZone, own: Option<&Own>) -> Vec<Busy> {
    let mut out: Vec<Busy> = Vec::new();
    let mut named: Vec<Span> = Vec::new();
    for e in events {
        let (from, to) = (e.start.moment(home).timestamp().as_second(), e.end.moment(home).timestamp().as_second());
        let counts = !e.free && e.status != Status::Cancelled && e.reply != Some(Reply::No) && e.kind != Kind::Place;
        if !counts || !times.iter().any(|t| t.0 < to && from < t.1) {
            continue;
        }
        named.push((from, to));
        if own.is_some_and(|o| *o.uid == *e.uid && o.from == from) {
            continue;
        }
        let maybe = matches!(e.reply, Some(Reply::Waiting | Reply::Maybe)) || e.status == Status::Tentative;
        out.push(Busy { from, to, title: e.title.clone(), all_day: e.all_day(), maybe });
    }
    // (Something they don't show, at the very time of the event itself,
    // can't be told from it.)
    named.extend(own.map(|o| (o.from, o.to)));
    out.extend(without(times, &together(named)).into_iter().map(Busy::only));
    out.sort_by_key(|b| (b.from, -b.to));
    out
}

/// Spans in order, those that touch as one.
pub fn together(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|s| s.0 < s.1);
    spans.sort_unstable();
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for s in spans {
        match out.last_mut() {
            Some(l) if s.0 <= l.1 => l.1 = l.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// What of `spans` isn't in `taken`. Both are in order and apart.
pub fn without(spans: &[Span], taken: &[Span]) -> Vec<Span> {
    let mut out = Vec::new();
    for s in spans {
        let mut from = s.0;
        for t in taken.iter().filter(|t| t.0 < s.1 && s.0 < t.1) {
            if from < t.0 {
                out.push((from, t.0));
            }
            from = from.max(t.1);
        }
        if from < s.1 {
            out.push((from, s.1));
        }
    }
    out
}

/// What is in both. Both are in order and apart.
fn both(a: &[Span], b: &[Span]) -> Vec<Span> {
    let mut out: Vec<Span> = a.iter().flat_map(|x| b.iter().map(|y| (x.0.max(y.0), x.1.min(y.1)))).filter(|s| s.0 < s.1).collect();
    out.sort_unstable();
    out
}

/// A time that suits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub from: i64,
    pub to: i64,
    /// Everyone but this one, by their place in the list.
    pub but: Option<usize>,
}

/// The time each person can't give between two moments: what they have,
/// and the hours they don't work.
pub fn taken(busy: &[Busy], hours: &[Span], within: Span) -> Vec<Span> {
    let mut out: Vec<Span> = without(&[within], hours);
    out.extend(busy.iter().map(|b| (b.from.max(within.0), b.to.min(within.1))));
    together(out)
}

/// The times that suit everyone for something this long, and those that
/// suit all but one. `taken` is what each person can't give, in order and
/// apart. A stretch begins on a quarter of an hour when it is long enough
/// for that.
pub fn suits(taken: &[Vec<Span>], long: i64, within: Span) -> (Vec<Slot>, Vec<Slot>) {
    let free: Vec<Vec<Span>> = taken.iter().map(|t| without(&[within], t)).collect();
    let common = |but: Option<usize>| free.iter().enumerate().filter(|(i, _)| Some(*i) != but).fold(vec![within], |all, (_, f)| both(&all, f));
    let slot = |(from, to): Span, but| {
        let whole = from + (-from).rem_euclid(QUARTER);
        Slot { from: if to - whole >= long { whole } else { from }, to, but }
    };
    let all = common(None).into_iter().filter(|s| s.1 - s.0 >= long).map(|s| slot(s, None)).collect();
    // (With two people, all but one is one alone.)
    let mut most = Vec::new();
    for p in (0..taken.len()).filter(|_| taken.len() > 2) {
        for w in common(Some(p)).into_iter().filter(|s| s.1 - s.0 >= long) {
            // Each thing this one has in there, with as much time around it
            // as is needed, first after it.
            let mut has: Vec<Span> = Vec::new();
            for (from, to) in both(&[w], &taken[p]) {
                let to = to.max((from + long).min(w.1));
                let from = from.min(to - long);
                match has.last_mut() {
                    Some(l) if from < l.1 => l.1 = l.1.max(to),
                    _ => has.push((from, to)),
                }
            }
            most.extend(has.into_iter().map(|s| slot(s, Some(p))));
        }
    }
    most.sort_by_key(|s| (s.from, s.to, s.but));
    (all, most)
}

/// The body of the question to Google.
pub(crate) fn question((from, to): Span, who: &[&str]) -> Value {
    let stamp = |t: i64| Timestamp::from_second(t).unwrap_or_default().to_string();
    json!({ "timeMin": stamp(from), "timeMax": stamp(to), "items": who.iter().map(|a| json!({ "id": a })).collect::<Vec<_>>() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CalId;

    const H: i64 = 3600;

    #[test]
    fn times_that_suit() {
        let day = (9 * H, 18 * H);
        let t = |s: &[(f64, f64)]| together(s.iter().map(|(a, b)| ((a * H as f64) as i64, (b * H as f64) as i64)).collect());
        let show = |s: &[Slot]| s.iter().map(|s| (s.from as f64 / H as f64, s.to as f64 / H as f64, s.but)).collect::<Vec<_>>();
        // You, and two others.
        let taken = [t(&[(10.0, 11.0), (12.5, 13.5)]), t(&[(11.0, 12.0), (16.5, 17.5)]), t(&[(9.5, 11.0), (14.0, 14.5)])];
        let (all, most) = suits(&taken, H, day);
        assert_eq!(show(&all), [(14.5, 16.5, None)]);
        assert_eq!(show(&most), [(9.0, 10.0, Some(2)), (11.0, 12.0, Some(1)), (12.5, 13.5, Some(0)), (14.0, 15.0, Some(2)), (16.5, 17.5, Some(1))]);
        // Half an hour fits in more places.
        assert_eq!(show(&suits(&taken, H / 2, day).0), [(9.0, 9.5, None), (12.0, 12.5, None), (13.5, 14.0, None), (14.5, 16.5, None), (17.5, 18.0, None)]);
        // Something short takes the time around it too, and two of those can
        // be one.
        let (all, most) = suits(&[vec![], vec![], t(&[(9.0, 11.0), (11.5, 14.75), (15.0, 15.25), (15.5, 18.0)])], H, day);
        assert_eq!((show(&all), show(&most)), (vec![], vec![(9.0, 11.0, Some(2)), (11.5, 14.75, Some(2)), (15.0, 18.0, Some(2))]));
        // A stretch begins on a quarter of an hour, unless that makes it too
        // short.
        let odd = [together(vec![(9 * H, 10 * H + 300), (12 * H, 13 * H + 300), (14 * H + 300, 18 * H)])];
        let (all, _) = suits(&odd, H, day);
        assert_eq!(all.iter().map(|s| (s.from - 10 * H, s.to - s.from)).collect::<Vec<_>>(), [(900, 6300), (3 * H + 300, H)]);
        // One other person: all but one says nothing.
        assert!(suits(&taken[..2], H, day).1.is_empty());
    }

    #[test]
    fn hours_on_another_clock() {
        let home = TimeZone::get("Europe/Amsterdam").unwrap();
        let said = json!({ "timeZone": "America/New_York", "workingHours": { "workingHoursEnabled": true, "availableTimes": [
            { "dayOfWeek": "thursday", "periodStart": 540, "periodEnd": 1200 }, { "dayOfWeek": "wednesday", "periodStart": 540, "periodEnd": 720 }] } });
        let h = Hours::read(&said).unwrap();
        let thursday = jiff::civil::date(2027, 1, 14);
        assert_eq!(h.of_day(thursday, &home), [(15 * 60, 24 * 60)]);
        // (It ends at two at night.)
        assert_eq!(h.of_day(thursday.tomorrow().unwrap(), &home), [(0, 120)]);
        assert_eq!(Hours::default().of_day(thursday, &home), [(540, 1080)]);
        assert!(Hours::default().of_day(jiff::civil::date(2027, 1, 16), &home).is_empty());
        let off = json!({ "workingHours": { "workingHoursEnabled": false, "availableTimes": [] } });
        assert!(Hours::read(&off).is_none() && Hours::read(&json!({ "timeZone": "Europe/Amsterdam" })).is_none());
    }

    #[test]
    fn names_are_laid_over_the_times_that_count() {
        let id = CalId::new("sam@harbour.example", "mona@harbour.example");
        let e = |uid: &str, from: i64, to: i64, more: Value| {
            let at = |h: i64| json!({ "dateTime": Timestamp::from_second(h * H).unwrap().to_string() });
            let mut v = json!({ "id": uid, "iCalUID": uid, "summary": uid, "start": at(from), "end": at(to) });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            Event::read(&id, &v, None).unwrap()
        };
        let no = json!({ "attendees": [{ "email": "mona@harbour.example", "self": true, "responseStatus": "declined" }] });
        let events = [e("printer", 11, 12, json!({})), e("walk", 9, 10, json!({ "transparency": "transparent" })), e("no", 16, 17, no), e("fair", 15, 16, json!({}))];
        let own = Own { uid: "fair".into(), from: 15 * H, to: 16 * H, with: vec![] };
        let shown = |own| lay_over(&[(11 * H, 13 * H), (15 * H, 17 * H)], &events, &TimeZone::UTC, own).into_iter().map(|b| (b.from / H, b.to / H, b.title)).collect::<Vec<_>>();
        // (16 to 17 is another event, which she doesn't show.)
        assert_eq!(shown(Some(&own)), [(11, 12, "printer".into()), (12, 13, String::new()), (16, 17, String::new())]);
        assert_eq!(shown(None)[2], (15, 16, "fair".into()));
    }
}
