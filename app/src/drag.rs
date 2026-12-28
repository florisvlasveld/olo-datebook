//! Making, moving and stretching events with the pointer.

use std::time::Duration;

use datebook_core::days::{Happening, midnight};
use jiff::{ToSpan as _, Zoned, civil::Date};
use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Styled as _, TimerId, div, px, size,
};

use crate::{
    acts::{COPY, Touch, one, when_part},
    card::{self, What},
    fields, month, others, say, side,
    win::{Item, Main, Shape},
    week,
    words::{self, away, plus, w},
};

/// The key of an event that is being drawn.
pub const DRAWN: &str = "drawn";
/// Times go in steps of so many minutes.
const STEP: i32 = 15;
/// A press that moves less than this is a click.
pub const STILL: f64 = 5.0;
/// This near to the top or bottom, what is under the pointer scrolls.
const NEAR: f32 = 22.0;
const TICK: Duration = Duration::from_millis(16);
const DAY: i32 = 24 * 60;
/// A second click comes within this time and this near to the first, as Olo
/// counts them.
const TWICE: Duration = Duration::from_millis(400);
const NEAR_TO: f32 = 5.0;

/// Where the pointer is, as a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// In the hours, at a minute of the day.
    Hours(Date, i32),
    /// In the row of whole days.
    Whole(Date),
    /// On a day of a month, which says nothing about the hour.
    Day(Date),
}

impl At {
    pub fn day(self) -> Date {
        match self {
            At::Hours(d, _) | At::Whole(d) | At::Day(d) => d,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    New,
    Move,
    Stretch(End),
}

pub struct Drag {
    doing: Doing,
    item: Option<Item>,
    /// With Side by Side: the account of the column.
    account: Option<String>,
    /// A new event in a colleague's column is with them.
    with: Option<String>,
    from: At,
    press: Point<Pixels>,
    now: Point<Pixels>,
    copy: bool,
    started: bool,
    /// When it is now: start, end and whether it takes whole days.
    to: Option<(Zoned, Zoned, bool)>,
    timer: Option<TimerId>,
}

/// A press in the week or the month: what is under it, and when that is.
pub fn press(v: &mut Main, item: Option<Item>, end: Option<End>, at: At, (account, with): (Option<String>, Option<String>), e: &MouseDownEvent, cx: &mut Cx<Main>) {
    cancel(v, cx);
    if e.click_count == 2 {
        match (&item, at) {
            (Some(i), _) => {
                let key = i.key.clone();
                if v.open(&key, cx) && v.may(&i.h, Touch::Rest) {
                    card::edit(v, What::Title, cx);
                }
            }
            (None, At::Hours(d, m)) => {
                // (The half hour that was clicked, for the usual length.)
                let start = moment(v, d, m / 30 * 30);
                let end = start.saturating_add(v.usual_length().minutes());
                v.begin(&start, &end, false, account.as_deref(), cx);
                bring(v, with, cx);
            }
            (None, At::Whole(d)) => {
                let (start, end) = v.whole_days(d, d);
                v.begin(&start, &end, true, account.as_deref(), cx);
                bring(v, with, cx);
            }
            (None, At::Day(d)) => v.open_day(d, cx),
        }
        return;
    }
    match &item {
        // (The panel stays while it goes from one event to the next, or the
        // hours would widen for as long as the button is down.)
        Some(i) if v.docked() => {
            v.on = Some(i.key.clone());
            cx.invalidate();
        }
        _ => v.choose(item.as_ref().map(|i| i.key.clone()), cx),
    }
    // (An event that isn't made yet moves in its card.)
    let doing = match (&item, end) {
        (None, _) => Doing::New,
        (Some(_), Some(end)) => Doing::Stretch(end),
        (Some(_), None) => Doing::Move,
    };
    v.drag = Some(Drag { doing, item, account, with, from: at, press: e.position, now: e.position, copy: false, started: false, to: None, timer: None });
}

/// Invites the one in whose column a new event was drawn.
fn bring(v: &mut Main, with: Option<String>, cx: &mut Cx<Main>) {
    if let Some(address) = with {
        others::invite(v, &address, cx);
    }
}

/// Takes the event that is planned along, or one of its ends.
pub fn take(v: &mut Main, item: Item, end: Option<End>, at: At, e: &MouseDownEvent, cx: &mut Cx<Main>) {
    cancel(v, cx);
    let doing = end.map_or(Doing::Move, Doing::Stretch);
    v.drag = Some(Drag { doing, item: Some(item), account: None, with: None, from: at, press: e.position, now: e.position, copy: false, started: false, to: None, timer: None });
}

pub fn moment(v: &Main, d: Date, minute: i32) -> Zoned {
    let zone = v.now.time_zone();
    let (d, minute) = (plus(d, i64::from(minute.div_euclid(DAY))), minute.rem_euclid(DAY));
    d.at((minute / 60) as i8, (minute % 60) as i8, 0, 0).to_zoned(zone.clone()).unwrap_or_else(|_| midnight(d, zone))
}

fn minute(z: &Zoned) -> i32 {
    i32::from(z.hour()) * 60 + i32::from(z.minute())
}

/// When an event would be with the pointer there.
fn time(v: &Main, d: &Drag, at: At) -> Option<(Zoned, Zoned, bool)> {
    let floor = |m: i32| m.div_euclid(STEP) * STEP;
    match d.doing {
        Doing::New => match (d.from, at) {
            (At::Hours(day, a), At::Hours(_, b)) => {
                // (It stays in the day it began in.)
                let (a, b) = (floor(a), floor(b.clamp(0, DAY - 1)));
                let (start, end) = if b >= a { (a, b + STEP) } else { (b, a + STEP) };
                Some((moment(v, day, start), moment(v, day, end), false))
            }
            (At::Hours(..), _) => d.to.clone(),
            (a, b) => {
                let (start, end) = v.whole_days(a.day(), b.day());
                Some((start, end, true))
            }
        },
        Doing::Move => {
            let h = &d.item.as_ref()?.h;
            let days = i64::from(away(at.day(), d.from.day()));
            match (d.from, at, h.all_day) {
                // Down out of the row of whole days: it gets an hour.
                (At::Whole(_), At::Hours(day, m), true) => {
                    let start = moment(v, day, m / 30 * 30);
                    let end = start.saturating_add(v.usual_length().minutes());
                    Some((start, end, false))
                }
                // Up into it.
                (At::Hours(..), At::Whole(_), false) => {
                    let (start, end) = v.whole_days(plus(h.first_day(), days), plus(h.last_day(), days));
                    Some((start, end, true))
                }
                (_, _, true) => {
                    let (start, end) = v.whole_days(plus(h.first_day(), days), plus(h.last_day(), days));
                    Some((start, end, true))
                }
                _ => {
                    let by = match (d.from, at) {
                        (At::Hours(_, a), At::Hours(_, b)) => ((b - a) as f32 / STEP as f32).round() as i32 * STEP,
                        _ => 0,
                    };
                    let start = moment(v, plus(h.start.date(), days), minute(&h.start) + by);
                    let long = h.end.timestamp().as_second() - h.start.timestamp().as_second();
                    let end = start.saturating_add(long.seconds());
                    Some((start, end, false))
                }
            }
        }
        Doing::Stretch(which) => {
            let h = &d.item.as_ref()?.h;
            if h.all_day {
                let (a, b) = match which {
                    End::Start => (at.day().min(h.last_day()), h.last_day()),
                    End::End => (h.first_day(), at.day().max(h.first_day())),
                };
                let (start, end) = v.whole_days(a, b);
                return Some((start, end, true));
            }
            let At::Hours(day, m) = at else { return d.to.clone() };
            let to = moment(v, day, ((m as f32 / STEP as f32).round() as i32 * STEP).clamp(0, DAY));
            Some(match which {
                End::Start => (to.min(h.end.saturating_sub(STEP.minutes())), h.end.clone(), false),
                End::End => (h.start.clone(), to.max(h.start.saturating_add(STEP.minutes())), false),
            })
        }
    }
}

/// Where the pointer is now, also a little outside of the week.
fn at(v: &Main, d: &Drag) -> Option<At> {
    if d.item.is_some()
        && let Some(day) = side::date_at(v, d.now)
    {
        return Some(At::Day(day));
    }
    match v.shape {
        Shape::Hours => week::at(v, d.now, matches!(d.from, At::Hours(..)) && (d.doing != Doing::Move || v.plan.is_some())),
        Shape::Month => month::at(v, d.now),
        Shape::Year | Shape::Strip => None,
    }
}

pub fn moved(v: &mut Main, e: &MouseMoveEvent, cx: &mut Cx<Main>) {
    let Some(d) = &mut v.drag else { return };
    d.now = e.position;
    d.copy = e.modifiers.alt && d.doing == Doing::Move && v.plan.is_none();
    if !d.started {
        let far = f64::from(f32::from(e.position.x - d.press.x)).hypot(f64::from(f32::from(e.position.y - d.press.y)));
        if far < STILL {
            return;
        }
        d.started = true;
        let (item, copy, account, press) = (d.item.clone(), d.copy, d.account.clone(), d.press);
        let why = match &item {
            None if v.new_calendar(account.as_deref()).is_none() => Some(if v.read_only() { w("Changes are off.").into() } else { w("None of your calendars takes new events.").into() }),
            Some(i) if !copy => v.copy_for(&i.h, Touch::Time).err(),
            _ => None,
        };
        if let Some(why) = why {
            v.drag = None;
            let there = item.and_then(|i| v.place_of(&i.key)).unwrap_or(Bounds { origin: press, size: size(px(1.0), px(1.0)) });
            return v.say_at(&why, there, cx);
        }
        if v.plan.is_none() {
            v.close_card(cx);
        }
    }
    follow(v, cx);
    scroll(v, cx);
}

/// Shows the event where the pointer is.
fn follow(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(d) = &v.drag else { return };
    let Some(to) = at(v, d).and_then(|at| time(v, d, at)) else { return };
    let (item, copy, was, now) = (d.item.clone(), d.copy, d.to.clone(), d.now);
    let key = if copy { COPY } else { item.as_ref().map_or(DRAWN, |i| i.key.as_str()) };
    if was.as_ref() == Some(&to) && v.ghost(key).is_some() {
        return;
    }
    let new = match &item {
        Some(i) => Some(Happening { start: to.0.clone(), end: to.1.clone(), all_day: to.2, ..i.h.clone() }),
        None => v.sketch(&to.0, &to.1, to.2, v.drag.as_ref().and_then(|d| d.account.as_deref())),
    };
    let Some(new) = new else { return };
    v.put_out(COPY);
    v.put_out(key);
    if let Some(i) = &item {
        v.put_out(&i.key);
    }
    let said = words::when(&new, v.today());
    v.put_ghost(key, new);
    let over = item.as_ref().and_then(|_| side::day_at(v, now));
    if let Some(d) = &mut v.drag {
        d.to = Some(to);
    }
    if item.is_some() {
        v.on = Some(key.to_owned());
    }
    v.side.hover = over;
    v.relay(cx);
    // (The event says its own time as it goes. Over the small month it can
    // be out of sight, so a tip under that month says it there.)
    match over {
        Some(_) => {
            let tip: SharedString = if copy { say!("Copy: {}", said).into() } else { said.into() };
            olo_kit::tip::show_now(cx, "drag", tip.clone(), v.side.small.get());
            olo_kit::tip::retext(cx, "drag", tip);
        }
        None => olo_kit::tip::hide(cx),
    }
}

impl Drag {
    /// Whether the event with that key is the one under the pointer.
    pub fn moves(&self, key: &str) -> bool {
        self.started && key == if self.copy { COPY } else { self.item.as_ref().map_or(DRAWN, |i| i.key.as_str()) }
    }
}

/// Near the top or bottom, the hours or weeks go on under the pointer.
fn scroll(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(d) = &v.drag else { return };
    if d.timer.is_some() || !d.started {
        return;
    }
    let by = pull(v, d);
    if by == 0.0 {
        return;
    }
    let timer = cx.after_do(TICK, |v: &mut Main, cx| {
        let Some(d) = &mut v.drag else { return };
        d.timer = None;
        let by = v.drag.as_ref().map_or(0.0, |d| pull(v, d));
        let went = match v.shape {
            Shape::Hours => week::nudge(v, by, cx),
            Shape::Month => month::nudge(v, by, cx),
            Shape::Year | Shape::Strip => false,
        };
        if went {
            follow(v, cx);
            scroll(v, cx);
        }
    });
    if let Some(d) = &mut v.drag {
        d.timer = Some(timer);
    }
}

/// How far it scrolls in a moment: more, the nearer to the edge.
fn pull(v: &Main, d: &Drag) -> f32 {
    let area = match (v.shape, d.from) {
        // (Up in the row of whole days nothing scrolls.)
        (Shape::Hours, At::Hours(..)) => week::grid(v),
        (Shape::Month, _) => month::area(v),
        _ => return 0.0,
    };
    let out = d.doing != Doing::Move;
    if d.now.x < area.left() || d.now.x > area.right() || !out && d.now.y < area.top() {
        return 0.0;
    }
    let (over, under) = (f32::from(area.top() - d.now.y) + NEAR, f32::from(d.now.y - area.bottom()) + NEAR);
    if over > 0.0 {
        (over / 3.0).min(14.0)
    } else if under > 0.0 {
        -(under / 3.0).min(14.0)
    } else {
        0.0
    }
}

/// The card may have come under the pointer. For as long as a second click
/// can follow, that place is still the event's: it opens the title, and
/// not what is on the card there.
fn keep_second(v: &mut Main, at: Point<Pixels>, cx: &mut Cx<Main>) {
    let timer = cx.after_do(TWICE, |v: &mut Main, cx| {
        v.second = None;
        cx.invalidate();
    });
    if let Some((_, old)) = v.second.replace((at, timer)) {
        cx.cancel(old);
    }
}

/// That place, over the card.
pub fn cover(v: &Main, cx: &mut Cx<Main>) -> Option<Element> {
    let at = v.second.as_ref()?.0;
    let click = cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
        cx.stop_propagation();
        let may = v.card.as_ref().is_some_and(|c| v.may(c.happening(), Touch::Rest));
        if e.click_count == 2 && may {
            card::edit(v, What::Title, cx);
        }
    });
    let (left, top) = (at.x - px(NEAR_TO), at.y - px(NEAR_TO + olo_kit::menu::BAR_HEIGHT));
    Some(div().absolute().left(left).top(top).w(px(2.0 * NEAR_TO)).h(px(2.0 * NEAR_TO)).occlude().on_mouse_down(MouseButton::Left, click).into_element())
}

pub fn let_go(v: &mut Main, _: &MouseUpEvent, cx: &mut Cx<Main>) {
    let Some(d) = v.drag.take() else { return };
    if let Some(t) = d.timer {
        cx.cancel(t);
    }
    if !d.started {
        if let Some(i) = d.item.filter(|_| v.plan.is_none()) {
            v.open(&i.key, cx);
            keep_second(v, d.press, cx);
        }
        return;
    }
    olo_kit::tip::hide(cx);
    v.here.now();
    v.side.hover = None;
    for key in [DRAWN, COPY].into_iter().chain(d.item.iter().map(|i| i.key.as_str())) {
        v.put_out(key);
    }
    let Some((start, end, all_day)) = d.to else { return v.relay(cx) };
    match d.item {
        None => {
            v.begin(&start, &end, all_day, d.account.as_deref(), cx);
            bring(v, d.with, cx);
        }
        Some(i) => {
            v.on = Some(i.key.clone());
            let on = v.copy_for(&i.h, Touch::Time).unwrap_or_else(|_| i.h.clone());
            let part = when_part(&on.event, &start, &end, all_day);
            let same = (start, end, all_day) == (i.h.start.clone(), i.h.end.clone(), i.h.all_day);
            if d.copy {
                v.duplicate(&i.key, Some(part), cx);
            } else if same {
                v.relay(cx);
            } else {
                let name = if d.doing == Doing::Move { "Move" } else { "Change Time" };
                v.edit(name, &i.key, one("when", part), cx);
            }
            // (Nothing came of it: it is back where it was.)
            v.relay(cx);
        }
    }
}

/// Everything is as it was. False: nothing was dragged.
pub fn cancel(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    let Some(d) = v.drag.take() else { return false };
    if let Some(t) = d.timer {
        cx.cancel(t);
    }
    if !d.started {
        return false;
    }
    olo_kit::tip::hide(cx);
    v.here.now();
    v.side.hover = None;
    for key in [DRAWN, COPY].into_iter().chain(d.item.iter().map(|i| i.key.as_str())) {
        v.put_out(key);
    }
    v.on = d.item.map(|i| i.key);
    v.relay(cx);
    true
}

/// Moves the chosen event with the keyboard: by minutes, or by days.
pub fn nudge(v: &mut Main, days: i64, minutes: i32, cx: &mut Cx<Main>) -> bool {
    let Some(i) = v.about() else { return false };
    if i.h.all_day && minutes != 0 {
        return false;
    }
    let h = &i.h;
    let (start, end) = if h.all_day {
        v.whole_days(plus(h.first_day(), days), plus(h.last_day(), days))
    } else {
        let start = moment(v, plus(h.start.date(), days), minute(&h.start) + minutes);
        let long = h.end.timestamp().as_second() - h.start.timestamp().as_second();
        let end = start.saturating_add(long.seconds());
        (start, end)
    };
    let parts = fields::at(h, &start, &end, h.all_day);
    let key = i.key.clone();
    let did = v.edit("Move", &key, parts, cx);
    if did {
        // (It is never moved out of sight.)
        v.reveal(&key, cx);
    }
    did
}
