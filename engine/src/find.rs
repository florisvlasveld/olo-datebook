//! Search: every calendar, every year, without the network. Each event
//! once, at its next time or else at its last.

use std::{collections::HashSet, sync::Arc};

use jiff::{Timestamp, ToSpan as _, Zoned};

use crate::{
    book::{Book, Events},
    days::{Happening, of_calendar},
    many,
    model::{Calendar, Event, Id, Status},
    notes,
};

/// Small letters without accents, so that "cafe" finds "Café".
pub fn fold(s: &str) -> String {
    letters(s, false)
}

/// The same for a search, where a hyphen or a dash is a space, whichever of
/// them it is: "kick-off" finds "Kick off", and the other way round.
fn loose(s: &str) -> String {
    letters(s, true)
}

fn letters(s: &str, loose: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' | 'ð' => 'd',
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ğ' => 'g',
            'ì'..='ï' | 'ī' | 'ı' | 'į' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ť' | 'ţ' | 'ț' => 't',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ž' | 'ż' => 'z',
            '\u{300}'..='\u{36f}' => continue,
            'ß' => {
                out.push('s');
                's'
            }
            'æ' => {
                out.push('a');
                'e'
            }
            '’' | '‘' => '\'',
            // (One that says where a word may break is no part of it.)
            '\u{ad}' if loose => continue,
            '“' | '”' | '„' if loose => '"',
            '-' | '\u{2010}'..='\u{2015}' | '\u{2212}' if loose => ' ',
            c if loose && c.is_whitespace() => ' ',
            c => c,
        };
        if loose && plain == ' ' && out.ends_with(' ') {
            continue;
        }
        out.push(plain);
    }
    out
}

/// How well an event has these words: less is better. None: one of them
/// isn't in it.
fn score(e: &Event, words: &[String]) -> Option<u32> {
    let title = loose(&e.title);
    let mut rest = String::new();
    for s in std::iter::once(&e.place).chain(e.guests.iter().filter(|g| !g.me).flat_map(|g| [&g.name, &g.address])) {
        rest.push('\n');
        rest.push_str(&loose(s));
    }
    let mut notes = None::<String>;
    let mut raw = None::<String>;
    let mut total = 0;
    for w in words {
        total += match title.find(w.as_str()) {
            Some(0) => 0,
            Some(at) if !title[..at].ends_with(char::is_alphanumeric) => 1,
            Some(_) => 3,
            None if rest.contains(w.as_str()) => 4,
            // (The notes are taken apart only when the word is somewhere
            // in them, tags and all. A tag can stand between two parts of
            // one.)
            None if !e.notes.is_empty() && (raw.get_or_insert_with(|| loose(&e.notes)).contains(w.as_str()) || e.notes.contains('&') || w.contains(' ')) => {
                notes.get_or_insert_with(|| loose(&notes::plain(&e.notes))).contains(w.as_str()).then_some(8)?
            }
            None => return None,
        };
    }
    Some(total)
}

/// What a search found.
#[derive(Default)]
pub struct Hits {
    /// The nearest on top.
    pub to_come: Vec<Happening>,
    /// The latest on top.
    pub were: Vec<Happening>,
    /// Every event and series that has the words, however many there are.
    pub ids: HashSet<Id>,
}

/// Events with all these words, `most` of what is to come and of what was.
pub fn find(book: &Book, words: &str, now: &Zoned, most: usize) -> Hits {
    let words: Vec<String> = words.split_whitespace().map(|w| loose(w).trim().to_owned()).filter(|w| !w.is_empty()).collect();
    let (mut to_come, mut were) = (Vec::<(u32, Happening)>::new(), Vec::<(u32, Happening)>::new());
    if words.is_empty() {
        return Hits::default();
    }
    let all: Vec<_> = book.calendars().filter_map(|c| Some((c, book.events(&c.id)?))).flat_map(|(c, events)| events.all.values().map(move |e| (c, events, e))).collect();
    let look_at = |c: &Calendar, events: &Events, e: &Arc<Event>, points: u32| {
        if e.status == Status::Cancelled {
            return None;
        }
        if e.repeat.is_empty() {
            // A series is found by its own words. A changed day only when
            // the series doesn't have them, and is still there.
            let series = e.series.as_ref().and_then(|s| events.series.get(s));
            if series.map_or_else(|| !events.alone(e), |s| !s.days.iter().any(|d| d.id == e.id) || score(&s.of, &words).is_some()) {
                return None;
            }
            let h = Happening::of(Event::clone(e), c.colour, now.time_zone());
            return Some((h.end > *now || h.start >= *now, points, h));
        }
        let series = events.series.get(&e.id)?;
        let one = events.only(e);
        let look = |from: &Zoned, to: &Zoned| -> Vec<Happening> {
            let mut found = Vec::new();
            of_calendar(&one, c.colour, from, to, &|x| x.id == e.id, &mut found);
            found.sort_by_key(|h| h.start.timestamp());
            found
        };
        // (From when it begins, or back from when it ended.)
        let near = |t: i64, by: i64| Timestamp::from_second(t).and_then(|t| t.to_zoned(now.time_zone().clone()).checked_add(by.days())).unwrap_or_else(|_| now.clone());
        let (first, last) = (near(series.span.0, -1), series.span.1.map(|t| near(t, 1)));
        let (first, last) = (if first > *now { first } else { now.clone() }, last.filter(|l| l < now).unwrap_or_else(|| now.clone()));
        let far = |from: &Zoned, days: i64| from.checked_add(days.days()).unwrap_or_else(|_| from.clone());
        if series.span.1.is_none_or(|_| last == *now)
            && let Some(h) = [31, 400, 3660].iter().find_map(|d| look(&first, &far(&first, *d)).into_iter().next())
        {
            return Some((true, points, h));
        }
        [31_i64, 400, 3660, 14650].iter().find_map(|d| look(&far(&last, -d), &last).into_iter().next_back()).map(|h| (false, points, h))
    };
    let found = many::each(all, |(c, events, e)| score(e, &words).map(|points| (e.id.clone(), look_at(c, events, e, points))));
    let mut ids = HashSet::new();
    for (id, hit) in found.into_iter().flatten() {
        ids.insert(id);
        match hit {
            Some((true, points, h)) => to_come.push((points, h)),
            Some((false, points, h)) => were.push((points, h)),
            None => {}
        }
    }
    let good = |points: u32| points > 3 * words.len() as u32;
    let done = |mut v: Vec<(u32, Happening)>, back: i64| {
        v.sort_by_key(|(p, h)| (good(*p), back * h.start.timestamp().as_second()));
        let mut seen = HashSet::new();
        // (In two calendars it is found once.)
        v.retain(|(_, h)| seen.insert((h.event.uid.clone(), h.start.timestamp())));
        v.into_iter().map(|(_, h)| h).take(most).collect()
    };
    Hits { to_come: done(to_come, 1), were: done(were, -1), ids }
}
