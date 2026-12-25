//! The month: weeks under each other without an end. Events of several
//! days are bars, the others a line with a dot.

use std::cell::Cell;

use datebook_core::layout;
use jiff::civil::Date;
use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, Painter, ParentElement as _, Pixels, Point, ScrollHandle, Styled as _, agent, div,
    point, px, size, style, theme,
    widgets::{SCROLL_BAR, ScrollView},
};
use olo_theme::mix;

use crate::{
    drag::{self, At},
    draw, marks,
    motion::{self, Answers, Drift, Flight, Piece},
    sizes::sized,
    win::{Item, Main, first_of_month, week_of},
    words::{self, away, count, plus},
};

/// So many weeks can be scrolled through before they are counted anew.
const WEEKS: i64 = 520;
/// The weeks worked out above and below those in view.
const MORE: i64 = 5;
/// The weeks in a window that is high enough.
const USUAL: f32 = 5.0;
/// Months further apart than this change at once.
const NEAR: f32 = 7.0;

/// A bar, or its part in one week.
#[derive(Debug, Clone, Copy)]
struct Bar {
    item: usize,
    col: usize,
    span: usize,
    row: usize,
    before: bool,
    after: bool,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    item: usize,
    col: usize,
    row: usize,
}

/// How a piece of an event is drawn, and in which week.
#[derive(Debug, Clone, Copy)]
enum What {
    Bar(i64, Bar),
    Line(i64, Line),
}

impl What {
    fn week(&self) -> i64 {
        match self {
            What::Bar(w, _) | What::Line(w, _) => *w,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Week {
    bars: Vec<Bar>,
    lines: Vec<Line>,
    /// How many events of each day have no room.
    more: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Item(usize),
    More(Date),
    Day(Date),
}

#[derive(Default)]
pub struct State {
    pub wide: f32,
    high: f32,
    /// The first day of the first week that can be scrolled to.
    base: Option<Date>,
    /// Go to the month of this day.
    aim: Option<Date>,
    pub items: Vec<Item>,
    /// Which weeks from `base` on are worked out, and how they look.
    from: i64,
    weeks: Vec<Week>,
    /// The days of a week that show, from its first.
    days: Vec<i64>,
    cell: f32,
    rev: u64,
    pub hover: Option<Hit>,
    scroll: ScrollHandle,
    pending: Cell<Option<f32>>,
    ask: bool,
    named: Option<Date>,
    flight: Option<Flight<What>>,
    answers: Option<Answers>,
    /// How far below where they stand the weeks are.
    slide: Option<Drift>,
}

impl State {
    pub fn aim(&mut self, d: Date) {
        self.aim = Some(d);
    }

    /// The size of the text changed: the week at the top stays there.
    pub fn refit(&mut self) {
        if let Some(d) = self.first_shown() {
            self.aim = Some(plus(d, 6));
        }
    }

    fn offset(&self) -> f32 {
        -self.pending.get().unwrap_or_else(|| f32::from(self.scroll.offset().y))
    }

    /// The first day of the week at the top.
    pub fn first_shown(&self) -> Option<Date> {
        Some(plus(self.base?, (self.offset() / self.cell.max(1.0)).round() as i64 * 7))
    }

    fn rows(&self) -> f32 {
        (self.high / self.cell.max(1.0)).max(1.0)
    }

    /// The month the header names: that of the week in the middle.
    pub fn named(&self, today: Date) -> Date {
        let Some(base) = self.base else { return today };
        let middle = ((self.offset() + self.high / 2.0) / self.cell.max(1.0)).floor() as i64;
        plus(base, middle * 7 + 3)
    }

    /// Whether a day is among the weeks in view.
    pub fn has(&self, d: Date) -> bool {
        self.first_shown().is_some_and(|f| (0..(self.rows().floor() as i32 * 7)).contains(&away(d, f)))
    }

    fn step(&self) -> f32 {
        ((self.wide - SCROLL_BAR) / self.days.len().max(1) as f32).max(16.0)
    }

    fn day(&self, week: i64, col: usize) -> Date {
        plus(self.base.unwrap_or_default(), week * 7 + self.days[col])
    }

    /// Everything that is drawn, week by week.
    fn pieces(&self) -> Vec<Piece<What>> {
        let mut out = Vec::new();
        for (w, week) in (self.from..).zip(&self.weeks) {
            out.extend(week.lines.iter().map(|l| Piece { item: l.item, at: row_of(self, w, l.col, 1, l.row), what: What::Line(w, *l) }));
            out.extend(week.bars.iter().map(|b| Piece { item: b.item, at: row_of(self, w, b.col, b.span, b.row), what: What::Bar(w, *b) }));
        }
        out
    }

    /// Goes a step on with all that moves. False: nothing does.
    pub fn go_on(&mut self) -> bool {
        Flight::step(&mut self.flight) | motion::step(&mut self.slide) | Answers::step(&mut self.answers)
    }
}

/// From one line of a day to the next.
fn pitch() -> f32 {
    sized().bar() + 1.0
}

/// How many lines fit in a day.
fn fits(cell: f32) -> usize {
    ((cell - sized().number() - 1.0) / pitch()).floor().max(1.0) as usize
}

/// Works out the weeks in view and some above and below them.
pub fn lay(v: &mut Main) {
    let start = v.book.week_start();
    let high = (v.room_high() - sized().month_names()).max(1.0);
    let today = v.today();
    let days: Vec<i64> = (0..7).filter(|i| !v.settings.hide_weekends || week_day(start, *i) < 5).collect();
    let (moves, here, turned) = (motion::moves(), v.here.is() && v.drag.is_none(), std::mem::take(&mut v.turned));
    let c = &mut v.month;
    let shape = |c: &State| (c.base, c.cell, c.high, c.wide, c.days.len());
    let (was, stood, way) = (shape(c), c.offset(), motion::at(c.slide.as_ref(), 0.0));
    let old = (moves && (here || c.flight.is_some())).then(|| (c.pieces(), c.from..c.from + c.weeks.len() as i64));
    let least = sized().number() + pitch() * 2.0 + 2.0;
    let rows = (high / least).floor().clamp(1.0, USUAL);
    let cell = (high / rows).floor();
    if (c.cell, c.high) != (cell, high) && c.aim.is_none() {
        c.refit();
    }
    (c.high, c.cell, c.days) = (high, cell, days);
    if let Some(d) = c.aim.take().or_else(|| c.base.is_none().then_some(today)) {
        let top = week_of(first_of_month(d), start);
        let here = c.base.map(|b| i64::from(away(top, b)) / 7).filter(|n| (30..WEEKS - 40).contains(n) && c.base.is_some_and(|b| b.weekday() == start));
        let n = here.unwrap_or_else(|| {
            c.base = Some(plus(top, -7 * (WEEKS / 2)));
            WEEKS / 2
        });
        c.pending.set(Some(-(n as f32) * cell));
        c.ask = true;
    }
    // (From where the weeks are now, if that isn't far.)
    let near = moves && c.base.is_some() && (was.0, was.1) == (c.base, cell);
    let by = c.offset() - stood;
    if !near || by.abs() > NEAR * cell {
        c.slide = None;
    } else if turned && by != 0.0 {
        c.slide = Some(Drift::from(by + way));
    }
    let first = (c.offset() / cell).floor() as i64;
    let past = ((c.offset() - motion::at(c.slide.as_ref(), 0.0)) / cell).floor() as i64;
    let from = (first - MORE).min(past - 1).max(0);
    let to = (first.max(past) + c.rows().ceil() as i64 + 1).max(first + c.rows().ceil() as i64 + MORE).min(WEEKS);
    let base = c.base.unwrap_or(today);
    let items = v.between(plus(base, from * 7), plus(base, to * 7));
    let c = &mut v.month;
    let most = fits(cell);
    c.weeks = (from..to).map(|w| week(&items, plus(base, w * 7), &c.days, most)).collect();
    let before = std::mem::replace(&mut c.items, items);
    c.from = from;
    let no = v.said_no(&before, &v.month.items);
    let c = &mut v.month;
    c.flight = old.filter(|_| was == shape(c)).and_then(|(pieces, weeks)| {
        let both = |w: &What| weeks.contains(&w.week()) && (from..to).contains(&w.week());
        Flight::on(c.flight.take(), (&before, &pieces), (&c.items, &c.pieces()), &v.same, &no, here, both)
    });
    c.answers = Answers::on(c.answers.take(), &before, &c.items, &v.same, here);
    c.named = Some(c.named(today));
    c.rev += 1;
    c.hover = None;
}

/// Which day of the week, from Monday, the `n`th of a week is.
fn week_day(start: jiff::civil::Weekday, n: i64) -> i64 {
    (i64::from(start.to_monday_zero_offset()) + n) % 7
}

fn week(items: &[Item], first: Date, days: &[i64], most: usize) -> Week {
    let day = |col: usize| plus(first, days[col]);
    let cols = days.len();
    let mut bars: Vec<Bar> = Vec::new();
    let mut lines: Vec<(usize, usize)> = Vec::new();
    for (n, i) in items.iter().enumerate() {
        let (a, b) = (i.h.first_day(), i.h.last_day());
        let has: Vec<usize> = (0..cols).filter(|c| (a..=b).contains(&day(*c))).collect();
        let (Some(from), Some(to)) = (has.first().copied(), has.last().copied()) else { continue };
        if i.h.in_hours() {
            // (Past midnight, it is in the day it begins on.)
            if day(from) == a {
                lines.push((from, n));
            }
        } else {
            bars.push(Bar { item: n, col: from, span: to - from + 1, row: 0, before: a < day(from), after: b > day(to) });
        }
    }
    bars.sort_by_key(|b| (b.col, std::cmp::Reverse(b.span), b.item));
    let spans: Vec<(i32, i32)> = bars.iter().map(|b| (b.col as i32, (b.col + b.span - 1) as i32)).collect();
    for (b, row) in bars.iter_mut().zip(layout::rows(&spans)) {
        b.row = row;
    }
    // Lines go in the rows that no bar takes, by their times.
    let mut placed: Vec<Line> = Vec::new();
    let mut limit = vec![most; cols];
    let mut more = vec![0; cols];
    for col in 0..cols {
        let taken: Vec<usize> = bars.iter().filter(|b| (b.col..b.col + b.span).contains(&col)).map(|b| b.row).collect();
        let mut free = (0..).filter(|r| !taken.contains(r));
        let mine: Vec<Line> = lines.iter().filter(|l| l.0 == col).map(|l| Line { item: l.1, col, row: free.next().unwrap_or(0) }).collect();
        if taken.iter().copied().chain(mine.iter().map(|l| l.row)).any(|r| r >= most) {
            limit[col] = most - 1;
        }
        more[col] = taken.iter().copied().chain(mine.iter().map(|l| l.row)).filter(|r| *r >= limit[col]).count();
        placed.extend(mine.into_iter().filter(|l| l.row < limit[col]));
    }
    // (A bar shows in the days that have room for its row.)
    let mut shown = Vec::new();
    for b in &bars {
        let has: Vec<usize> = (b.col..b.col + b.span).filter(|c| b.row < limit[*c]).collect();
        for run in has.chunk_by(|a, b| a + 1 == *b) {
            let (from, to) = (run[0], run[run.len() - 1]);
            shown.push(Bar { col: from, span: run.len(), before: b.before || from > b.col, after: b.after || to + 1 < b.col + b.span, ..*b });
        }
    }
    Week { bars: shown, lines: placed, more }
}

/// An event's place in the weeks, from the left and the top of them all.
fn row_of(c: &State, week: i64, col: usize, span: usize, row: usize) -> Bounds<Pixels> {
    let step = c.step();
    let y = week as f32 * c.cell + sized().number() + pitch() * row as f32;
    Bounds { origin: point(px(step * col as f32 + 3.0), px(y)), size: size(px(step * span as f32 - 6.0), px(sized().bar())) }
}

pub fn area(v: &Main) -> Bounds<Pixels> {
    let o = v.origin();
    Bounds { origin: point(o.x, o.y + px(sized().month_names())), size: size(px(v.month.wide), px(v.month.high)) }
}

/// Where “2 more” is that an event is in.
fn more_of(c: &State, key: &str) -> Option<Bounds<Pixels>> {
    let day = c.items.iter().find(|i| i.key == key)?.h.first_day();
    let n = i64::from(away(day, c.base?));
    let col = c.days.iter().position(|d| *d == n.rem_euclid(7))?;
    Some(row_of(c, n.div_euclid(7), col, 1, fits(c.cell) - 1))
}

pub fn place_of(v: &Main, key: &str) -> Option<Bounds<Pixels>> {
    let (c, a) = (&v.month, area(v));
    let at = c.weeks.iter().enumerate().find_map(|(w, week)| {
        let w = c.from + w as i64;
        let bar = week.bars.iter().find(|b| c.items[b.item].key == key).map(|b| row_of(c, w, b.col, b.span, b.row));
        bar.or_else(|| week.lines.iter().find(|l| c.items[l.item].key == key).map(|l| row_of(c, w, l.col, 1, l.row)))
    });
    let at = at.or_else(|| more_of(c, key))?;
    let r = Bounds { origin: point(a.left() + at.left(), a.top() + at.top() - px(c.offset())), size: at.size };
    r.intersects(&a).then(|| r.intersect(&a))
}

fn hit(v: &Main, at: Point<Pixels>) -> Option<Hit> {
    let (c, a) = (&v.month, area(v));
    let inside = point(at.x - a.left(), at.y - a.top() + px(c.offset()));
    let col = (f32::from(inside.x) / c.step()).floor();
    if !a.contains(&at) || col < 0.0 || col >= c.days.len() as f32 {
        return None;
    }
    let (w, col) = ((f32::from(inside.y) / c.cell).floor() as i64, col as usize);
    let day = c.day(w, col);
    let Some(week) = c.weeks.get(usize::try_from(w - c.from).ok()?) else { return Some(Hit::Day(day)) };
    if let Some(b) = week.bars.iter().find(|b| row_of(c, w, b.col, b.span, b.row).contains(&inside)) {
        return Some(Hit::Item(b.item));
    }
    if let Some(l) = week.lines.iter().find(|l| row_of(c, w, l.col, 1, l.row).contains(&inside)) {
        return Some(Hit::Item(l.item));
    }
    if week.more[col] > 0 && row_of(c, w, col, 1, fits(c.cell) - 1).contains(&inside) {
        return Some(Hit::More(day));
    }
    Some(Hit::Day(day))
}

/// The day under the pointer, or the nearest one.
pub fn at(v: &Main, at: Point<Pixels>) -> Option<At> {
    let (c, a) = (&v.month, area(v));
    let col = (f32::from(at.x - a.left()) / c.step()).floor().clamp(0.0, c.days.len().max(1) as f32 - 1.0) as usize;
    let y = f32::from(at.y.max(a.top()).min(a.bottom() - px(1.0)) - a.top()) + c.offset();
    (c.cell > 0.0 && !c.days.is_empty()).then(|| At::Day(c.day((y / c.cell).floor() as i64, col)))
}

/// Scrolls the weeks by this much. False: they are at their end.
pub fn nudge(v: &mut Main, by: f32, cx: &mut Cx<Main>) -> bool {
    let c = &mut v.month;
    let was = c.offset();
    let y = (was - by).clamp(0.0, (c.cell * WEEKS as f32 - c.high).max(0.0));
    c.pending.set(Some(-y));
    c.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(-y)));
    cx.invalidate();
    y != was
}

fn paint_names(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (c, step) = (&v.month, v.month.step());
    let quiet = marks::quiet(&p, p.document_background);
    for col in 0..c.days.len() {
        let d = c.day(0, col);
        let (long, short) = (words::weekday_long(d), words::weekday_short(d));
        let room = step - 12.0;
        let name = [long, short.clone()].into_iter().find(|t| style::text_width_app(t, sized().plain(), &marks::plain()) <= room).unwrap_or_else(|| short.chars().take(1).collect());
        let at = style::label(g, b.left() + px(step * col as f32 + 8.0), b.center().y, style::Align::Left, name, sized().plain(), marks::plain(), quiet);
        g.agent(agent::Node { role: "Label", name: Some(words::weekday_long(d).into()), bounds: at, enabled: true, ..Default::default() });
    }
    style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&p));
}

fn paint(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (z, c, today, step) = (sized(), &v.month, v.today(), v.month.step());
    let seen = g.visible_bounds();
    let named = c.named.unwrap_or(today);
    let clip = g.content_mask().bounds;
    // (While the weeks slide, those that will show are worked out too:
    // whoever reads the window finds them where they will stand.)
    let (stand, slide) = (b, motion::at(c.slide.as_ref(), 0.0));
    let b = Bounds { origin: point(b.left(), b.top() + px(slide)), size: b.size };
    let end = c.from + c.weeks.len() as i64;
    let row = |y: Pixels, b: Bounds<Pixels>| f32::from(y - b.top()) / c.cell;
    let first = (row(seen.top(), b).min(row(seen.top(), stand)).floor() as i64).max(c.from);
    let last = (row(seen.bottom(), b).max(row(seen.bottom(), stand)).ceil() as i64).min(end);
    let other = |d: Date| (d.year(), d.month()) != (named.year(), named.month());
    let ground = |w: i64, col: usize| {
        let d = c.day(w, col);
        match () {
            () if d == today => mix(p.document_background, p.control_highlight, 0.07),
            () if other(d) => mix(p.document_background, p.document_text, 0.032),
            () => p.document_background,
        }
    };
    let to_stand = |r: Bounds<Pixels>| Bounds { origin: point(r.left(), r.top() - px(slide)), size: r.size };
    for w in first..last {
        let week = &c.weeks[(w - c.from) as usize];
        for (col, more) in week.more.iter().copied().enumerate().take(c.days.len()) {
            let (d, ground) = (c.day(w, col), ground(w, col));
            let at = |col: usize, row: i64| point(b.left() + px(step * col as f32), b.top() + px(c.cell * row as f32));
            let cell = Bounds::from_corners(at(col, w), at(col + 1, w + 1));
            if ground != p.document_background {
                style::fill_rect(g, style::snap(g, cell), style::c(ground));
            }
            if col > 0 {
                style::vline(g, cell.left(), cell.top(), cell.bottom(), marks::rule(&p));
            }
            if w > 0 {
                style::hline(g, cell.left(), if col + 1 == c.days.len() { b.right() } else { cell.right() }, cell.top(), marks::rule(&p));
            }
            let cy = cell.top() + px(z.grown(14.0, 0.9));
            let x = cell.left() + px(7.0);
            // (The first has its month with it, as the language writes a
            // date: "1 January", "1 января", "1月1日".)
            let whole = Some(words::day_month(d)).filter(|t| d.day() == 1 && style::text_width_app(t, z.plain(), &marks::bold()) + 14.0 <= f32::from(cell.size.width));
            let number = whole.unwrap_or_else(|| d.day().to_string());
            let faint = marks::faint(&p, ground);
            let mut end = x;
            if d == today {
                let wide = style::text_width_app(&number, z.plain(), &marks::bold()) + 12.0;
                end = marks::pill(g, point(x + px(wide / 2.0 - 2.0), cy), &number, (wide, z.grown(17.0, 1.5)), z.plain(), marks::bold(), &p).right();
            } else {
                let (font, ink) = if other(d) { (marks::plain(), faint) } else { (marks::bold(), style::c(p.document_text)) };
                end = end.max(style::label(g, x, cy, style::Align::Left, number, z.plain(), font, ink).right());
            }
            if col == 0 {
                let said = crate::say!("week {}", d.iso_week_date().week());
                if style::text_width_app(&said, z.small(), &marks::plain()) + 8.0 <= f32::from(cell.right() - px(7.0) - end) {
                    marks::beside(g, cell.right() - px(7.0), cy, style::Align::Right, said, (z.small(), z.plain()), marks::plain(), faint);
                }
            }
            g.agent(agent::Node { role: "Cell", name: Some(words::date_long(d, today).into()), bounds: to_stand(cell), enabled: true, clickable: true, ..Default::default() });
            if more > 0 {
                let r = row_of(c, w, col, 1, fits(c.cell) - 1);
                let r = style::snap(g, Bounds { origin: b.origin + r.origin, size: r.size });
                let said = count(more, "1 more", "{n} more");
                let ink = if c.hover == Some(Hit::More(d)) { style::c(p.document_text) } else { marks::quiet(&p, ground) };
                let x = r.left() + px(17.0);
                let at = style::label_fit(g, x, r.center().y, style::Align::Left, said.clone(), z.event(), marks::plain(), ink, r.size.width - px(20.0));
                g.agent(agent::Node::button(said, to_stand(at)));
            }
        }
    }
    let mut lit = None;
    let mut piece = |g: &mut Painter, what: What, item: &Item, hover: bool, (at, shown, over): (Bounds<Pixels>, f32, bool), stands: Option<Bounds<Pixels>>, fades: bool| {
        let moved = |b: Bounds<Pixels>, r: Bounds<Pixels>| Bounds { origin: b.origin + r.origin, size: r.size };
        let was = c.answers.as_ref().and_then(|a| a.of(&item.key));
        let to = draw::Place { at: moved(b, at), shown, fades, was, over, stands: stands.map(|r| (moved(stand, r), clip)) };
        let look = draw::State { hover, ..v.state(item) };
        match what {
            What::Line(w, l) => draw::line(g, to, &item.h, look, ground(w, l.col), &v.now, &p),
            What::Bar(w, bar) => draw::bar(g, to, &item.h, look, (bar.before, bar.after), ground(w, bar.col), &v.now, &p),
        }
        lit = Some((to.at, v.light_on(&item.key))).filter(|l| l.1 > 0.0).or(lit);
    };
    for (o, shown) in c.flight.iter().flat_map(Flight::gone) {
        piece(g, o.what, &o.item, false, (o.at, shown, false), None, o.fades);
    }
    let all = c.pieces();
    // (Those that go to another day go over the others.)
    let over = |n: usize| c.flight.as_ref().is_some_and(|w| w.travels(n, all[n].at));
    for past in [false, true] {
        for (n, one) in all.iter().enumerate().filter(|(n, one)| over(*n) == past && (past || (first..last).contains(&one.what.week()))) {
            let (at, shown) = c.flight.as_ref().map_or((one.at, 1.0), |w| w.at(n, one.at));
            let moves = c.flight.as_ref().is_some_and(|w| w.moves(n));
            piece(g, one.what, &c.items[one.item], c.hover == Some(Hit::Item(one.item)), (at, shown, moves), Some(one.at), false);
        }
        if c.flight.is_none() {
            break;
        }
    }
    let hidden = || v.light().and_then(|(key, _)| Some((more_of(c, key)?, v.light_on(key)))).map(|(r, strong)| (Bounds { origin: b.origin + r.origin, size: r.size }, strong));
    if let Some((at, strong)) = lit.or_else(hidden) {
        motion::light(g, at, strong);
    }
}

fn drawn(v: &Main) -> u64 {
    let c = &v.month;
    let hover = match c.hover {
        Some(Hit::Item(n)) => (1, n as i32),
        Some(Hit::More(d)) => (2, away(d, v.today())),
        _ => (0, 0),
    };
    let named = c.named.map(|d| (d.year(), d.month()));
    let far = (c.flight.as_ref().map(|f| f.far().to_bits()), motion::at(c.slide.as_ref(), 0.0).to_bits(), c.answers.as_ref().map(|a| a.far().to_bits()));
    style::key((c.rev, hover, &v.on, v.focused, c.wide.to_bits(), named, far, v.light(), v.faint()))
}

/// The weeks moved: the header names another month, and more of them are
/// worked out when the end of those that are comes near.
fn scrolled(v: &mut Main, cx: &mut Cx<Main>) {
    let today = v.today();
    let c = &mut v.month;
    c.pending.set(None);
    let named = c.named(today);
    if c.named.is_none_or(|n| (n.year(), n.month()) != (named.year(), named.month())) {
        c.named = Some(named);
        cx.invalidate();
    }
    let first = (c.offset() / c.cell.max(1.0)).floor() as i64;
    let last = first + c.rows().ceil() as i64;
    let (from, to) = (c.from, c.from + c.weeks.len() as i64);
    if first - 1 < from && from > 0 || last + 1 > to && to < WEEKS {
        lay(v);
        cx.invalidate();
    }
}

pub fn reveal(v: &mut Main, key: &str, cx: &mut Cx<Main>) {
    if place_of(v, key).is_none()
        && let Some(day) = v.month.items.iter().find(|i| i.key == key).map(|i| i.h.first_day())
    {
        v.month.aim(day);
        lay(v);
        cx.invalidate();
    }
}

pub fn view(v: &mut Main, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    if std::mem::take(&mut v.month.ask)
        && let Some(y) = v.month.pending.get()
    {
        v.month.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(y)));
    }
    let c = &v.month;
    let names = olo_kit::view_canvas::<Main>(paint_names).key_by::<Main>(|v| style::key((v.month.wide.to_bits(), &v.month.days, v.month.base.map(|d| d.to_string())))).w_full().h(px(sized().month_names())).flex_shrink_0();
    let cells = olo_kit::view_canvas::<Main>(paint).key_by::<Main>(drawn).absolute().inset_0();
    let inner = div().relative().w_full().h(px(c.cell * WEEKS as f32)).child(cells);
    let weeks = ScrollView::new(&c.scroll).border(false).background(p.document_background).on_scroll(cx.listener(|v: &mut Main, _: &Point<Pixels>, cx| scrolled(v, cx))).child(inner);
    div()
        .size_full()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                match hit(v, e.position) {
                    Some(Hit::More(d)) => v.day_menu(d, None, e.position, cx),
                    Some(Hit::Item(n)) => {
                        let item = v.month.items[n].clone();
                        let Some(when) = at(v, e.position) else { return };
                        drag::press(v, Some(item), None, when, (None, None), e, cx);
                    }
                    Some(Hit::Day(d)) => drag::press(v, None, None, At::Day(d), (None, None), e, cx),
                    None => v.choose(None, cx),
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                match hit(v, e.position) {
                    Some(Hit::Item(n)) => {
                        let key = v.month.items[n].key.clone();
                        v.event_menu(&key, e.position, cx);
                    }
                    Some(Hit::Day(d) | Hit::More(d)) => v.day_menu(d, None, e.position, cx),
                    None => {}
                }
            }),
        )
        .on_drag_move(cx.listener(drag::moved))
        .on_mouse_up(MouseButton::Left, cx.listener(drag::let_go))
        .on_mouse_up_out(MouseButton::Left, cx.listener(drag::let_go))
        .on_mouse_move(cx.listener(|v: &mut Main, e: &MouseMoveEvent, cx| {
            if v.drag.is_some() {
                return;
            }
            let over = hit(v, e.position).filter(|h| !matches!(h, Hit::Day(_)));
            if v.month.hover != over {
                v.month.hover = over;
                cx.invalidate();
            }
        }))
        .on_hover(cx.listener(|v: &mut Main, over: &bool, cx| {
            if !over && v.month.hover.take().is_some() {
                cx.invalidate();
            }
        }))
        .child(names)
        .child(div().relative().w_full().flex_1().min_h_0().child(weeks))
        .into_element()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use datebook_core::{
        days::Happening,
        model::{CalId, Event},
    };
    use jiff::civil::date;
    use serde_json::json;

    use super::*;

    fn item(id: &str, first: Date, days: i64, hour: Option<i8>) -> Item {
        let cal = CalId::new("sam@example.com", "sam@example.com");
        let last = plus(first, days);
        let v = json!({ "id": id, "summary": id, "start": { "date": first.to_string() }, "end": { "date": last.to_string() } });
        let zone = jiff::tz::TimeZone::UTC;
        let start = first.at(hour.unwrap_or(0), 0, 0, 0).to_zoned(zone.clone()).unwrap();
        let end = match hour {
            Some(h) => first.at(h + 1, 0, 0, 0).to_zoned(zone).unwrap(),
            None => last.at(0, 0, 0, 0).to_zoned(zone).unwrap(),
        };
        let h = Happening { event: Arc::new(Event::read(&cal, &v, None).unwrap()), also: Vec::new(), start, end, all_day: hour.is_none(), colours: vec![[0, 0, 0]] };
        Item { key: h.key(), h }
    }

    /// Everything of a day is there: in a bar, in a line, or counted.
    #[test]
    fn nothing_of_a_day_is_left_out_or_covered() {
        let monday = date(2027, 1, 11);
        let items = vec![
            item("fair", date(2027, 1, 9), 5, None),
            item("away", date(2027, 1, 12), 2, None),
            item("birthday", date(2027, 1, 12), 1, None),
            item("standup", date(2027, 1, 12), 1, Some(9)),
            item("review", date(2027, 1, 12), 1, Some(14)),
            item("dinner", date(2027, 1, 14), 1, Some(19)),
        ];
        let days: Vec<i64> = (0..7).collect();
        for most in 1..7 {
            let w = week(&items, monday, &days, most);
            for col in 0..7 {
                let d = plus(monday, col as i64);
                let there = items.iter().filter(|i| (i.h.first_day()..=i.h.last_day()).contains(&d)).count();
                let mut rows: Vec<usize> = w.bars.iter().filter(|b| (b.col..b.col + b.span).contains(&col)).map(|b| b.row).chain(w.lines.iter().filter(|l| l.col == col).map(|l| l.row)).collect();
                assert_eq!(rows.len() + w.more[col], there, "{most} rows, {d}");
                if w.more[col] > 0 {
                    rows.push(most - 1);
                }
                rows.sort_unstable();
                let n = rows.len();
                rows.dedup();
                assert_eq!(rows.len(), n, "{most} rows, {d}: two in one row");
                assert!(rows.iter().all(|r| *r < most), "{most} rows, {d}: under the foot of its day");
            }
        }
    }
}
