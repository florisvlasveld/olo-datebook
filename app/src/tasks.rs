//! Tickbox's tasks beside the events, when the person wants them there.
//! One with a time has its place in the hours, and the others of a day are
//! one line. They are changed in Tickbox.

use datebook_core::{
    model::{Kind, Rgb},
    tasks::{self, PLACE, Task},
};
use jiff::civil::Date;
use olo_kit::{Bounds, Cx, Menu, point, px};

use crate::{
    hub::hub,
    say,
    win::{Item, Main, colour_of},
    words::{self, count, plus, w},
};

pub const TICKBOX: &str = "io.github.florisvlasveld.Tickbox";
/// What several tasks of one day are called in a key.
const SEVERAL: &str = "several";
/// Todoist's four priorities, the most urgent last.
const COLOURS: [Rgb; 4] = [[0x7a, 0x80, 0x88], [0x24, 0x6f, 0xe0], [0xeb, 0x89, 0x09], [0xd1, 0x45, 0x3b]];

/// What there is of Tickbox on this computer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Beside {
    /// Someone is signed in there.
    pub here: bool,
    /// Its copy has a form this Datebook doesn't know.
    pub newer: bool,
    pub tasks: Vec<Task>,
}

pub fn is(i: &Item) -> bool {
    i.h.event.kind == Kind::Task
}

/// Whether they show.
pub fn on(v: &Main) -> bool {
    v.settings.tasks && v.tasks.here && v.plan.is_none()
}

fn colour(t: &Task) -> Rgb {
    COLOURS[usize::from(t.priority.clamp(1, 4)) - 1]
}

/// Those of a day that have no time.
fn of_day(v: &Main, day: Date) -> Vec<&Task> {
    let zone = v.now.time_zone();
    let mut all: Vec<&Task> = v.tasks.tasks.iter().filter(|t| matches!(t.at, tasks::At::Day(d) if d == day) && t.hours(zone).is_none()).collect();
    all.sort_by_key(|t| std::cmp::Reverse(t.priority));
    all
}

fn timed(v: &Main, t: &Task) -> Option<Item> {
    let (start, end) = t.hours(v.now.time_zone())?;
    tasks::shown(&t.id, &t.title, &t.project, &start, &end, false, colour(t)).map(|h| Item { key: h.key(), h })
}

fn whole(v: &Main, day: Date) -> Option<Item> {
    let all = of_day(v, day);
    let (start, end) = v.whole_days(day, day);
    let h = match all[..] {
        [] => return None,
        [t] => tasks::shown(&t.id, &t.title, &t.project, &start, &end, true, colour(t)),
        _ => tasks::shown(SEVERAL, &count(all.len(), "1 task", "{n} tasks"), "", &start, &end, true, COLOURS[0]),
    };
    h.map(|h| Item { key: h.key(), h })
}

/// Those of these days, the first and all before the last.
pub fn between(v: &Main, from: Date, to: Date) -> Vec<Item> {
    if !on(v) {
        return Vec::new();
    }
    let zone = v.now.time_zone();
    let days = 0..i64::from(words::away(to, from));
    let near = |t: &&Task| (plus(from, -1)..to).contains(&t.day(zone));
    let mut all: Vec<Item> = v.tasks.tasks.iter().filter(near).filter_map(|t| timed(v, t)).filter(|i| i.h.last_day() >= from).collect();
    all.extend(days.filter_map(|n| whole(v, plus(from, n))));
    all
}

pub fn find(v: &Main, key: &str) -> Option<Item> {
    let mut parts = key.strip_prefix(PLACE)?.strip_prefix('/')?.strip_prefix(PLACE)?.strip_prefix('/')?.split('/');
    let (id, start) = (parts.next()?, parts.next()?.parse::<i64>().ok()?);
    let day = jiff::Timestamp::from_second(start).ok()?.to_zoned(v.now.time_zone().clone()).date();
    if !on(v) {
        return None;
    }
    let found = if id == SEVERAL { None } else { v.tasks.tasks.iter().find(|t| t.id == id).and_then(|t| timed(v, t)) };
    found.or_else(|| whole(v, day)).filter(|i| i.key == key)
}

/// What a click on one opens: what it is, and the way to Tickbox.
pub fn open(v: &mut Main, i: &Item, cx: &mut Cx<Main>) {
    v.on = Some(i.key.clone());
    let day = i.h.first_day();
    let menu = if *i.h.event.id == *SEVERAL {
        let named = Menu::new(words::day_heading(day, v.today()));
        of_day(v, day).into_iter().fold(named, |m, t| m.item(t.title.clone(), format!("task:{}", t.id)).swatch(colour_of(colour(t))).detail(t.project.clone()))
    } else {
        let when = if i.h.all_day { words::day_heading(day, v.today()).to_string() } else { words::times(&i.h) };
        let said = if i.h.event.place.is_empty() { when } else { format!("{when}, {}", i.h.event.place) };
        Menu::new(words::title(&i.h.event)).note(said).separator().item(w("Open in Tickbox"), format!("task:{}", i.h.event.id)).english("Open in Tickbox")
    };
    let at: Bounds<_> = v.place_of(&i.key).unwrap_or_else(|| Bounds { origin: v.origin() + point(px(20.0), px(20.0)), size: Default::default() });
    v.menu_at(menu, point(at.left() + px(4.0), at.bottom() + px(2.0)), cx);
    cx.invalidate();
}

/// Opens Tickbox at a task.
pub fn show(v: &mut Main, id: &str, cx: &mut Cx<Main>) -> bool {
    // (Todoist's IDs are letters and digits. Nothing else goes into a
    // command line.)
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return false;
    }
    let (id, key) = (id.to_owned(), v.on.clone().unwrap_or_default());
    cx.work(
        move || {
            let app = olo_xdg::desktop_entry::find(TICKBOX)?;
            olo_xdg::spawn_detached_app(&format!("{} --show {id}", app.command()?), &app.id).ok()
        },
        move |done| crate::win::Msg::Opened(done.is_some(), key),
    );
    true
}

pub fn opened(v: &mut Main, did: bool, key: &str, cx: &mut Cx<Main>) {
    if !did {
        v.say_why(&say!("{} couldn’t be opened.", "Tickbox"), key, cx);
    }
}

/// Shows them or not, from now on.
pub fn turn(v: &mut Main, cx: &mut Cx<Main>) {
    v.settings.tasks = !v.settings.tasks;
    v.save();
    hub().tasks(v.settings.tasks);
    v.week.placed = false;
    v.rework(cx);
}
