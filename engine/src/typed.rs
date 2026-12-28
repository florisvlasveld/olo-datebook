//! One line of text read as an event: `Lunch with Mona thu 12:30-14:00 at
//! De Kas /private alert 30 min`. What isn't understood stays in the
//! title.

use std::ops::Range;

use jiff::{
    ToSpan as _, Zoned,
    civil::{Date, DateTime, Time, Weekday},
    tz::TimeZone,
};
use olo_calendar::{
    event::When,
    rrule::{Freq, Rule, Until},
};

use crate::{
    Book,
    account::login,
    find::fold,
    model::{Access, CalId},
    video,
    when::{self, At, Context, Repeat, Unit, What},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    When,
    Repeat,
    Place,
    Calendar,
    Guest,
    Reminder,
    Link,
}

/// Words that were understood, and where they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub span: Range<usize>,
    pub kind: Kind,
}

/// Someone from earlier events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub address: String,
    pub name: String,
    /// In how many events.
    pub times: usize,
}

impl Person {
    pub fn called(&self) -> &str {
        if self.name.is_empty() { &self.address } else { &self.name }
    }
}

/// A calendar that can get new events, with every name it goes by.
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub id: CalId,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Typed {
    /// What is left of the line.
    pub title: String,
    pub at: Option<At>,
    pub minutes: Option<i64>,
    /// Where it ends, when that was typed by itself.
    pub until: Option<At>,
    pub repeat: Option<Repeat>,
    pub place: String,
    pub calendar: Option<CalId>,
    pub guests: Vec<String>,
    pub reminders: Vec<i64>,
    /// A web address: a meeting's, or something for the notes.
    pub link: Option<String>,
    /// "with Mona": who that could be. They aren't invited by it.
    pub offer: Option<Person>,
    pub marks: Vec<Mark>,
}

/// Everyone in the calendars' events, those met most often first.
pub fn people(book: &Book) -> Vec<Person> {
    let mut all: std::collections::HashMap<String, Person> = std::collections::HashMap::new();
    let mine: Vec<&str> = book.accounts.iter().map(|a| login(&a.account.address)).collect();
    for c in book.calendars() {
        for e in book.events(&c.id).into_iter().flat_map(|e| e.all.values()) {
            for g in e.guests.iter().chain(&e.organiser).filter(|g| !g.me && !g.room && g.address.contains('@') && !g.address.ends_with("calendar.google.com")) {
                let key = g.address.to_lowercase();
                if mine.contains(&key.as_str()) {
                    continue;
                }
                let p = all.entry(key.clone()).or_insert_with(|| Person { address: key, name: String::new(), times: 0 });
                p.times += 1;
                if p.name.is_empty() {
                    p.name.clone_from(&g.name);
                }
            }
        }
    }
    let mut all: Vec<Person> = all.into_values().collect();
    all.sort_by(|a, b| b.times.cmp(&a.times).then_with(|| a.address.cmp(&b.address)));
    all
}

/// Those whose name or address has words that begin with these.
pub fn matching<'a>(people: &'a [Person], typed: &str) -> impl Iterator<Item = &'a Person> {
    let words: Vec<String> = fold(typed).split_whitespace().map(str::to_owned).collect();
    people.iter().filter(move |p| {
        let (name, address) = (fold(&p.name), p.address.to_lowercase());
        !words.is_empty() && words.iter().all(|w| address.starts_with(w.as_str()) || name.split(|c: char| !c.is_alphanumeric() && c != '\'').any(|n| n.starts_with(w.as_str())))
    })
}

/// The calendars that can get new events. `main_name` is what a window
/// calls an account's own calendar, which has no name at Google.
pub fn calendars(book: &Book, main_name: &str) -> Vec<Named> {
    book.accounts
        .iter()
        .flat_map(|a| {
            let main = book.of(&a.account.address).into_iter().find(|c| c.primary).map(|c| c.id.clone());
            book.of(&a.account.address).into_iter().filter(|c| c.access >= Access::Write && !c.closed).map(move |c| {
                let mut names = vec![c.name.clone()];
                if main.as_ref() == Some(&c.id) {
                    names.extend([a.name.clone(), login(&a.account.address).to_owned()]);
                }
                if c.name.is_empty() {
                    names.push(main_name.to_owned());
                }
                names.retain(|n| !n.is_empty());
                Named { id: c.id.clone(), names }
            })
        })
        .collect()
}

pub fn is_address(s: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+' | b'\''));
    s.split_once('@').is_some_and(|(who, host)| ok(who) && ok(host) && host.contains('.') && !host.starts_with('.') && !host.ends_with('.'))
}

/// The pieces between spaces, and where they stand.
fn pieces(line: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    line.split_whitespace().map(|w| {
        let at = w.as_ptr() as usize - line.as_ptr() as usize;
        (at..at + w.len(), w)
    })
}

/// Small letters, and no accents or a comma behind it.
fn plain(w: &str) -> String {
    fold(w.trim_end_matches([',', '.', ';', ':']))
}

/// "30 min", "1 hour", "2 dagen", "45m": minutes, and how many pieces.
fn stretch(words: &[(Range<usize>, &str)]) -> Option<(i64, usize)> {
    let first = plain(words.first()?.1);
    if let Some(m) = when::minutes(&first) {
        return Some((i64::from(m), 1));
    }
    let digits = first.len() - first.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let n: i64 = first[..digits].parse().ok()?;
    let (unit, used) = if digits < first.len() { (first[digits..].to_owned(), 1) } else { (plain(words.get(1)?.1), 2) };
    let each = match &*unit {
        "m" | "min" | "mins" | "minute" | "minutes" | "minuut" | "minuten" | "minuto" | "minutos" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" | "u" | "uur" | "std" | "stunde" | "stunden" | "hora" | "horas" => 60,
        "d" | "day" | "days" | "dag" | "dagen" | "tag" | "tage" | "tagen" | "dia" | "dias" => 24 * 60,
        "w" | "week" | "weeks" | "weken" | "woche" | "wochen" | "semana" | "semanas" => 7 * 24 * 60,
        _ => return None,
    };
    Some((n * each, used))
}

const REMIND: [&str; 9] = ["alert", "remind", "reminder", "melding", "herinnering", "alarm", "erinnerung", "aviso", "alerta"];
const AT: [&str; 4] = ["at", "@", "bij", "bei"];
const WITH: [&str; 5] = ["with", "w/", "met", "mit", "con"];
const AND: [&str; 5] = ["and", "en", "und", "&", "+"];

/// `plain_words` are understood words that the person wants as ordinary
/// text.
pub fn read(line: &str, c: &Context, calendars: &[Named], people: &[Person], plain_words: &[String]) -> Typed {
    read_after(line, 0, c, calendars, people, plain_words)
}

/// The same for a line that begins with a title from elsewhere, so many
/// bytes of it: "Room 12/3 is free" stays as it is, and only what is typed
/// behind it is read.
pub fn read_after(line: &str, stays: usize, c: &Context, calendars: &[Named], people: &[Person], plain_words: &[String]) -> Typed {
    let mut t = Typed::default();
    let stays = if line.is_char_boundary(stays) { stays } else { 0 };
    let words: Vec<(Range<usize>, &str)> = pieces(line).collect();
    let kept = |span: &Range<usize>| span.start < stays || plain_words.iter().any(|p| *p == line[span.clone()]);
    let free = |t: &Typed, span: &Range<usize>| !t.marks.iter().any(|m| m.span.start < span.end && span.start < m.span.end);
    let mut i = 0;
    while i < words.len() {
        let (span, w) = (words[i].0.clone(), words[i].1);
        let bare = w.trim_matches([',', ';', '<', '>', '(', ')']);
        let from = i;
        i += 1;
        if kept(&span) {
            continue;
        }
        if bare.starts_with("https://") && bare.len() > 10 {
            t.link.get_or_insert_with(|| bare.to_owned());
            t.marks.push(Mark { span, kind: Kind::Link });
        } else if is_address(bare) {
            // ("with" before them goes with them, and "and" between them.)
            let before = from.checked_sub(1).map(|n| (&words[n].0, words[n].1.to_lowercase()));
            let joined = before.filter(|(s, w)| {
                let follows = t.marks.last().is_some_and(|m| m.kind == Kind::Guest && from >= 2 && m.span.end == words[from - 2].0.end);
                free(&t, s) && (WITH.contains(&&**w) || follows && AND.contains(&&**w))
            });
            let span = joined.map_or(span.start, |(s, _)| s.start)..span.end;
            if !kept(&span) {
                t.guests.push(bare.to_lowercase());
                t.marks.push(Mark { span, kind: Kind::Guest });
            }
        } else if let Some(name) = w.strip_prefix('/').filter(|n| !n.is_empty()) {
            // A name of several words, as many of them as fit.
            let found = (1..=4usize.min(words.len() - from)).rev().find_map(|n| {
                let end = words[from + n - 1].0.end;
                let asked = plain(&line[span.start + 1..end]);
                let of = |test: &dyn Fn(&str) -> bool| calendars.iter().find(|c| c.names.iter().any(|x| test(&fold(x))));
                let hit = of(&|x| x == asked).or_else(|| of(&|x| n == 1 && fold(name).len() >= 2 && x.starts_with(&asked)))?;
                Some((hit.id.clone(), span.start..end, n))
            });
            if let Some((id, span, n)) = found.filter(|f| !kept(&f.1)) {
                t.calendar = Some(id);
                t.marks.push(Mark { span, kind: Kind::Calendar });
                i = from + n;
            }
        } else if REMIND.contains(&&*plain(w))
            && let Some((minutes, used)) = stretch(&words[i..]).filter(|m| m.0 <= 40320)
        {
            let span = span.start..words[i + used - 1].0.end;
            if !kept(&span) {
                t.reminders.push(minutes);
                t.marks.push(Mark { span, kind: Kind::Reminder });
                i += used;
            }
        }
    }
    // (A time by itself is today's, whether or not it has gone.)
    let dawn = Context { now: c.now.start_of_day().unwrap_or_else(|_| c.now.clone()), ..c.clone() };
    let mut skip: Vec<Range<usize>> = t.marks.iter().map(|m| m.span.clone()).collect();
    skip.extend((stays > 0).then_some(0..stays));
    // ("gedurende 2 uur" is a length, though "2 uur" by itself is a time.)
    let lasts = when::find_duration(line, c, &skip).filter(|f| !kept(&f.0));
    skip.extend(lasts.iter().map(|l| l.0.clone()));
    // ("until 17:00" is an end, and never a start. In "9 until 17:00" and
    // "every day until 1 march" it belongs to what comes before.)
    let whole = |u: &Range<usize>| when::find(line, c, &skip).is_some_and(|f| f.span.start <= u.start && u.end <= f.span.end);
    let mut until = when::find_until(line, c, &skip).filter(|(u, _)| !whole(u));
    // From one day to another. ("every monday until 1 march" is a repeat.)
    let repeats = |s: &Range<usize>| when::find(line, c, &skip).is_some_and(|f| matches!(f.what, What::Repeat(_)) && f.span.start < s.end && s.start < f.span.end);
    if let Some((span, a, b)) = when::find_span(line, c, &skip).filter(|f| !kept(&f.0) && !repeats(&f.0)) {
        (t.at, t.until, until) = (Some(a), Some(b), None);
        skip.push(span.clone());
        t.marks.push(Mark { span, kind: Kind::When });
    }
    skip.extend(until.iter().map(|u| u.0.clone()));
    while let Some(f) = when::find(line, c, &skip).filter(|_| t.at.is_none()) {
        skip.push(f.span.clone());
        if f.what == What::Never || kept(&f.span) {
            continue;
        }
        let kind = match f.what {
            What::Repeat(r) => {
                t.repeat = Some(r);
                Kind::Repeat
            }
            What::Once(at) => {
                t.at = Some(at);
                Kind::When
            }
            What::Never => continue,
        };
        t.minutes = f.minutes;
        t.marks.push(Mark { span: f.span, kind });
        // A day and a time can stand apart: "thu lunch 12:30".
        if let Some(At::Day(d)) = t.at
            && let Some(g) = when::find(line, &dawn, &skip)
            && let What::Once(At::Local(l)) = g.what
            && l.date() == c.now.date()
            && !kept(&g.span)
        {
            (t.at, t.minutes) = (Some(At::Local(d.to_datetime(l.time()))), g.minutes);
            skip.push(g.span.clone());
            t.marks.push(Mark { span: g.span, kind: Kind::When });
        }
        // The same for "every monday 18:00-19:30".
        if let Some(r) = t.repeat.as_mut().filter(|r| r.time.is_none())
            && let Some(g) = when::find(line, &dawn, &skip)
            && let What::Once(At::Local(l)) = g.what
            && !kept(&g.span)
        {
            (r.time, t.minutes) = (Some(l.time()), g.minutes);
            skip.push(g.span.clone());
            t.marks.push(Mark { span: g.span, kind: Kind::When });
        }
        break;
    }
    if let Some((span, minutes)) = lasts {
        t.minutes = Some(minutes);
        t.marks.push(Mark { span, kind: Kind::When });
    } else if t.minutes.is_none()
        && let Some((span, at)) = until.filter(|f| !kept(&f.0))
    {
        t.until = Some(at);
        t.marks.push(Mark { span, kind: Kind::When });
    }
    // A place begins with a capital, after something that can be a title,
    // and goes on until the next thing that was understood.
    for i in 1..words.len() {
        let (span, w) = (&words[i].0, words[i].1);
        let lower = w.to_lowercase();
        let after = words.get(i + 1);
        let word = AT.contains(&&*lower) && after.is_some_and(|(s, a)| free(&t, s) && a.chars().next().is_some_and(char::is_uppercase));
        if !word || !free(&t, span) || !words[..i].iter().any(|(s, _)| free(&t, s)) {
            continue;
        }
        let end = words[i + 1..].iter().take_while(|(s, w)| free(&t, s) && !w.starts_with('/') && !WITH.contains(&&*w.to_lowercase())).last().map(|(s, _)| s.end).unwrap_or(span.end);
        let whole = span.start..end;
        if !kept(&whole) {
            t.place = line[span.end..end].trim().trim_end_matches(',').to_owned();
            t.marks.push(Mark { span: whole, kind: Kind::Place });
            break;
        }
    }
    // Who "with Mona" could be, as long as it is one person.
    for i in 0..words.len() {
        if !WITH.contains(&&*words[i].1.to_lowercase()) || !words.get(i + 1).is_some_and(|w| free(&t, &w.0) && w.1.chars().next().is_some_and(char::is_uppercase)) {
            continue;
        }
        let two = words.get(i + 2).filter(|w| free(&t, &w.0)).map(|w| line[words[i + 1].0.start..w.0.end].trim_end_matches([',', '.']).to_owned());
        let one = words[i + 1].1.trim_end_matches([',', '.']).trim_end_matches("’s").trim_end_matches("'s");
        for name in two.as_deref().into_iter().chain([one]) {
            let mut found = matching(people, name).filter(|p| !t.guests.contains(&p.address));
            if let (Some(p), None) = (found.next().cloned(), found.next()) {
                t.offer = Some(p);
                break;
            }
        }
        break;
    }
    t.marks.sort_by_key(|m| m.span.start);
    let mut rest = String::new();
    let mut at = stays;
    for end in t.marks.iter().map(|m| m.span.start).chain([line.len()]) {
        // (Of "Lunch at 12:30?" the question stays: "Lunch?")
        let piece = &line[at..end];
        let asks = piece.len() - piece.trim_start_matches(when::ASKS).len();
        let before = rest.trim_end().len();
        if asks > 0 && at > stays {
            rest.truncate(before);
        }
        rest.push_str(if at > 0 && before == 0 && stays == 0 { &piece[asks..] } else { piece });
        rest.push(' ');
        at = t.marks.iter().find(|m| m.span.start == end).map_or(end, |m| m.span.end);
    }
    let left: Vec<&str> = rest.split_whitespace().filter(|w| !matches!(*w, "," | "." | ";" | "-")).collect();
    t.title = left.join(" ").trim_end_matches([',', ';']).to_owned();
    if stays > 0 {
        let apart = line[..stays].ends_with(char::is_whitespace) || rest.starts_with(char::is_whitespace);
        t.title = format!("{}{}{}", &line[..stays], if apart { " " } else { "" }, t.title).split_whitespace().collect::<Vec<_>>().join(" ");
    }
    t
}

/// How much of a line is still the title it began with, `stays` bytes of
/// `was`, after someone typed in it. What is changed inside it belongs to
/// it. A line that is all new has none.
pub fn still(was: &str, now: &str, stays: usize) -> usize {
    let same = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| a.zip(b).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum::<usize>();
    let head = same(&mut was.chars(), &mut now.chars());
    let tail = same(&mut was[head..].chars().rev(), &mut now[head..].chars().rev());
    let (old, new) = (was.len() - tail, now.len() - tail);
    match () {
        () if head >= stays => stays,
        () if head == 0 && old >= stays => 0,
        () if old <= stays => stays - old + new,
        () => head,
    }
}

/// Whole hours or half ones, as a new event begins: at the next one.
pub fn next_half(now: &Zoned) -> DateTime {
    let at = now.datetime();
    let half = at.date().at(at.hour(), if at.minute() < 30 { 0 } else { 30 }, 0, 0);
    if half == at { half } else { half.saturating_add(30.minutes()) }
}

fn day_code(n: i8) -> Weekday {
    Weekday::from_monday_one_offset(n).unwrap_or(Weekday::Monday)
}

const WORKDAYS: [Weekday; 5] = [Weekday::Monday, Weekday::Tuesday, Weekday::Wednesday, Weekday::Thursday, Weekday::Friday];

/// A repeat as Google keeps it, for an event that starts then. None: one
/// a calendar doesn't have, such as every two hours.
pub fn rule(r: &Repeat, start: &When) -> Option<String> {
    let every = |freq: Freq, n: i32| Rule { interval: n.max(1) as u32, ..Rule::every(freq) };
    let mut out = match &r.rule {
        when::Rule::Every(_, Unit::Minute | Unit::Hour) => return None,
        when::Rule::Every(n, Unit::Day) => every(Freq::Daily, *n),
        when::Rule::Every(1, Unit::Workday) => Rule { by_day: WORKDAYS.map(|d| (None, d)).to_vec(), ..every(Freq::Weekly, 1) },
        when::Rule::Every(_, Unit::Workday) => return None,
        when::Rule::Every(n, Unit::Week) => every(Freq::Weekly, *n),
        when::Rule::Every(n, Unit::Month) => every(Freq::Monthly, *n),
        when::Rule::Every(n, Unit::Quarter) => every(Freq::Monthly, n * 3),
        when::Rule::Every(n, Unit::Year) => every(Freq::Yearly, *n),
        when::Rule::Weekdays(days, n) => Rule { by_day: days.iter().map(|d| (None, day_code(*d))).collect(), ..every(Freq::Weekly, *n) },
        when::Rule::Days(days) => Rule { by_month_day: days.clone(), ..every(Freq::Monthly, 1) },
        when::Rule::Dates(dates) => {
            let month = dates.first()?.0;
            if dates.iter().any(|d| d.0 != month) {
                return None;
            }
            Rule { by_month: vec![month], by_month_day: dates.iter().map(|d| d.1).collect(), ..every(Freq::Yearly, 1) }
        }
        when::Rule::Nth(list) => {
            let (n, what, month) = *list.first()?;
            if list.iter().any(|x| x.2 != month || (x.1 == 0) != (what == 0) || (what == 0 && list.len() > 1)) {
                return None;
            }
            let base = if month.is_some() { every(Freq::Yearly, 1) } else { every(Freq::Monthly, 1) };
            let base = Rule { by_month: month.into_iter().collect(), ..base };
            match what {
                0 => Rule { by_day: WORKDAYS.map(|d| (None, d)).to_vec(), by_set_pos: vec![i32::from(n)], ..base },
                _ => Rule { by_day: list.iter().map(|x| (Some(x.0), day_code(x.1))).collect(), ..base },
            }
        }
    };
    out.until = r.end.map(|d| last_day(d, start));
    Some(out.write())
}

/// The end of a rule on this day, as Google wants it for such a start.
pub fn last_day(d: Date, start: &When) -> Until {
    match start {
        When::Date(_) => Until::Date(d),
        other => Until::Instant(other.at(d.at(23, 59, 59, 0)).moment(&TimeZone::UTC).timestamp().as_second()),
    }
}

/// When the event is that was typed. `from` and `minutes` are what it has
/// without a word about it: a time, or a whole day. None: nothing about a
/// time was typed.
pub fn span(t: &Typed, c: &Context, from: DateTime, minutes: i64) -> Option<(When, When)> {
    let zone = c.now.time_zone();
    let today = c.now.date();
    let at = match (&t.repeat, t.at, t.until) {
        (Some(r), ..) => {
            let first = r.start.unwrap_or(today);
            let day = match &r.rule {
                when::Rule::Every(_, Unit::Workday) => (0..7).map(|n| when::plus(first, n)).find(|d| when::weekday(*d) <= 5).unwrap_or(first),
                when::Rule::Every(..) => first,
                when::Rule::Weekdays(days, _) => (0..7).map(|n| when::plus(first, n)).find(|d| days.contains(&when::weekday(*d))).unwrap_or(first),
                _ => r.next(when::plus(first, -1)).unwrap_or(first),
            };
            match r.time {
                // (Today's time that has gone: the next one it names.)
                Some(time) if day == today && r.start.is_none() && day.to_datetime(time) < c.now.datetime() => At::Local(r.next(day).unwrap_or(day).to_datetime(time)),
                Some(time) => At::Local(day.to_datetime(time)),
                None => At::Day(day),
            }
        }
        (None, Some(at), _) => at,
        (None, None, Some(At::Local(_))) => At::Local(from),
        (None, None, None) if t.minutes.is_some() => At::Local(from),
        _ => return None,
    };
    let zoned = |d: DateTime| d.to_zoned(zone.clone()).map(When::Zoned).unwrap_or(When::Floating(d));
    Some(match at {
        // A day with a length: at the time it would have had.
        At::Day(d) if t.minutes.is_some() || matches!(t.until, Some(At::Local(_))) => timed(t, d.to_datetime(from.time()), minutes, &zoned),
        At::Day(d) => {
            let last = t.until.map(At::day).filter(|u| *u >= d).unwrap_or(d);
            (When::Date(d), When::Date(when::plus(last, 1)))
        }
        At::Local(l) => timed(t, l, minutes, &zoned),
    })
}

fn timed(t: &Typed, from: DateTime, minutes: i64, zoned: &dyn Fn(DateTime) -> When) -> (When, When) {
    let end = match (t.minutes, t.until) {
        (Some(m), _) => from.saturating_add(m.minutes()),
        // (On a later day, when it said which.)
        (None, Some(At::Local(u))) if t.at.is_some_and(|a| a.day() < u.date()) => u,
        (None, Some(At::Local(u))) => {
            let e = from.date().to_datetime(u.time());
            if e > from { e } else { e.saturating_add(1.day()) }
        }
        (None, Some(At::Day(d))) if d > from.date() => d.to_datetime(from.time()).saturating_add(minutes.minutes()),
        _ => from.saturating_add(minutes.minutes()),
    };
    (zoned(from), zoned(end))
}

/// Another time for an event that is there: "fri" keeps its hours, "9:30"
/// its day, and "for 2 hours" its start. Gives back start, end and whether
/// it takes whole days. None for words that say anything else.
pub fn moved(text: &str, (start, end, all_day): (DateTime, DateTime, bool), usual: i64, c: &Context) -> Option<(DateTime, DateTime, bool)> {
    let c = &Context { only: true, ..c.clone() };
    let t = read(text, c, &[], &[], &[]);
    let more = !t.title.is_empty() || t.repeat.is_some() || !t.place.is_empty() || t.calendar.is_some() || !t.guests.is_empty() || !t.reminders.is_empty() || t.link.is_some();
    if more {
        return None;
    }
    let long = end.since(start).ok()?;
    let minutes = |from: DateTime| -> Option<DateTime> {
        match (t.minutes, t.until) {
            (Some(m), _) => Some(from.saturating_add(m.minutes())),
            (None, Some(At::Local(u))) if t.at.is_some_and(|a| a.day() < u.date()) => Some(u),
            (None, Some(At::Local(u))) => {
                let e = from.date().to_datetime(u.time());
                Some(if e > from { e } else { e.saturating_add(1.day()) })
            }
            _ => None,
        }
    };
    let day = |d: Date| d.to_datetime(Time::midnight());
    match (t.at, t.until) {
        // From one day to another.
        (at, Some(At::Day(last))) => {
            let first = at.map_or(start.date(), At::day);
            (last >= first).then(|| (day(first), day(when::plus(last, 1)), true))
        }
        (Some(At::Day(d)), _) if all_day && t.minutes.is_none() && t.until.is_none() => Some((day(d), day(d).saturating_add(long), true)),
        (Some(At::Day(d)), _) => {
            let from = d.to_datetime(start.time());
            Some((from, minutes(from).unwrap_or_else(|| from.saturating_add(long)), false))
        }
        (Some(At::Local(l)), _) => {
            let from = if when::names_day(text, c) { l } else { start.date().to_datetime(l.time()) };
            let same = if all_day { from.saturating_add(usual.minutes()) } else { from.saturating_add(long) };
            Some((from, minutes(from).unwrap_or(same), false))
        }
        (None, _) if all_day => None,
        (None, _) => Some((start, minutes(start)?, false)),
    }
}

/// When an event is that had a time (start, end, whole days) before its
/// line was typed: what the line says changes that.
pub fn given(t: &Typed, line: &str, was: (DateTime, DateTime, bool), usual: i64, c: &Context) -> Option<(When, When)> {
    let zone = c.now.time_zone();
    let whens = |(a, b, all_day): (DateTime, DateTime, bool)| {
        let of = |d: DateTime| if all_day { Some(When::Date(d.date())) } else { d.to_zoned(zone.clone()).ok().map(When::Zoned) };
        Some((of(a)?, of(b)?))
    };
    let (start, end, all_day) = was;
    let from = if all_day { start.date().to_datetime(next_half(&c.now).time()) } else { start };
    if let Some(r) = &t.repeat {
        // (It begins with the day that was given, and at its time.)
        let day = Context { now: start.date().to_zoned(zone.clone()).ok()?, ..c.clone() };
        let (a, b) = span(t, &day, from, usual)?;
        return match a {
            When::Date(d) if !all_day && r.time.is_none() => whens((d.to_datetime(start.time()), d.to_datetime(start.time()).saturating_add(end.since(start).ok()?), false)),
            _ => Some((a, b)),
        };
    }
    let words: Vec<&str> = t.marks.iter().filter(|m| m.kind == Kind::When).filter_map(|m| line.get(m.span.clone())).collect();
    if words.is_empty() {
        return whens(was);
    }
    moved(&words.join(" "), was, usual, c).and_then(whens).or_else(|| span(t, c, from, usual))
}

/// Notes and place with a typed web address in them: a meeting's stands
/// with the place, where every calendar finds it.
pub fn link(t: &Typed) -> (String, String) {
    match &t.link {
        Some(l) if video::links(l).next().is_some() && t.place.is_empty() && video::is_meeting(l) => (l.clone(), String::new()),
        Some(l) => (t.place.clone(), l.clone()),
        None => (t.place.clone(), String::new()),
    }
}

/// A time of the day by itself, "9:30" or "half tien".
pub fn time(text: &str, c: &Context) -> Option<Time> {
    match when::read(text, c)?.what {
        What::Once(At::Local(l)) => Some(l.time()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(lang: &str) -> Context {
        // A Wednesday.
        Context::new("2027-01-13T13:52:00+01:00[Europe/Amsterdam]".parse().unwrap(), lang, 1, false)
    }

    /// Guests leave no "with" behind, and a "/name" that no calendar has
    /// isn't a part of the place.
    #[test]
    fn words_that_belong_to_guests_go_with_them() {
        let read = |line: &str, plain: &[&str]| read(line, &context("en"), &[], &[], &plain.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>());
        let t = read("Choir tomorrow 20:30 with mona@harbour.example and joost@harbour.example", &[]);
        assert_eq!((t.title.as_str(), t.guests.len()), ("Choir", 2));
        assert_eq!(read("Rock and roll mona@harbour.example", &[]).title, "Rock and roll");
        let t = read("Mail with mona@harbour.example", &["with mona@harbour.example"]);
        assert_eq!((t.title.as_str(), t.guests.len()), ("Mail with mona@harbour.example", 0));
        let t = read("Lunch at De Kas /nowhere", &[]);
        assert_eq!((t.place.as_str(), t.title.as_str()), ("De Kas", "Lunch /nowhere"));
        // An end alone is no start.
        let t = read("Meeting until 17:00", &[]);
        assert_eq!((t.title.as_str(), t.at, t.until.is_some()), ("Meeting", None, true));
        assert_eq!(read("Meeting 9 until 17:00", &[]).minutes, Some(8 * 60));
    }

    #[test]
    fn another_time_for_an_event() {
        let c = context("en");
        let at = |s: &str| s.parse::<DateTime>().unwrap();
        // An event of an hour and a half next Monday.
        let was = (at("2027-01-18T14:00"), at("2027-01-18T15:30"), false);
        for (typed, start, end, all_day) in [
            ("fri", "2027-01-15T14:00", "2027-01-15T15:30", false),
            ("sat", "2027-01-16T14:00", "2027-01-16T15:30", false),
            ("9:30", "2027-01-18T09:30", "2027-01-18T11:00", false),
            ("9-10:30", "2027-01-18T09:00", "2027-01-18T10:30", false),
            ("fri 9-10:30", "2027-01-15T09:00", "2027-01-15T10:30", false),
            ("today 16:00", "2027-01-13T16:00", "2027-01-13T17:30", false),
            ("tomorrow", "2027-01-14T14:00", "2027-01-14T15:30", false),
            ("for 2 hours", "2027-01-18T14:00", "2027-01-18T16:00", false),
            ("until 17:00", "2027-01-18T14:00", "2027-01-18T17:00", false),
            ("14 jan until 16 jan", "2027-01-14T00:00", "2027-01-17T00:00", true),
            ("mon to wed", "2027-01-18T00:00", "2027-01-21T00:00", true),
            ("fri 18:00 to sun 16:00", "2027-01-15T18:00", "2027-01-17T16:00", false),
        ] {
            assert_eq!(moved(typed, was, 60, &c), Some((at(start), at(end), all_day)), "{typed}");
        }
        for (lang, typed) in [("nl", "vr"), ("nl", "za 9-10"), ("de", "Mi"), ("es", "vie")] {
            assert!(moved(typed, was, 60, &context(lang)).is_some(), "{typed} in {lang}");
        }
        // Two whole days.
        let was = (at("2027-01-18T00:00"), at("2027-01-20T00:00"), true);
        assert_eq!(moved("fri", was, 60, &c), Some((at("2027-01-15T00:00"), at("2027-01-17T00:00"), true)));
        // In a later week a weekday is that week's, and a number is in its
        // month. In this week and before it, it is the next one.
        let of = |day: &str, typed: &str| {
            let was = (at(&format!("{day}T10:00")), at(&format!("{day}T11:00")), false);
            moved(typed, was, 60, &context("en").near(day.parse().unwrap())).map(|m| m.0.to_string())
        };
        for (day, typed, is) in [
            ("2027-01-20", "fri", "2027-01-22T10:00:00"),
            ("2027-01-20", "mon 9:30", "2027-01-18T09:30:00"),
            ("2027-01-20", "fri 9-10", "2027-01-22T09:00:00"),
            ("2027-01-20", "tomorrow", "2027-01-14T10:00:00"),
            ("2027-01-20", "11:30", "2027-01-20T11:30:00"),
            ("2027-03-10", "22nd", "2027-03-22T10:00:00"),
            ("2027-01-14", "mon", "2027-01-18T10:00:00"),
            ("2027-01-04", "fri", "2027-01-15T10:00:00"),
        ] {
            assert_eq!(of(day, typed).as_deref(), Some(is), "{typed} on {day}");
        }
        assert_eq!(moved("9:30", was, 45, &c), Some((at("2027-01-18T09:30"), at("2027-01-18T10:15"), false)));
        for no in ["", "lunch fri", "every monday", "soon"] {
            assert_eq!(moved(no, was, 60, &c), None, "{no}");
        }
    }

    fn some() -> (Vec<Named>, Vec<Person>) {
        let named = |a: &str, names: &[&str]| Named { id: CalId::new("sam@example.com", a), names: names.iter().map(|s| (*s).to_owned()).collect() };
        let person = |a: &str, n: &str| Person { address: a.into(), name: n.into(), times: 1 };
        (
            vec![named("sam", &["Private", "sam@example.com"]), named("fam", &["Family"]), named("club", &["Rowing club"])],
            vec![person("mona@harbour.example", "Mona Visser"), person("eva@harbour.example", "Eva de Wit"), person("eva.b@example.com", "Eva Bos")],
        )
    }

    fn typed(line: &str, lang: &str) -> (Typed, String) {
        let c = context(lang);
        let (calendars, people) = some();
        let t = read(line, &c, &calendars, &people, &[]);
        let at = match span(&t, &c, next_half(&c.now), 60) {
            Some((When::Date(a), When::Date(b))) => format!("{a} to {b}"),
            Some((a, b)) => format!("{} to {}", a.local().strftime("%a %d %b %H:%M"), b.local().strftime("%H:%M")),
            None => "-".into(),
        };
        (t, at)
    }

    #[test]
    fn lines_as_people_type_them() {
        for (lang, line, title, at) in [
            ("en", "Lunch with Mona thu 12:30", "Lunch with Mona", "Thu 14 Jan 12:30 to 13:30"),
            ("en", "Dentist tomorrow 9-10:30", "Dentist", "Thu 14 Jan 09:00 to 10:30"),
            ("en", "Call tomorrow 14:00 until 16:00", "Call", "Thu 14 Jan 14:00 to 16:00"),
            ("en", "Workshop fri 9:00 for 2 hours", "Workshop", "Fri 15 Jan 09:00 to 11:00"),
            ("en", "Studio move 22 jan until 24 jan", "Studio move", "2027-01-22 to 2027-01-25"),
            ("en", "Thu lunch 12:30", "lunch", "Thu 14 Jan 12:30 to 13:30"),
            ("en", "Meeting 9-10 thu", "Meeting", "Thu 14 Jan 09:00 to 10:00"),
            // (From one day to another, the last one with it.)
            ("en", "Away thu to fri", "Away", "2027-01-14 to 2027-01-16"),
            ("en", "Away mon to wed", "Away", "2027-01-18 to 2027-01-21"),
            ("en", "Skiing 14-16 feb", "Skiing", "2027-02-14 to 2027-02-17"),
            ("en", "Skiing feb 14-16", "Skiing", "2027-02-14 to 2027-02-17"),
            ("en", "Fair 20 to 22 january in Utrecht", "Fair in Utrecht", "2027-01-20 to 2027-01-23"),
            ("en", "Fri-sun sailing", "sailing", "2027-01-15 to 2027-01-18"),
            ("nl", "Vakantie ma t/m wo", "Vakantie", "2027-01-18 to 2027-01-21"),
            ("nl", "Beurs 30 januari tot en met 2 februari", "Beurs", "2027-01-30 to 2027-02-03"),
            ("de", "Urlaub Montag bis Freitag", "Urlaub", "2027-01-18 to 2027-01-23"),
            ("es", "Feria lunes a martes", "Feria", "2027-01-18 to 2027-01-20"),
            ("en", "Sailing fri 18:00 to sun 16:00", "Sailing", "Fri 15 Jan 18:00 to 16:00"),
            ("en", "Read chapter 3 to 5", "Read chapter 3 to 5", "-"),
            ("en", "Party sat to sun", "Party", "2027-01-16 to 2027-01-18"),
            ("en", "Flight ams to mon", "Flight ams to", "2027-01-18 to 2027-01-19"),
            ("en", "Read 9-10 of the march report", "Read 9-10 of the march report", "-"),
            ("en", "Tea fri 2-3pm", "Tea", "Fri 15 Jan 14:00 to 15:00"),
            ("en", "Talk 15:00 - 16:30", "Talk", "Wed 13 Jan 15:00 to 16:30"),
            ("en", "Read pages 9-10", "Read pages 9-10", "-"),
            ("en", "Rowing every tue 18:00-19:30", "Rowing", "Tue 19 Jan 18:00 to 19:30"),
            ("en", "Buy a bike", "Buy a bike", "-"),
            // (The subject of a mail asks.)
            ("en", "Lunch on Friday at 12:30?", "Lunch?", "Fri 15 Jan 12:30 to 13:30"),
            ("en", "Lunch at 12:30 on Friday?", "Lunch?", "Fri 15 Jan 12:30 to 13:30"),
            ("en", "Friday? Lunch!", "Lunch!", "2027-01-15 to 2027-01-16"),
            ("en", "Party on sat!!", "Party!!", "2027-01-16 to 2027-01-17"),
            ("en", "Dinner tomorrow 19:00-21:00?", "Dinner?", "Thu 14 Jan 19:00 to 21:00"),
            ("en", "Rowing every tue 18:00?", "Rowing?", "Tue 19 Jan 18:00 to 19:00"),
            ("nl", "Lunch vrijdag om 12:30?", "Lunch?", "Fri 15 Jan 12:30 to 13:30"),
            ("en", "Is this ours?", "Is this ours?", "-"),
            ("en", "Who ? thu 9:00", "Who ?", "Thu 14 Jan 09:00 to 10:00"),
            ("en", "Holiday 14 jan", "Holiday", "2027-01-14 to 2027-01-15"),
            ("nl", "Lunch bij De Kas morgen 12:30", "Lunch", "Thu 14 Jan 12:30 to 13:30"),
            ("nl", "Overleg vrijdag 9:00 tot 10:30", "Overleg", "Fri 15 Jan 09:00 to 10:30"),
            // (A length that would be a time by itself, and a short day before
            // two hours.)
            ("nl", "Overleg vrijdag 9:00 gedurende 2 uur", "Overleg", "Fri 15 Jan 09:00 to 11:00"),
            ("nl", "Overleg do 14:00 2 uur lang", "Overleg", "Thu 14 Jan 14:00 to 16:00"),
            ("nl", "Overleg vr 10-12", "Overleg", "Fri 15 Jan 10:00 to 12:00"),
            ("de", "Besprechung Fr 10-12", "Besprechung", "Fri 15 Jan 10:00 to 12:00"),
            ("de", "Workshop Freitag 9 Uhr 2 Stunden lang", "Workshop", "Fri 15 Jan 09:00 to 11:00"),
            ("de", "Zahnarzt morgen um 9 Uhr", "Zahnarzt", "Thu 14 Jan 09:00 to 10:00"),
            ("es", "Dentista mañana a las 9", "Dentista", "Thu 14 Jan 09:00 to 10:00"),
        ] {
            let (t, when) = typed(line, lang);
            assert_eq!((&*t.title, &*when), (title, at), "{line}: {t:?}");
        }
    }

    /// The subject of a mail is a title, whatever it seems to say.
    #[test]
    fn a_title_from_elsewhere_stays() {
        let c = context("en");
        let (calendars, people) = some();
        let after = |title: &str, more: &str| read_after(&format!("{title}{more}"), title.len(), &c, &calendars, &people, &[]);
        for title in ["Room 12/3 is free every Monday", "Kick-off /family 2pm - part 2", "Lunch on Friday at 12:30?", "Away thu to fri, for 2 hours", "Dinner at De Kas alert 30 min", "Mail mona@harbour.example", "https://harbour.zoom.us/j/981", "Until 17:00"] {
            let t = after(title, "");
            assert_eq!(t, Typed { title: title.into(), ..Typed::default() });
            // And what is typed behind it is read.
            let t = after(title, " thu 15:00 at Kade 12 /rowing club");
            assert_eq!((&*t.title, t.at, &*t.place), (title, Some(At::Local("2027-01-14T15:00".parse().unwrap())), "Kade 12"), "{t:?}");
            assert_eq!(t.calendar.map(|c| c.id.to_string()), Some("club".into()));
        }
        assert_eq!(after("Lunch", "es fri").title, "Lunches");
        assert_eq!(after("Lunch", " fri?").title, "Lunch?");
        assert_eq!(after("Lunch with Mona on Friday", "").offer.map(|p| p.address), Some("mona@harbour.example".into()));
    }

    #[test]
    fn a_title_that_is_changed_is_still_one() {
        let title = "Fwd: Room 12/3 is free";
        let n = title.len();
        for (now, stays) in [
            ("Fwd: Room 12/3 is free", n),
            ("Fwd: Room 12/3 is free fri", n),
            ("Room 12/3 is free", n - 5),
            ("Fwd: Room 12/3 is free now", n),
            ("Fwd: Room é12/3 is free", n + 2),
            ("Fwd: Room 12/3", 14),
            ("", 0),
            ("Lunch fri", 0),
        ] {
            assert_eq!(still(title, now, n), stays, "{now}");
        }
        // Behind it there was something already.
        assert_eq!(still("Lunch 5/2 fri", "Lunch 5/2 sat", 9), 9);
        assert_eq!(still("Lunch 5/2 fri", "Lunch 5/2", 9), 9);
        assert_eq!(still("Lunch 5/2 fri", "Lunch", 9), 5);
        assert_eq!(still("Lunch 5/2 fri", "Tea", 9), 0);
    }

    #[test]
    fn a_line_after_a_time_that_was_given() {
        let c = context("en");
        let title = "Room 12/3";
        let time = |t: &str| t.parse::<DateTime>().unwrap();
        let at_two = (time("2027-01-18T14:00"), time("2027-01-18T15:00"), false);
        let all_day = (time("2027-01-18T00:00"), time("2027-01-19T00:00"), true);
        for (was, more, at) in [
            (at_two, "", "Mon 18 Jan 14:00 to 15:00"),
            (at_two, " 16:30", "Mon 18 Jan 16:30 to 17:30"),
            (at_two, " fri", "Fri 15 Jan 14:00 to 15:00"),
            (at_two, " for 2 hours", "Mon 18 Jan 14:00 to 16:00"),
            (at_two, " tomorrow 9-10:30", "Thu 14 Jan 09:00 to 10:30"),
            (at_two, " every week", "Mon 18 Jan 14:00 to 15:00"),
            (at_two, " every fri", "Fri 22 Jan 14:00 to 15:00"),
            (at_two, " at Kade 12", "Mon 18 Jan 14:00 to 15:00"),
            (all_day, "", "2027-01-18 to 2027-01-19"),
            (all_day, " 16:30", "Mon 18 Jan 16:30 to 17:30"),
            (all_day, " fri", "2027-01-15 to 2027-01-16"),
            (all_day, " every week", "2027-01-18 to 2027-01-19"),
            (all_day, " for 2 hours", "Mon 18 Jan 14:00 to 16:00"),
        ] {
            let line = format!("{title}{more}");
            let t = read_after(&line, title.len(), &c, &[], &[], &[]);
            let said = match given(&t, &line, was, 60, &c) {
                Some((When::Date(a), When::Date(b))) => format!("{a} to {b}"),
                Some((a, b)) => format!("{} to {}", a.local().strftime("%a %d %b %H:%M"), b.local().strftime("%H:%M")),
                None => "-".into(),
            };
            assert_eq!(said, at, "{more}: {t:?}");
        }
    }

    #[test]
    fn the_rest_of_a_line() {
        let (t, _) = typed("Dinner at De Kas with Eva fri 19:00 /rowing club alert 30 min mona@harbour.example", "en");
        assert_eq!((&*t.title, &*t.place), ("Dinner with Eva", "De Kas"));
        assert_eq!((t.calendar.as_ref().map(|c| &*c.id), &*t.reminders, &*t.guests), (Some("club"), &[30][..], &["mona@harbour.example".to_owned()][..]));
        assert_eq!(t.offer, None, "two people are called Eva");
        let (t, _) = typed("Lunch with Mona thu /priv", "en");
        assert_eq!((t.offer.map(|p| p.address), t.calendar.map(|c| c.id.to_string())), (Some("mona@harbour.example".into()), Some("sam".into())));
        // Small letters after "at", a slash that is no calendar's, and a
        // title that is nothing but a place stay as they are.
        for line in ["Look at photos", "Either/or /nothing", "At Home"] {
            assert_eq!(typed(line, "en").0.title, line);
        }
        let (t, _) = typed("Sync https://harbour.zoom.us/j/981 tomorrow", "en");
        assert_eq!((&*t.title, link(&t).0), ("Sync", "https://harbour.zoom.us/j/981".into()));
        // A word that the person wants as it is.
        let c = context("en");
        let t = read("Read Tomorrow never knows", &c, &[], &[], &["Tomorrow".into()]);
        assert_eq!((&*t.title, t.at), ("Read Tomorrow never knows", None));
    }

    #[test]
    fn repeats_as_google_keeps_them() {
        for (line, rrule, first) in [
            ("Rowing every monday 18:00", "FREQ=WEEKLY;BYDAY=MO", "Mon 18 Jan 18:00 to 19:00"),
            ("Bins every 2 weeks", "FREQ=WEEKLY;INTERVAL=2", "2027-01-13 to 2027-01-14"),
            ("Stand-up every weekday 9:30", "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", "Thu 14 Jan 09:30 to 10:30"),
            ("Report every last day", "FREQ=MONTHLY;BYMONTHDAY=-1", "2027-01-31 to 2027-02-01"),
            ("Course every tue 19:00 until 30 mar", "FREQ=WEEKLY;UNTIL=20270330T215959Z;BYDAY=TU", "Tue 19 Jan 19:00 to 20:00"),
        ] {
            let c = context("en");
            let (t, when) = typed(line, "en");
            let (start, _) = span(&t, &c, next_half(&c.now), 60).unwrap();
            assert_eq!((rule(t.repeat.as_ref().unwrap(), &start).as_deref(), &*when), (Some(rrule), first), "{line}: {t:?}");
        }
    }
}
