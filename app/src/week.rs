//! The hours: one day or several beside each other, with the events of
//! whole days above them.

use std::cell::Cell;

use datebook_core::{
    Id,
    days::midnight,
    layout::{self, Place},
    sync::Why,
};
use jiff::{
    Zoned,
    civil::{Date, Time},
};
use olo_kit::{
    Bounds, ContentMask, CursorStyle, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, Painter, ParentElement as _, PinchEvent, Pixels, Point, ScrollHandle,
    ScrollWheelEvent, Styled as _, TouchPhase, agent, canvas, div, point, px, size, style, theme,
    widgets::{SCROLL_BAR, ScrollView},
};
use olo_theme::{Palette, Rgba, mix};

use crate::{
    acts::Touch,
    drag::{self, At, End},
    draw, marks,
    motion::{self, Answers, Drift, Flight, Piece},
    others::{self, is_theirs},
    plan, say,
    sizes::{Sizes, sized},
    win::{Item, Main},
    words::{self, count, plus, w},
};

/// The least width of the column of hours.
const GUTTER: f32 = 52.0;
/// How many rows the events of whole days take, before “3 more”.
const MOST: usize = 4;
/// The least width of a day, and of one when more than a week was asked
/// for.
const LEAST: f32 = 80.0;
const LEAST_OF_MANY: f32 = 54.0;
/// An event over another begins this much further right.
const STEP_IN: f32 = 8.0;
const DAY: i32 = 24 * 60;
/// The lowest an event is drawn.
const LOWEST: f32 = 14.0;

/// A column: a day, with Side by Side one account's part of it, or while a
/// time is found or colleagues show someone's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Col {
    pub day: Date,
    pub account: Option<Id>,
    /// By their place among those who show.
    pub who: Option<usize>,
}

impl Col {
    /// One of several of the same day.
    fn part(&self) -> bool {
        self.account.is_some() || self.who.is_some()
    }
}

/// An event above the hours: its row, and the columns it runs over.
#[derive(Debug, Clone, Copy)]
struct Bar {
    item: usize,
    col: usize,
    span: usize,
    row: usize,
    before: bool,
    after: bool,
}

/// An event in the hours, or its part in one day, in minutes.
#[derive(Debug, Clone, Copy)]
struct Slab {
    item: usize,
    col: usize,
    from: i32,
    to: i32,
    /// Where the next one below it begins, for one that is lower than its
    /// words.
    room: i32,
    /// Where another lies over it.
    clear: Option<i32>,
    place: Place,
}

/// A colleague's busy time in their lane of a day.
#[derive(Debug, Clone, Copy)]
struct Lane {
    col: usize,
    who: usize,
    /// By its place in their times.
    busy: usize,
    from: i32,
    to: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Item(usize),
    More(usize),
    Name(usize),
    Empty(usize),
}

/// The days that show, and where everything in them goes.
#[derive(Default)]
struct Lay {
    wide: f32,
    cols: Vec<Col>,
    items: Vec<Item>,
    bars: Vec<Bar>,
    slabs: Vec<Slab>,
    lanes: Vec<Lane>,
    /// How many colleagues have a lane.
    aside: usize,
    rows: usize,
}

/// How a piece of an event is drawn.
#[derive(Debug, Clone, Copy)]
enum What {
    Bar(Bar),
    Slab(Slab),
}

/// Days that slide past, pushed out by those that come.
struct Slide {
    /// So many columns to the right of where they stand the days are.
    off: Drift,
    /// The days that go, and how many columns right of the new ones they
    /// stand. The last that went is first.
    past: Vec<(f32, Lay)>,
}

/// Hours on their way to another height, or up and down to where an event
/// is.
struct Roll {
    way: Drift,
    /// How high an hour was, and where the first one began, from the top of
    /// what shows of them.
    hour: f32,
    top: f32,
}

/// Days as they are drawn: so many columns to the right, and which of the
/// columns of the window they are seen in.
struct Sheet<'a> {
    lay: &'a Lay,
    at: f32,
    from: f32,
    to: f32,
    /// They stay.
    live: bool,
}

#[derive(Default)]
pub struct State {
    /// The width of the hours with their gutter and the scroll bar.
    pub wide: f32,
    lay: Lay,
    flight: Option<Flight<What>>,
    slide: Option<Slide>,
    /// How high the head is, when that changes.
    head: Option<Drift>,
    roll: Option<Roll>,
    answers: Option<Answers>,
    /// Where the pointer is, while it is over the days.
    pub pointer: Option<Point<Pixels>>,
    /// Goes up whenever anything of this changed.
    rev: u64,
    pub hover: Option<Hit>,
    scroll: ScrollHandle,
    /// Where it is about to scroll to, once it is laid out.
    pending: Cell<Option<f32>>,
    /// The hours were put where they begin.
    pub placed: bool,
    /// Nobody scrolled since then.
    begun: Cell<bool>,
    /// Where the hours were at the last scroll.
    last: Cell<f32>,
    /// Events of an account's first round were still on their way.
    filling: bool,
    /// What a swipe has moved so far of the way to the next day.
    swiped: f32,
    /// The pointer is on an end of an event that can be drawn out.
    edge: Option<CursorStyle>,
}

/// How many of `wanted` days fit in this width.
pub fn fitting(wide: f32, wanted: usize) -> usize {
    let room = wide - GUTTER - SCROLL_BAR;
    let least = |n: usize| sized().wide(if n > 7 { LEAST_OF_MANY } else { LEAST });
    [wanted, 7, 3].into_iter().find(|n| wide == 0.0 || *n <= wanted && room >= least(*n) * *n as f32).unwrap_or(1)
}

fn minute(z: &Zoned) -> i32 {
    z.hour() as i32 * 60 + z.minute() as i32
}

/// Works out where everything goes.
pub fn lay(v: &mut Main) {
    if v.plan.is_some() {
        let (cols, items, of) = plan::columns(v);
        return arrange(v, cols, items, |_, n, col| of[n].is_none_or(|w| col.who == Some(w)));
    }
    let days = v.columns();
    let (Some(first), Some(last)) = (days.first().copied(), days.last().copied()) else { return };
    let mut items = v.between(first, plus(last, 1));
    // (With hidden weekends some days between are left out.)
    items.retain(|i| days.iter().any(|d| (i.h.first_day()..=i.h.last_day()).contains(d)));
    let who = others::shown(v).len();
    if who > 0 && days.len() == 1 {
        // (One day: a column for each of them.)
        let cols = (0..who).map(|n| Col { day: first, account: None, who: Some(n) }).collect();
        let mut of = vec![0; items.len()];
        for (n, item) in others::items(v, first) {
            items.push(item);
            of.push(n);
        }
        return arrange(v, cols, items, |_, n, c| c.who == Some(of[n]));
    }
    let accounts: Vec<Id> = v.book.accounts.iter().filter(|a| v.book.of(&a.account.address).iter().any(|c| v.shows(c))).map(|a| Id::from(a.account.address.as_str())).collect();
    let apart = v.settings.side_by_side && days.len() == 1 && accounts.len() > 1;
    let first_one = accounts.first().cloned();
    let cols: Vec<Col> = if apart { accounts.into_iter().map(|a| Col { day: first, account: Some(a), who: None }).collect() } else { days.into_iter().map(|day| Col { day, account: None, who: None }).collect() };
    // (Tasks are in no account of Google's. They stand in the first column.)
    arrange(v, cols, items, |i, _, c| c.account.as_ref().is_none_or(|a| i.h.copies().any(|e| e.calendar.account == *a) || crate::tasks::is(i) && c.account == first_one));
}

/// Puts the items in the columns that `mine` says they are in.
fn arrange(v: &mut Main, cols: Vec<Col>, items: Vec<Item>, mine: impl Fn(&Item, usize, &Col) -> bool) {
    let mut bars = Vec::new();
    let mut slabs = Vec::new();
    for (n, i) in items.iter().enumerate() {
        let (from, to) = (i.h.first_day(), i.h.last_day());
        let has: Vec<usize> = (0..cols.len()).filter(|c| (from..=to).contains(&cols[*c].day) && mine(i, n, &cols[*c])).collect();
        if i.h.in_hours() {
            for col in has {
                let day = cols[col].day;
                let a = if i.h.start.date() < day { 0 } else { minute(&i.h.start) };
                let b = if i.h.end.date() > day { DAY } else { minute(&i.h.end) };
                slabs.push(Slab { item: n, col, from: a, to: b.max(a), room: DAY, clear: None, place: Place { column: 0, columns: 1, span: 1, depth: 0 } });
            }
            continue;
        }
        // (Columns beside each other are one bar.)
        for run in has.chunk_by(|a, b| a + 1 == *b) {
            let (a, b) = (run[0], run[run.len() - 1]);
            bars.push(Bar { item: n, col: a, span: run.len(), row: 0, before: from < cols[a].day, after: to > cols[b].day });
        }
    }
    bars.sort_by_key(|b| (b.col, std::cmp::Reverse(b.span), b.item));
    let spans: Vec<(i32, i32)> = bars.iter().map(|b| (b.col as i32, (b.col + b.span - 1) as i32)).collect();
    for (b, row) in bars.iter_mut().zip(layout::rows(&spans)) {
        b.row = row;
    }

    // Side by side, or over each other.
    let title = sized().title_minutes();
    let mut done: Vec<Slab> = Vec::with_capacity(slabs.len());
    for col in 0..cols.len() {
        let mut day: Vec<Slab> = slabs.iter().filter(|s| s.col == col).copied().collect();
        day.sort_by_key(|s| (s.from, -s.to));
        // (An event without a length takes a quarter of an hour.)
        let times: Vec<(i32, i32)> = day.iter().map(|s| (s.from, s.to.max(s.from + 15))).collect();
        for (s, place) in day.iter_mut().zip(layout::columns(&times, title)) {
            s.place = place;
        }
        for n in 0..day.len() {
            let beside = |a: &Place, b: &Place| {
                // (Both in parts of the whole width.)
                let (al, ar) = (a.column * b.columns, (a.column + a.span) * b.columns);
                let (bl, br) = (b.column * a.columns, (b.column + b.span) * a.columns);
                ar <= bl || br <= al
            };
            let others = || day.iter().enumerate().filter(|(m, o)| *m != n && !beside(&day[n].place, &o.place)).map(|(_, o)| o);
            let room = others().filter(|o| o.from >= times[n].1.min(day[n].to.max(day[n].from + 1))).map(|o| o.from).min().unwrap_or(DAY);
            let clear = others().filter(|o| o.place.depth > day[n].place.depth && o.from > day[n].from && o.from < day[n].to).map(|o| o.from).min();
            (day[n].room, day[n].clear) = (room, clear);
        }
        done.extend(day);
    }
    let (aside, lanes) = lanes(v, &cols);
    let rows = bars.iter().map(|b| b.row + 1).max().unwrap_or(0);
    let new = Lay { wide: v.week.wide, cols, items, bars, slabs: done, lanes, aside, rows };
    let turned = std::mem::take(&mut v.turned);
    let (moves, here) = (motion::moves(), v.here.is() && v.drag.is_none());
    let gutter = gutters(v).0;
    let old = std::mem::replace(&mut v.week.lay, new);
    let no = v.said_no(&old.items, &v.week.lay.items);
    let c = &mut v.week;
    c.rev += 1;
    c.hover = None;
    if !moves || old.cols.is_empty() || old.wide != c.wide {
        (c.flight, c.slide, c.head, c.roll, c.answers) = (None, None, None, None, None);
        return;
    }
    let (was, high) = (motion::at(c.head.as_ref(), old.head_high()), c.lay.head_high());
    if old.cols == c.lay.cols {
        let hour = sized().hour();
        let (from, to) = (old.pieces(gutter, hour), c.lay.pieces(gutter, hour));
        c.flight = Flight::on(c.flight.take(), (&old.items, &from), (&c.lay.items, &to), &v.same, &no, here, |_| true);
        c.answers = Answers::on(c.answers.take(), &old.items, &c.lay.items, &v.same, here);
        if c.flight.is_some() {
            // (Its places are those in hours of this height.)
            c.roll.take_if(|r| r.hour != hour);
        }
        if old.head_high() != high {
            c.head = here.then(|| Drift::from(was));
        }
        return;
    }
    (c.flight, c.answers) = (None, None);
    c.slide = passed(&old.cols, &c.lay.cols).filter(|_| turned).and_then(|by| Slide::on(c.slide.take(), old, by));
    c.head = c.slide.as_ref().filter(|_| was != high).map(|_| Drift::from(was));
}

/// How many columns the window goes on from the old days to the new ones,
/// back when below zero. None: they are too far apart to see one from the
/// other, or aren't the same kind of columns.
fn passed(old: &[Col], new: &[Col]) -> Option<i32> {
    let (a, b) = (old.first()?.day, new.first()?.day);
    if a == b || old.len() != new.len() || !old.iter().zip(new).all(|(a, b)| (&a.account, a.who) == (&b.account, b.who)) {
        return None;
    }
    let n = new.len() as i32;
    let on = |first: &[Col], then: &[Col]| {
        let day = then[0].day;
        if let Some(n) = first.iter().position(|c| c.day == day) {
            return Some(n as i32);
        }
        // (A weekend that is hidden lies between.)
        let gap = words::away(day, first[first.len() - 1].day);
        (gap <= if n == 1 || first[0].part() { 1 } else { 3 }).then_some(n)
    };
    if b > a { on(old, new) } else { on(new, old).map(|n| -n) }
}

impl Slide {
    /// Goes `by` columns on from the days that stood there, which may be on
    /// their way themselves.
    fn on(way: Option<Slide>, old: Lay, by: i32) -> Option<Slide> {
        let (n, by) = (old.cols.len() as f32, by as f32);
        let (off, past) = way.map_or((0.0, Vec::new()), |s| (s.off.at(0.0), s.past));
        let from = off + by;
        // (Nobody can follow more.)
        if from.abs() > 3.0 * n {
            return None;
        }
        let mut all = vec![(-by, old)];
        all.extend(past.into_iter().map(|(at, l)| (at - by, l)));
        // (Those that go by no more are let go.)
        all.retain(|(at, _)| at + from.max(0.0) > -n && at + from.min(0.0) < n);
        Some(Slide { off: Drift::from(from), past: all })
    }
}

/// The colleagues' times in the days of a week, and how many have a lane.
fn lanes(v: &Main, cols: &[Col]) -> (usize, Vec<Lane>) {
    let who = others::shown(v);
    if v.plan.is_some() || who.is_empty() || cols.iter().any(Col::part) {
        return (0, Vec::new());
    }
    let zone = v.now.time_zone();
    let mut out = Vec::new();
    for (col, day) in cols.iter().map(|c| c.day).enumerate() {
        let (start, end) = (others::seconds(&midnight(day, zone)), others::seconds(&midnight(plus(day, 1), zone)));
        for (n, x) in who.iter().enumerate().skip(1) {
            for (busy, b) in x.busy.iter().enumerate().filter(|(_, b)| b.from < end && b.to > start) {
                let at = |t: i64, out: i32| if t <= start || t >= end { out } else { minute(&others::at(v, t)) };
                let (from, to) = (if b.from <= start { 0 } else { at(b.from, 0) }, at(b.to, DAY));
                out.push(Lane { col, who: n, busy, from, to });
            }
        }
    }
    (who.len() - 1, out)
}

/// A lane's width, and from one to the next.
fn lane_wide() -> (f32, f32) {
    let wide = sized().grown(13.0, 0.8).round();
    (wide, wide + 2.0)
}

impl Lay {
    /// How much of a day the lanes take.
    fn lanes_wide(&self, step: f32) -> f32 {
        if self.aside == 0 { 0.0 } else { (lane_wide().1 * self.aside as f32 + 2.0).min((step * 0.4).round()) }
    }

    fn lane_at(&self, l: &Lane, gutter: f32, hour: f32) -> Bounds<Pixels> {
        let step = self.step(gutter);
        let each = (self.lanes_wide(step) - 2.0) / self.aside.max(1) as f32;
        let x = gutter + step * (l.col + 1) as f32 - 3.0 - each * (self.aside + 1 - l.who) as f32 + 2.0;
        let (y, high) = (l.from as f32 / 60.0 * hour, ((l.to - l.from) as f32 / 60.0 * hour - 1.0).max(3.0));
        Bounds { origin: point(px(x), px(y)), size: size(px((each - 2.0).max(2.0)), px(high)) }
    }

    fn step(&self, gutter: f32) -> f32 {
        ((self.wide - gutter - SCROLL_BAR) / self.cols.len().max(1) as f32).max(16.0)
    }

    /// From one row of whole days to the next.
    fn lane() -> f32 {
        sized().bar() + 2.0
    }

    /// The names over the columns.
    fn names(&self) -> f32 {
        if self.planned() { others::names_high() } else { sized().names() }
    }

    fn planned(&self) -> bool {
        self.cols.first().is_some_and(|c| c.who.is_some())
    }

    pub fn head_high(&self) -> f32 {
        // (The people's day has a row for whole days when one is in it.)
        if self.rows == 0 && self.planned() {
            return self.names();
        }
        self.names() + Self::lane() * (self.rows.min(MOST) + (self.rows > MOST) as usize).max(1) as f32 + 4.0
    }

    /// Where a bar is under the names, from the left of the whole.
    fn bar(&self, b: &Bar, gutter: f32) -> Bounds<Pixels> {
        let step = self.step(gutter);
        Bounds { origin: point(px(gutter + step * b.col as f32 + 2.0), px(self.names() + Self::lane() * b.row as f32)), size: size(px(step * b.span as f32 - 5.0), px(sized().bar())) }
    }

    fn slab(&self, s: &Slab, gutter: f32) -> Bounds<Pixels> {
        self.slab_at(s, gutter, sized().hour())
    }

    /// The same with hours of another height.
    fn slab_at(&self, s: &Slab, gutter: f32, hour: f32) -> Bounds<Pixels> {
        let step = self.step(gutter);
        let part = (step - 5.0 - self.lanes_wide(step)) / s.place.columns.max(1) as f32;
        let deep = (s.place.depth as f32 * STEP_IN).min(part * s.place.span as f32 * 0.6);
        let y = s.from as f32 / 60.0 * hour;
        let room = (s.room - s.from) as f32 / 60.0 * hour - 1.0;
        let high = ((s.to - s.from) as f32 / 60.0 * hour - 1.0).max(LOWEST.min(room)).max(6.0);
        let last = s.place.column + s.place.span >= s.place.columns;
        let wide = part * s.place.span as f32 - deep - if last { 0.0 } else { 2.0 };
        Bounds { origin: point(px(gutter + step * s.col as f32 + 2.0 + part * s.place.column as f32 + deep), px(y)), size: size(px(wide.max(4.0)), px(high)) }
    }

    /// Everything that is drawn, the bars first.
    fn pieces(&self, gutter: f32, hour: f32) -> Vec<Piece<What>> {
        let bars = self.bars.iter().filter(|b| b.row < MOST).map(|b| Piece { item: b.item, at: self.bar(b, gutter), what: What::Bar(*b) });
        bars.chain(self.slabs.iter().map(|s| Piece { item: s.item, at: self.slab_at(s, gutter, hour), what: What::Slab(*s) })).collect()
    }

    /// How many events of whole days have no row in this column.
    fn hidden(&self, col: usize) -> usize {
        self.bars.iter().filter(|b| b.row >= MOST && (b.col..b.col + b.span).contains(&col)).count()
    }

    /// Where an event of whole days is: in its row, or in “2 more”.
    fn seen(&self, b: &Bar, gutter: f32) -> Bounds<Pixels> {
        if b.row < MOST { self.bar(b, gutter) } else { self.bar(&Bar { span: 1, row: MOST, ..*b }, gutter) }
    }

    /// The first of an event's parts.
    fn part(&self, key: &str) -> Option<(Option<&Bar>, Option<&Slab>)> {
        let of = |n: usize| self.items[n].key == key;
        if let Some(b) = self.bars.iter().find(|b| of(b.item)) {
            return Some((Some(b), None));
        }
        self.slabs.iter().find(|s| of(s.item)).map(|s| (None, Some(s)))
    }
}

impl State {
    pub fn items(&self) -> &[Item] {
        &self.lay.items
    }

    fn offset(&self) -> f32 {
        self.pending.get().unwrap_or_else(|| f32::from(self.scroll.offset().y))
    }

    /// How high an hour is drawn now that will be `hour` high, and where the
    /// first one begins, from the top of what shows of them.
    fn rolled(&self, hour: f32) -> (f32, f32) {
        let top = self.offset();
        self.roll.as_ref().map_or((hour, top), |r| (motion::mixed(r.hour, hour, r.way.far()), motion::mixed(r.top, top, r.way.far())))
    }

    /// From where the hours were seen (`rolled`) they go to where they are.
    fn roll_from(&mut self, (hour, top): (f32, f32)) {
        let moves = motion::moves() && (hour, top) != (sized().hour(), self.offset());
        self.roll = moves.then(|| Roll { way: Drift::from(0.0), hour, top });
    }

    /// The days as they are drawn now, those that stay first. Each is seen
    /// where none before it is.
    fn sheets(&self) -> Vec<Sheet<'_>> {
        let n = self.lay.cols.len() as f32;
        let Some(s) = &self.slide else { return vec![Sheet { lay: &self.lay, at: 0.0, from: 0.0, to: n, live: true }] };
        let off = s.off.at(0.0);
        let part = |from: f32, to: f32| (from.clamp(0.0, n), to.clamp(0.0, n));
        let (from, to) = part(off, off + n);
        let mut out = vec![Sheet { lay: &self.lay, at: off, from, to, live: true }];
        let (mut lo, mut hi) = (off, off + n);
        for (at, lay) in &s.past {
            let (a, b) = (off + at, off + at + n);
            for (from, to) in [part(a, lo.min(b)), part(hi.max(a), b)] {
                if to > from {
                    out.push(Sheet { lay, at: a, from, to, live: false });
                }
            }
            (lo, hi) = (lo.min(a), hi.max(b));
        }
        out
    }

    /// Goes a step on with all that moves. False: nothing does.
    pub fn go_on(&mut self) -> bool {
        let mut on = Flight::step(&mut self.flight) | motion::step(&mut self.head) | Answers::step(&mut self.answers);
        if let Some(r) = self.roll.take() {
            let mut way = Some(r.way);
            motion::step(&mut way);
            self.roll = way.map(|way| Roll { way, ..r });
            on |= self.roll.is_some();
        }
        if let Some(s) = self.slide.take() {
            let mut off = Some(s.off);
            motion::step(&mut off);
            self.slide = off.map(|off| Slide { off, past: s.past });
            on |= self.slide.is_some();
        }
        on
    }
}

/// How wide the column of hours is, and the one of the other time zone
/// left of it.
fn gutters(v: &Main) -> (f32, f32) {
    // (22:00 and 10 PM are the widest hours.)
    let wide = |t: String| style::text_width_app(&t, sized().small(), &marks::plain()).ceil() + 16.0;
    let one = wide(words::hour(Time::constant(22, 0, 0, 0))).max(wide(w("all day").to_string())).max(wide(words::time(Time::constant(22, 52, 0, 0))) + 2.0).max(GUTTER);
    let other = v.settings.other_zone().map_or(0.0, |_| wide(words::time(Time::constant(22, 30, 0, 0))));
    (one + other, other)
}

/// Where the hours are in the window.
pub fn grid(v: &Main) -> Bounds<Pixels> {
    let o = v.origin();
    let head = v.week.lay.head_high();
    Bounds { origin: point(o.x, o.y + px(head)), size: size(px(v.week.wide), px((v.room_high() - head).max(0.0))) }
}

/// Where an event is in the window, for its card.
pub fn place_of(v: &Main, key: &str) -> Option<Bounds<Pixels>> {
    let (c, gutter, grid) = (&v.week.lay, gutters(v).0, grid(v));
    match c.part(key)? {
        (Some(b), _) => {
            let r = c.seen(b, gutter);
            Some(Bounds { origin: v.origin() + r.origin, size: r.size })
        }
        (_, Some(s)) => {
            let r = c.slab(s, gutter);
            Some(Bounds { origin: point(grid.left() + r.left(), grid.top() + r.top() + px(v.week.offset())), size: r.size }.intersect(&grid))
        }
        _ => None,
    }
}

/// The column under the pointer.
fn column(v: &Main, at: Point<Pixels>) -> Option<usize> {
    let gutter = gutters(v).0;
    let col = ((f32::from(at.x - v.origin().x) - gutter) / v.week.lay.step(gutter)).floor();
    (col >= 0.0 && col < v.week.lay.cols.len() as f32).then_some(col as usize)
}

fn hit(v: &Main, at: Point<Pixels>) -> Option<Hit> {
    let (c, gutter, grid, o) = (&v.week.lay, gutters(v).0, grid(v), v.origin());
    let col = column(v, at).filter(|_| at.y >= o.y)?;
    let inside = point(at.x - o.x, at.y - o.y);
    if f32::from(inside.y) < c.names() {
        return Some(Hit::Name(col));
    }
    if at.y < grid.top() {
        if let Some(b) = c.bars.iter().find(|b| b.row < MOST && c.bar(b, gutter).contains(&inside)) {
            return Some(Hit::Item(b.item));
        }
        let more = c.names() + Lay::lane() * MOST as f32;
        return Some(if c.hidden(col) > 0 && f32::from(inside.y) >= more { Hit::More(col) } else { Hit::Empty(col) });
    }
    if !grid.contains(&at) {
        return None;
    }
    let inside = point(at.x - grid.left(), at.y - grid.top() - px(v.week.offset()));
    // (The one on top is drawn last.)
    let over = c.slabs.iter().rev().find(|s| c.slab(s, gutter).contains(&inside));
    Some(over.map_or(Hit::Empty(col), |s| Hit::Item(s.item)))
}

/// How near to its end an event is drawn longer or shorter.
const EDGE: f32 = 5.0;

/// The end of an event that is under the pointer.
fn end(v: &Main, n: usize, at: Point<Pixels>) -> Option<End> {
    let (c, gutter, grid, o) = (&v.week.lay, gutters(v).0, grid(v), v.origin());
    if at.y < grid.top() {
        let inside = point(at.x - o.x, at.y - o.y);
        let b = c.bars.iter().find(|b| b.item == n && c.bar(b, gutter).contains(&inside))?;
        let r = c.bar(b, gutter);
        return match () {
            () if !b.after && f32::from(r.right() - inside.x) < EDGE => Some(End::End),
            () if !b.before && f32::from(inside.x - r.left()) < EDGE => Some(End::Start),
            () => None,
        };
    }
    let inside = point(at.x - grid.left(), at.y - grid.top() - px(v.week.offset()));
    let s = c.slabs.iter().rev().find(|s| s.item == n && c.slab(s, gutter).contains(&inside))?;
    let (r, h, day) = (c.slab(s, gutter), &c.items[n].h, c.cols[s.col].day);
    let near = EDGE.min(f32::from(r.size.height) / 4.0);
    match () {
        () if h.last_day() == day && f32::from(r.bottom() - inside.y) < near => Some(End::End),
        () if h.first_day() == day && f32::from(inside.y - r.top()) < near => Some(End::Start),
        () => None,
    }
}

/// The time under the pointer. `hours`: also above and below the hours it
/// is a time in them.
pub fn at(v: &Main, at: Point<Pixels>, hours: bool) -> Option<At> {
    let (c, gutter, grid, o) = (&v.week.lay, gutters(v).0, grid(v), v.origin());
    let col = ((f32::from(at.x - o.x) - gutter) / c.step(gutter)).floor().clamp(0.0, c.cols.len().max(1) as f32 - 1.0) as usize;
    let day = c.cols.get(col)?.day;
    if !hours && at.y < grid.top() {
        return Some(At::Whole(day));
    }
    let y = f32::from(at.y.max(grid.top()).min(grid.bottom()) - grid.top()) - v.week.offset();
    Some(At::Hours(day, (y / sized().hour() * 60.0).round().clamp(0.0, DAY as f32) as i32))
}

/// Scrolls the hours by this much. False: they are at their end.
pub fn nudge(v: &mut Main, by: f32, cx: &mut Cx<Main>) -> bool {
    let was = v.week.offset();
    scroll_to(v, was + by, cx);
    v.week.offset() != was
}

/// The first events of an account come in calendar by calendar. Until all
/// are there the hours begin anew with each, unless someone scrolled.
pub fn begin_again(v: &mut Main) {
    let filling = !v.loaded || v.book.accounts.iter().any(|a| a.state.synced.is_none() && matches!(a.state.why, None | Some(Why::Unreachable | Why::Wait)));
    let c = &mut v.week;
    if (filling || c.filling) && c.begun.get() {
        c.placed = false;
    }
    c.filling = filling;
}

/// Another height of an hour or size of text: what is at `at`, or in the
/// middle, stays there. `glides`: the hours are seen to grow round it.
pub fn refit(v: &mut Main, was: Sizes, at: Option<Point<Pixels>>, glides: bool, cx: &mut Cx<Main>) {
    let g = grid(v);
    let at = at.filter(|p| g.contains(p));
    let c = &mut v.week;
    // (They may have been on their way.)
    let seen = c.rolled(was.hour());
    c.roll = None;
    if !c.placed {
        return;
    }
    let high = f32::from(g.size.height);
    let y = at.map_or(high / 2.0, |p| f32::from(p.y - g.top()).clamp(0.0, high));
    let hour = (y - c.offset()) / was.hour();
    scroll_to(v, y - hour * sized().hour(), cx);
    if glides {
        // (An event on its way knows its place in the old hours only.)
        v.week.flight = None;
        v.week.roll_from(seen);
    }
}

/// How far the hours can go up.
fn lowest(v: &Main) -> f32 {
    (f32::from(grid(v).size.height) - 24.0 * sized().hour()).min(0.0)
}

fn scroll_to(v: &Main, y: f32, cx: &mut Cx<Main>) {
    let y = y.clamp(lowest(v), 0.0).round();
    v.week.begun.set(false);
    v.week.pending.set(Some(y));
    v.week.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(y)));
}

/// Scrolls until an event shows, if it is above or below what does. After
/// something was done to it here, the hours go there as it does.
pub fn reveal(v: &mut Main, key: &str, cx: &mut Cx<Main>) {
    if !v.week.placed {
        return;
    }
    let (g, c) = (grid(v), &v.week.lay);
    let Some((_, Some(s))) = c.part(key) else { return };
    let r = c.slab(s, 0.0);
    let (top, high, room) = (f32::from(r.top()), f32::from(r.size.height), f32::from(g.size.height));
    let shown = -v.week.offset();
    if top >= shown && (top + high <= shown + room || top + 40.0 <= shown + room && high > room) {
        return;
    }
    let seen = v.week.rolled(sized().hour());
    scroll_to(v, -(top - (room - high).max(0.0) * 0.35).max(0.0), cx);
    if v.here.is() {
        v.week.roll_from(seen);
    }
}

/// Where the hours begin: just before the first event of the days in
/// view, or an hour before now when that is earlier. Now is always in
/// view.
fn begin(v: &Main) -> f32 {
    let (c, hour) = (&v.week.lay, sized().hour());
    let room = f32::from(grid(v).size.height) / hour;
    let first = c.slabs.iter().filter(|s| s.from >= 5 * 60).map(|s| s.from as f32 / 60.0 - 0.75).fold(f32::INFINITY, f32::min);
    let now = v.now.hour() as f32 + v.now.minute() as f32 / 60.0;
    let on = v.on.as_ref().and_then(|k| c.part(k)).and_then(|p| p.1).map(|s| s.from as f32 / 60.0);
    let morning = c.cols.iter().flat_map(|c| hours(v, c)).map(|h| h.0 as f32 / 60.0).fold(9.0, f32::min);
    let mut from = if first.is_finite() { first } else { morning - 0.75 };
    if c.cols.iter().any(|d| d.day == v.today()) {
        from = from.min(now - 1.0).max(now + 1.5 - room);
    }
    if let Some(at) = on {
        from = from.min(at - 0.5).max(at + 1.5 - room);
    }
    (from * hour).max(0.0)
}

/// The working hours of a column, in minutes of its day.
fn hours(v: &Main, col: &Col) -> Vec<(i32, i32)> {
    let whose = col.who.and_then(|n| others::shown(v).get(n)).map_or(&v.hours, |w| &w.hours);
    whose.of_day(col.day, v.now.time_zone())
}

// Drawing.

/// Where `r` is in the window. Its left edge is as many device pixels from
/// its day's line in every column, at every scale.
fn beside_line(g: &Painter, b: Bounds<Pixels>, r: Bounds<Pixels>) -> Bounds<Pixels> {
    let (gap, scale) = (2.0, g.scale_factor());
    let left = style::snap_coord(g, b.left() + r.left() - px(gap)) + px((gap * scale).ceil() / scale);
    Bounds { origin: point(left, b.top() + r.top()), size: size(b.left() + r.right() - left, r.size.height) }
}

/// How high an hour is drawn now, and where all of them are, for a canvas
/// that will stand at `b`.
fn rolled(v: &Main, b: Bounds<Pixels>) -> (f32, Bounds<Pixels>) {
    let (hour, top) = v.week.rolled(sized().hour());
    (hour, if v.week.roll.is_some() { Bounds { origin: point(b.left(), b.top() + px(top - v.week.offset())), size: size(b.size.width, px(24.0 * hour)) } } else { b })
}

/// Draws the days in the columns under the hours' names, those that slide
/// past too: `f` gets a sheet of them, where its canvas is (`b` for those
/// that don't slide), and for the days that stay where that will be
/// (`stand`) and what cuts it.
fn each_sheet(v: &Main, g: &mut Painter, (b, stand): (Bounds<Pixels>, Bounds<Pixels>), gutter: f32, f: impl Fn(&mut Painter, &Sheet, Bounds<Pixels>, Option<(Bounds<Pixels>, Bounds<Pixels>)>)) {
    let (c, clip) = (&v.week, g.content_mask().bounds);
    let step = c.lay.step(gutter);
    for s in c.sheets() {
        let stands = s.live.then_some((stand, clip));
        if c.slide.is_none() {
            f(g, &s, b, stands);
            continue;
        }
        let x = |n: f32| style::snap_coord(g, b.left() + px(gutter + step * n));
        let seen = Bounds::from_corners(point(x(s.from), b.top()), point(x(s.to), b.bottom()));
        let there = Bounds { origin: point(b.left() + px(step * s.at), b.top()), size: b.size };
        g.with_content_mask(Some(ContentMask { bounds: seen }), |g| f(g, &s, there, stands));
    }
}

fn tinted(v: &Main, c: &Lay, col: usize, p: &Palette) -> Rgba {
    if c.cols.len() > 1 && !c.cols[col].part() && c.cols[col].day == v.today() { mix(p.document_background, p.control_highlight, 0.07) } else { p.document_background }
}

/// The days' grounds and the lines between them.
fn columns(v: &Main, c: &Lay, g: &mut Painter, b: Bounds<Pixels>, gutter: f32, p: &Palette) {
    let step = c.step(gutter);
    let at = |n: usize| b.left() + px(gutter + step * n as f32);
    for n in 0..c.cols.len() {
        let ground = tinted(v, c, n, p);
        if ground != p.document_background {
            let r = Bounds::from_corners(point(at(n), b.top()), point(at(n + 1), b.bottom()));
            style::fill_rect(g, style::snap(g, r), style::c(ground));
        }
        style::vline(g, at(n), b.top(), b.bottom(), marks::rule(p));
    }
}

fn state(v: &Main, s: &Sheet, n: usize) -> draw::State {
    draw::State { hover: s.live && v.week.hover == Some(Hit::Item(n)), ..v.state(&s.lay.items[n]) }
}

/// A piece as it is drawn now.
struct Now<'a> {
    what: What,
    item: &'a Item,
    /// Its number in the days that stay. None: it is going.
    n: Option<usize>,
    at: Bounds<Pixels>,
    shown: f32,
    fades: bool,
    /// Where it stands.
    to: Bounds<Pixels>,
}

impl<'a> Now<'a> {
    /// Where it is drawn, from the left and the top of `b`, and where whoever
    /// reads the window finds it.
    fn place(&self, v: &'a Main, g: &Painter, b: Bounds<Pixels>, stands: Option<(Bounds<Pixels>, Bounds<Pixels>)>) -> draw::Place<'a> {
        let stands = stands.filter(|_| self.n.is_some()).map(|(b, clip)| (beside_line(g, b, self.to), clip));
        let was = v.week.answers.as_ref().and_then(|a| a.of(&self.item.key));
        draw::Place { at: beside_line(g, b, self.at), shown: self.shown, fades: self.fades, was, over: false, stands }
    }

    fn look(&self, v: &Main, s: &Sheet) -> draw::State {
        self.n.map_or_else(|| v.state(self.item), |n| state(v, s, n))
    }
}

/// Draws the pieces of a sheet that `f` draws, on their way or not, in hours
/// of this height. Those that go past others lie over them, and so do those
/// that go and lay over others before.
fn each_piece<'a>(v: &'a Main, s: &Sheet<'a>, gutter: f32, hour: f32, mut f: impl FnMut(Now<'a>)) {
    let flight = v.week.flight.as_ref().filter(|_| s.live);
    let all = s.lay.pieces(gutter, hour);
    let stand = v.week.roll.is_some().then(|| s.lay.pieces(gutter, sized().hour()));
    let goes = |o: &'a motion::Gone<What>, shown: f32| Now { what: o.what, item: &o.item, n: None, at: o.at, shown, fades: o.fades, to: o.at };
    let lay_over = |w: What| matches!(w, What::Slab(s) if s.place.depth > 0);
    for (o, shown) in flight.into_iter().flat_map(|w| w.gone()).filter(|(o, _)| !lay_over(o.what)) {
        f(goes(o, shown));
    }
    let over = |n: usize| flight.is_some_and(|w| w.travels(n, all[n].at));
    for past in [false, true] {
        for (n, p) in all.iter().enumerate().filter(|(n, _)| over(*n) == past) {
            let (at, shown) = flight.map_or((p.at, 1.0), |w| w.at(n, p.at));
            f(Now { what: p.what, item: &s.lay.items[p.item], n: Some(p.item), at, shown, fades: false, to: stand.as_ref().map_or(p.at, |all| all[n].at) });
        }
        if flight.is_none() {
            return;
        }
        if !past {
            for (o, shown) in flight.into_iter().flat_map(|w| w.gone()).filter(|(o, _)| lay_over(o.what)) {
                f(goes(o, shown));
            }
        }
    }
}

/// The days' names and the events of whole days.
fn paint_head(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (z, c) = (sized(), &v.week.lay);
    let (gutter, other) = gutters(v);
    let quiet = marks::quiet(&p, p.document_background);
    each_sheet(v, g, (b, b), gutter, |g, s, b, stands| {
        columns(v, s.lay, g, b, gutter, &p);
        paint_names(v, s, g, b, stands, gutter, &p);
        let mut lit = None;
        each_piece(v, s, gutter, sized().hour(), |x| {
            let What::Bar(bar) = x.what else { return };
            let to = x.place(v, g, b, stands);
            draw::bar(g, to, &x.item.h, x.look(v, s), (bar.before, bar.after), tinted(v, s.lay, bar.col, &p), &v.now, &p);
            lit = Some((to.at, v.light_on(&x.item.key))).filter(|l| l.1 > 0.0).or(lit);
        });
        let hidden = || {
            let (key, _) = v.light().filter(|_| s.live)?;
            let b = s.lay.part(key)?.0.filter(|b| b.row >= MOST)?;
            Some((s.lay.seen(b, gutter), v.light_on(key)))
        };
        let hidden = hidden().map(|(r, strong)| (style::snap(g, Bounds { origin: b.origin + r.origin, size: r.size }), strong));
        if let Some((at, strong)) = lit.or(hidden) {
            motion::light(g, at, strong);
        }
    });
    if v.week.slide.is_some() {
        style::vline(g, b.left() + px(gutter), b.top(), b.bottom(), marks::rule(&p));
    }
    let cy = b.top() + px(c.names() / 2.0);
    // (Smaller words stand on the line of the larger ones beside them.)
    let first = style::snap(g, Bounds { origin: point(b.left(), b.top() + px(c.names())), size: size(px(gutter), px(z.bar())) });
    let on = style::baseline_at(g, first.center().y, z.event());
    if c.rows > 0 || !c.planned() {
        style::label_on_baseline(g, b.left() + px(gutter - 8.0), on, style::Align::Right, w("all day"), z.small(), marks::plain(), quiet);
    }
    if other > 0.0 {
        // Both zones by their short names, over their hours.
        let at = v.now.timestamp();
        let short = |t: &jiff::tz::TimeZone| t.to_offset_info(at).abbreviation().to_owned();
        if let Some(there) = v.settings.other_zone() {
            let on = style::baseline_at(g, cy, day_points());
            style::label_on_baseline_fit(g, b.left() + px(other - 8.0), on, style::Align::Right, short(&there), z.small(), marks::plain(), quiet, px(other - 8.0));
            style::label_on_baseline_fit(g, b.left() + px(gutter - 8.0), on, style::Align::Right, short(v.now.time_zone()), z.small(), marks::plain(), quiet, px(gutter - other - 8.0));
        }
    }
    style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&p));
}

/// How large a day's number at its head is. What is beside it stands on its
/// line.
fn day_points() -> f32 {
    sized().plain() + 1.0
}

/// The names over the columns, and how many events have no row.
fn paint_names(v: &Main, s: &Sheet, g: &mut Painter, b: Bounds<Pixels>, stands: Option<(Bounds<Pixels>, Bounds<Pixels>)>, gutter: f32, p: &Palette) {
    let (z, c, today) = (sized(), s.lay, v.today());
    let step = c.step(gutter);
    let quiet = marks::quiet(p, p.document_background);
    let cy = b.top() + px(c.names() / 2.0);
    let hovers = |h: Hit| s.live && v.week.hover == Some(h);
    for (n, col) in c.cols.iter().enumerate() {
        if let Some(who) = col.who {
            let r = Bounds { origin: point(b.left() + px(gutter + step * n as f32), b.top()), size: size(px(step), px(c.names())) };
            others::paint_name(v, g, r, who);
        }
        // (Its name begins where the titles under it do.)
        let under = style::snap(g, beside_line(g, b, c.bar(&Bar { item: 0, col: n, span: 1, row: 0, before: false, after: false }, gutter)));
        let x = under.left() + px(9.0);
        let full = words::date_long(col.day, today);
        let room = px(step - 14.0);
        let hover = hovers(Hit::Name(n)) && c.cols.len() > 1;
        let name = match &col.account {
            _ if col.who.is_some() => String::new(),
            Some(a) => {
                let name = v.account_name(a);
                style::label_fit(g, x, cy, style::Align::Left, name.clone(), z.plain(), marks::bold(), style::c(p.document_text), room);
                name
            }
            None => {
                let short = words::weekday_short(col.day);
                let number = col.day.day().to_string();
                let points = day_points();
                let pill = (style::text_width_app(&number, points, &marks::bold()) + 12.0, z.grown(18.0, 1.5));
                let is = col.day == today;
                let need = |name: &str| style::text_width_app(name, z.plain(), &marks::plain()) + 8.0 + if is { pill.0 } else { pill.0 - 12.0 };
                // (A narrow column has a letter, a narrower one the number.)
                let letter: String = short.chars().take(1).collect();
                let name = [short, letter].into_iter().find(|t| need(t) <= f32::from(room));
                let mut x = x;
                if let Some(name) = name {
                    let ink = if hover { style::c(p.document_text) } else { quiet };
                    x = marks::beside(g, x, cy, style::Align::Left, name, (z.plain(), points), marks::plain(), ink).right() + px(6.0);
                }
                if is {
                    marks::pill(g, point(x + px(pill.0 / 2.0), cy), &number, pill, points, marks::bold(), p);
                } else {
                    style::label(g, x, cy, style::Align::Left, number, points, marks::bold(), style::c(p.document_text));
                }
                full
            }
        };
        // (Whoever reads the window finds the days where they will stand.)
        if let Some((b, clip)) = stands.filter(|_| col.who.is_none()) {
            let r = Bounds { origin: point(b.left() + px(gutter + step * n as f32), b.top()), size: size(px(step), px(c.names())) };
            g.agent(agent::Node { role: "Heading", name: Some(name.into()), bounds: r, clip: Some(clip), enabled: true, clickable: c.cols.len() > 1, ..Default::default() });
        }
        let hidden = c.hidden(n);
        if hidden > 0 {
            let said = count(hidden, "1 more", "{n} more");
            let y = b.top() + px(c.names() + Lay::lane() * MOST as f32 + z.bar() / 2.0);
            let ink = if hovers(Hit::More(n)) { style::c(p.document_text) } else { quiet };
            let at = style::label_fit(g, x, y, style::Align::Left, said.clone(), z.small(), marks::plain(), ink, room);
            if let Some((to, clip)) = stands {
                g.agent(agent::Node { clip: Some(clip), ..agent::Node::button(said, Bounds { origin: at.origin + (to.origin - b.origin), size: at.size }) });
            }
        }
    }
}

/// The grounds and the hours' lines, under the events.
fn paint_grid(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let gutter = gutters(v).0;
    let (hour, b) = rolled(v, b);
    each_sheet(v, g, (b, b), gutter, |g, s, b, _| {
        columns(v, s.lay, g, b, gutter, &p);
        paint_shades(v, s.lay, g, b, (gutter, hour), &p);
    });
    if v.week.slide.is_some() {
        style::vline(g, b.left() + px(gutter), b.top(), b.bottom(), marks::rule(&p));
    }
    for h in 1..24 {
        style::hline(g, b.left() + px(gutter), b.right(), b.top() + px(hour * h as f32), marks::rule(&p));
    }
}

/// What lies outside working hours.
fn paint_shades(v: &Main, c: &Lay, g: &mut Painter, b: Bounds<Pixels>, (gutter, hour): (f32, f32), p: &Palette) {
    let step = c.step(gutter);
    let shade = |ground: Rgba| style::c(mix(ground, p.document_text, if c.planned() { 0.055 } else { 0.032 }));
    let band = plan::band(v);
    let line = px(marks::whole(g, 1.0));
    for (n, col) in c.cols.iter().enumerate() {
        let ink = shade(tinted(v, c, n, p));
        let (l, r) = (style::snap_coord(g, b.left() + px(gutter + step * n as f32)) + line, style::snap_coord(g, b.left() + px(gutter + step * (n + 1) as f32)));
        let mut part = |from: f32, to: f32| {
            let r = Bounds::from_corners(point(l, b.top() + px(from * hour)), point(r, b.top() + px(to * hour)));
            style::fill_rect(g, style::snap(g, r), ink);
        };
        let mut from = 0;
        for (start, end) in hours(v, col) {
            if start > from {
                part(from as f32 / 60.0, start as f32 / 60.0);
            }
            from = from.max(end);
        }
        if from < DAY {
            part(from as f32 / 60.0, 24.0);
        }
        // (The time that suits everyone.)
        if let Some((from, to)) = band {
            let at = |m: i32| b.top() + px(m as f32 / 60.0 * hour);
            style::fill_rect(g, style::snap(g, Bounds::from_corners(point(l, at(from)), point(r, at(to)))), style::c(mix(p.document_background, p.control_highlight, 0.12)));
        }
    }
}

fn paint_slabs(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    let p = theme::palette();
    let (gutter, stand) = (gutters(v).0, b);
    let (hour, b) = rolled(v, b);
    each_sheet(v, g, (b, stand), gutter, |g, s, b, stands| {
        for l in &s.lay.lanes {
            if let Some(busy) = others::shown(v).get(l.who).and_then(|w| w.busy.get(l.busy)) {
                let r = s.lay.lane_at(l, gutter, hour);
                others::paint_lane(v, g, Bounds { origin: b.origin + r.origin, size: r.size }, l.who, busy, tinted(v, s.lay, l.col, &p), &p);
            }
        }
        let mut lit = None;
        each_piece(v, s, gutter, hour, |x| {
            let What::Slab(slab) = x.what else { return };
            let to = x.place(v, g, b, stands);
            let clear = slab.clear.map(|m| (m - slab.from) as f32 / 60.0 * hour - 1.0);
            draw::block(g, to, &x.item.h, x.look(v, s), tinted(v, s.lay, slab.col, &p), clear, &v.now, &p);
            lit = Some((to.at, v.light_on(&x.item.key))).filter(|l| l.1 > 0.0).or(lit);
        });
        // (Over those beside it.)
        if let Some((at, strong)) = lit {
            motion::light(g, at, strong);
        }
    });
}

/// The hours' names with the time it is, drawn again as the minute turns.
/// The line is behind the events, whose titles it would strike through.
/// `today` is how many columns from the first it is, which isn't a whole
/// number while the days slide. `stays`: it is among the days that come.
/// An hour is drawn `hour` high, and all of them `down` below their place.
#[allow(clippy::too_many_arguments)]
fn now((today, stays): (Option<f32>, bool), (hour, down): (f32, f32), columns: usize, gutters: (f32, f32), step: f32, other: Option<jiff::tz::TimeZone>, day: Date, line: bool, wide: f32) -> Element {
    let zone = other.as_ref().and_then(|t| t.iana_name().map(str::to_owned));
    canvas(move |g, b| {
        let p = theme::palette();
        let z = datebook_core::clock::now();
        let (gutter, other_wide) = gutters;
        let hours = z.hour() as f32 + z.minute() as f32 / 60.0;
        let stands = style::snap_coord(g, b.top() + px(hours * sized().hour()));
        let b = Bounds { origin: point(b.left(), b.top() + px(down)), size: b.size };
        let y = style::snap_coord(g, b.top() + px(hours * hour));
        let ink = style::c(p.document_text);
        if today.is_some() {
            g.paint_again_within((60 - z.second() as i64).max(1) as f64);
        }
        if line {
            let Some(col) = today else { return };
            let (first, last) = (b.left() + px(gutter), b.left() + px(wide - SCROLL_BAR));
            let at = first + px(step * col);
            // (In one day it goes over all of it.)
            let to = (if columns == 1 { at + (last - first) } else { at + px(step) }).min(last);
            let x = at.max(first);
            if to <= x {
                return;
            }
            let r = style::snap(g, Bounds { origin: point(x, y - px(1.0)), size: size(to - x, px(2.0)) });
            style::fill_rect(g, r, ink);
            g.agent(agent::Node { role: "Label", name: Some(say!("Now: {}", words::time(z.time())).into()), bounds: Bounds { origin: point(r.left(), r.top() + stands - y), size: r.size }, enabled: true, ..Default::default() });
            return;
        }
        let quiet = marks::quiet(&p, p.document_background);
        let small = sized().small();
        let pill = stays.then(|| words::time(z.time()));
        let mut hours: Vec<(f32, String)> = (1..24).map(|h| (hour * h as f32, words::hour(Time::constant(h, 0, 0, 0)))).collect();
        // (An hour's name that the time would touch isn't there.)
        let clear = sized().grown(14.0, 1.2);
        hours.retain(|h| pill.is_none() || (b.top() + px(h.0) - y).abs() > px(clear));
        for (at, name) in hours {
            style::label(g, b.left() + px(gutter - 8.0), b.top() + px(at), style::Align::Right, name, small, marks::plain(), quiet);
        }
        if let Some(there) = &other {
            for h in 1..24i8 {
                let Ok(here) = day.at(h, 0, 0, 0).to_zoned(z.time_zone().clone()) else { continue };
                style::label(g, b.left() + px(other_wide - 8.0), b.top() + px(hour * h as f32), style::Align::Right, words::time(here.with_time_zone(there.clone()).time()), small, marks::plain(), quiet);
            }
        }
        if let Some(said) = pill {
            let wide = style::text_width_app(&said, small, &marks::plain()) + 10.0;
            let r = style::snap(g, Bounds { origin: point(b.left() + px(gutter - 3.0 - wide), y - px(sized().grown(7.5, 0.6))), size: size(px(wide), px(sized().grown(15.0, 1.2))) });
            g.paint_quad(olo_kit::fill(r, ink).corner_radii(r.size.height / 2.0));
            style::label(g, r.center().x, r.center().y, style::Align::Center, said, small, marks::plain(), style::c(p.document_background));
        }
        // (It goes along with its day, as far as the hours' names.)
        if let Some(col) = today.filter(|c| *c >= 0.0 && gutter + step * c < wide - SCROLL_BAR) {
            marks::disc(g, point(b.left() + px(gutter + step * col), y), 8.0, ink);
        }
    })
    .paint_key(style::key((today.map(f32::to_bits), stays, hour.to_bits(), down.to_bits(), columns, step.to_bits(), gutters.0.to_bits(), gutters.1.to_bits(), zone, day.to_string(), line, wide.to_bits())))
    .absolute()
    .inset_0()
}

/// How far everything that moves is: the days and the hours, and the events
/// in them.
fn far(c: &State) -> ([Option<u32>; 2], [Option<u32>; 2]) {
    let days = [c.slide.as_ref().map(|s| s.off.at(0.0).to_bits()), c.roll.as_ref().map(|r| r.way.far().to_bits())];
    (days, [c.flight.as_ref().map(|f| f.far().to_bits()), c.answers.as_ref().map(|a| a.far().to_bits())])
}

fn drawn(v: &Main) -> u64 {
    let c = &v.week;
    let hover = match c.hover {
        Some(Hit::Item(n)) => (1, n),
        Some(Hit::More(n)) => (2, n),
        Some(Hit::Name(n)) => (3, n),
        _ => (0, 0),
    };
    style::key((c.rev, hover, &v.on, v.focused, c.wide.to_bits(), far(c), v.light(), v.faint()))
}

/// The wheel and the touchpad over the hours: sideways goes to other
/// days, with ⌥ the hours grow, and up and down scrolls.
fn wheel(v: &mut Main, e: &ScrollWheelEvent, cx: &mut Cx<Main>) {
    let d = e.delta.pixel_delta(px(20.0));
    let (x, y) = (f32::from(d.x), f32::from(d.y));
    if e.modifiers.alt {
        cx.stop_propagation();
        if y != 0.0 {
            v.zoom(1.0025_f32.powf(y), e.position, false, cx);
        }
        if matches!(e.touch_phase, TouchPhase::Ended) {
            v.save();
        }
        return;
    }
    if matches!(e.touch_phase, TouchPhase::Ended) {
        v.week.swiped = 0.0;
        return;
    }
    if x.abs() <= y.abs() {
        return;
    }
    cx.stop_propagation();
    v.week.swiped += x;
    // (A day goes by for each half of its width.)
    let far = (v.week.lay.step(gutters(v).0) * 0.5).clamp(36.0, 90.0);
    let days = (v.week.swiped / far).trunc();
    if days != 0.0 {
        v.week.swiped -= days * far;
        v.slide(-days as i64, cx);
    }
}

fn press(v: &mut Main, e: &MouseDownEvent, cx: &mut Cx<Main>) {
    if v.plan.is_some() {
        // (Whatever is under it: the event goes there.)
        let (Some(hit), Some(when)) = (hit(v, e.position), at(v, e.position, false)) else { return };
        let n = if let Hit::Item(n) = hit { Some(n) } else { None };
        let (item, end) = (n.map(|n| v.week.lay.items[n].clone()), n.and_then(|n| end(v, n, e.position)));
        v.focus.focus(cx);
        return plan::press(v, item.as_ref(), end, when, e, cx);
    }
    v.focus.focus(cx);
    match hit(v, e.position) {
        Some(hit @ (Hit::Item(_) | Hit::Empty(_))) => {
            let Some(when) = at(v, e.position, false) else { return };
            // (Someone else's time can't be opened: it is as an empty place
            // in their column.)
            let own = match hit {
                Hit::Item(n) if !is_theirs(&v.week.lay.items[n].key) => Some(n),
                _ => None,
            };
            let (item, end) = (own.map(|n| v.week.lay.items[n].clone()), own.and_then(|n| end(v, n, e.position)));
            let col = if own.is_none() { column(v, e.position).and_then(|n| v.week.lay.cols.get(n)) } else { None };
            let with = col.and_then(|c| c.who).filter(|n| *n > 0).and_then(|n| others::shown(v).get(n)).map(|w| w.address.clone());
            let account = col.and_then(|c| c.account.as_ref()).map(|a| a.to_string()).or_else(|| others::account_with(v, with.as_ref()?));
            drag::press(v, item, end, when, (account, with), e, cx);
        }
        Some(Hit::More(col)) => {
            let day = v.week.lay.cols[col].day;
            let c = &v.week.lay;
            let keys = c.bars.iter().filter(|b| b.row >= MOST && (b.col..b.col + b.span).contains(&col)).map(|b| c.items[b.item].key.clone()).collect();
            v.day_menu(day, Some(keys), e.position, cx);
        }
        Some(Hit::Name(col)) if v.week.lay.cols.len() > 1 && !v.week.lay.cols[col].part() => {
            let day = v.week.lay.cols[col].day;
            v.open_day(day, cx);
        }
        _ => {
            // (An empty place closes the card and lets go of the event.)
            v.choose(None, cx);
        }
    }
}

pub fn view(v: &mut Main, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    if !v.week.placed && v.week.wide > 0.0 && !v.week.lay.cols.is_empty() {
        let y = -begin(v);
        scroll_to(v, y, cx);
        v.week.roll = None;
        v.week.placed = true;
        v.week.begun.set(true);
    }
    let (gutter, other) = gutters(v);
    let c = &v.week;
    let step = c.lay.step(gutter);
    let today = c.sheets().iter().find_map(|s| s.lay.cols.iter().position(|d| d.day == v.today()).map(|n| s.at + n as f32));
    let zone = v.settings.other_zone();
    let columns = if c.lay.cols.iter().any(Col::part) { 1 } else { c.lay.cols.len() };
    let day = c.lay.cols.first().map_or(v.today(), |d| d.day);
    let stays = c.lay.cols.iter().any(|d| d.day == v.today());
    let (hour, top) = c.rolled(sized().hour());
    let layer = |line: bool| now((today, stays), (hour, top - c.offset()), columns, (gutter, other), step, zone.clone(), day, line, c.wide);
    let names = olo_kit::view_canvas::<Main>(paint_head).key_by::<Main>(drawn).size_full();
    let lines = olo_kit::view_canvas::<Main>(paint_grid).key_by::<Main>(|v| style::key((v.week.rev, v.week.wide.to_bits(), far(&v.week).0))).absolute().inset_0();
    let slabs = olo_kit::view_canvas::<Main>(paint_slabs).key_by::<Main>(drawn).absolute().inset_0();
    let head = div().relative().w_full().h(px(motion::at(c.head.as_ref(), c.lay.head_high()).round())).flex_shrink_0().child(names).on_scroll_wheel(cx.listener(wheel));
    let inner = div()
        .relative()
        .w_full()
        .h(px(24.0 * sized().hour()))
        .child(lines)
        .child(layer(true))
        .child(slabs)
        .child(layer(false))
        .on_scroll_wheel(cx.listener(wheel))
        .on_pinch(cx.listener(|v: &mut Main, e: &PinchEvent, cx| v.zoom(e.step, e.position, matches!(e.phase, TouchPhase::Ended), cx)));
    let scrolled = cx.listener(|v: &mut Main, at: &Point<Pixels>, _| {
        // (Neither what was asked for here, nor a view that grew and is
        // kept within its ends, is someone who scrolls.)
        let (ours, was) = (v.week.pending.take().is_some(), v.week.last.replace(f32::from(at.y)));
        if !ours && was >= lowest(v) - 0.5 {
            v.week.begun.set(false);
        }
    });
    let hours = ScrollView::new(&c.scroll).border(false).background(p.document_background).on_scroll(scrolled).child(inner);
    div()
        .size_full()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, cx.listener(press))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                if let Some(Hit::Item(n)) = hit(v, e.position).filter(|h| v.plan.is_none() && !matches!(h, Hit::Item(n) if is_theirs(&v.week.lay.items[*n].key))) {
                    let key = v.week.lay.items[n].key.clone();
                    v.event_menu(&key, e.position, cx);
                }
            }),
        )
        .cursor(if v.drag.is_some() { CursorStyle::Arrow } else { v.week.edge.unwrap_or(CursorStyle::Arrow) })
        .on_mouse_move(cx.listener(|v: &mut Main, e: &MouseMoveEvent, cx| {
            v.week.pointer = Some(e.position);
            if v.drag.is_some() {
                return;
            }
            let over = hit(v, e.position).filter(|h| !matches!(h, Hit::Empty(_)) && !matches!(h, Hit::Item(n) if is_theirs(&v.week.lay.items[*n].key)));
            let edge = match over {
                Some(Hit::Item(n)) if (v.plan.is_none() || v.on.as_ref() == Some(&v.week.lay.items[n].key)) && end(v, n, e.position).is_some() && v.may(&v.week.lay.items[n].h, Touch::Time) => {
                    Some(if e.position.y < grid(v).top() { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown })
                }
                _ => None,
            };
            if v.week.hover != over || v.week.edge != edge {
                (v.week.hover, v.week.edge) = (over, edge);
                cx.invalidate();
            }
        }))
        .on_drag_move(cx.listener(drag::moved))
        .on_mouse_up(MouseButton::Left, cx.listener(drag::let_go))
        .on_mouse_up_out(MouseButton::Left, cx.listener(drag::let_go))
        .on_hover(cx.listener(|v: &mut Main, over: &bool, cx| {
            if !over {
                v.week.pointer = None;
                if v.week.hover.take().is_some() {
                    cx.invalidate();
                }
            }
        }))
        .child(head)
        .child(div().relative().w_full().flex_1().min_h_0().child(hours))
        .into_element()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    fn cols(first: i8, n: i64, weekends: bool) -> Vec<Col> {
        let all = (0..n).map(|i| plus(date(2027, 1, first), i));
        all.filter(|d| weekends || d.weekday().to_monday_zero_offset() < 5).map(|day| Col { day, account: None, who: None }).collect()
    }

    #[test]
    fn days_that_are_near_slide_and_others_do_not() {
        let week = |first| cols(first, 7, true);
        assert_eq!(passed(&week(4), &week(11)), Some(7));
        assert_eq!(passed(&week(11), &week(4)), Some(-7));
        // (A swipe goes a day on, and Friday comes before Monday when
        // weekends are hidden.)
        assert_eq!(passed(&week(4), &week(5)), Some(1));
        assert_eq!(passed(&cols(4, 7, false), &cols(11, 7, false)), Some(5));
        assert_eq!(passed(&week(4), &week(18)), None);
        assert_eq!(passed(&cols(4, 1, true), &cols(5, 1, true)), Some(1));
        assert_eq!(passed(&cols(4, 1, true), &cols(6, 1, true)), None);
        assert_eq!(passed(&week(4), &week(4)), None);
        assert_eq!(passed(&week(4), &cols(11, 3, true)), None);
    }

    /// However often the person goes on or back while the days slide, each
    /// column of the window shows one day, and the first frame shows what
    /// was there.
    #[test]
    fn sliding_days_never_lie_over_each_other() {
        let lay = |first: i8| Lay { wide: 700.0, cols: cols(first, 7, true), ..Lay::default() };
        for steps in [vec![4, 11, 18], vec![11, 18, 11], vec![11, 4, 11, 18], vec![11, 12, 13, 12], vec![4, 11, 18, 25]] {
            let mut s = State { lay: lay(steps[0]), ..State::default() };
            for to in &steps[1..] {
                let seen = |s: &State| {
                    let mut all: Vec<(i32, i32, i32)> = s.sheets().iter().filter(|s| s.to > s.from).map(|s| (s.from.round() as i32, s.to.round() as i32, i32::from(s.lay.cols[0].day.day()) - s.at.round() as i32)).collect();
                    all.sort_unstable();
                    // (Which day stands in each column.)
                    all.iter().flat_map(|(a, b, first)| (*a..*b).map(move |c| (c, c + first))).collect::<Vec<_>>()
                };
                let was = seen(&s);
                let old = std::mem::replace(&mut s.lay, lay(*to));
                let by = passed(&old.cols, &s.lay.cols).unwrap();
                s.slide = Slide::on(s.slide.take(), old, by);
                let now = seen(&s);
                assert_eq!(now, was, "{steps:?}, to {to}");
                assert_eq!(now.iter().map(|c| c.0).collect::<Vec<_>>(), (0..7).collect::<Vec<_>>(), "{steps:?}, to {to}");
            }
        }
    }
}
