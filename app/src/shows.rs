//! A whole calendar shown as busy in another account: its menu in the
//! sidebar, the form that turns it on, the question that turns it off, and
//! what the foot of the window says of it. The blocks themselves are
//! `datebook_core::whole`'s.

use datebook_core::{
    Book, CalId,
    account::keeper_name,
    model::Calendar,
    people::Hours,
    whole::{self, Turn},
};
use jiff::civil::Weekday;
use olo_kit::{
    ClickEvent, Cx, Element, IntoElement as _, ParentElement as _, Styled as _, View, div, metrics as m,
    menu::Menu,
    px,
    widgets::{Button, CheckBox, RadioButton, StringView, button_width},
};

use crate::{
    forms::{self, form},
    hub::hub,
    say,
    view::Foot,
    win::{Main, Msg, colour_of},
    words::{self, count, w},
};

/// Between the two calendars of a command. No ID has one.
const AND: char = '\n';

fn command(from: &CalId, into: &CalId) -> String {
    format!("shows:{}{AND}{}", from.key(), into.key())
}

fn both(rest: &str) -> Option<(CalId, CalId)> {
    let (from, into) = rest.split_once(AND)?;
    Some((CalId::parse(from)?, CalId::parse(into)?))
}

/// The main calendars of the other accounts, in which this one can show as
/// busy. None: there are none.
pub fn menu(v: &Main, c: &Calendar) -> Option<Menu> {
    let on = whole::choices(&v.book);
    let on = |into: &CalId| on.iter().any(|x| x.from == c.id && x.into == *into);
    let mut menu = Menu::new(w("Show as Busy In"));
    let mut any = false;
    for into in v.book.calendars().filter(|x| on(&x.id) || whole::may(&v.book, &c.id, &x.id)) {
        any = true;
        menu = menu.item(crate::fields::seen_in(v, &into.id), command(&c.id, &into.id)).swatch(colour_of(into.colour)).checked(on(&into.id)).enabled(v.takes(into));
    }
    any.then_some(menu)
}

/// What begins with “shows”.
pub fn act(v: &mut Main, name: &str, rest: &str, cx: &mut Cx<Main>) -> Option<bool> {
    match name {
        "shows" => {
            let (from, into) = both(rest)?;
            if whole::choices(&v.book).iter().any(|c| c.from == from && c.into == into) { stop(v, from, into, cx) } else { start(v, from, into, cx) }
        }
        // From the foot of the window.
        "shows-stop" => {
            let c = asking(&v.book)?;
            stop(v, c.from, c.into, cx);
        }
        "shows-go-on" => {
            let c = asking(&v.book)?;
            hub().go_on(c.from, c.into);
        }
        "shows-refused" => refused(v, cx),
        _ => return None,
    }
    Some(true)
}

/// The names of the two, as a sentence has them.
fn names(v: &Main, from: &CalId, into: &CalId) -> (String, String) {
    let name = v.book.calendar(from).map_or_else(|| from.id.to_string(), |c| v.calendar_name(c));
    (name, crate::fields::seen_in(v, into))
}

fn stop(v: &mut Main, from: CalId, into: CalId, cx: &mut Cx<Main>) {
    let (name, there) = names(v, &from, &into);
    let said = say!("“{}” will no longer show you as busy in {}. Its blocks from today on go too, unless you keep them.", name, there);
    v.ask(&w("Stop Showing as Busy"), &said, &[w("Cancel"), w("Keep Blocks"), w("Stop")], cx, move |v, answer, cx| {
        if answer > 0 {
            let hours = whole::choices(&v.book).iter().find(|c| c.from == from && c.into == into).is_none_or(|c| c.hours);
            v.turn_to("Stop Showing as Busy", Turn { from, into, hours, on: false, keep: answer == 1, anew: false }, cx);
        }
    });
}

/// Colleagues will see it, and nobody looks at each block: so it is asked
/// first, with how many there will be.
fn start(v: &mut Main, from: CalId, into: CalId, cx: &mut Cx<Main>) {
    if !whole::may(&v.book, &from, &into) || !v.mode().takes(&into) {
        return;
    }
    let (name, there) = names(v, &from, &into);
    let many = [true, false].map(|hours| whole::count(&v.book, &from, &into, hours, &v.now));
    let (said, week) = (say!("Colleagues see a private “Busy” in {} at the times of “{}”, and nothing else of its events.", there, name), hours(&v.book.hours()));
    let to = cx.messenger();
    forms::open(&mut v.picker, w("Show as Busy"), WIDE, move |_| Start { said, week, many, hours: true, done: Box::new(move |hours| _ = to.send(Msg::Shows(Turn { from: from.clone(), into: into.clone(), hours, on: true, keep: false, anew: true }))) });
}

const WIDE: f32 = 384.0;

struct Start {
    said: String,
    /// When the person works, in words.
    week: String,
    /// How many events in those hours, and how many at all.
    many: [usize; 2],
    hours: bool,
    done: Box<dyn Fn(bool)>,
}

impl View for Start {
    type Message = ();

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        match command {
            "close" => cx.close_window(),
            "done" => self.done(cx),
            _ => return false,
        }
        true
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let tick = CheckBox::new(w("Only in my working hours"), self.hours).id("in-hours").on_toggle(cx.listener(|v: &mut Start, on: &bool, cx| {
            v.hours = *on;
            cx.invalidate();
        }));
        let week = div().pl(px(RadioButton::LABEL_INSET)).child(StringView::new(self.week.clone()).dim(true).wrap(true));
        let many = count(self.many[usize::from(!self.hours)], "1 event from today on, and each new one. Nobody gets mail.", "{n} events from today on, and each new one. Nobody gets mail.");
        let verb = w("Show as Busy");
        let least = button_width(&w("Cancel"), false).max(button_width(&verb, false));
        let least = if 2.0 * least + m::SPACING <= WIDE - 2.0 * m::WINDOW_INSET { least } else { 0.0 };
        let buttons = div()
            .mt(px(m::TIGHT))
            .flex()
            .justify_end()
            .gap(px(m::SPACING))
            .child(Button::new(w("Cancel")).id("cancel").min_width(least).on_click(cx.listener(|_: &mut Start, _: &ClickEvent, cx| cx.close_window())))
            .child(Button::new(verb).id("done").default(true).min_width(least).on_click(cx.listener(|v: &mut Start, _: &ClickEvent, cx| v.done(cx))));
        form(cx)
            .child(StringView::new(self.said.clone()).wrap(true))
            .child(div().mt(px(m::TIGHT)).flex().flex_col().child(tick).child(week))
            .child(div().mt(px(m::TIGHT)).child(StringView::new(many).dim(true).wrap(true)))
            .child(buttons)
            .into_element()
    }
}

impl Start {
    fn done(&mut self, cx: &mut Cx<Self>) {
        (self.done)(self.hours);
        cx.close_window();
    }
}

/// “Monday to Friday, 09:00 to 18:00”.
fn hours(h: &Hours) -> String {
    let week = h.week();
    let mut said: Vec<String> = Vec::new();
    let mut seen: Vec<&Vec<(i32, i32)>> = Vec::new();
    for spans in week.iter().filter(|s| !s.is_empty()) {
        if seen.contains(&spans) {
            continue;
        }
        seen.push(spans);
        let days: Vec<usize> = (0..7).filter(|d| week[*d] == *spans).collect();
        let name = |d: usize| words::weekday_name(Weekday::from_monday_zero_offset(d as i8).unwrap_or(Weekday::Monday), false);
        let at = |minute: i32| words::time(jiff::civil::Time::midnight().wrapping_add(jiff::SignedDuration::from_mins(i64::from(minute))));
        let times = words::list(spans.iter().map(|s| say!("{} to {}", at(s.0), at(s.1))).collect());
        let (first, last) = (days[0], days[days.len() - 1]);
        said.push(if days.len() > 2 && last - first + 1 == days.len() { say!("{} to {}, {}", name(first), name(last), times) } else { say!("{}, {}", words::list(days.into_iter().map(name).collect()), times) });
    }
    words::capital(&said.join("; "))
}

/// The choice that waits for an answer: too many blocks would change.
fn asking(book: &Book) -> Option<whole::Choice> {
    whole::choices(book).into_iter().find(|c| c.asks > 0)
}

fn how_many(v: &Main, into: &CalId, refused: usize) -> String {
    let said = count(refused, "{} refused 1 “Busy” block in {}.", "{} refused {n} “Busy” blocks in {}.");
    words::fill(said.into(), &[&keeper_name(&into.account), &crate::fields::seen_in(v, into)])
}

/// What the foot of the window says of blocks: once, and not for each.
pub fn foot(v: &Main) -> Option<Foot> {
    if let Some((into, all)) = whole::refused(&v.book).into_iter().next() {
        return Some((how_many(v, &into, all.len()), vec![(w("Show"), "shows-refused")]));
    }
    let c = asking(&v.book)?;
    let (name, there) = names(v, &c.from, &c.into);
    let said = count(c.asks as usize, "“{}” would change 1 “Busy” block in {}.", "“{}” would change {n} “Busy” blocks in {}.");
    Some((words::fill(said.into(), &[&name, &there]), vec![(w("Stop…"), "shows-stop"), (w("Continue"), "shows-go-on")]))
}

/// Why a server refused some blocks, and what to do about it.
fn refused(v: &mut Main, cx: &mut Cx<Main>) {
    let Some((into, all)) = whole::refused(&v.book).into_iter().next() else { return };
    let Some(why) = v.book.waiting.iter().find(|w| all.contains(&w.n)).map(|w| w.why.clone()) else { return };
    let said = format!("{}\n\n{}", how_many(v, &into, all.len()), say!("{} says: {}", keeper_name(&into.account), why));
    v.ask(&w("Show as Busy"), &said, &[w("Cancel"), w("Discard"), w("Retry")], cx, move |_, answer, _| {
        for n in all {
            match answer {
                1 => hub().write(move |s| s.discard(n)),
                2 => hub().write(move |s| s.retry(n, None)),
                _ => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn working_hours_in_words() {
        let at = |a: &str, b: &str| say!("{} to {}", a, b);
        let t = |h: i8, m: i8| words::time(jiff::civil::time(h, m, 0, 0));
        assert_eq!(hours(&Hours::default()), format!("Monday to Friday, {}", at(&t(9, 0), &t(18, 0))));
        // (Two parts of a day, and a Friday that ends early.)
        let mut all: Vec<_> = ["monday", "tuesday", "thursday"].iter().flat_map(|d| [json!({ "dayOfWeek": d, "periodStart": 540, "periodEnd": 720 }), json!({ "dayOfWeek": d, "periodStart": 780, "periodEnd": 1080 })]).collect();
        all.push(json!({ "dayOfWeek": "friday", "periodStart": 540, "periodEnd": 780 }));
        let some = Hours::read(&json!({ "workingHours": { "workingHoursEnabled": true, "availableTimes": all } })).unwrap();
        let (a, b, c) = (at(&t(9, 0), &t(12, 0)), at(&t(13, 0), &t(18, 0)), at(&t(9, 0), &t(13, 0)));
        assert_eq!(hours(&some), format!("Monday, Tuesday and Thursday, {a} and {b}; Friday, {c}"));
    }
}
