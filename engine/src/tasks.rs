//! Tasks beside the events, from Tickbox's copy of Todoist on this
//! computer. Datebook only reads that copy. It knows the file as Tickbox's
//! first format has it, and reads nothing from a newer one.
//!
//! What still has to go to Todoist lies in a queue in the same file, and
//! is laid over what Todoist said here too, as far as it changes when a
//! task is or what it is called.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::Duration,
};

use jiff::{Timestamp, Zoned, civil::Date, civil::DateTime, tz::TimeZone};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use crate::{
    days::Happening,
    model::{CalId, Event, Id, Kind, Rgb},
};

/// The account and the calendar that a task's key begins with.
pub const PLACE: &str = "tickbox";
/// A task with a time and no length is drawn as long as this.
pub const USUAL: i64 = 30;
const FORMAT: i64 = 1;
/// Tickbox's states of a change: Todoist refused it, so it doesn't count.
const REFUSED: i64 = 3;

/// When a task is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    Day(Date),
    /// The same time on every clock.
    Local(DateTime),
    Fixed(Timestamp),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub at: At,
    pub minutes: Option<i64>,
    /// As Todoist counts: 4 is the most urgent.
    pub priority: u8,
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// A newer Tickbox made the copy.
    Newer,
    Other(String),
}

impl From<rusqlite::Error> for Trouble {
    fn from(e: rusqlite::Error) -> Trouble {
        Trouble::Other(e.to_string())
    }
}

/// Where Tickbox keeps what it knows.
pub fn data() -> PathBuf {
    olo_xdg::user_data_home().unwrap_or_else(|| PathBuf::from("/nonexistent")).join("tickbox")
}

/// The file that says who is signed in there.
pub fn listed(data: &Path) -> PathBuf {
    data.join("account.json")
}

/// The folder of who is signed in, and who that is.
pub fn folder(data: &Path) -> Option<(PathBuf, String)> {
    let v: Value = serde_json::from_slice(&std::fs::read(listed(data)).ok()?).ok()?;
    let me = v.get("id")?.as_str()?.to_owned();
    let name: String = me.chars().filter(char::is_ascii_alphanumeric).collect();
    let folder = data.join(&name);
    (!name.is_empty() && folder.join("copy.db").is_file()).then_some((folder, me))
}

/// Tickbox writes this file after each change.
pub fn marker(folder: &Path) -> PathBuf {
    folder.join("changed")
}

/// The open tasks with a date that are the person's own.
pub fn read(folder: &Path, me: &str) -> Result<Vec<Task>, Trouble> {
    let db = Connection::open_with_flags(folder.join("copy.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(5))?;
    // (One moment of the file, for both tables.)
    db.execute_batch("BEGIN")?;
    let format: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if format != FORMAT {
        return Err(Trouble::Newer);
    }
    let mut items: BTreeMap<String, Value> = BTreeMap::new();
    let mut projects: HashMap<String, String> = HashMap::new();
    let mut of = db.prepare("SELECT kind, id, json FROM object WHERE kind IN ('items', 'projects') AND standing IN (0, 1)")?;
    let mut rows = of.query([])?;
    while let Some(r) = rows.next()? {
        let (kind, id, text): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        if kind == "items" {
            items.insert(id, v);
        } else {
            projects.insert(id, v["name"].as_str().unwrap_or_default().to_owned());
        }
    }
    let known: HashMap<String, String> = db.prepare("SELECT temp, id FROM temp_id")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut of = db.prepare("SELECT kind, args, temp_id FROM command WHERE state <> ? ORDER BY seq")?;
    let mut rows = of.query([REFUSED])?;
    while let Some(r) = rows.next()? {
        let (kind, args, temp): (String, String, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let Ok(args) = serde_json::from_str::<Value>(&args) else { continue };
        lay(&mut items, &known, &kind, &args, temp);
    }
    Ok(items.iter().filter_map(|(id, v)| task(id, v, me, &projects)).collect())
}

/// One change that hasn't come back from Todoist yet.
fn lay(items: &mut BTreeMap<String, Value>, known: &HashMap<String, String>, kind: &str, args: &Value, temp: Option<String>) {
    let id = args["id"].as_str().map(|id| known.get(id).map_or(id, String::as_str).to_owned());
    match (kind, id) {
        ("item_add", _) => {
            // (An answer that brought the task and not yet the end of its
            // command: it is there once.)
            if let Some(temp) = temp.filter(|t| !known.get(t).is_some_and(|id| items.contains_key(id))) {
                items.insert(temp, args.clone());
            }
        }
        ("item_update" | "item_move" | "item_update_date_complete", Some(id)) => {
            let Some(Value::Object(item)) = items.get_mut(&id) else { return };
            for (name, to) in args.as_object().into_iter().flatten().filter(|(name, _)| *name != "id") {
                item.insert(name.clone(), to.clone());
            }
        }
        // (A repeat that was done has its next day from Todoist, so until
        // then it is nowhere.)
        ("item_delete" | "item_complete" | "item_close", Some(id)) => _ = items.remove(&id),
        _ => {}
    }
}

fn task(id: &str, v: &Value, me: &str, projects: &HashMap<String, String>) -> Option<Task> {
    let yes = |name: &str| v[name].as_bool() == Some(true) || v[name].as_i64() == Some(1);
    if yes("checked") || yes("is_deleted") || v["responsible_uid"].as_str().is_some_and(|r| r != me) {
        return None;
    }
    let date = v["due"]["date"].as_str()?;
    let at = match date {
        d if d.len() == 10 => At::Day(d.parse().ok()?),
        d if d.ends_with('Z') => At::Fixed(d.parse().ok()?),
        d => At::Local(d.parse().ok()?),
    };
    let length = &v["duration"];
    Some(Task {
        id: id.to_owned(),
        title: plain(v["content"].as_str().unwrap_or_default()),
        at,
        minutes: length["amount"].as_i64().filter(|n| *n > 0 && length["unit"].as_str() != Some("day")),
        priority: v["priority"].as_u64().unwrap_or(1).clamp(1, 4) as u8,
        project: v["project_id"].as_str().and_then(|p| projects.get(p)).cloned().unwrap_or_default(),
    })
}

/// A task's name without the marks Todoist reads as bold, code or a link.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '['
            && let Some((said, after)) = rest[1..].split_once("](")
            && let Some((_, after)) = after.split_once(')')
            && !said.contains(['[', '\n'])
        {
            out.push_str(said);
            rest = after;
            continue;
        }
        if let Some(mark) = ["**", "__", "`"].into_iter().find(|m| rest.starts_with(m))
            && let Some((said, after)) = rest[mark.len()..].split_once(mark)
            && !said.is_empty()
        {
            out.push_str(said);
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out.trim().to_owned()
}

impl Task {
    /// Its place in the hours. None: it is of a whole day.
    pub fn hours(&self, zone: &TimeZone) -> Option<(Zoned, Zoned)> {
        let start = match self.at {
            At::Day(_) => return None,
            At::Local(t) => t.to_zoned(zone.clone()).ok()?,
            At::Fixed(t) => t.to_zoned(zone.clone()),
        };
        let end = start.saturating_add(jiff::SignedDuration::from_mins(self.minutes.unwrap_or(USUAL)));
        Some((start, end))
    }

    pub fn day(&self, zone: &TimeZone) -> Date {
        match self.at {
            At::Day(d) => d,
            At::Local(t) => t.date(),
            At::Fixed(t) => t.to_zoned(zone.clone()).date(),
        }
    }
}

/// Something of Tickbox's as the views draw it: like an event that takes
/// no time and is in no calendar of Google's. Its project stands where an
/// event has its place.
pub fn shown(id: &str, title: &str, project: &str, start: &Zoned, end: &Zoned, whole: bool, colour: Rgb) -> Option<Happening> {
    let of = |z: &Zoned| if whole { json!({ "date": z.date().to_string() }) } else { json!({ "dateTime": z.timestamp().to_string() }) };
    let place = CalId { account: Id::from(PLACE), id: Id::from(PLACE) };
    let mut e = Event::read(&place, &json!({ "id": id, "summary": title, "location": project, "start": of(start), "end": of(end), "transparency": "transparent" }), Some(start.time_zone()))?;
    e.kind = Kind::Task;
    Some(Happening::of(e, colour, start.time_zone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "77";

    /// A copy as Tickbox makes it, with made-up tasks.
    fn copy(objects: &[(&str, Value)], queue: &[(&str, Value, Option<&str>, i64)]) -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(listed(data.path()), json!({ "id": ME, "name": "Sam", "email": "sam@example.com" }).to_string()).unwrap();
        let folder = data.path().join(ME);
        std::fs::create_dir(&folder).unwrap();
        let db = Connection::open(folder.join("copy.db")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE object(kind TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, standing INTEGER NOT NULL, change INTEGER NOT NULL, PRIMARY KEY(kind, id)) WITHOUT ROWID;
             CREATE TABLE command(seq INTEGER PRIMARY KEY AUTOINCREMENT, uuid TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, args TEXT NOT NULL, temp_id TEXT, state INTEGER NOT NULL, refusal TEXT, made INTEGER NOT NULL, sent INTEGER);
             CREATE TABLE temp_id(temp TEXT PRIMARY KEY, id TEXT NOT NULL) WITHOUT ROWID;
             PRAGMA user_version=1;",
        )
        .unwrap();
        for (kind, v) in objects {
            db.execute("INSERT INTO object VALUES(?, ?, ?, 0, 1)", (kind, v["id"].as_str().unwrap(), v.to_string())).unwrap();
        }
        for (n, (kind, args, temp, state)) in queue.iter().enumerate() {
            db.execute("INSERT INTO command(uuid, kind, args, temp_id, state, made) VALUES(?, ?, ?, ?, ?, 0)", (n.to_string(), kind, args.to_string(), temp, state)).unwrap();
        }
        data
    }

    fn item(id: &str, title: &str, date: &str) -> (&'static str, Value) {
        ("items", json!({ "id": id, "content": title, "due": { "date": date }, "priority": 1, "project_id": "p" }))
    }

    fn all(data: &tempfile::TempDir) -> Vec<Task> {
        let (folder, me) = folder(data.path()).unwrap();
        read(&folder, &me).unwrap()
    }

    #[test]
    fn a_task_has_the_day_the_time_and_the_length_it_has_in_tickbox() {
        let mut long = item("b", "Write the *story* of **the ferry**", "2027-01-14T14:00:00");
        long.1["duration"] = json!({ "amount": 90, "unit": "minute" });
        long.1["priority"] = json!(4);
        let data = copy(&[("projects", json!({ "id": "p", "name": "Studio" })), item("a", "Order [paper](https://example.com/a)", "2027-01-14"), long, item("c", "Call Oslo", "2027-01-14T13:00:00Z")], &[]);
        let all = all(&data);
        assert_eq!(all.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Order paper", "Write the *story* of the ferry", "Call Oslo"]);
        assert_eq!((all[1].minutes, all[1].priority, all[1].project.as_str()), (Some(90), 4, "Studio"));
        let zone = TimeZone::get("Europe/Amsterdam").unwrap();
        assert_eq!(all[0].hours(&zone), None);
        let (start, end) = all[1].hours(&zone).unwrap();
        assert_eq!((start.hour(), end.hour(), end.minute()), (14, 15, 30));
        assert_eq!(all[2].hours(&zone).unwrap().0.hour(), 14);
        // Where the person is now, a time without a zone stays as it is.
        let zone = TimeZone::get("America/New_York").unwrap();
        assert_eq!((all[1].hours(&zone).unwrap().0.hour(), all[2].hours(&zone).unwrap().0.hour()), (14, 8));
    }

    #[test]
    fn what_is_done_or_someone_elses_or_without_a_date_stays_out() {
        let (mut done, mut others, mut none, mut mine) = (item("a", "Done", "2027-01-14"), item("b", "Eva’s", "2027-01-14"), item("c", "Someday", "2027-01-14"), item("d", "Mine", "2027-01-14"));
        done.1["checked"] = json!(true);
        others.1["responsible_uid"] = json!("88");
        none.1["due"] = Value::Null;
        mine.1["responsible_uid"] = json!(ME);
        assert_eq!(all(&copy(&[done, others, none, mine], &[])).iter().map(|t| t.title.clone()).collect::<Vec<_>>(), ["Mine"]);
    }

    #[test]
    fn what_todoist_has_not_heard_yet_counts() {
        let data = copy(
            &[item("a", "Order paper", "2027-01-14"), item("b", "Water the plants", "2027-01-14"), item("c", "Call Oslo", "2027-01-14"), item("d", "Bins", "2027-01-14")],
            &[
                ("item_update", json!({ "id": "a", "due": { "date": "2027-01-15" }, "content": "Order more paper" }), None, 0),
                ("item_close", json!({ "id": "b" }), None, 1),
                ("item_add", json!({ "content": "New one", "due": { "date": "2027-01-16" } }), Some("t-1"), 0),
                ("item_update", json!({ "id": "t-1", "content": "New one, named" }), None, 0),
                // (Todoist refused this one.)
                ("item_delete", json!({ "id": "c" }), None, REFUSED),
            ],
        );
        let said: Vec<(String, At)> = all(&data).into_iter().map(|t| (t.title, t.at)).collect();
        let on = |d: i8| At::Day(jiff::civil::date(2027, 1, d));
        assert_eq!(said, [("Order more paper".into(), on(15)), ("Call Oslo".into(), on(14)), ("Bins".into(), on(14)), ("New one, named".into(), on(16))]);
    }

    #[test]
    fn nothing_is_read_from_a_newer_copy_and_nothing_is_written() {
        let data = copy(&[item("a", "Order paper", "2027-01-14")], &[]);
        let (folder, me) = folder(data.path()).unwrap();
        let was = std::fs::read(folder.join("copy.db")).unwrap();
        read(&folder, &me).unwrap();
        assert_eq!(std::fs::read(folder.join("copy.db")).unwrap(), was);
        Connection::open(folder.join("copy.db")).unwrap().execute_batch("PRAGMA user_version=2").unwrap();
        assert_eq!(read(&folder, &me), Err(Trouble::Newer));
        assert_eq!(super::folder(&data.path().join("nowhere")), None);
    }
}
