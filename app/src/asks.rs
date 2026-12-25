//! The invitations that wait for an answer: a list in the place of the
//! agenda, with Yes, Maybe and No at each of them.

use datebook_core::days::{Happening, unanswered};
use olo_kit::{
    Bounds, Cx, Element, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, Painter, ParentElement as _, Pixels, Styled as _, agent, div, metrics as m, point, px, size, style,
    theme,
    widgets::{Button, StringView},
};
use olo_theme::{Hue, Rgba};

use crate::{
    card, draw,
    marks::{self, Mark},
    say, side,
    sizes::sized,
    view::{does, does_that, tool},
    win::{Item, Main},
    words::{self, count, w},
};

/// Between the words of an invitation and the buttons under them, and
/// under those.
const GAP: f32 = 5.0;
const UNDER: f32 = 11.0;

/// An invitation, with what it would overlap.
pub struct Ask {
    pub item: Item,
    crosses: Option<String>,
}

/// Which wait now. What they overlap is only looked for when the list
/// shows.
pub fn all(v: &Main, open: bool) -> Vec<Ask> {
    // (One that was just answered is on its way to Google.)
    let waits = |i: &Item| v.item(&i.key).is_none_or(|i| draw::sure(&i.h) == draw::Sure::Waiting);
    Item::all(unanswered(&v.book, &v.now)).into_iter().filter(waits).map(|item| Ask { crosses: if open { words::overlaps(&card::crosses(v, &item.h)) } else { None }, item }).collect()
}

/// How many there are, in words.
pub fn said(n: usize) -> String {
    count(n, "1 invitation to answer", "{n} invitations to answer")
}

/// How high one is in the list.
pub fn high(a: &Ask) -> f32 {
    let z = sized();
    z.agenda_row() + z.agenda_second() * lines(a) as f32 + GAP + m::SMALL_BUTTON_HEIGHT + UNDER
}

/// The lines under its title.
fn lines(a: &Ask) -> usize {
    1 + who(&a.item.h).is_some() as usize + (!a.item.h.event.repeat.is_empty() || a.item.h.event.series.is_some()) as usize + a.crosses.is_some() as usize
}

fn who(h: &Happening) -> Option<String> {
    h.event.organiser.as_ref().filter(|o| !o.me).map(|o| say!("Asked by {}", o.called()))
}

/// The list's name, and the way back to the agenda.
pub fn head(right: f32, left: f32, cx: &mut Cx<Main>) -> Element {
    div()
        .w_full()
        .flex_shrink_0()
        .pl(px(left))
        .pr(px(right))
        .py(px(m::STACK))
        .flex()
        .flex_row()
        .items_center()
        .child(div().flex_1().min_w_0().child(StringView::new(w("Invitations")).size(sized().plain()).bold(true).cut(true)))
        .child(tool("stop-finding", w("Back to the Agenda"), Mark::Cross, does(cx, "stop-finding")))
        .into_element()
}

pub fn paint(v: &Main, g: &mut Painter, r: Bounds<Pixels>, a: &Ask, (left, right): (f32, f32), hover: bool, ground: Rgba) {
    let p = theme::palette();
    let (z, h) = (sized(), &a.item.h);
    let on = v.is_on(&a.item);
    let words_high = z.agenda_row() + z.agenda_second() * lines(a) as f32;
    let mut ground = ground;
    if on || hover {
        ground = if on { style::selection_ground(&p, ground, true) } else { olo_theme::mix(ground, p.panel_text, 0.05) };
        style::fill_rect(g, style::snap(g, r), style::c(ground));
    }
    let quiet = marks::quiet(&p, ground);
    let own = draw::colour(h.colours.first().copied().unwrap_or([128; 3]), ground);
    let bar = style::snap(g, Bounds { origin: point(r.left() + px(left), r.top() + px(4.0)), size: size(px(3.0), px(words_high - 6.0)) });
    let line = px(marks::whole(g, 1.0));
    g.paint_quad(olo_kit::fill(bar, style::c([0, 0, 0, 0])).corner_radii(px(1.5)).border_widths(line).border_color(style::c(own)));
    let x = r.left() + px(left + 11.0);
    let room = r.right() - px(right) - x;
    let title = words::title(&h.event);
    let mut cy = r.top() + px(z.agenda_row() / 2.0);
    style::label_fit(g, x, cy, style::Align::Left, title.clone(), z.plain(), marks::plain(), style::c(p.panel_text), room);
    if style::text_width_app(&title, z.plain(), &marks::plain()) > f32::from(room) {
        olo_kit::cut::note(g, title.clone().into(), r);
    }
    let when = side::found_line(v, &a.item);
    let repeat = if h.event.repeat.is_empty() && h.event.series.is_none() { None } else { Some(words::repeat(&h.event, v.today()).unwrap_or_else(|| w("One of a series").into())) };
    let amber = style::c(olo_theme::readable(p.hue_text(Hue::Yellow), ground, 4.5));
    let second = [Some((when.clone(), quiet)), repeat.map(|r| (r, quiet)), who(h).map(|o| (o, quiet)), a.crosses.clone().map(|c| (c, amber))];
    let mut heard = Vec::new();
    for (said, ink) in second.into_iter().flatten() {
        cy += px(z.agenda_second());
        style::label_fit(g, x, cy, style::Align::Left, said.clone(), z.small(), marks::plain(), ink, room);
        heard.push(said);
    }
    let node = Bounds { size: size(r.size.width, px(words_high)), ..r };
    g.agent(agent::Node { role: "ListItem", name: Some(title.into()), value: Some(heard.join(", ").into()), bounds: node, enabled: true, clickable: true, selected: Some(on), ..Default::default() });
}

/// The three answers, over the painted row whose top is at `y`.
pub fn buttons(v: &Main, a: &Ask, y: f32, left: f32, cx: &mut Cx<Main>) -> Element {
    let key = &a.item.key;
    let may = v.may(&a.item.h, crate::acts::Touch::Answer);
    let title = words::title(&a.item.h.event);
    let one = |word: &'static str, said| Button::new(w(word)).id(format!("{said}-{key}")).tip(say!("{} to “{}”", w(word), title)).small().enabled(may).on_click(does_that(cx, format!("answer:{said}:{key}")));
    div()
        .absolute()
        .left(px(left + 11.0))
        .top(px(y + high(a) - UNDER - m::SMALL_BUTTON_HEIGHT))
        .flex()
        .flex_row()
        .gap(px(m::TIGHT))
        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, cx| cx.stop_propagation())
        .child(one("Yes", "yes"))
        .child(one("Maybe", "maybe"))
        .child(one("No", "no"))
        .into_element()
}
