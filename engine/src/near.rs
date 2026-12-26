//! What a window reads first. An account can have a hundred thousand
//! events, of which it shows a few hundred, and those lie far apart in the
//! copy: from a disk, finding each is as slow as reading all of them. So
//! whoever has read everything puts what matters from some weeks ago on
//! together, in one piece in the same file. The next program reads that,
//! and then only what changed since.

use jiff::{ToSpan as _, civil::Date};
use rusqlite::{OptionalExtension as _, Transaction, params};

use crate::{
    Book,
    model::CalId,
    store::{EventRow, Standing, Trouble, Words},
};

/// It is put together again after this many days, or it would grow.
const DAYS: i32 = 30;
/// And once this many events changed: each of those is looked for by
/// itself.
const CHANGES: i64 = 500;
/// With more than this, reading everything is as quick. (After the first
/// start, what was kept is of before the first round.)
const FAR: i64 = 2000;

pub(crate) struct Kept {
    pub since: Date,
    /// The change of the copy up to which this is right.
    pub change: i64,
    pub events: Vec<EventRow>,
}

fn there(t: &Transaction) -> rusqlite::Result<bool> {
    t.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='near'", [], |r| r.get::<_, i64>(0)).map(|n| n > 0)
}

/// Since when, and up to which change.
fn of(t: &Transaction) -> Result<Option<(Date, i64)>, Trouble> {
    // (A copy that an older version made has no such table before
    // something is kept.)
    if !there(t)? {
        return Ok(None);
    }
    let row = t.query_row("SELECT since, change FROM near", [], |r| Ok((r.get::<_, String>(0)?, r.get(1)?))).optional()?;
    Ok(row.and_then(|(d, n)| Some((d.parse().ok()?, n))))
}

/// Whether no more than so many events changed since.
fn few(t: &Transaction, change: i64, most: i64) -> rusqlite::Result<bool> {
    let newer: i64 = t.query_row("SELECT count(*) FROM (SELECT 1 FROM events INDEXED BY events_change WHERE change > ?1 LIMIT ?2)", [change, most + 1], |r| r.get(0))?;
    Ok(newer <= most)
}

/// Whether what is kept still does for who begins at this day.
pub(crate) fn serves(t: &Transaction, from: Date) -> Result<bool, Trouble> {
    let Some((since, change)) = of(t)? else { return Ok(false) };
    Ok(since <= from && since.saturating_add(DAYS.days()) >= from && few(t, change, CHANGES)?)
}

/// The events that matter from this day on, in Google's own words.
pub(crate) fn pack(t: &Transaction, book: &Book, from: Date) -> Result<Vec<u8>, Trouble> {
    let mut out = Vec::new();
    let mut put = |s: &str| {
        out.extend((s.len() as u32).to_le_bytes());
        out.extend(s.as_bytes());
    };
    let mut row = t.prepare_cached("SELECT json, standing FROM events WHERE account=?1 AND calendar=?2 AND id=?3")?;
    for (calendar, ids) in book.matters(from) {
        for id in ids {
            // (One that was made here and hasn't gone to Google has none.)
            let found: Option<(String, i64)> = row.query_row(params![&*calendar.account, &*calendar.id, &*id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            if let Some((json, standing)) = found {
                for s in [&calendar.account, &calendar.id, &id] {
                    put(s);
                }
                put(&standing.to_string());
                put(&json);
            }
        }
    }
    Ok(zstd::bulk::compress(&out, 3)?)
}

pub(crate) fn write(t: &Transaction, since: Date, change: i64, events: &[u8]) -> Result<(), Trouble> {
    t.execute_batch("CREATE TABLE IF NOT EXISTS near(n INTEGER PRIMARY KEY, since TEXT NOT NULL, change INTEGER NOT NULL, events BLOB NOT NULL)")?;
    t.execute("INSERT OR REPLACE INTO near(n, since, change, events) VALUES(1, ?1, ?2, ?3)", params![since.to_string(), change, events])?;
    Ok(())
}

pub(crate) fn read(t: &Transaction) -> Result<Option<Kept>, Trouble> {
    let Some((since, change)) = of(t)? else { return Ok(None) };
    if !few(t, change, FAR)? {
        return Ok(None);
    }
    let packed: Vec<u8> = t.query_row("SELECT events FROM near", [], |r| r.get(0))?;
    let events = zstd::decode_all(&*packed).ok().and_then(|all| unpack(&all));
    if events.is_none() {
        // (Everything is read then, as without it.)
        tracing::warn!("what was kept together of the copy can't be read");
    }
    Ok(events.map(|events| Kept { since, change, events }))
}

fn unpack(mut all: &[u8]) -> Option<Vec<EventRow>> {
    fn take<'a>(all: &mut &'a [u8]) -> Option<&'a str> {
        let (n, rest) = all.split_first_chunk::<4>()?;
        let (s, rest) = rest.split_at_checked(u32::from_le_bytes(*n) as usize)?;
        *all = rest;
        std::str::from_utf8(s).ok()
    }
    let mut out: Vec<EventRow> = Vec::new();
    while !all.is_empty() {
        let (account, id) = (take(&mut all)?, take(&mut all)?);
        // (One ID for a calendar's thousands of events.)
        let calendar = match out.last() {
            Some(e) if &*e.calendar.account == account && &*e.calendar.id == id => e.calendar.clone(),
            _ => CalId::new(account, id),
        };
        let id = take(&mut all)?.to_owned();
        let standing = Standing::from_code(take(&mut all)?.parse().ok()?);
        out.push(EventRow { calendar, id, json: Words::Raw(take(&mut all)?.into()), standing });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_it_is_nothing() {
        let mut all = Vec::new();
        for s in ["sam@example.com", "team", "a1", "0", "{\"summary\":\"Kaffee – später\"}"] {
            all.extend((s.len() as u32).to_le_bytes());
            all.extend(s.as_bytes());
        }
        let one = unpack(&all).unwrap();
        assert_eq!((one.len(), &*one[0].id, one[0].standing), (1, "a1", Standing::Known));
        assert_eq!(one[0].json.read()["summary"], "Kaffee – später");
        assert!((1..all.len()).all(|n| unpack(&all[..n]).is_none()));
        assert_eq!(unpack(&[]).unwrap().len(), 0);
    }
}
