//! The sidebar: the small month, and under it the agenda, the calendars,
//! or what a search finds. In a narrow window the agenda is the main part.

use std::cell::Cell;

use datebook_core::{
    CalId,
    account::{login, title},
    days::Happening,
    model::{Access, Kind, Rgb},
};
use jiff::{ToSpan as _, civil::Date};
use olo_kit::{
    Bounds, ClickEvent, Cx, Element, InteractiveElement as _, IntoElement as _, KeyDownEvent, Menu, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Painter, ParentElement as _, Pixels, Point,
    ScrollHandle, Styled as _, agent, canvas, div, metrics as m, point, px, size, style, theme,
    widgets::{EmptyState, MenuField, ScrollView, StringView, sidebar},
};
use olo_theme::Rgba;

use crate::{
    asks::{self, Ask},
    draw::{self, Sure},
    marks::{self, Mark},
    others, say,
    sizes::sized,
    view::{does, tool},
    win::{Item, Main, Shape, first_of_month, week_of},
    words::{self, away, plus, w},
};

/// The agenda goes this many days on.
const DAYS: i64 = 14;
/// A meeting is named in the header from so many seconds before its start
/// until so many after it.
pub const SOON: i64 = 10 * 60;
pub const LATE: i64 = 5 * 60;
const HEADER: f32 = 20.0;
const TABS: f32 = 27.0;
/// The least of the list that shows under the small month.
const LIST: f32 = 96.0;
/// Text begins here, under the menu bar's first word.
const LEFT: f32 = 16.0;
const RIGHT: f32 = 12.0;
/// Between two labels, beside and under each other.
const BETWEEN: f32 = 3.0;

/// A row of one of the lists.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    Day(Date),
    /// One of the events, on a day it touches.
    Event(usize, Date),
    /// That day's events of whole days, beside and under each other.
    Labels(Vec<Label>, Date),
    /// One of the invitations.
    Ask(usize),
    /// How many of those there are, and the way to them.
    Asks(usize),
    /// Today has nothing (more).
    Nothing,
    Heading(String, Option<String>),
    Calendar(CalId),
    /// A colleague, by their place in the list.
    Person(usize),
    /// The way to one more.
    AddPerson,
    /// Whether Tickbox's tasks show.
    Tasks,
    /// A quiet line under an account.
    Says(String),
    Gap,
}

/// An event of a whole day in the lists.
#[derive(Debug, Clone, PartialEq)]
struct Label {
    /// Its place in the list's events.
    of: usize,
    /// From the left and the top of its row.
    at: (f32, f32),
    wide: f32,
}

/// An event with hours that began on an earlier day. (One of whole days is
/// there on each of them.)
fn goes_on(h: &Happening, day: Date) -> bool {
    !h.all_day && h.first_day() < day
}

/// Rows under each other, each with its top.
#[derive(Default)]
struct List {
    items: Vec<Item>,
    rows: Vec<(Row, f32)>,
    high: f32,
    /// How wide the list was when its rows were made.
    wide: f32,
    rev: u64,
    /// The row under the pointer, and which of its labels.
    hover: Option<(usize, usize)>,
    scroll: ScrollHandle,
}

impl List {
    fn put(&mut self, r: Row, high: f32) {
        self.rows.push((r, self.high));
        self.high += high;
    }

    fn clear(&mut self) {
        (self.rows, self.high, self.hover) = (Vec::new(), 0.0, None);
        self.rev += 1;
    }

    fn end(&self, n: usize) -> f32 {
        self.rows.get(n + 1).map_or(self.high, |r| r.1)
    }

    /// What is there: a row, and which of its labels.
    fn at(&self, p: Point<Pixels>) -> Option<(usize, usize)> {
        let b = self.scroll.bounds();
        let (x, y) = (f32::from(p.x - b.left()), f32::from(p.y - b.top() - self.scroll.offset().y));
        let n = (0..self.rows.len()).find(|n| (self.rows[*n].1..self.end(*n)).contains(&y))?;
        let Row::Labels(all, _) = &self.rows[n].0 else { return Some((n, 0)) };
        let y = y - self.rows[n].1;
        let i = all.iter().position(|l| (l.at.0..l.at.0 + l.wide).contains(&x) && (l.at.1..l.at.1 + sized().bar()).contains(&y))?;
        Some((n, i))
    }

    /// The event there.
    fn event_at(&self, (n, i): (usize, usize)) -> Option<&Item> {
        match &self.rows.get(n)?.0 {
            Row::Event(i, _) | Row::Ask(i) => self.items.get(*i),
            Row::Labels(all, _) => self.items.get(all.get(i)?.of),
            _ => None,
        }
    }

    /// Where an event stands, from the list's top: its first row, or its
    /// label.
    fn place(&self, key: &str) -> Option<(f32, f32)> {
        let is = |i: usize| self.items.get(i).is_some_and(|i| i.key == key);
        self.rows.iter().enumerate().find_map(|(n, (row, y))| match row {
            Row::Event(i, _) | Row::Ask(i) if is(*i) => Some((*y, self.end(n))),
            Row::Labels(all, _) => all.iter().find(|l| is(l.of)).map(|l| (y + l.at.1, y + l.at.1 + sized().bar())),
            _ => None,
        })
    }

    /// A day's events: those of whole days as labels, then the others.
    fn put_day(&mut self, day: Date, of: &[usize]) {
        let z = sized();
        // (A task has a box to tick, so it keeps a row of its own.)
        let whole = |i: &&usize| {
            let h = &self.items[**i].h;
            (h.all_day || h.first_day() < day) && h.event.kind != Kind::Task
        };
        let (labels, rows): (Vec<&usize>, Vec<&usize>) = of.iter().partition(whole);
        // (The agenda is nearly always long enough for a scroll bar.)
        let room = (self.wide - LEFT - 4.0 - olo_kit::widgets::scroll::SCROLL_BAR).max(40.0);
        let (mut all, mut x, mut y) = (Vec::new(), 0.0, 1.0);
        for i in labels {
            let h = &self.items[*i].h;
            let wide = draw::bar_wide(h, goes_on(h, day)).min(room);
            if x > 0.0 && x + wide > room {
                (x, y) = (0.0, y + z.bar() + BETWEEN);
            }
            // (Where someone works has no ground: its sign begins the line.)
            let out = if x == 0.0 && h.event.kind == Kind::Place { 4.0 } else { 0.0 };
            all.push(Label { of: *i, at: (LEFT + x - out, y), wide });
            x += wide + BETWEEN;
        }
        if !all.is_empty() {
            self.put(Row::Labels(all, day), y + z.bar() + if rows.is_empty() { 3.0 } else { 5.0 });
        }
        for i in rows {
            let second = second_line(&self.items[*i]).is_some();
            self.put(Row::Event(*i, day), z.agenda_row() + if second { z.agenda_second() } else { 0.0 });
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The month the person turned to in the small one.
    pub month: Option<Date>,
    first: Option<Date>,
    weeks: usize,
    dots: Vec<Vec<Rgb>>,
    rev: u64,
    pub hover: Option<usize>,
    /// The week whose number the pointer is on.
    hover_week: Option<usize>,
    /// The days between which the pointer is dragged.
    drag: Option<(usize, usize)>,
    pub small: std::rc::Rc<Cell<Bounds<Pixels>>>,
    agenda: List,
    calendars: List,
    found: List,
    /// The day that Day shows.
    of_day: List,
    /// What waits for an answer.
    pub asks: Vec<Ask>,
    /// What happens today and tomorrow, for the header.
    soon: Vec<Item>,
}

impl State {
    pub fn today(&self) -> &[Item] {
        &self.soon
    }

    /// The events of the agenda, each once.
    pub fn shown(&self) -> impl Iterator<Item = &Item> {
        self.agenda.items.iter()
    }
}

/// The month the small one shows.
fn small_month(v: &Main) -> Date {
    if let Some(d) = v.side.month {
        return d;
    }
    let d = match v.shape {
        Shape::Month => v.month.named(v.today()),
        Shape::Year | Shape::Strip => v.at(),
        Shape::Hours => {
            // (A week over two months is in the one with most of it.)
            let days = v.columns();
            days.get(days.len() / 2).copied().unwrap_or_else(|| v.at())
        }
    };
    first_of_month(d)
}

pub fn lay(v: &mut Main) {
    let today = v.today();
    v.side.month = None;
    lay_month(v);
    v.side.soon = v.events(today, plus(today, 2));

    v.side.asks = asks::all(v, v.found.as_ref().is_some_and(|f| f.asks));
    lay_agenda(v);
    lay_day(v);
    let people = others::wanted(v) && !v.book.accounts.is_empty();
    let z = sized();
    let c = &mut v.side.calendars;
    c.clear();
    c.high = 2.0;
    for (n, account) in v.book.accounts.iter().enumerate() {
        if n > 0 {
            c.put(Row::Gap, 10.0);
        }
        let address = &account.account.address;
        c.put(Row::Heading(account.name.clone(), Some(address.clone())), z.side_heading());
        let mut any = false;
        for of in v.book.of(address).into_iter().filter(|c| !c.hidden || v.sets.shows(c)) {
            any = true;
            c.put(Row::Calendar(of.id.clone()), z.side_row());
        }
        if !any {
            let said = if account.state.why.is_some() || !account.account.allowed { w("Its calendars can’t be read") } else { w("Its calendars aren’t here yet") };
            c.put(Row::Says(said.into()), z.side_row());
        }
    }
    if v.tasks.here {
        c.put(Row::Gap, 10.0);
        c.put(Row::Heading("Tickbox".into(), None), z.side_heading());
        c.put(Row::Tasks, z.side_row());
        if v.tasks.newer {
            c.put(Row::Says(w("This Datebook can’t read its tasks").into()), z.side_row());
        }
    }
    if people {
        c.put(Row::Gap, 10.0);
        c.put(Row::Heading(w("Colleagues").into(), None), z.side_heading());
        for n in 0..v.others.list.all().len() {
            c.put(Row::Person(n), z.side_row());
        }
        c.put(Row::AddPerson, z.side_row());
    }
    c.put(Row::Gap, 10.0);
    lay_found(v);
}

fn lay_agenda(v: &mut Main) {
    let from = if v.shape == Shape::Strip { v.at() } else { v.today() };
    let items = v.between(from, plus(from, DAYS));
    let (z, waiting, known) = (sized(), v.side.asks.len(), v.knows(from));
    let a = &mut v.side.agenda;
    a.clear();
    a.items = items;
    a.high = 10.0;
    if waiting > 0 {
        a.put(Row::Asks(waiting), z.side_row());
        a.put(Row::Gap, 8.0);
    }
    for n in 0..DAYS {
        let day = plus(from, n);
        let of: Vec<usize> = (0..a.items.len()).filter(|i| (a.items[*i].h.first_day()..=a.items[*i].h.last_day()).contains(&day)).collect();
        if of.is_empty() && day != from {
            continue;
        }
        if n > 0 {
            a.put(Row::Gap, 10.0);
        }
        a.put(Row::Day(day), z.side_heading());
        if of.is_empty() && known {
            a.put(Row::Nothing, z.agenda_row());
        }
        a.put_day(day, &of);
    }
    a.put(Row::Gap, 10.0);
}

fn lay_day(v: &mut Main) {
    let day = v.at();
    let items = v.between(day, plus(day, 1));
    let (z, known) = (sized(), v.knows(day));
    let l = &mut v.side.of_day;
    l.clear();
    l.high = 8.0;
    l.items = items;
    l.put(Row::Day(day), z.side_heading());
    if l.items.is_empty() && known {
        l.put(Row::Nothing, z.agenda_row());
    }
    l.put_day(day, &(0..l.items.len()).collect::<Vec<_>>());
    l.put(Row::Gap, 10.0);
}

fn lay_month(v: &mut Main) {
    let month = small_month(v);
    let first = week_of(month, v.book.week_start());
    let after = month.checked_add(1.month()).unwrap_or(month);
    let weeks = (away(after, first) as usize).div_ceil(7);
    let items = v.events(first, plus(first, weeks as i64 * 7));
    let mut dots: Vec<Vec<Rgb>> = vec![Vec::new(); weeks * 7];
    for i in items.iter().filter(|i| draw::sure(&i.h) != Sure::No) {
        let (a, b) = (away(i.h.first_day(), first).max(0) as usize, away(i.h.last_day(), first));
        for of in dots.iter_mut().take((b.max(-1) + 1) as usize).skip(a) {
            for c in &i.h.colours {
                if of.len() < 3 && !of.contains(c) {
                    of.push(*c);
                }
            }
        }
    }
    let s = &mut v.side;
    (s.first, s.weeks, s.dots) = (Some(first), weeks, dots);
    s.rev += 1;
}

fn lay_found(v: &mut Main) {
    let (z, waits) = (sized(), v.late() && !v.whole());
    let Some(f) = &v.found else { return };
    let l = &mut v.side.found;
    l.clear();
    if f.asks {
        l.items = v.side.asks.iter().map(|a| a.item.clone()).collect();
        for (n, a) in v.side.asks.iter().enumerate() {
            l.put(Row::Ask(n), asks::high(a));
        }
        return;
    }
    l.items = f.to_come.iter().chain(&f.were).cloned().collect();
    l.high = 6.0;
    let n = f.to_come.len();
    for (from, list, name) in [(0, &f.to_come, w("To come")), (n, &f.were, w("Earlier"))] {
        if list.is_empty() {
            continue;
        }
        l.put(Row::Heading(name.into(), None), z.side_heading());
        for (i, item) in list.iter().enumerate() {
            l.put(Row::Event(from + i, item.h.first_day()), z.agenda_row() + z.agenda_second());
        }
        l.put(Row::Gap, 10.0);
    }
    if waits && !f.words.is_empty() {
        l.put(Row::Says(w("Loading…").into()), z.agenda_row());
    }
}

/// Laid out again when an answer comes in.
pub fn found(v: &mut Main) {
    lay_found(v);
}

/// The meeting that begins now, for the header.
pub fn next_meeting(v: &Main) -> Option<Item> {
    let now = v.now.timestamp().as_second();
    let near = |i: &&Item| {
        let start = i.h.start.timestamp().as_second();
        i.h.in_hours() && (start - SOON..start + LATE).contains(&now)
    };
    let all = v.side.soon.iter().filter(near).filter(|i| Main::sure_of(&i.h) < 3);
    all.min_by_key(|i| (Main::sure_of(&i.h), (i.h.start.timestamp().as_second() - now).abs())).cloned()
}

/// The next meeting with someone, or the next event with a time.
pub fn coming(v: &Main) -> Option<String> {
    if let Some(n) = &v.next {
        return Some(n.key.clone());
    }
    let all = v.events(v.today(), plus(v.today(), 60));
    let ahead: Vec<&Item> = all.iter().filter(|i| i.h.in_hours() && i.h.start > v.now).collect();
    let with = ahead.iter().find(|i| i.h.event.video.is_some() || i.h.event.others().next().is_some());
    with.or(ahead.first()).map(|i| i.key.clone())
}

/// What a row of the agenda says under the title.
fn second_line(i: &Item) -> Option<String> {
    if draw::sure(&i.h) == Sure::Waiting {
        return Some(w("Not answered yet").into());
    }
    i.h.event.place.lines().next().map(str::trim).filter(|p| !p.is_empty() && !p.starts_with("http")).map(str::to_owned)
}

pub fn reveal(v: &mut Main, key: &str, _: &mut Cx<Main>) {
    for a in [&v.side.agenda, &v.side.found] {
        if let Some((top, end)) = a.place(key) {
            a.scroll.reveal_span(px(top - 24.0), px(end));
        }
    }
}

/// Where a row of the agenda is in the window, for a card beside it.
pub fn place_of(v: &Main, key: &str) -> Option<Bounds<Pixels>> {
    let a = if v.found.is_some() { &v.side.found } else { &v.side.agenda };
    let (top, end) = a.place(key)?;
    let b = a.scroll.bounds();
    let r = Bounds { origin: point(b.left(), b.top() + a.scroll.offset().y + px(top)), size: size(b.size.width, px(end - top)) };
    r.intersects(&b).then(|| r.intersect(&b))
}

// The small month.

/// What the numbers of the weeks take, before the days. 0: the days need
/// all of the room.
fn weeks_wide(wide: f32) -> f32 {
    let z = sized();
    let column = z.wide(12.0) + 8.0;
    if (wide - column) / 7.0 >= z.grown(21.0, 1.5) { column } else { 0.0 }
}

/// A week's number: that of the day in the middle, as the header has it.
fn number(v: &Main, week: usize) -> Option<(Date, i8)> {
    let first = plus(v.side.first?, week as i64 * 7);
    Some((first, plus(first, 3).iso_week_date().week()))
}

/// Its height without the header.
fn days_high(v: &Main) -> f32 {
    sized().letters() + sized().day_row() * v.side.weeks as f32
}

fn paint_month(v: &Main, g: &mut Painter, b: Bounds<Pixels>, ground: Rgba) {
    olo_kit::review::own_grid(g, b);
    v.side.small.set(b);
    let p = theme::palette();
    let (z, s, today) = (sized(), &v.side, v.today());
    let Some(first) = s.first else { return };
    let month = small_month(v);
    let column = px(weeks_wide(f32::from(b.size.width)));
    let step = (b.size.width - column) / 7.0;
    let quiet = marks::quiet(&p, ground);
    let at = |n: usize| {
        let (x, y) = (b.left() + column + step * (n % 7) as f32, b.top() + px(z.letters() + z.day_row() * (n / 7) as f32));
        Bounds { origin: point(x, y), size: size(step, px(z.day_row())) }
    };
    for n in 0..7 {
        let name = words::weekday_letter(plus(first, n as i64));
        style::label(g, at(n).center().x, b.top() + px(z.letters() / 2.0 - 1.0), style::Align::Center, name, z.small(), marks::plain(), quiet);
    }
    // The band under the days in view, or under those dragged over.
    let shown: Vec<usize> = match (s.drag, v.shape) {
        (Some((a, b)), _) => (a.min(b)..=a.max(b)).collect(),
        (_, Shape::Month) => Vec::new(),
        (_, Shape::Year) => usize::try_from(away(v.at(), first)).ok().into_iter().collect(),
        (_, Shape::Strip) => (0..7).filter_map(|n| usize::try_from(away(plus(week_of(v.at(), v.book.week_start()), n), first)).ok()).collect(),
        _ => v.columns().iter().filter_map(|d| usize::try_from(away(*d, first)).ok()).collect(),
    };
    let shown: Vec<usize> = shown.into_iter().filter(|n| *n < s.weeks * 7).collect();
    let band = style::selection_ground(&p, ground, true);
    for run in shown.chunk_by(|a, b| a + 1 == *b && b % 7 != 0) {
        let r = Bounds::from_corners(at(run[0]).origin, at(run[run.len() - 1]).bottom_right());
        g.paint_quad(olo_kit::fill(style::snap(g, r), style::c(band)).corner_radii(px(5.0)));
    }
    // (The number and its dots stand together in the middle of the row.)
    let pill = z.grown(17.0, 1.25);
    let level = px((z.day_row() - pill - 5.0) / 2.0 + pill / 2.0 - 0.5);
    for n in (0..s.weeks).filter(|_| column > px(0.0)) {
        let Some((_, week)) = number(v, n) else { continue };
        let top = at(n * 7).top();
        let ink = if s.hover_week == Some(n) { style::c(p.panel_text) } else { marks::faint(&p, ground) };
        marks::beside(g, b.left() + column - px(4.0), top + level, style::Align::Right, week.to_string(), (z.small(), z.event()), marks::plain(), ink);
        let r = Bounds { origin: point(b.left(), top), size: size(column, px(z.day_row())) };
        g.agent(agent::Node::button(say!("Week {}", week), r));
    }
    for n in 0..s.weeks * 7 {
        let (d, r) = (plus(first, n as i64), at(n));
        let behind = if shown.contains(&n) { band } else { ground };
        let points = z.event();
        let middle = point(r.center().x, r.top() + level);
        let said = d.day().to_string();
        if d == today {
            marks::pill(g, middle, &said, (z.grown(21.0, 1.5), pill), points, marks::bold(), &p);
        } else {
            if s.hover == Some(n) {
                let r = style::snap_centred(g, middle, z.grown(21.0, 1.5), pill);
                let line = style::hairline(g);
                g.paint_quad(olo_kit::fill(r, style::c([0, 0, 0, 0])).corner_radii(r.size.height / 2.0).border_widths(line).border_color(quiet));
            }
            let ink = if d.month() != month.month() { marks::faint(&p, behind) } else { style::c(p.panel_text) };
            style::label(g, middle.x, middle.y, style::Align::Center, said, points, marks::plain(), ink);
        }
        if d.month() == month.month() {
            draw::dots(g, point(r.center().x, middle.y + px(pill / 2.0 + 3.0)), &s.dots[n], behind);
        }
        g.agent(agent::Node { role: "Button", name: Some(words::date_long(d, today).into()), bounds: r, enabled: true, clickable: true, selected: Some(shown.contains(&n)), ..Default::default() });
    }
}

/// The day of the small month under the pointer, when that shows.
pub fn date_at(v: &Main, at: Point<Pixels>) -> Option<Date> {
    day_at(v, at).zip(v.side.first).map(|(n, first)| plus(first, n as i64))
}

pub fn day_at(v: &Main, at: Point<Pixels>) -> Option<usize> {
    cell_at(v, at).and_then(|(week, day)| Some(week * 7 + day?))
}

/// The week under the pointer in the small month, and its day. No day: the
/// week's number.
fn cell_at(v: &Main, at: Point<Pixels>) -> Option<(usize, Option<usize>)> {
    if v.plan.is_some() {
        return None;
    }
    if !v.beside(v.wide) && !v.over {
        return None;
    }
    let b = v.side.small.get();
    let wide = f32::from(b.size.width);
    let column = weeks_wide(wide);
    let (x, y) = (f32::from(at.x - b.left()), (f32::from(at.y - b.top()) - sized().letters()) / sized().day_row());
    if !(0.0..wide).contains(&x) || y < 0.0 || y >= v.side.weeks as f32 {
        return None;
    }
    let day = (x >= column).then_some(((x - column) / ((wide - column) / 7.0)) as usize);
    Some((y as usize, day.map(|d| d.min(6))))
}

/// Turns the small month, and nothing else.
fn turn(v: &mut Main, by: i32, cx: &mut Cx<Main>) {
    let month = small_month(v);
    v.side.month = month.checked_add(by.months()).ok();
    lay_month(v);
    cx.invalidate();
}

/// The small month with its name and arrows. In the strip its header is
/// the window's.
pub fn small(v: &mut Main, named: bool, ground: Rgba, cx: &mut Cx<Main>) -> Element {
    let high = days_high(v);
    let key = move |v: &Main| style::key((v.side.rev, (v.side.hover, v.side.hover_week), v.side.drag, format!("{:?}", v.columns()), v.shape, v.day.map(|d| d.to_string()), v.wide.to_bits()));
    let days = olo_kit::view_canvas::<Main>(move |v, g, b| paint_month(v, g, b, ground)).key_by::<Main>(key).w_full().h(px(high));
    let days = div()
        .w_full()
        .child(days)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                v.side.drag = day_at(v, e.position).map(|n| (n, n));
                if let Some((week, None)) = cell_at(v, e.position)
                    && let Some((first, _)) = number(v, week)
                {
                    show_week(v, first, cx);
                }
                cx.invalidate();
            }),
        )
        .on_mouse_move(cx.listener(|v: &mut Main, e: &MouseMoveEvent, cx| {
            let over = cell_at(v, e.position);
            let (day, week) = (over.and_then(|(w, d)| Some(w * 7 + d?)), over.filter(|o| o.1.is_none()).map(|o| o.0));
            if (v.side.hover, v.side.hover_week) != (day, week) {
                (v.side.hover, v.side.hover_week) = (day, week);
                cx.invalidate();
            }
        }))
        .on_drag_move(cx.listener(|v: &mut Main, e: &MouseMoveEvent, cx| {
            if let (Some((from, to)), Some(n)) = (v.side.drag, day_at(v, e.position)) {
                // (Fourteen days are the most that show.)
                let n = n.clamp(from.saturating_sub(13), from + 13);
                if n != to {
                    v.side.drag = Some((from, n));
                    cx.invalidate();
                }
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(let_go))
        .on_mouse_up_out(MouseButton::Left, cx.listener(let_go))
        .on_hover(cx.listener(|v: &mut Main, over: &bool, cx| {
            if !over && (v.side.hover.take().is_some() | v.side.hover_week.take().is_some()) {
                cx.invalidate();
            }
        }));
    let mut col = div().w_full().flex_shrink_0().px(px(RIGHT)).pt(px(if named { 10.0 } else { 6.0 })).pb(px(8.0)).flex().flex_col();
    if named {
        let month = small_month(v);
        let name = if month.year() == v.today().year() { words::capital(&words::month(month)) } else { words::month_year(month) };
        let arrow = |id: &'static str, name, k, by: i32| tool(id, name, k, cx.listener(move |v: &mut Main, _: &ClickEvent, cx| turn(v, by, cx)));
        let head = div()
            .w_full()
            .h(px(HEADER))
            .mb(px(4.0))
            .pl(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .child(div().flex_1().min_w_0().child(StringView::new(name).size(sized().plain()).bold(true).cut(true)))
            .child(arrow("month-back", w("The Month Before"), Mark::Left, -1))
            .child(arrow("month-next", w("The Month After"), Mark::Right, 1));
        col = col.child(head);
    }
    col.child(days).into_element()
}

/// A click on a week's number shows that week.
fn show_week(v: &mut Main, first: Date, cx: &mut Cx<Main>) {
    v.command_later(format!("open-week:{first}"), cx);
    if !v.beside(v.wide) {
        v.over = false;
    }
}

fn let_go(v: &mut Main, _: &MouseUpEvent, cx: &mut Cx<Main>) {
    let Some((a, b)) = v.side.drag.take() else { return };
    let Some(first) = v.side.first else { return };
    let (a, b) = (a.min(b), a.max(b));
    let turned = v.side.month;
    let day = plus(first, a as i64);
    if a == b {
        v.go(Some(day), cx);
    } else {
        v.command_later(format!("days-shown:{day}+{}", b - a + 1), cx);
    }
    // (The month the person turned to stays while its days are in it.)
    if let Some(m) = turned.filter(|m| (m.year(), m.month()) == (day.year(), day.month())) {
        v.side.month = Some(m);
        lay_month(v);
    }
    if !v.beside(v.wide) {
        v.over = false;
    }
    cx.invalidate();
}

// The lists.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Which {
    Agenda,
    Calendars,
    Found,
    Day,
}

fn list(v: &Main, k: Which) -> &List {
    match k {
        Which::Agenda => &v.side.agenda,
        Which::Calendars => &v.side.calendars,
        Which::Found => &v.side.found,
        Which::Day => &v.side.of_day,
    }
}

fn list_mut(v: &mut Main, k: Which) -> &mut List {
    match k {
        Which::Agenda => &mut v.side.agenda,
        Which::Calendars => &mut v.side.calendars,
        Which::Found => &mut v.side.found,
        Which::Day => &mut v.side.of_day,
    }
}

/// The agenda's times, or its “all day” when that is longer.
fn time_wide() -> f32 {
    let z = sized();
    let word = style::text_width_app(&w("all day"), z.plain() - 1.0, &marks::plain()).ceil() + 5.0;
    z.agenda_time().max(word.min(z.agenda_time() * 1.6))
}

fn paint_event(v: &Main, g: &mut Painter, r: Bounds<Pixels>, i: &Item, day: Date, (hover, found): (bool, bool), ground: Rgba) {
    let p = theme::palette();
    let z = sized();
    let on = v.is_on(i);
    let mut ground = ground;
    if on || hover {
        ground = if on { style::selection_ground(&p, ground, true) } else { olo_theme::mix(ground, p.panel_text, 0.05) };
        style::fill_rect(g, style::snap(g, r), style::c(ground));
    }
    let (over, sure) = (i.h.is_over(&v.now) && !found, draw::sure(&i.h));
    let quiet = marks::quiet(&p, ground);
    let ink = if over || sure == Sure::No { quiet } else { style::c(p.panel_text) };
    let own = draw::colour(i.h.colours.first().copied().unwrap_or([128; 3]), ground);
    let edge = style::c(if over { olo_theme::mix(ground, own, 0.5) } else { own });
    let cy = r.top() + px(z.agenda_row() / 2.0);
    let mut x = r.left() + px(LEFT);
    if !found {
        let when = if i.h.all_day || i.h.first_day() < day { w("all day").to_string() } else { words::hour(i.h.start.time()) };
        let on = style::baseline_at(g, cy, z.plain());
        style::label_on_baseline_fit(g, x, on, style::Align::Left, when, z.plain() - 1.0, marks::plain(), quiet, px(time_wide() - 4.0));
        x += px(time_wide());
    }
    let bar = style::snap(g, Bounds { origin: point(x, r.top() + px(4.0)), size: size(px(3.0), r.size.height - px(8.0)) });
    if i.h.event.kind == Kind::Task {
        marks::task(g, point(x + px(1.5), marks::level(g, cy, z.plain())), edge);
    } else if sure == Sure::Waiting {
        let line = px(marks::whole(g, 1.0));
        g.paint_quad(olo_kit::fill(bar, style::c([0, 0, 0, 0])).corner_radii(px(1.5)).border_widths(line).border_color(edge));
    } else if i.h.colours.len() > 1 && !over {
        let part = bar.size.height / i.h.colours.len() as f32;
        for (n, c) in i.h.colours.iter().enumerate() {
            let b = Bounds { origin: point(bar.left(), bar.top() + part * n as f32), size: size(bar.size.width, part) };
            g.paint_quad(olo_kit::fill(style::snap(g, b), style::c(draw::colour(*c, ground))));
        }
    } else {
        g.paint_quad(olo_kit::fill(bar, edge).corner_radii(px(1.5)));
    }
    x += px(11.0);
    let room = r.right() - px(RIGHT) - x;
    let title = draw::named(&i.h, v.state(i));
    let at = style::label_fit(g, x, cy, style::Align::Left, title.clone(), z.plain(), marks::plain(), ink, room);
    if sure == Sure::No {
        style::hline(g, at.left(), at.right(), at.center().y, ink);
    }
    if style::text_width_app(&title, z.plain(), &marks::plain()) > f32::from(room) {
        olo_kit::cut::note(g, title.clone().into(), r);
    }
    let second = if found { Some(found_line(v, i)) } else { second_line(i) };
    if let Some(s) = second {
        let y = cy + px(z.agenda_second());
        style::label_fit(g, x, y, style::Align::Left, s, z.small(), marks::plain(), quiet, room);
    }
    g.agent(agent::Node { role: "ListItem", name: Some(title.into()), value: Some(draw::said(&i.h, v.state(i), &v.now).into()), bounds: r, enabled: true, clickable: true, selected: Some(on), ..Default::default() });
}

/// “Fri 15 January 2027, 14:00”.
pub fn found_line(v: &Main, i: &Item) -> String {
    let d = i.h.first_day();
    let day = format!("{} {}", words::weekday_short(d), words::date(d, v.today()));
    if i.h.all_day { day } else { say!("{}, {}", day, words::time(i.h.start.time())) }
}

fn paint_list(v: &Main, g: &mut Painter, b: Bounds<Pixels>, k: Which, ground: Rgba) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (z, l) = (sized(), list(v, k));
    let quiet = marks::quiet(&p, ground);
    let caps = |g: &mut Painter, r: Bounds<Pixels>, said: String, name: String| {
        let at = style::label_fit(g, r.left() + px(LEFT), r.center().y, style::Align::Left, said, z.small(), marks::bold(), quiet, r.size.width - px(LEFT + RIGHT));
        g.agent(agent::Node { role: "Heading", name: Some(name.into()), bounds: at, enabled: true, ..Default::default() });
    };
    for (n, (row, y)) in l.rows.iter().enumerate() {
        let row_n = n;
        let r = Bounds { origin: point(b.left(), b.top() + px(*y)), size: size(b.size.width, px(l.end(n) - y)) };
        let hover = l.hover.is_some_and(|h| h.0 == n);
        match row {
            Row::Day(d) => {
                let said = words::day_heading(*d, v.today());
                caps(g, r, said.to_uppercase(), said);
            }
            // (An address in capitals reads as another address, and so does
            // the name that someone signs in with.)
            Row::Heading(name, of) => caps(g, r, if name.contains('@') || of.as_ref().is_some_and(|k| *name == login(k) || *name == title(k)) { name.clone() } else { name.to_uppercase() }, name.clone()),
            Row::Event(i, day) => paint_event(v, g, r, &l.items[*i], *day, (hover, k == Which::Found), ground),
            Row::Labels(all, day) => {
                for (n, of) in all.iter().enumerate() {
                    let i = &l.items[of.of];
                    let at = Bounds { origin: r.origin + point(px(of.at.0), px(of.at.1)), size: size(px(of.wide), px(z.bar())) };
                    let s = draw::State { hover: l.hover == Some((row_n, n)), ..v.state(i) };
                    let to = draw::Place { at, shown: 1.0, fades: false, was: None, over: false, stands: Some((at, b)) };
                    draw::bar(g, to, &i.h, s, (goes_on(&i.h, *day), false), ground, &v.now, &p);
                }
            }
            Row::Ask(i) => asks::paint(v, g, r, &v.side.asks[*i], (LEFT, RIGHT), hover, ground),
            Row::Asks(n) => {
                if hover {
                    style::fill_rect(g, style::snap(g, r), style::c(olo_theme::mix(ground, p.panel_text, 0.05)));
                }
                let (cy, said) = (r.center().y, asks::said(*n));
                marks::ring(g, point(r.left() + px(LEFT + 6.0), marks::level(g, cy, z.plain())), 9.0, style::c(p.control_highlight));
                let end = r.right() - px(RIGHT);
                marks::mark_of(g, Mark::Right, point(end - px(4.0), marks::level(g, cy, z.plain())), 10.0, quiet);
                let x = r.left() + px(LEFT + 21.0);
                style::label_fit(g, x, cy, style::Align::Left, said.clone(), z.plain(), marks::plain(), style::c(p.panel_text), end - px(14.0) - x);
                g.agent(agent::Node::button(said, r));
            }
            Row::Nothing | Row::Says(_) => {
                let said = if let Row::Says(s) = row { s.clone() } else { w("Nothing planned").into() };
                let at = style::label_fit(g, r.left() + px(LEFT), r.center().y, style::Align::Left, said.clone(), z.plain(), marks::plain(), quiet, r.size.width - px(LEFT + RIGHT));
                g.agent(agent::Node::label(said, at));
            }
            Row::Calendar(id) => {
                let Some(c) = v.book.calendar(id) else { continue };
                let on = v.shows(c);
                if hover {
                    style::fill_rect(g, style::snap(g, r), style::c(olo_theme::mix(ground, p.panel_text, 0.05)));
                }
                let name = v.calendar_name(c);
                let cy = r.center().y;
                marks::square(g, point(r.left() + px(LEFT + 6.0), marks::level(g, cy, z.plain())), draw::colour(c.colour, ground), on);
                let mut end = r.right() - px(RIGHT);
                // (Busy times only: a lock says why there are no titles.)
                if c.access == Access::Busy {
                    marks::mark_of(g, Mark::Lock, point(end - px(6.0), cy), 12.0, quiet);
                    end -= px(18.0);
                }
                let x = r.left() + px(LEFT + 21.0);
                let ink = if on { style::c(p.panel_text) } else { quiet };
                style::label_fit(g, x, cy, style::Align::Left, name.clone(), z.plain(), marks::plain(), ink, end - x);
                if style::text_width_app(&name, z.plain(), &marks::plain()) > f32::from(end - x) {
                    olo_kit::cut::note(g, name.clone().into(), r);
                }
                g.agent(agent::Node { role: "CheckBox", name: Some(name.into()), bounds: r, enabled: true, clickable: true, checked: Some(on), ..Default::default() });
            }
            Row::Tasks => {
                if hover {
                    style::fill_rect(g, style::snap(g, r), style::c(olo_theme::mix(ground, p.panel_text, 0.05)));
                }
                let (on, cy, name) = (v.settings.tasks, r.center().y, w("Tasks"));
                marks::square(g, point(r.left() + px(LEFT + 6.0), marks::level(g, cy, z.plain())), draw::colour([0x7a, 0x80, 0x88], ground), on);
                style::label(g, r.left() + px(LEFT + 21.0), cy, style::Align::Left, name.clone(), z.plain(), marks::plain(), if on { style::c(p.panel_text) } else { quiet });
                g.agent(agent::Node { role: "CheckBox", name: Some(name), bounds: r, enabled: true, clickable: true, checked: Some(on), ..Default::default() });
            }
            Row::Person(n) => {
                if hover {
                    style::fill_rect(g, style::snap(g, r), style::c(olo_theme::mix(ground, p.panel_text, 0.05)));
                }
                others::paint_row(v, g, r, *n, (LEFT, RIGHT), ground, &p);
            }
            Row::AddPerson => {
                let (cy, ink) = (r.center().y, if hover { style::c(p.panel_text) } else { quiet });
                marks::mark_of(g, Mark::Plus, point(r.left() + px(LEFT + 6.0), cy), 12.0, ink);
                let at = style::label_fit(g, r.left() + px(LEFT + 21.0), cy, style::Align::Left, w("Add a Colleague"), z.plain(), marks::plain(), ink, r.size.width - px(LEFT + RIGHT + 21.0));
                g.agent(agent::Node::button(w("Add a Colleague"), at));
            }
            Row::Gap => {}
        }
    }
}

fn drawn(v: &Main, k: Which) -> u64 {
    let l = list(v, k);
    let hover = l.hover.filter(|(n, _)| matches!(l.rows.get(*n), Some((Row::Event(..) | Row::Labels(..) | Row::Ask(_) | Row::Asks(_) | Row::Calendar(_) | Row::Tasks | Row::Person(_) | Row::AddPerson, _))));
    style::key((l.rev, hover, &v.on, v.card.is_some(), v.sets.write()))
}

/// One of the lists, scrolled.
fn rows(v: &mut Main, k: Which, wide: f32, ground: Rgba, cx: &mut Cx<Main>) -> Element {
    // (Its labels are as wide as it lets them.)
    if list(v, k).wide != wide {
        list_mut(v, k).wide = wide;
        match k {
            Which::Agenda => lay_agenda(v),
            Which::Day => lay_day(v),
            Which::Calendars | Which::Found => {}
        }
    }
    let l = list(v, k);
    let rows = olo_kit::view_canvas::<Main>(move |v, g, b| paint_list(v, g, b, k, ground)).key_by::<Main>(move |v| drawn(v, k)).absolute().inset_0();
    let inner = div()
        .relative()
        .w_full()
        .h(px(l.high))
        .min_h_full()
        .child(rows)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                let Some(at) = list(v, k).at(e.position) else {
                    v.close_card(cx);
                    return cx.invalidate();
                };
                if let Some(key) = list(v, k).event_at(at).map(|i| i.key.clone()) {
                    v.open_lit(&key, cx);
                    if !v.beside(v.wide) && v.shape != Shape::Strip {
                        v.over = false;
                    }
                    return cx.invalidate();
                }
                match list(v, k).rows[at.0].0.clone() {
                    Row::Day(d) => v.go(Some(d), cx),
                    Row::Asks(_) => v.command_later("asked".into(), cx),
                    Row::Calendar(id) => v.command_later(format!("calendar:{}", id.key()), cx),
                    Row::Person(n) => {
                        if let Some(c) = v.others.list.all().get(n) {
                            v.command_later(format!("colleague:{}", c.address), cx);
                        }
                    }
                    Row::AddPerson => v.command_later("colleague".into(), cx),
                    Row::Tasks => v.command_later("tasks".into(), cx),
                    _ => {
                        v.close_card(cx);
                    }
                }
                cx.invalidate();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                let Some(at) = list(v, k).at(e.position) else { return };
                if let Some(key) = list(v, k).event_at(at).map(|i| i.key.clone()) {
                    return v.event_menu(&key, e.position, cx);
                }
                match list(v, k).rows[at.0].0.clone() {
                    Row::Calendar(id) => v.calendar_menu(&id, e.position, cx),
                    Row::Person(n) => {
                        if let Some(menu) = v.others.list.all().get(n).and_then(|c| others::menu(v, &c.address)) {
                            v.menu_at(menu, e.position, cx);
                        }
                    }
                    Row::Heading(name, Some(address)) => {
                        let menu = Menu::new(name).item(w("Rename…"), format!("rename-account:{address}")).english("Rename…").item(w("Accounts…"), "accounts").english("Accounts…");
                        v.menu_at(menu, e.position, cx);
                    }
                    _ => {}
                }
            }),
        )
        .on_mouse_move(cx.listener(move |v: &mut Main, e: &MouseMoveEvent, cx| {
            let l = list_mut(v, k);
            let over = l.at(e.position);
            if l.hover != over {
                l.hover = over;
                cx.invalidate();
            }
        }))
        .on_hover(cx.listener(move |v: &mut Main, over: &bool, cx| {
            if !over && list_mut(v, k).hover.take().is_some() {
                cx.invalidate();
            }
        }));
    let tops: Vec<(usize, f32)> = list(v, k).rows.iter().filter_map(|(r, y)| if let Row::Ask(n) = r { Some((*n, *y)) } else { None }).collect();
    let over: Vec<Element> = tops.into_iter().map(|(n, y)| asks::buttons(v, &v.side.asks[n], y, LEFT, cx)).collect();
    ScrollView::new(&list(v, k).scroll).border(false).auto_hide(true).background(ground).child(inner.children(over)).into_element()
}

/// The two tabs: words, the chosen one with a line under it.
fn tabs(v: &Main, cx: &mut Cx<Main>) -> Element {
    let on = v.settings.calendars;
    let names = [w("Agenda"), w("Calendars")];
    let wide: Vec<f32> = names.iter().map(|n| style::text_width_app(n, sized().plain(), &marks::bold()).ceil()).collect();
    let tab = |n: usize| {
        let (name, chosen) = (names[n].clone(), (n == 1) == on);
        let said = name.clone();
        olo_kit::widgets::control(if n == 0 { "agenda" } else { "calendars" }, wide[n], TABS, move |g, b, s| {
            let p = theme::palette();
            let ink = if chosen || s.hovered { style::c(p.panel_text) } else { style::secondary_text(&p) };
            style::label(g, b.left(), b.center().y - px(1.0), style::Align::Left, said.clone(), sized().plain(), if chosen { marks::bold() } else { marks::plain() }, ink);
            if chosen {
                let r = Bounds { origin: point(b.left(), b.bottom() - px(2.0)), size: size(b.size.width, px(2.0)) };
                style::fill_rect(g, style::snap(g, r), style::c(p.control_highlight));
            }
            if s.focused {
                style::frame_rect(g, style::snap(g, b), style::c(p.control_highlight));
            }
        })
        .look((chosen, sized().text()))
        .focusable()
        .agent("Tab", name, Some(chosen))
        .on_click(does(cx, if n == 0 { "tab:agenda" } else { "tab:calendars" }))
    };
    let line = canvas(|g, b| style::hline_above(g, b.left(), b.right(), b.bottom(), sidebar::edge(&theme::palette()))).paint_key(5).absolute().inset_0();
    div().relative().w_full().h(px(TABS)).flex_shrink_0().px(px(LEFT)).flex().flex_row().gap(px(16.0)).child(line).child(tab(0)).child(tab(1)).into_element()
}

/// The set in use, over the calendars.
fn set_field(v: &Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let all = v.sets.all(&v.book);
    let at = all.iter().position(|s| *s == v.sets.now).unwrap_or(0);
    let field = MenuField::new("set", all.iter().map(|s| v.set_name(s).into()).collect(), at)
        .name(w("Calendars shown"))
        .width(wide - LEFT - RIGHT)
        .on_change(cx.listener(|v: &mut Main, n: &usize, cx| v.command_later(format!("set:{}", n + 1), cx)));
    div().w_full().flex_shrink_0().pl(px(LEFT)).pr(px(RIGHT)).pt(px(10.0)).pb(px(6.0)).child(field).into_element()
}

/// The agenda without the sidebar round it.
pub fn agenda(v: &mut Main, ground: Rgba, cx: &mut Cx<Main>) -> Element {
    rows(v, Which::Agenda, v.wide, ground, cx)
}

/// The list beside the one day in the hours: that day's events, with
/// their places and who is there.
pub fn day_list(v: &mut Main, wide: f32, ground: Rgba, cx: &mut Cx<Main>) -> Element {
    rows(v, Which::Day, wide, ground, cx)
}

/// The field and what it found.
pub fn finding(v: &mut Main, ground: Rgba, cx: &mut Cx<Main>) -> Element {
    // (Without a sidebar it stands under the header's own buttons.)
    let side = if v.covered() { m::WINDOW_INSET } else { RIGHT };
    let field = div()
        .capture_key_down(cx.listener(|v: &mut Main, e: &KeyDownEvent, cx| crate::view::search_key(v, e, cx)))
        .w_full()
        .flex_shrink_0()
        .px(px(side))
        .py(px(m::STACK))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(m::TIGHT))
        .child(div().flex_1().min_w_0().child(olo_kit::widgets::TextControl::new(cx, v.search.read(cx).field())))
        .child(tool("stop-finding", w("Stop Finding"), Mark::Cross, does(cx, "stop-finding")));
    let Some(f) = &v.found else { return div().into_element() };
    if f.asks {
        let inner = if v.side.asks.is_empty() {
            EmptyState::new(w("Everything is answered")).detail(w("New invitations come here.")).compact(true).into_element()
        } else {
            rows(v, Which::Found, 0.0, ground, cx)
        };
        return div().size_full().flex().flex_col().child(asks::head(side, LEFT, cx)).child(div().flex_1().min_h_0().child(inner)).into_element();
    }
    let none = f.done && f.listed().next().is_none();
    let inner = if none && !f.words.is_empty() {
        let words = f.words.clone();
        EmptyState::new(w("Nothing found")).detail(say!("No event has “{}”.", words)).compact(true).into_element()
    } else if f.words.is_empty() {
        EmptyState::new(w("Find an event")).detail(w("By its title, place, guests or notes, in all calendars.")).compact(true).into_element()
    } else {
        rows(v, Which::Found, 0.0, ground, cx)
    };
    div().size_full().flex().flex_col().children((!crate::view::has_field(v, v.wide)).then_some(field)).child(div().flex_1().min_h_0().child(inner)).into_element()
}

/// What was found, at the right of the days, while the sidebar is hidden.
pub fn found_list(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let ground = sidebar::row_behind(&p, false, false);
    let edge = canvas(|g, b| style::vline(g, b.left(), b.top(), b.bottom(), sidebar::edge(&theme::palette()))).paint_key(12).absolute().inset_0();
    let scale = olo_kit::scale_factor();
    let inner = div().size_full().pl(px(style::line_pixels(scale) / scale)).child(finding(v, ground, cx));
    div().relative().w(px(wide)).flex_shrink_0().h_full().bg(sidebar::ground(&p)).child(inner).child(edge).into_element()
}

pub fn view(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let ground = sidebar::row_behind(&p, false, false);
    let edge = canvas(|g, b| style::vline_left_of(g, b.right(), b.top(), b.bottom(), sidebar::edge(&theme::palette()))).paint_key(3).absolute().inset_0();
    // (Exactly the line's width: at 1.75× that is less than a point.)
    let scale = olo_kit::scale_factor();
    let mut col = div().size_full().flex().flex_col().pr(px(style::line_pixels(scale) / scale));
    if v.found.is_some() {
        col = col.child(finding(v, ground, cx));
    } else {
        // (A low window has room for the month or for the list.)
        let month = days_high(v) + HEADER + 22.0;
        if v.high - month - TABS >= LIST {
            col = col.child(small(v, true, ground, cx));
        } else {
            col = col.child(div().h(px(m::TIGHT)).flex_shrink_0());
        }
        col = col.child(tabs(v, cx));
        if v.settings.calendars {
            col = col.child(set_field(v, wide - 1.0, cx)).child(div().flex_1().min_h_0().child(rows(v, Which::Calendars, wide, ground, cx)));
        } else {
            col = col.child(div().flex_1().min_h_0().child(rows(v, Which::Agenda, wide - 1.0, ground, cx)));
        }
    }
    div().relative().size_full().bg(sidebar::ground(&p)).child(col).child(edge).into_element()
}

/// The agenda begins at its first row again.
pub fn to_top(v: &Main, cx: &mut Cx<Main>) {
    v.side.agenda.scroll.set_offset(cx, point(px(0.0), px(0.0)));
}
