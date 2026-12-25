//! The year: twelve small months. A day is shaded by how many hours are
//! taken, and what lasts whole days is a line under them, so that a
//! holiday shows as one stretch.

use datebook_core::{days::Happening, layout, model::Rgb};
use jiff::{ToSpan as _, civil::Date};
use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, Painter, ParentElement as _, Pixels, Point, ScrollHandle, Styled as _, agent, div,
    point, px, size, style, theme, tip,
    widgets::{SCROLL_BAR, ScrollView},
};
use olo_theme::mix;

use crate::{
    draw::{self, Sure},
    marks,
    sizes::sized,
    win::{Item, Main, first_of_month, week_of},
    words::{self, away, count, plus, w},
};

const INSET: f32 = 20.0;
const BESIDE: f32 = 28.0;
const UNDER: f32 = 14.0;
/// Lines under a day, and from one to the next.
const LINES: usize = 2;
const LINE: f32 = 3.0;
/// How many events a tip names.
const NAMED: usize = 9;
const TIP: &str = "year-day";

/// How much of a day is taken: from no hours to most of them.
const SHADES: [f32; 4] = [0.0, 0.12, 0.25, 0.40];

/// Something of whole days, as day numbers of the year.
#[derive(Debug, Clone, Copy)]
struct Span {
    from: i32,
    to: i32,
    row: usize,
    colour: Rgb,
}

#[derive(Default)]
pub struct State {
    pub wide: f32,
    high: f32,
    /// What the scroll bar takes, when the months don't fit.
    bar: f32,
    year: i16,
    items: Vec<Item>,
    /// The minutes that are taken, for each day.
    taken: Vec<i64>,
    spans: Vec<Span>,
    /// Months beside each other, and the size of a day.
    cols: usize,
    cell: (f32, f32),
    rev: u64,
    pub hover: Option<Date>,
    scroll: ScrollHandle,
    /// The chosen day's month has to come into view.
    pub aim: bool,
}

impl State {
    fn first(&self) -> Date {
        Date::new(self.year, 1, 1).unwrap_or_default()
    }

    fn month_wide(&self) -> f32 {
        self.cell.0 * 8.0
    }

    fn month_high(&self) -> f32 {
        name_high() + sized().letters() + self.cell.1 * 6.0
    }

    /// The room between two months that stand beside each other.
    fn gap(&self) -> f32 {
        let free = self.wide - self.bar - 2.0 * INSET - self.month_wide() * self.cols as f32;
        if self.cols > 1 { (free / (self.cols - 1) as f32).floor() } else { 0.0 }
    }

    fn all_high(&self) -> f32 {
        let rows = 12usize.div_ceil(self.cols.max(1)) as f32;
        2.0 * UNDER + rows * self.month_high() + (rows - 1.0) * UNDER
    }

    /// How far they are scrolled.
    fn offset(&self) -> f32 {
        if self.bar > 0.0 { -f32::from(self.scroll.offset().y) } else { 0.0 }
    }

    /// Where a month is, from the top of them all.
    fn month(&self, m: usize) -> Point<Pixels> {
        let (col, row) = (m % self.cols.max(1), m / self.cols.max(1));
        point(px(INSET + (self.month_wide() + self.gap()) * col as f32), px(UNDER + (self.month_high() + UNDER) * row as f32))
    }
}

fn name_high() -> f32 {
    sized().grown(24.0, 1.5)
}

/// Whether something of whole days stands out in a year. What is there
/// every week doesn't, and neither does where someone works.
fn stands_out(v: &Main, h: &Happening) -> bool {
    let e = &h.event;
    let repeats = v.series_of(e).is_some_and(|s| s.repeat.iter().any(|l| l.starts_with("RRULE") && !l.contains("FREQ=YEARLY")));
    h.all_day && e.kind != datebook_core::model::Kind::Place && !repeats
}

pub fn lay(v: &mut Main) {
    let year = v.at().year();
    let first = Date::new(year, 1, 1).unwrap_or_default();
    let n = away(first.last_of_year(), first) + 1;
    let items = v.events(first, plus(first, i64::from(n)));
    let mut taken = vec![0i64; n as usize];
    // (Two at once take the time once.)
    let mut until = i64::MIN;
    let mut spans = Vec::new();
    for i in items.iter().filter(|i| draw::sure(&i.h) != Sure::No) {
        let h = &i.h;
        if stands_out(v, h) {
            let (from, to) = (away(h.first_day(), first).max(0), away(h.last_day(), first).min(n - 1));
            spans.push(Span { from, to, row: 0, colour: h.colours.first().copied().unwrap_or([128; 3]) });
        } else if !h.all_day && !h.event.free {
            let (mut a, b) = (h.start.timestamp().as_second().max(until), h.end.timestamp().as_second());
            until = until.max(b);
            // Its hours count on the days they are in.
            for day in away(h.first_day(), first).max(0)..=away(h.last_day(), first).min(n - 1) {
                let end = datebook_core::days::midnight(plus(first, i64::from(day) + 1), v.now.time_zone()).timestamp().as_second();
                if a < b.min(end) {
                    taken[day as usize] += (b.min(end) - a) / 60;
                }
                a = a.max(end);
            }
        }
    }
    spans.sort_by_key(|s| (s.from, -s.to));
    let of: Vec<(i32, i32)> = spans.iter().map(|s| (s.from, s.to)).collect();
    for (s, row) in spans.iter_mut().zip(layout::rows(&of)) {
        s.row = row;
    }
    spans.retain(|s| s.row < LINES);

    let z = sized();
    let c = &mut v.year;
    (c.year, c.items, c.taken, c.spans) = (year, items, taken, spans);
    let room = v.high - crate::view::HEADER;
    let c = &mut v.year;
    c.high = room;
    // As many months beside each other as have room, and as high as lets
    // all of them show.
    let (least_w, least_h) = (z.grown(22.0, 1.6), z.grown(19.0, 1.4));
    let wide = |cols: usize, bar: f32| ((c.wide - bar - 2.0 * INSET - BESIDE * (cols - 1) as f32) / cols as f32 / 8.0).floor();
    let cols = [4, 3, 2, 1].into_iter().find(|n| wide(*n, SCROLL_BAR) >= least_w).unwrap_or(1);
    let rows = 12usize.div_ceil(cols) as f32;
    let high = (((room - UNDER * (rows + 1.0)) / rows - name_high() - z.letters()) / 6.0).floor();
    c.cols = cols;
    c.cell.1 = high.clamp(least_h, least_h * 1.7);
    c.bar = if c.all_high() > room { SCROLL_BAR } else { 0.0 };
    c.cell.0 = wide(cols, c.bar).clamp(16.0, z.grown(40.0, 2.0));
    c.rev += 1;
    c.hover = None;
}

/// A day's place, from the top of all months.
fn place(c: &State, d: Date, start: jiff::civil::Weekday) -> Bounds<Pixels> {
    let first = first_of_month(d);
    let n = away(d, week_of(first, start));
    let at = c.month(d.month() as usize - 1);
    let (w, h) = c.cell;
    let top = name_high() + sized().letters();
    Bounds { origin: at + point(px(w * (1 + n % 7) as f32), px(top + h * (n / 7) as f32)), size: size(px(w), px(h)) }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    Day(Date),
    Month(Date),
}

fn hit(v: &Main, at: Point<Pixels>) -> Option<Hit> {
    let (c, o) = (&v.year, v.origin());
    let at = point(at.x - o.x, at.y - o.y + px(c.offset()));
    let start = v.book.week_start();
    (0..12).find_map(|m| {
        let first = Date::new(c.year, m as i8 + 1, 1).ok()?;
        let from = c.month(m);
        let whole = Bounds { origin: from, size: size(px(c.month_wide()), px(c.month_high())) };
        if !whole.contains(&at) {
            return None;
        }
        if at.y < from.y + px(name_high()) {
            return Some(Hit::Month(first));
        }
        (1..=first.days_in_month()).filter_map(|d| Date::new(c.year, m as i8 + 1, d).ok()).find(|d| place(c, *d, start).contains(&at)).map(Hit::Day)
    })
}

/// What a day has, for its tip.
fn said(v: &Main, d: Date) -> String {
    let c = &v.year;
    let of: Vec<&Item> = c.items.iter().filter(|i| (i.h.first_day()..=i.h.last_day()).contains(&d)).collect();
    let mut lines = vec![words::date_long(d, v.today())];
    let taken = c.taken.get(away(d, c.first()) as usize).copied().unwrap_or(0);
    if taken > 0 {
        lines[0] = say!("{}, {}", lines[0], say!("{} taken", words::long(taken)));
    }
    let most = if of.len() > NAMED { NAMED - 1 } else { NAMED };
    for i in of.iter().take(most) {
        let time = if i.h.all_day || i.h.first_day() != d { w("all day").to_string() } else { words::hour(i.h.start.time()) };
        lines.push(format!("{time}  {}", words::title(&i.h.event)));
    }
    if of.len() > most {
        lines.push(count(of.len() - most, "1 more", "{n} more"));
    }
    lines.join("\n")
}

fn paint(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (z, c, today, on, start) = (sized(), &v.year, v.today(), v.at(), v.book.week_start());
    let ground = p.document_background;
    let (quiet, faint, ink) = (marks::quiet(&p, ground), marks::faint(&p, ground), style::c(p.document_text));
    let seen = g.visible_bounds();
    let first = c.first();
    for m in 0..12usize {
        let Ok(month) = Date::new(c.year, m as i8 + 1, 1) else { continue };
        let at = b.origin + c.month(m);
        let whole = Bounds { origin: at, size: size(px(c.month_wide()), px(c.month_high())) };
        if !whole.intersects(&seen) {
            continue;
        }
        let name = words::capital(&words::month(month));
        let r = style::label(g, at.x + px(c.cell.0 + 5.0), at.y + px(name_high() / 2.0), style::Align::Left, name.clone(), z.plain() + 1.0, marks::bold(), ink);
        g.agent(agent::Node::button(name, r));
        let base = week_of(month, start);
        let letters = at.y + px(name_high() + z.letters() / 2.0 - 1.0);
        for n in 0..7 {
            let name = words::weekday_letter(plus(base, n));
            style::label(g, at.x + px(c.cell.0 * (n as f32 + 1.5)), letters, style::Align::Center, name, z.small(), marks::plain(), quiet);
        }
        let days: Vec<Date> = (0..month.days_in_month()).map(|n| plus(month, i64::from(n))).collect();
        // (The lines have the foot of the day.)
        let tall = c.cell.1 - LINE * LINES as f32 - 1.0;
        let boxed = |g: &Painter, d: Date| {
            let r = place(c, d, start);
            style::snap(g, Bounds { origin: b.origin + r.origin + point(px(1.0), px(0.5)), size: size(r.size.width - px(2.0), px(tall)) })
        };
        // The numbers of the weeks.
        for week in days.chunk_by(|_, b| b.weekday() != start) {
            let y = boxed(g, week[0]).center().y;
            // (By the week's Thursday, wherever it begins.)
            let of = plus(week_of(week[0], start), i64::from((4 - start.to_monday_one_offset()).rem_euclid(7)));
            marks::beside(g, at.x + px(c.cell.0 - 5.0), y, style::Align::Right, of.iso_week_date().week().to_string(), (z.small(), z.event()), marks::plain(), faint);
            // The lines of whole days, week by week.
            let (from, to) = (away(week[0], first), away(week[week.len() - 1], first));
            for s in c.spans.iter().filter(|s| s.from <= to && s.to >= from) {
                let (x0, x1) = (place(c, plus(first, i64::from(s.from.max(from))), start), place(c, plus(first, i64::from(s.to.min(to))), start));
                let y = b.top() + x0.bottom() - px(LINE * (LINES - s.row) as f32 + 0.5);
                let (l, r) = (if s.from >= from { 3.0 } else { 0.0 }, if s.to <= to { 3.0 } else { 0.0 });
                let line = Bounds::from_corners(point(b.left() + x0.left() + px(l), y), point(b.left() + x1.right() - px(r), y + px(2.0)));
                style::fill_rect(g, style::snap(g, line), style::c(draw::colour(s.colour, ground)));
            }
        }
        for d in days {
            let r = place(c, d, start);
            let r = Bounds { origin: b.origin + r.origin, size: r.size };
            let taken = c.taken.get(away(d, first) as usize).copied().unwrap_or(0);
            // (A short meeting every morning would shade all days alike.)
            let shade = match taken {
                ..60 => 0,
                60..180 => 1,
                180..330 => 2,
                _ => 3,
            };
            let box_ = boxed(g, d);
            let mut behind = mix(ground, p.control_highlight, SHADES[shade]);
            if d == on && d != today {
                behind = style::selection_ground(&p, ground, v.focused);
            }
            if behind != ground {
                g.paint_quad(olo_kit::fill(box_, style::c(behind)).corner_radii(px(3.0)));
            }
            let middle = box_.center();
            if d == today {
                marks::pill(g, middle, &d.day().to_string(), (z.grown(22.0, 1.5), tall.min(z.grown(17.0, 1.25))), z.event(), marks::bold(), &p);
            } else {
                style::label(g, middle.x, middle.y, style::Align::Center, d.day().to_string(), z.event(), marks::plain(), ink);
            }
            if c.hover == Some(d) {
                let line = style::hairline(g);
                g.paint_quad(olo_kit::fill(box_, style::c([0, 0, 0, 0])).corner_radii(px(3.0)).border_widths(line).border_color(quiet));
            }
            let value = (taken > 0).then(|| say!("{} taken", words::long(taken)).into());
            g.agent(agent::Node { role: "Button", name: Some(words::date_long(d, today).into()), value, bounds: r, enabled: true, clickable: true, selected: Some(d == on), ..Default::default() });
        }
    }
}

/// The pointer is on another day, or on none.
fn over(v: &mut Main, d: Option<Date>, cx: &mut Cx<Main>) {
    if v.year.hover == d {
        return;
    }
    v.year.hover = d;
    tip::hover(cx, TIP, "", Bounds::default(), false);
    if let Some(d) = d {
        let r = place(&v.year, d, v.book.week_start());
        let o = v.origin();
        let r = Bounds { origin: point(o.x + r.left(), o.y + r.top() - px(v.year.offset())), size: r.size };
        tip::hover(cx, TIP, said(v, d), r, true);
    }
    cx.invalidate();
}

/// Another day is chosen with the arrows, in the next year too.
pub fn step(v: &mut Main, key: &str, cx: &mut Cx<Main>) {
    let by = match key {
        "up" => -7,
        "down" => 7,
        "left" => -1,
        _ => 1,
    };
    let d = plus(v.at(), by);
    v.day = Some(d).filter(|d| *d != v.today());
    v.rework(cx);
    let r = place(&v.year, d, v.book.week_start());
    show(&v.year, r.top().into(), r.bottom().into(), cx);
}

/// Scrolls as far as it takes to have this in view.
fn show(c: &State, top: f32, foot: f32, cx: &mut Cx<Main>) {
    let shown = c.offset();
    if top < shown {
        scroll(c, top - UNDER, cx);
    } else if foot > shown + c.high {
        scroll(c, foot + UNDER - c.high, cx);
    }
}

fn scroll(c: &State, to: f32, cx: &mut Cx<Main>) {
    c.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(-to.clamp(0.0, (c.all_high() - c.high).max(0.0)))));
}

/// As many years on or back.
pub fn turn(d: Date, by: i32) -> Date {
    d.checked_add(by.years()).unwrap_or(d)
}

fn drawn(v: &Main) -> u64 {
    let c = &v.year;
    let days = [c.hover, Some(v.at()), Some(v.today())].map(|d| d.map(|d| away(d, c.first())));
    style::key((c.rev, days, v.focused, c.wide.to_bits(), c.high.to_bits()))
}

pub fn view(v: &mut Main, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    if std::mem::take(&mut v.year.aim) {
        let c = &v.year;
        // (Its month at the top, if it doesn't show already.)
        let top = f32::from(c.month(v.at().month() as usize - 1).y);
        if top < c.offset() || top + c.month_high() > c.offset() + c.high {
            scroll(c, top - UNDER, cx);
        }
    }
    let c = &v.year;
    let months = olo_kit::view_canvas::<Main>(paint).key_by::<Main>(drawn).absolute().inset_0();
    let inner = div().relative().w_full().h(px(c.all_high().max(c.high))).child(months);
    let all = if c.bar > 0.0 {
        ScrollView::new(&c.scroll).border(false).background(p.document_background).on_scroll(cx.listener(|v: &mut Main, _: &Point<Pixels>, cx| over(v, None, cx))).child(inner).into_element()
    } else {
        inner.into_element()
    };
    div()
        .size_full()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                v.focus.focus(cx);
                match hit(v, e.position) {
                    Some(Hit::Day(d)) => v.command_later(format!("open-week:{d}"), cx),
                    Some(Hit::Month(d)) => v.command_later(format!("open-month:{d}"), cx),
                    None => {}
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                if let Some(Hit::Day(d)) = hit(v, e.position) {
                    over(v, None, cx);
                    v.day_menu(d, None, e.position, cx);
                }
            }),
        )
        .on_mouse_move(cx.listener(|v: &mut Main, e: &MouseMoveEvent, cx| {
            let d = hit(v, e.position).and_then(|h| if let Hit::Day(d) = h { Some(d) } else { None });
            over(v, d, cx);
        }))
        .on_hover(cx.listener(|v: &mut Main, on: &bool, cx| {
            if !on {
                over(v, None, cx);
            }
        }))
        .child(all)
        .into_element()
}
