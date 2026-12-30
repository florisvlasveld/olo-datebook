//! Finding a time with others: a column for each person beside the list of
//! times that suit everyone. It stands in the place of the sidebar and the
//! days while the event is planned, and works on the open card: what is
//! chosen here is in the card afterwards.

use datebook_core::{
    Book,
    account::keeper_name,
    change::Parts,
    days::{Happening, Pick, between, midnight},
    model::{Calendar, Kind, Reply},
    net::Fault,
    people::{self, Busy, Hours, Own, Person, Sees, Slot, Span},
    rooms as places, status,
};
use jiff::{ToSpan as _, Zoned, civil::Date};
use olo_kit::{
    ClickEvent, Cx, Element, InteractiveElement as _, IntoElement as _, Menu, MouseButton, MouseDownEvent, ParentElement as _, ScrollHandle, SharedString, Styled as _, agent, canvas, div,
    metrics as m, person, point, px, style, theme,
    widgets::{Button, ScrollView, StringView, button_width, control, sidebar},
};
use olo_theme::Hue;

use crate::{
    acts::{Touch, one, when_part},
    card::{self, Fresh, What},
    draw, fields, filled,
    marks::{self, Mark},
    motion::Here,
    others::{self, Who, at, seconds},
    rooms, say,
    sizes::sized,
    view::{HEADER, does, does_that, tool},
    week::Col,
    win::{Item, Main, Msg, week_of},
    words::{self, away, count, plus, w},
};

/// Google is asked for this many days at once.
pub const DAYS: i64 = 14;
/// Next Free Time looks this many times as far.
const FAR: usize = 6;
/// So many times of each kind show at first.
const SOME: (usize, usize) = (5, 3);
const LEFT: f32 = 16.0;
/// The hours have at least this beside the panel.
const REST: f32 = 260.0;
/// The card's event as it was: Cancel brings it back.
#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(default)]
pub struct Was {
    fresh: Option<Fresh>,
    parts: Parts,
    /// The days that showed.
    day: Option<String>,
    run: Option<(String, usize)>,
}

impl Was {
    fn of(v: &Main, c: &card::Card) -> Was {
        Was { fresh: c.fresh.clone(), parts: c.parts.clone(), day: v.day.map(|d| d.to_string()), run: v.run.map(|(d, n)| (d.to_string(), n)) }
    }

    fn days(&self, v: &mut Main) {
        v.day = self.day.as_ref().and_then(|d| d.parse().ok());
        v.run = self.run.as_ref().and_then(|(d, n)| Some((d.parse().ok()?, *n)));
    }
}

pub struct Plan {
    pub was: Was,
    /// The first of the days Google is asked about.
    from: Date,
    /// Numbers the questions: an old answer is known for old.
    run: u64,
    /// Whom Google is asked about now.
    asking: Vec<String>,
    trouble: Option<(String, Fault)>,
    /// Whose server is asked now.
    of: String,
    /// What Google said of the days from `from` on.
    people: Vec<Person>,
    /// The person first, then the guests.
    pub who: Vec<Who>,
    /// The person's own events in those days.
    mine: Vec<Happening>,
    pub all: Vec<Slot>,
    pub most: Vec<Slot>,
    /// All of a list shows, not only the first ones.
    more: (bool, bool),
    /// The first free time after this moment is wanted, and how often it
    /// was looked for.
    next: Option<(i64, usize)>,
    /// What looking further came to.
    said: Option<SharedString>,
    scroll: ScrollHandle,
}

/// The panel's width in a window this wide. All of it: there is no room
/// for the hours.
pub fn wide(wide: f32) -> f32 {
    let own = sized().wide(248.0);
    if wide - own < REST { wide } else { own }
}

/// Why no time can be found for an event. None: it can.
fn why_not(v: &Main, h: &Happening) -> Option<String> {
    if h.all_day {
        return Some(w("This event takes whole days.").into());
    }
    if status::is(h.event.kind) {
        return Some(w("This is yours alone, without guests.").into());
    }
    v.copy_for(h, Touch::Time).err()
}

/// Whether there is an event to find a time for.
pub fn may(v: &Main, h: &Happening) -> bool {
    why_not(v, h).is_none()
}

pub fn open(v: &mut Main, was: Option<Was>, cx: &mut Cx<Main>) -> bool {
    if v.plan.is_some() {
        return true;
    }
    if v.card.is_none() {
        let Some(key) = v.on.clone() else { return false };
        if !v.open(&key, cx) {
            return false;
        }
    }
    card::commit(v, cx);
    let Some(c) = &v.card else { return false };
    if c.fresh.as_ref().is_some_and(|f| f.sent) {
        return false;
    }
    let (key, h) = (c.key().to_owned(), c.happening().clone());
    if let Some(why) = why_not(v, &h) {
        v.say_why(&why, &key, cx);
        return false;
    }
    let was = was.unwrap_or_else(|| Was::of(v, c));
    let day = h.first_day().max(v.today());
    v.plan = Some(Plan {
        was,
        from: first_day(v, day),
        run: 0,
        asking: Vec::new(),
        of: String::new(),
        trouble: None,
        people: Vec::new(),
        who: Vec::new(),
        mine: Vec::new(),
        all: Vec::new(),
        most: Vec::new(),
        more: (false, false),
        next: None,
        said: None,
        scroll: ScrollHandle::new(),
    });
    v.let_go(cx);
    v.over = false;
    v.on = Some(key);
    show(v, day);
    v.week.placed = false;
    v.refresh_width();
    v.rework(cx);
    true
}

/// A week is asked for from its first day on, or from today.
fn first_day(v: &Main, day: Date) -> Date {
    week_of(day, v.book.week_start()).max(v.today())
}

fn show(v: &mut Main, day: Date) {
    v.day = Some(day).filter(|d| *d != v.today());
    v.run = None;
}

/// Back to the days, with what was chosen in the card. False: nothing was
/// being planned.
pub fn done(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    fields::cancel(v, cx);
    if v.plan.take().is_none() {
        return false;
    }
    if let Some(day) = v.about().map(|i| i.h.first_day()) {
        show(v, day);
    }
    if let Some(c) = &mut v.card {
        c.again();
    }
    v.week.placed = false;
    v.focus.focus(cx);
    v.refresh_width();
    v.rework(cx);
    // (Without guests nobody has to be asked.)
    let alone = v.card.as_ref().filter(|c| !c.parts.is_empty() && v.book.told(&c.happening().event) == 0);
    if alone.is_some() {
        v.send_changes(datebook_core::change::Mail::Nobody, cx);
    }
    true
}

/// Back to the days as they were before.
pub fn cancel(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    fields::cancel(v, cx);
    let Some(p) = v.plan.take() else { return false };
    p.was.days(v);
    if let Some(c) = &mut v.card {
        let key = c.key().to_owned();
        if c.fresh.is_some() {
            c.fresh = p.was.fresh;
        }
        c.parts = p.was.parts;
        v.put_out(&key);
    }
    if let Some(c) = &mut v.card {
        c.again();
    }
    v.week.placed = false;
    v.focus.focus(cx);
    v.refresh_width();
    v.rework(cx);
    true
}

// Who is busy when.

/// Why a server didn't say when people are busy.
pub fn unheard((who, f): &(String, Fault)) -> String {
    match f {
        Fault::Unreachable(_) | Fault::Server(_) => say!("{} can’t be reached.", who),
        Fault::Wait(_) => say!("{} asked Datebook to wait.", who),
        f => say!("{} refused: {}", who, f),
    }
}

/// Someone else's calendar that the person follows: what is in it doesn't
/// take their own time.
fn of_another(c: &Calendar) -> bool {
    !c.primary && c.id.id.contains('@') && !c.id.id.ends_with("calendar.google.com")
}

/// What takes the person's own time, in the calendars that show and the
/// main one of each account.
pub fn own_time(book: &Book, shows: &dyn Fn(&Calendar) -> bool, from: &Zoned, to: &Zoned) -> Vec<Happening> {
    let counts = |c: &Calendar| (shows(c) || c.primary) && !of_another(c);
    let mut all = between(book, from, to, &Pick { calendar: &counts, declined: false });
    all.retain(|h| !places::only(book, h));
    all
}

pub fn takes(o: &Happening) -> bool {
    !o.event.free && !matches!(o.event.kind, Kind::Place | Kind::Birthday)
}

pub fn as_busy(o: &Happening) -> Busy {
    Busy { from: seconds(&o.start), to: seconds(&o.end), title: words::title(&o.event), all_day: o.all_day, maybe: !matches!(o.event.reply, None | Some(Reply::Yes)) }
}

impl Plan {
    fn span(&self, v: &Main) -> (Zoned, Zoned) {
        let zone = v.now.time_zone();
        (midnight(self.from, zone), midnight(plus(self.from, DAYS), zone))
    }

    /// Whether Google was asked about this day.
    fn has(&self, day: Date) -> bool {
        (0..DAYS as i32).contains(&away(day, self.from))
    }

    /// The time that suits which an event lies in.
    pub fn slot_of(&self, h: &Happening) -> Option<Slot> {
        let (from, to) = (seconds(&h.start), seconds(&h.end));
        self.all.iter().chain(&self.most).find(|s| s.from <= from && to <= s.to).copied()
    }
}

/// Works it out anew: the copy, the guests, the length or the day may have
/// changed.
pub fn lay(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(mut p) = v.plan.take() else { return };
    let Some((key, h)) = v.card.as_ref().and_then(|c| Some((c.key().to_owned(), v.item(c.key())?.h))) else {
        // (The event is gone, or on its way to Google.)
        p.was.days(v);
        return v.refresh_width();
    };
    if !p.has(v.at()) {
        p.from = first_day(v, v.at());
        p.people.clear();
        p.asking.clear();
    }
    let (from, to) = p.span(v);
    let real = v.real(&key).map(|i| i.h);
    let same = |o: &Happening| real.as_ref().is_some_and(|r| o.event.uid == r.event.uid && o.start == r.start);
    let counts = |c: &Calendar| (v.shows(c) || c.primary) && !of_another(c);
    p.mine = own_time(&v.book, &|c| v.shows(c), &from, &to).into_iter().filter(|o| !same(o)).collect();
    let accounts: Vec<String> = v.book.accounts.iter().filter(|a| v.book.of(&a.account.address).iter().any(|c| counts(c))).map(|a| a.name.clone()).collect();
    let you = Who { address: String::new(), name: w("You").into(), sees: Some(Sees::Details), busy: p.mine.iter().filter(|o| takes(o)).map(as_busy).collect(), hours: v.hours.clone(), about: words::list(accounts) };
    p.who = vec![you];
    // (A room that said no is out of it once there is another.)
    let other = places::of(&h.event).any(|g| g.reply != Reply::No);
    for g in h.event.guests.iter().filter(|g| !g.me && !g.address.is_empty() && !(g.room && g.reply == Reply::No && other)) {
        let room = places::is_room(&g.address);
        let known = p.people.iter().find(|x| x.address.eq_ignore_ascii_case(&g.address));
        let sees = known.map(|k| k.sees);
        p.who.push(Who {
            address: g.address.clone(),
            name: if room { places::parts(g.called()).0 } else { g.called() }.to_owned(),
            sees,
            busy: known.map(|k| k.busy.clone()).unwrap_or_default(),
            hours: known.and_then(|k| k.hours.clone()).unwrap_or_else(|| if room { Hours::always() } else { v.hours.clone() }),
            about: if room && sees == Some(Sees::Busy) { rooms::has(g.called()) } else { others::about(sees) },
        });
    }
    // (Only those whose time can be seen say anything about it.)
    let within = (seconds(&v.now).max(seconds(&from)), seconds(&to));
    let long = seconds(&h.end) - seconds(&h.start);
    let seen: Vec<usize> = (0..p.who.len()).filter(|n| p.who[*n].sees.is_some_and(|s| s > Sees::Nothing)).collect();
    let zone = v.now.time_zone();
    let taken: Vec<Vec<Span>> = seen.iter().map(|n| people::taken(&p.who[*n].busy, &p.who[*n].hours.spans(p.from, plus(p.from, DAYS), zone), within)).collect();
    (p.all, p.most) = people::suits(&taken, long.max(60), within);
    for s in &mut p.most {
        s.but = s.but.map(|n| seen[n]);
    }

    let missing: Vec<String> = p.who[1..].iter().filter(|x| x.sees.is_none()).map(|x| x.address.clone()).collect();
    if missing.is_empty() {
        p.asking.clear();
    } else if p.trouble.is_none() && p.asking != missing {
        // (The event's own account knows its colleagues best.)
        let mut accounts = v.book.askable();
        accounts.sort_by_key(|a| **a != *h.event.calendar.account);
        let own = real.map(|r| Own {
            uid: r.event.uid.to_string(),
            from: seconds(&r.start),
            to: seconds(&r.end),
            with: r.event.guests.iter().chain(&r.event.organiser).filter(|g| g.reply != Reply::No).map(|g| g.address.clone()).collect(),
        });
        p.run += 1;
        p.asking = missing.clone();
        let (run, span) = (p.run, (seconds(&from), seconds(&to)));
        p.of = accounts.first().map(|a| keeper_name(a).to_owned()).unwrap_or_default();
        // (Its rooms are asked by that account alone.)
        let home = h.event.calendar.account.to_string();
        cx.work(move || people::ask_for(&home, &accounts, &missing, span, own.as_ref()), move |r| Msg::Planned(run, r));
    }
    v.plan = Some(p);
}

pub fn heard(v: &mut Main, run: u64, said: Result<Vec<Person>, (String, Fault)>, cx: &mut Cx<Main>) {
    let Some(p) = v.plan.as_mut().filter(|p| p.run == run) else { return };
    p.asking.clear();
    match said {
        Ok(new) => {
            p.people.retain(|x| !new.iter().any(|n| n.address == x.address));
            p.people.extend(new);
        }
        Err(f) => p.trouble = Some(f),
    }
    // (When the others are busy is there at once.)
    v.here = Here::default();
    v.rework(cx);
    look_on(v, cx);
}

/// Asks everyone again.
fn again(v: &mut Main, cx: &mut Cx<Main>) {
    if let Some(p) = &mut v.plan {
        p.trouble = None;
        p.people.clear();
        p.asking.clear();
    }
    v.rework(cx);
}

// Choosing a time.

/// The event begins then, as long as it is.
fn put(v: &mut Main, from: i64, cx: &mut Cx<Main>) {
    let Some(i) = v.about() else { return };
    let start = at(v, from);
    let end = start.saturating_add((seconds(&i.h.end) - seconds(&i.h.start)).seconds());
    move_to(v, &i, &start, &end, cx);
}

fn move_to(v: &mut Main, i: &Item, start: &Zoned, end: &Zoned, cx: &mut Cx<Main>) {
    if let Some(p) = &mut v.plan {
        p.said = None;
    }
    let on = v.copy_for(&i.h, Touch::Time).unwrap_or_else(|_| i.h.clone());
    show(v, start.date());
    v.turned = true;
    if !v.edit("Change Time", &i.key, one("when", when_part(&on.event, start, end, false)), cx) {
        return;
    }
    v.rework(cx);
    crate::week::reveal(v, &i.key, cx);
}

/// The first time that suits everyone after the one the event has, further
/// on if there is none in these days.
fn look_on(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(p) = &mut v.plan else { return };
    let Some((after, tries)) = p.next.filter(|_| p.asking.is_empty() && p.trouble.is_none()) else { return };
    if let Some(s) = p.all.iter().find(|s| s.from > after) {
        let from = s.from;
        p.next = None;
        return put(v, from, cx);
    }
    if tries + 1 >= FAR {
        p.next = None;
        let weeks = (tries + 1) * DAYS as usize / 7;
        p.said = Some(count(weeks, "No time in the next week suits everyone.", "No time in the next {n} weeks suits everyone.").into());
        // (Back to where it was looked from.)
        let day = v.about().map_or(v.today(), |i| i.h.first_day().max(v.today()));
        show(v, day);
        return v.rework(cx);
    }
    p.next = Some((after, tries + 1));
    let day = plus(p.from, DAYS);
    show(v, day);
    v.rework(cx);
    look_on(v, cx);
}

/// To another day. The event stays where it is.
pub fn go(v: &mut Main, day: Date, cx: &mut Cx<Main>) {
    show(v, day.max(v.today()));
    v.turned = true;
    v.rework(cx);
}

/// Another time that suits: the one before or after the event's.
fn step(v: &mut Main, forward: bool, cx: &mut Cx<Main>) -> bool {
    let (Some(p), Some(i)) = (&v.plan, v.about()) else { return false };
    let now = seconds(&i.h.start);
    let to = if forward { p.all.iter().find(|s| s.from > now) } else { p.all.iter().rev().find(|s| s.from < now) };
    let Some(from) = to.map(|s| s.from) else { return false };
    put(v, from, cx);
    true
}

/// The keys that go somewhere.
pub fn key(v: &mut Main, key: &str, cx: &mut Cx<Main>) -> bool {
    match key {
        "up" => step(v, false, cx),
        "down" => step(v, true, cx),
        "left" => act(v, "back", "", cx).unwrap_or(false),
        "right" => act(v, "next", "", cx).unwrap_or(false),
        _ => false,
    }
}

/// How long it can be. What it is now is there too.
fn length_menu(v: &Main) -> Menu {
    let now = v.about().map_or(60, |i| (seconds(&i.h.end) - seconds(&i.h.start)) / 60);
    let mut all = vec![15, 30, 45, 60, 90, 120, 180];
    if !all.contains(&now) {
        all.push(now);
        all.sort_unstable();
    }
    all.into_iter().fold(Menu::new(w("Length")), |menu, n| menu.item(words::long(n), format!("length:{n}")).checked(n == now))
}

/// What the commands do while a time is found. None: they do what they
/// always do. False: they do nothing now.
pub fn act(v: &mut Main, name: &str, rest: &str, cx: &mut Cx<Main>) -> Option<bool> {
    match (name, rest) {
        ("find-time", _) => return Some(open(v, None, cx)),
        _ if v.plan.is_none() => return None,
        ("plan", "cancel") => return Some(cancel(v, cx)),
        ("plan", "done") => return Some(done(v, cx)),
        ("plan", "again") | ("sync", _) => again(v, cx),
        ("plan", "more-free") => _ = v.plan.as_mut().map(|p| p.more.0 = !p.more.0),
        ("plan", "more-most") => _ = v.plan.as_mut().map(|p| p.more.1 = !p.more.1),
        ("next-free", _) => {
            let after = v.about().map(|i| seconds(&i.h.start));
            let shown = seconds(&midnight(v.at(), v.now.time_zone()));
            // (From the day that shows, when the event is on an earlier one.)
            let after = after.map(|a| a.max(shown - 1));
            if let Some(p) = &mut v.plan {
                p.next = after.map(|a| (a, 0));
                p.said = None;
            }
            look_on(v, cx);
        }
        ("free" | "most", n) => {
            let p = v.plan.as_ref()?;
            let all = if name == "free" { &p.all } else { &p.most };
            let Some(from) = n.parse::<usize>().ok().and_then(|n| all.get(n.checked_sub(1)?)).map(|s| s.from) else { return Some(false) };
            put(v, from, cx);
        }
        ("length", n) => {
            let (Some(n), Some(i)) = (n.parse::<i64>().ok().filter(|n| (5..=24 * 60).contains(n)), v.about()) else { return Some(false) };
            let end = i.h.start.saturating_add(n.minutes());
            move_to(v, &i, &i.h.start.clone(), &end, cx);
        }
        ("today", _) => go(v, v.today(), cx),
        ("back", _) => go(v, plus(v.at(), -1), cx),
        ("next", _) => go(v, plus(v.at(), 1), cx),
        ("slide", n) => go(v, plus(v.at(), n.parse().ok()?), cx),
        ("goto", d) => go(v, words::read_day(d, v.today())?, cx),
        // What is chosen goes along.
        ("send" | "add-event", _) => {
            v.plan = None;
            if let Some(day) = v.about().map(|i| i.h.first_day()) {
                show(v, day);
            }
            v.week.placed = false;
            v.refresh_width();
    v.rework(cx);
            return None;
        }
        ("show" | "accounts" | "close" | "quit", _) => {
            done(v, cx);
            return None;
        }
        (
            "edit" | "invite" | "uninvite" | "room" | "remove-room" | "another-room" | "copy" | "nudge" | "hours" | "bigger" | "smaller" | "usual-text" | "text-size" | "spacing" | "animations" | "reminders" | "invitations" | "read-only" | "about" | "letters"
            | "new-key" | "start-service" | "integrations",
            _,
        ) => return None,
        _ => return Some(false),
    }
    cx.invalidate();
    Some(true)
}

/// A press in the hours: the event begins there, or is taken along.
pub fn press(v: &mut Main, item: Option<&Item>, end: Option<crate::drag::End>, when: crate::drag::At, e: &MouseDownEvent, cx: &mut Cx<Main>) {
    card::commit(v, cx);
    let own = item.filter(|i| v.on.as_deref() == Some(&i.key));
    if let Some(i) = own {
        return crate::drag::take(v, i.clone(), end, when, e, cx);
    }
    if let crate::drag::At::Hours(day, minute) = when {
        let from = seconds(&crate::drag::moment(v, day, minute / 15 * 15));
        if from >= seconds(&v.now) - 15 * 60 {
            put(v, from, cx);
        }
    }
}

// What the hours show.

/// The columns, and what is in them. An event in none in particular is in
/// all.
pub fn columns(v: &Main) -> (Vec<Col>, Vec<Item>, Vec<Option<usize>>) {
    let (Some(p), day) = (&v.plan, v.at()) else { return Default::default() };
    let zone = v.now.time_zone();
    let cols = (0..p.who.len()).map(|n| Col { day, account: None, who: Some(n) }).collect();
    let (from, to) = (midnight(day, zone), midnight(plus(day, 1), zone));
    let here = |h: &Happening| h.start < to && (h.end > from || h.start == h.end && h.start >= from);
    let (mut items, mut of) = (Vec::new(), Vec::new());
    for h in p.mine.iter().filter(|h| here(h)) {
        items.push(Item { key: h.key(), h: h.clone() });
        of.push(Some(0));
    }
    for (n, i) in others::items(v, day) {
        items.push(i);
        of.push(Some(n));
    }
    if let Some(i) = v.about().filter(|i| here(&i.h)) {
        items.push(i);
        of.push(None);
    }
    (cols, items, of)
}

/// The stretch of time that suits around the event, in minutes of the day
/// that shows.
pub fn band(v: &Main) -> Option<(i32, i32)> {
    let (p, i) = (v.plan.as_ref()?, v.about()?);
    let s = p.slot_of(&i.h).filter(|s| s.but.is_none())?;
    let (from, to) = (at(v, s.from), at(v, s.to));
    (from.date() == v.at()).then(|| (minute(&from), if to.date() > from.date() { 24 * 60 } else { minute(&to) }))
}

fn minute(z: &Zoned) -> i32 {
    i32::from(z.hour()) * 60 + i32::from(z.minute())
}

// The panel.

/// The day over the columns, and the way to other days.
pub fn header(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let points = sized().heading();
    let (today, next) = (button_width(&w("Today"), true), button_width(&w("Next Free Time"), true));
    let has_next = wide >= 420.0;
    let taken = 2.0 * m::WINDOW_INSET + 48.0 + 2.0 * m::TIGHT + today + if has_next { m::WINDOW_INSET + next } else { 0.0 } + m::STACK;
    let room = (wide - taken).max(40.0);
    let day = v.at();
    let mut name = words::date_long(day, v.today());
    if style::text_width_app(&name, points, &marks::bold()).ceil() > room {
        name = words::date_short(day);
    }
    let said = name.clone();
    let title = canvas(move |g, b| {
        olo_kit::review::own_grid(g, b);
        let base = crate::view::line(g, b);
        let at = style::label_on_baseline_fit(g, b.left(), base, style::Align::Left, said.clone(), points, marks::bold(), style::c(theme::palette().panel_text), b.size.width);
        g.agent(agent::Node { role: "Heading", name: Some(said.clone().into()), bounds: at, enabled: true, ..Default::default() });
    })
    .paint_key(style::key((&name, points.to_bits())))
    .flex_1()
    .min_w_0()
    .h_full();
    let line = canvas(|g, b| style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&theme::palette()))).paint_key(6).absolute().inset_0();
    let mut row = div()
        .relative()
        .w_full()
        .h(px(HEADER))
        .flex_shrink_0()
        .px(px(m::WINDOW_INSET))
        .flex()
        .flex_row()
        .items_center()
        .child(line)
        .child(title)
        .child(tool("back", w("Back"), Mark::Left, does(cx, "back")).enabled(day > v.today()))
        .child(div().px(px(m::TIGHT)).child(Button::new(w("Today")).id("today").small().beside(style::PLAIN_SIZE).on_click(does(cx, "today"))))
        .child(tool("next", w("Forward"), Mark::Right, does(cx, "next")));
    if has_next {
        row = row.child(div().ml(px(m::WINDOW_INSET)).child(Button::new(w("Next Free Time")).id("next-free").small().beside(style::PLAIN_SIZE).on_click(does(cx, "next-free"))));
    }
    row.into_element()
}

/// Small capitals over a list.
fn caps(said: SharedString) -> Element {
    let shown = said.to_uppercase();
    canvas(move |g, b| {
        let p = theme::palette();
        let ground = sidebar::row_behind(&p, false, false);
        let at = style::label_fit(g, b.left() + px(LEFT), b.bottom() - px(sized().side_heading() / 2.0), style::Align::Left, shown.clone(), sized().small(), marks::bold(), marks::quiet(&p, ground), b.size.width - px(2.0 * LEFT));
        g.agent(agent::Node { role: "Heading", name: Some(said.clone()), bounds: at, enabled: true, ..Default::default() });
    })
    .w_full()
    .h(px(sized().side_heading() + 12.0))
    .flex_shrink_0()
}

fn says(text: impl Into<SharedString>) -> Element {
    let p = theme::palette();
    div().w_full().flex_shrink_0().px(px(LEFT)).py(px(4.0)).child(StringView::new(text.into()).size(sized().plain()).wrap(true).color(marks::quiet(&p, sidebar::row_behind(&p, false, false)))).into_element()
}

/// “Friday 15”, and with its month from four weeks on.
fn day_name(d: Date, today: Date) -> String {
    match away(d, today) {
        0 | 1 => words::day(d, today),
        2..28 => words::capital(&format!("{} {}", words::weekday_long(d), d.day())),
        _ => words::date_short(d),
    }
}

/// A time that suits: its day, from when until when, and who it doesn't.
fn slot(v: &Main, n: usize, s: &Slot, on: bool, wide: f32, cx: &mut Cx<Main>) -> Element {
    let (from, to) = (at(v, s.from), at(v, s.to));
    let day = day_name(from.date(), v.today());
    let times = say!("{} to {}", words::time(from.time()), words::time(to.time()));
    let why = s.but.and_then(|n| v.plan.as_ref()?.who.get(n)).map(|x| x.why((s.from, s.to)));
    let z = sized();
    let (row, second) = (z.agenda_row() + 2.0, z.agenda_second());
    let high = row + if why.is_some() { second } else { 0.0 };
    let (kind, command) = if s.but.is_some() { ("most", format!("most:{}", n + 1)) } else { ("free", format!("free:{}", n + 1)) };
    let name = say!("{}, {}", day, times);
    let key = style::key((&day, &times, &why, on, z.text()));
    let value = why.clone().unwrap_or_default();
    control(format!("{kind}-{n}"), wide, high, move |g, b, s| {
        let p = theme::palette();
        let ground = sidebar::row_behind(&p, on, true);
        if let Some(c) = sidebar::row_ground(&p, on, true, s.hovered) {
            style::fill_rect(g, style::snap(g, b), c);
        }
        if s.focused && !on {
            style::frame_rect(g, style::snap(g, b), style::c(p.control_highlight));
        }
        let ink = sidebar::row_text(&p, on, true);
        let quiet = if on { ink } else { marks::quiet(&p, ground) };
        let cy = b.top() + px(row / 2.0);
        let time = style::label(g, b.right() - px(LEFT), cy, style::Align::Right, times.clone(), z.plain(), marks::plain(), quiet);
        let x = b.left() + px(LEFT);
        style::label_fit(g, x, cy, style::Align::Left, day.clone(), z.plain(), marks::plain(), ink, time.left() - px(8.0) - x);
        if let Some(why) = &why {
            style::label_fit(g, x, cy + px(second), style::Align::Left, why.clone(), z.small(), marks::plain(), quiet, b.right() - px(LEFT) - x);
            if style::text_width_app(why, z.small(), &marks::plain()) > f32::from(b.size.width) - 2.0 * LEFT {
                olo_kit::cut::note(g, why.clone().into(), b);
            }
        }
    })
    .look(key)
    .focusable()
    .agent_value("ListItem", name, value)
    .on_click(does_that(cx, command))
    .into_element()
}

/// Words that do something, in the link's colour.
fn link(id: &'static str, said: String, command: &'static str, left: f32, wide: f32, cx: &mut Cx<Main>) -> Element {
    let shown = said.clone();
    control(id, wide, sized().agenda_row() + 2.0, move |g, b, s| {
        let p = theme::palette();
        let ink = style::c(olo_theme::readable(p.control_highlight, sidebar::row_behind(&p, false, false), 4.5));
        let at = style::label_fit(g, b.left() + px(left), b.center().y, style::Align::Left, shown.clone(), sized().plain(), marks::plain(), ink, b.size.width - px(left + LEFT));
        if s.hovered || s.focused {
            style::hline(g, at.left(), at.right(), at.bottom(), ink);
        }
    })
    .look((&said, sized().text()))
    .pointing()
    .focusable()
    .agent("Button", said, None)
    .on_click(does(cx, command))
    .into_element()
}

/// A guest: who, and whether the chosen time is in their way. The cross
/// takes them off the list.
fn guest(who: &Who, busy: bool, may: bool, wide: f32, cx: &mut Cx<Main>) -> Element {
    let someone = who.mark();
    let room = who.is_room();
    let (name, address) = (who.name.clone(), who.address.clone());
    let state: SharedString = match who.sees {
        None => "".into(),
        Some(Sees::Nothing) => w("not shared"),
        Some(_) if busy && room => w("taken"),
        Some(_) if busy => w("busy"),
        Some(_) => "".into(),
    };
    let amber = busy && who.sees > Some(Sees::Nothing);
    let z = sized();
    let shown = name.clone();
    let row = control(format!("guest-{address}"), wide, z.guest() + 1.0, {
        let state = state.clone();
        move |g, b, s| {
            let p = theme::palette();
            let ground = sidebar::row_behind(&p, false, false);
            let (cy, across) = (b.center().y, z.grown(18.0, 1.0));
            let middle = point(b.left() + px(LEFT + across / 2.0), cy);
            if room {
                marks::mark(g, Mark::Door, middle, marks::quiet(&p, ground));
            } else {
                person::mark(g, middle, across, &someone, ground);
            }
            let quiet = marks::quiet(&p, ground);
            let mut end = b.right() - px(LEFT);
            if may && s.hovered {
                marks::mark(g, Mark::Cross, point(end - px(6.0), marks::level(g, cy, z.plain())), style::c(p.panel_text));
                end -= px(20.0);
            }
            if !state.is_empty() {
                let ink = if amber { style::c(p.hue_text(Hue::Yellow)) } else { quiet };
                end = marks::beside(g, end, cy, style::Align::Right, state.clone(), (z.small(), z.plain()), marks::plain(), ink).left() - px(8.0);
            }
            let x = b.left() + px(LEFT + across + 8.0);
            style::label_fit(g, x, cy, style::Align::Left, shown.clone(), z.plain(), marks::plain(), style::c(p.panel_text), end - x);
        }
    })
    .look((&name, &state, may, z.text()))
    .agent_value("ListItem", name.clone(), state);
    let gone = address.clone();
    let row = if may {
        row.on_click(cx.listener(move |v: &mut Main, e: &ClickEvent, cx| {
            if e.position().x > px(self::wide(v.wide) - LEFT - 18.0) {
                if room { rooms::remove(v, &gone, cx) } else { fields::uninvite(v, &gone, cx) }
            }
        }))
    } else {
        row
    };
    div()
        .w_full()
        .flex_shrink_0()
        .child(row)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| {
                let mut menu = Menu::new(name.clone()).item(w("Copy Address"), format!("copy:{address}")).english("Copy Address");
                if may && room {
                    menu = menu.separator().item(w("Remove Room"), format!("remove-room:{address}")).english("Remove Room");
                } else if may {
                    menu = menu.separator().item(w("Remove Guest"), format!("uninvite:{address}")).english("Remove Guest");
                }
                v.menu_at(menu, e.position, cx);
            }),
        )
        .into_element()
}

/// What the event is: its name, which leads back to its card, its
/// calendar and how long it takes.
fn about(h: &Happening, name: String, calendar: String, wide: f32, cx: &mut Cx<Main>) -> Element {
    let z = sized();
    let room = wide - 2.0 * LEFT;
    let points = z.title();
    let lines = marks::wrapped(&name, points, &marks::bold(), room, 3);
    let step = (points * style::LINE_HEIGHT).round();
    let shown = lines.clone();
    let title = control("plan-title", room, step * lines.len() as f32, move |g, b, s| {
        let p = theme::palette();
        for (n, l) in shown.iter().enumerate() {
            let at = style::label_fit(g, b.left(), b.top() + px(step * (n as f32 + 0.5)), style::Align::Left, l.clone(), points, marks::bold(), style::c(p.panel_text), b.size.width);
            if s.hovered || s.focused {
                style::hline(g, at.left(), at.right(), at.bottom(), style::c(p.panel_text));
            }
        }
    })
    .look((&lines, z.text()))
    .pointing()
    .focusable()
    .agent("Button", name, None)
    .tip(w("Back to the Event, with This Time"))
    .on_click(does(cx, "plan:done"));
    let colour = h.colours.first().copied().unwrap_or([128; 3]);
    let long = words::long((seconds(&h.end) - seconds(&h.start)) / 60);
    let long_w = style::text_width_app(&long, z.plain(), &marks::plain()).ceil() + 16.0;
    let of = calendar.clone();
    let natural = style::text_width_app(&calendar, z.plain(), &marks::plain()).ceil() + 20.0;
    // (Beside each other, or with larger text under each other.)
    let beside = natural + 10.0 + long_w <= room;
    let calendar_w = natural.min(room);
    let whose = canvas(move |g, b| {
        let p = theme::palette();
        let ground = sidebar::row_behind(&p, false, false);
        let cy = b.center().y;
        marks::disc(g, point(b.left() + px(4.5), marks::level(g, cy, z.plain())), 9.0, style::c(draw::colour(colour, ground)));
        let x = b.left() + px(17.0);
        let at = style::label_fit(g, x, cy, style::Align::Left, of.clone(), z.plain(), marks::plain(), marks::quiet(&p, ground), b.right() - x);
        g.agent(agent::Node::label(of.clone(), at));
    })
    .paint_key(style::key((&calendar, colour, z.text())))
    .w(px(calendar_w))
    .h(px(z.side_row()))
    .flex_shrink_0();
    let said = long.clone();
    let long = control("plan-length", long_w, z.side_row(), move |g, b, s| {
        let p = theme::palette();
        let ink = if s.hovered || s.focused { style::c(p.panel_text) } else { marks::quiet(&p, sidebar::row_behind(&p, false, false)) };
        let cy = b.center().y;
        let at = style::label(g, b.left(), cy, style::Align::Left, said.clone(), z.plain(), marks::plain(), ink);
        marks::mark_of(g, Mark::Down, point(at.right() + px(9.0), marks::level(g, cy, z.plain())), 9.0, ink);
    })
    .look((&long, z.text()))
    .focusable()
    .agent("Button", long, None)
    .tip(w("Length"))
    .on_click(cx.listener(|v: &mut Main, e: &ClickEvent, cx| {
        let menu = length_menu(v);
        v.menu_at(menu, e.position(), cx);
    }));
    div()
        .w_full()
        .flex_shrink_0()
        .px(px(LEFT))
        .pt(px(12.0))
        .flex()
        .flex_col()
        .child(title)
        .child(if beside { div().w_full().flex().flex_row().gap(px(10.0)).child(whose).child(long) } else { div().w_full().flex().flex_col().child(whose).child(long) })
        .into_element()
}

/// Everything beside the hours, or all of a narrow window.
pub fn panel(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let (Some(plan), Some(i)) = (&v.plan, v.about()) else { return div().into_element() };
    let h = i.h;
    let e = &h.event;
    let z = sized();
    let fresh = v.card.as_ref().is_some_and(|c| c.fresh.is_some());
    let calendar = v.book.calendar(&e.calendar).map(|c| v.calendar_name(c)).unwrap_or_default();
    let name = if fresh && e.title.is_empty() { w("New Event").to_string() } else { words::title(e) };
    let mut col = div().w_full().pb(px(12.0)).flex().flex_col().child(about(&h, name, calendar, wide, cx));

    col = col.child(caps(w("Guests")));
    let invites = v.may(&h, Touch::Guests) && !e.more_guests;
    let now = (seconds(&h.start), seconds(&h.end));
    for who in &plan.who[1..] {
        let g = e.guests.iter().find(|g| g.address == who.address);
        let leads = g.is_some_and(|g| g.organiser) || e.organiser.as_ref().is_some_and(|o| o.address == who.address);
        let busy = who.busy.iter().any(|b| b.from < now.1 && now.0 < b.to);
        col = col.child(guest(who, busy, invites && !leads && v.may(&h, Touch::Rest), wide, cx));
    }
    let across = z.grown(18.0, 1.0);
    if invites {
        let typing = v.card.as_ref().and_then(|c| c.edit.as_ref()).is_some_and(|e| matches!(e.what, What::Guest | What::Room));
        let field = if typing { fields::view(v, wide - 2.0 * LEFT, cx) } else { None };
        col = col.child(match field {
            Some((field, _)) => div().w_full().flex_shrink_0().px(px(LEFT)).py(px(3.0)).child(field).into_element(),
            None => control("plan-add", wide, z.guest() + 1.0, move |g, b, s| {
                let p = theme::palette();
                let ink = if s.hovered || s.focused { style::c(p.panel_text) } else { marks::quiet(&p, sidebar::row_behind(&p, false, false)) };
                let cy = b.center().y;
                marks::mark(g, Mark::Plus, point(b.left() + px(LEFT + across / 2.0), marks::level(g, cy, z.plain())), ink);
                style::label(g, b.left() + px(LEFT + across + 8.0), cy, style::Align::Left, w("Add someone"), z.plain(), marks::plain(), ink);
            })
            .look(z.text())
            .focusable()
            .agent("Button", w("Add someone"), None)
            .on_click(does(cx, "edit:guests"))
            .into_element(),
        });
    }

    let on = plan.slot_of(&h);
    let blind = plan.who.iter().any(|x| x.sees == Some(Sees::Nothing));
    let alone = plan.who.len() == 1;
    let heading = match () {
        () if alone => w("You’re free"),
        () if blind => w("Everyone else is free"),
        () => w("Everyone is free"),
    };
    col = col.child(caps(heading));
    if let Some(t) = &plan.trouble {
        col = col.child(says(unheard(t))).child(link("plan-again", w("Try Again").into(), "plan:again", LEFT, wide, cx));
    } else if !plan.asking.is_empty() {
        col = col.child(says(say!("Asking {}…", plan.of)));
    } else {
        if plan.all.is_empty() {
            col = col.child(says(plan.said.clone().unwrap_or_else(|| w("No time in these two weeks."))));
            if plan.said.is_none() {
                col = col.child(link("plan-further", w("Look Further").into(), "next-free", LEFT, wide, cx));
            }
        }
        let few = if plan.more.0 { plan.all.len() } else { SOME.0 };
        for (n, s) in plan.all.iter().enumerate().take(few) {
            col = col.child(slot(v, n, s, on == Some(*s), wide, cx));
        }
        if plan.all.len() > SOME.0 {
            let said = if plan.more.0 { w("Show Fewer").to_string() } else { say!("{} More", plan.all.len() - SOME.0) };
            col = col.child(link("plan-more-free", said, "plan:more-free", LEFT, wide, cx));
        }
        if let Some(said) = plan.said.clone().filter(|_| !plan.all.is_empty()) {
            col = col.child(says(said));
        }
        if !plan.most.is_empty() {
            col = col.child(caps(w("All but one")));
            let few = if plan.more.1 { plan.most.len() } else { SOME.1 };
            for (n, s) in plan.most.iter().enumerate().take(few) {
                col = col.child(slot(v, n, s, on == Some(*s), wide, cx));
            }
            if plan.most.len() > SOME.1 {
                let said = if plan.more.1 { w("Show Fewer").to_string() } else { say!("{} More", plan.most.len() - SOME.1) };
                col = col.child(link("plan-more-most", said, "plan:more-most", LEFT, wide, cx));
            }
        }
    }

    let go = card::last(v).map(|(said, command, may)| filled::filled("plan-go", said, filled::Size::Usual, m::BUTTON_MIN_WIDTH, does(cx, command)).enabled(may));
    let line = canvas(|g, b| style::hline(g, b.left(), b.right(), b.top(), sidebar::edge(&theme::palette()))).paint_key(4).absolute().inset_0();
    let foot = div()
        .relative()
        .w_full()
        .h(px(52.0))
        .flex_shrink_0()
        .px(px(LEFT))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(m::STACK))
        .child(line)
        .child(Button::new(w("Cancel")).id("plan-cancel").on_click(does(cx, "plan:cancel")))
        .child(div().flex_1().min_w_0())
        .children(go);
    let ground = sidebar::row_behind(&p, false, false);
    let edge = canvas(|g, b| style::vline_left_of(g, b.right(), b.top(), b.bottom(), sidebar::edge(&theme::palette()))).paint_key(3).absolute().inset_0();
    let scale = olo_kit::scale_factor();
    let list = ScrollView::new(&plan.scroll).border(false).auto_hide(true).background(ground).child(col);
    let col = div().size_full().flex().flex_col().pr(px(style::line_pixels(scale) / scale)).child(div().w_full().flex_1().min_h_0().child(list)).child(foot);
    div().relative().size_full().bg(sidebar::ground(&p)).child(col).child(edge).into_element()
}
