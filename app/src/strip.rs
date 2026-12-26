//! A narrow window: a week of days in a strip, or the whole small month,
//! with the agenda from the chosen day on under it.

use jiff::civil::Date;
use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, Painter, ParentElement as _, Pixels, ScrollWheelEvent, Styled as _, TouchPhase, agent, div, point, px,
    size, style, theme,
};

use crate::{
    draw, marks, side,
    sizes::sized,
    win::{Main, week_of},
    words::{self, plus},
};

const INSET: f32 = 6.0;

#[derive(Default)]
pub struct State {
    /// The whole month shows in place of the week.
    pub month: bool,
    swiped: f32,
    /// The agenda begins at its top again.
    pub again: bool,
}

impl State {
    pub fn top(&mut self) {
        self.again = true;
    }
}

fn first(v: &Main) -> Date {
    week_of(v.at(), v.book.week_start())
}

fn high() -> f32 {
    sized().grown(55.0, 3.5)
}

fn paint(v: &Main, g: &mut Painter, b: Bounds<Pixels>) {
    olo_kit::review::own_grid(g, b);
    let p = theme::palette();
    let (z, today, on) = (sized(), v.today(), v.at());
    let step = (b.size.width - px(2.0 * INSET)) / 7.0;
    let ground = p.panel_background;
    let from = first(v);
    let items = v.events(from, plus(from, 7));
    for n in 0..7 {
        let d = plus(from, n);
        let x = b.left() + px(INSET) + step * n as f32;
        let r = Bounds { origin: point(x, b.top()), size: size(step, b.size.height) };
        let cx = r.center().x;
        let number = point(cx, b.top() + px(z.grown(31.0, 2.0)));
        style::label(g, cx, b.top() + px(z.grown(13.0, 0.75)), style::Align::Center, words::weekday_short(d), z.small(), marks::plain(), style::secondary_text(&p));
        let (wide, tall) = (z.grown(26.0, 1.75), z.grown(20.0, 1.5));
        if d == today {
            marks::pill(g, number, &d.day().to_string(), (wide, tall), z.plain(), marks::bold(), &p);
        } else {
            if d == on {
                let r = style::snap_centred(g, number, wide, tall);
                g.paint_quad(olo_kit::fill(r, style::c(style::selection_ground(&p, ground, true))).corner_radii(r.size.height / 2.0));
            }
            style::label(g, number.x, number.y, style::Align::Center, d.day().to_string(), z.plain(), marks::bold(), style::c(p.panel_text));
        }
        let mut colours = Vec::new();
        for i in items.iter().filter(|i| (i.h.first_day()..=i.h.last_day()).contains(&d)) {
            for c in &i.h.colours {
                if !colours.contains(c) {
                    colours.push(*c);
                }
            }
        }
        draw::dots(g, point(cx, b.bottom() - px(8.0)), &colours, ground);
        g.agent(agent::Node { role: "Button", name: Some(words::date_long(d, today).into()), bounds: r, enabled: true, clickable: true, selected: Some(d == on), ..Default::default() });
    }
}

pub fn view(v: &mut Main, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    if std::mem::take(&mut v.strip.again) {
        side::to_top(v, cx);
    }
    let days = if v.strip.month {
        side::small(v, false, p.panel_background, cx)
    } else {
        let key = |v: &Main| style::key((first(v).to_string(), v.at().to_string(), v.today().to_string(), v.wide.to_bits(), sized().text(), sized().day_row().to_bits(), (v.book.read_to(), v.book.since().map(|d| d.to_string())), v.sets.write()));
        div()
            .w_full()
            .h(px(high()))
            .flex_shrink_0()
            .child(olo_kit::view_canvas::<Main>(paint).key_by::<Main>(key).size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v: &mut Main, e: &MouseDownEvent, cx| {
                    v.focus.focus(cx);
                    let b = cx.listener_bounds();
                    let n = (f32::from(e.position.x - b.left()) - INSET) / ((f32::from(b.size.width) - 2.0 * INSET) / 7.0);
                    let day = plus(first(v), (n.floor() as i64).clamp(0, 6));
                    v.go(Some(day), cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|v: &mut Main, e: &ScrollWheelEvent, cx| {
                if matches!(e.touch_phase, TouchPhase::Ended) {
                    v.strip.swiped = 0.0;
                    return;
                }
                let d = e.delta.pixel_delta(px(20.0));
                let by = if d.x.abs() > d.y.abs() { d.x } else { d.y };
                v.strip.swiped += f32::from(by);
                // (A week goes by at a time.)
                let weeks = (v.strip.swiped / 120.0).trunc();
                if weeks != 0.0 {
                    v.strip.swiped -= weeks * 120.0;
                    v.slide(-weeks as i64 * 7, cx);
                }
            }))
            .into_element()
    };
    let line = olo_kit::canvas(|g, b| style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&theme::palette()))).paint_key(2).absolute().inset_0();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().relative().w_full().flex_shrink_0().bg(style::c(p.panel_background)).child(days).child(line))
        .child(div().relative().w_full().flex_1().min_h_0().bg(style::c(p.document_background)).child(side::agenda(v, p.document_background, cx)))
        .into_element()
}
