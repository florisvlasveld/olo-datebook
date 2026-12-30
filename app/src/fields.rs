//! What can be typed in an event's card: one line of it at a time turns
//! into a field, and is saved when it is left. And the card's menus.

use std::rc::Rc;

use datebook_core::{
    Book, CalId,
    book::Invites,
    busy,
    change::{self, Parts},
    days::Happening,
    model::{Access, Calendar, Decline, EVENT_COLOURS, Event, Guard, Kind, Reply, Work},
    notes, remind,
    rooms::{self as places, Room},
    status,
    typed::{self, Person},
    when::Context,
};
use jiff::{
    ToSpan as _,
    civil::{Date, DateTime, Time},
};
use olo_calendar::ical::Line;
use olo_kit::{
    Child, Cx, Element, InteractiveElement as _, IntoElement as _, KeyDownEvent, Menu, ParentElement as _, Pixels, Point, SharedString, Styled as _, clock, div, metrics as m, px, style, theme,
    widgets::{CheckBox, MonthGrid, StringView, TextControl, TextField, TextFieldEvent, control, month::{self, Day}, text_field},
};
use olo_theme::Hue;
use serde_json::{Value, json};

use crate::{
    acts::{NEW, Touch, one, when_part},
    marks::{self},
    rooms, say,
    sizes::sized,
    win::{Main, Opens, colour_of},
    words::{self, plus, w},
};

/// How many people are offered for what was typed.
const OFFERS: usize = 5;
const OFFER: f32 = 24.0;
/// The line under a field.
const SAYS: f32 = 18.0;
/// The most Google keeps for one event.
const REMINDERS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum What {
    Title,
    When,
    Place,
    Room,
    Notes,
    Guest,
    Repeat,
    /// A few words with an answer.
    Note,
    /// What those hear who are declined by focus time.
    Declined,
}

impl What {
    const ALL: [(What, &'static str); 9] = [(What::Title, "title"), (What::When, "when"), (What::Place, "place"), (What::Room, "room"), (What::Notes, "notes"), (What::Guest, "guests"), (What::Repeat, "repeat"), (What::Note, "note"), (What::Declined, "declined")];

    pub fn word(self) -> &'static str {
        Self::ALL.iter().find(|w| w.0 == self).map_or("", |w| w.1)
    }

    pub fn of(word: &str) -> Option<What> {
        Self::ALL.iter().find(|w| w.1 == word).map(|w| w.0)
    }

    fn touch(self) -> Touch {
        match self {
            What::When => Touch::Time,
            What::Guest | What::Room => Touch::Guests,
            What::Note => Touch::Answer,
            _ => Touch::Rest,
        }
    }

    /// It stands in the place of the words it changes.
    fn in_place(self) -> bool {
        matches!(self, What::Title | What::Place | What::Notes)
    }
}

/// The line of the card that is a field now.
pub struct Edit {
    pub what: What,
    field: Child<TextField>,
    /// What it said at first.
    was: String,
    /// The month that shows under a time.
    month: (i32, u8),
    people: Rc<Vec<Person>>,
    pub rooms: Rc<Vec<Room>>,
    /// The room that goes when another is chosen.
    pub instead: Option<String>,
    /// Which of the offers Return takes.
    pub at: usize,
}

impl Edit {
    pub fn text(&self, cx: &Cx<Main>) -> String {
        self.field.read(cx).text().to_owned()
    }
}

/// Opens a field with what was typed in it before an update.
pub fn take_up(v: &mut Main, what: What, text: String, cx: &mut Cx<Main>) {
    if edit(v, what, cx)
        && let Some(e) = v.card.as_ref().and_then(|c| c.edit.as_ref())
    {
        e.field.update(cx, |f, cx| {
            f.set_text(text, cx);
            f.caret_to_end(cx);
        });
    }
}

/// What dates are read against: Google's settings, then the desktop's.
pub fn context(v: &Main) -> Context {
    context_of(&v.book, &v.now)
}

pub fn context_of(book: &Book, now: &jiff::Zoned) -> Context {
    let lang = book.setting("locale").unwrap_or_default();
    let lang = lang.split(['-', '_']).next().unwrap_or_default().to_owned();
    let desk = olo_kit::words::current().code;
    Context::new(now.clone(), if lang.is_empty() { desk } else { &lang }, book.week_start().to_monday_one_offset(), clock::date_order() == clock::DateOrder::MonthDayYear).at_desk(desk)
}

/// A typed time, as the part of the event it changes, and in words.
fn read_when(v: &Main, h: &Happening, text: &str) -> Option<(Value, String)> {
    let was = (h.start.datetime(), h.end.datetime(), h.all_day);
    let (a, b, all_day) = typed::moved(text, was, v.usual_length(), &context(v).near(h.first_day()))?;
    let zone = v.now.time_zone();
    let part = when_part(&h.event, &a.to_zoned(zone.clone()).ok()?, &b.to_zoned(zone.clone()).ok()?, all_day);
    let said = words::when(&h.with(&one("when", part.clone()), [0; 3]), v.today());
    Some((part, said))
}

/// A typed repeat, as Google keeps it, and in words.
fn read_repeat(v: &Main, h: &Happening, text: &str) -> Option<(Value, String)> {
    asked_repeat(v, h, text).filter(|(_, _, fits)| *fits).map(|(part, said, _)| (part, said))
}

/// The same, and whether Google can have it so.
fn asked_repeat(v: &Main, h: &Happening, text: &str) -> Option<(Value, String, bool)> {
    let t = typed::read(text, &Context { only: true, ..context(v) }, &[], &[], &[]);
    let r = t.repeat.filter(|_| t.title.is_empty())?;
    let rule = typed::rule(&r, &h.event.start)?;
    let part = recurrence(v, h, Some(&rule));
    let new = h.with(&one("recurrence", part.clone()), [0; 3]).event;
    let said = words::repeat(&new, v.today())?;
    Some((part, said, status::fits(&new)))
}

/// The lines of a series with this rule. What else there is stays.
fn recurrence(v: &Main, h: &Happening, rule: Option<&str>) -> Value {
    let Some(rule) = rule else { return Value::Null };
    let was = v.series_of(&h.event).map(|s| s.repeat.clone()).unwrap_or_default();
    let rest = was.into_iter().filter(|l| Line::parse(l).is_some_and(|l| l.name != "RRULE"));
    json!(std::iter::once(format!("RRULE:{rule}")).chain(rest).collect::<Vec<_>>())
}

fn field(what: What, v: &Main, h: &Happening, cx: &mut Cx<Main>) -> (Child<TextField>, String) {
    let e = &h.event;
    let text = match what {
        What::Title => e.title.clone(),
        What::Place => match &e.work {
            Some(Work::Office(s) | Work::Elsewhere(s)) => s.clone(),
            _ => own_place(e),
        },
        What::Notes => notes::plain(&e.notes),
        What::Declined => e.guard.as_ref().map(|g| if g.words.is_empty() { words::declined_words(e.kind).into() } else { g.words.clone() }).unwrap_or_default(),
        What::Note => e.guests.iter().find(|g| g.me).map(|g| g.note.clone()).unwrap_or_default(),
        What::When | What::Guest | What::Room | What::Repeat => String::new(),
    };
    let (name, hint) = match what {
        What::Title => (w("Title"), if h.event.calendar == v.home_of_new(h) { w("New Event") } else { w("Title") }),
        What::When => (w("When"), w("fri 9-10:30 or for 2 hours")),
        What::Place if e.kind == Kind::Place => (w("Place"), w("Where you work")),
        What::Place => (w("Place"), w("A room, an address or a link")),
        What::Room => (w("Room"), w("A room, or its address")),
        What::Notes => (w("Notes"), w("Notes")),
        What::Guest => (w("Guest"), w("A name or a mail address")),
        What::Repeat => (w("Repeat"), w("every 2 weeks until june")),
        What::Declined => (w("Message"), w("What people who invite you hear")),
        What::Note => (w("Note"), w("A few words with your answer")),
    };
    let z = sized();
    let of = text.clone();
    let f = text_field(cx, |f| {
        let f = f.name(name).hint(hint).with_text(of);
        match what {
            // (Never `no_controls` for these: a line break is a control
            // character too, and `said` sees to them.)
            What::Title => f.multiline(true).font_size(z.title()).font(marks::bold()),
            What::Place => f.multiline(true).font_size(z.plain()),
            What::Notes => f.multiline(false).font_size(z.plain()),
            _ => f,
        }
    });
    (f, text)
}

/// What a field says, as it is kept. Notes have their lines. A title and a
/// place are one line each: an address pasted from a letter gets commas.
fn said(what: What, text: &str) -> String {
    let text: String = text.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !c.is_control()).collect();
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>();
    match what {
        What::Title => lines().join(" "),
        What::Place => lines().join("\n").replace(",\n", "\n").replace('\n', ", "),
        _ => text.trim().to_owned(),
    }
}

/// The part of an event that a field is about, if that is a text, and what
/// it says.
fn text_of(what: What, e: &Event) -> Option<(&'static str, String)> {
    match what {
        What::Title => Some(("summary", e.title.clone())),
        What::Place if e.kind != Kind::Place => Some(("location", own_place(e))),
        What::Notes => Some(("description", e.notes.clone())),
        _ => None,
    }
}

/// The place of an event without the names of its rooms, which have lines of
/// their own.
pub fn own_place(e: &Event) -> String {
    places::without(&e.place, &places::names(e))
}

/// When an event is, as a part of it.
pub fn when_of(h: &Happening) -> Value {
    when_part(&h.event, &h.start, &h.end, h.all_day)
}

/// The parts that someone else can change while the person does, as they are
/// now. (Of the others there is no more than yes and no, or they are the
/// person's own.)
pub fn begins(h: &Happening, name: &str) -> Option<Value> {
    match name {
        "when" => Some(when_of(h)),
        "recurrence" => Some(json!(h.event.repeat)),
        _ => [What::Title, What::Place, What::Notes].into_iter().filter_map(|w| text_of(w, &h.event)).find(|(k, _)| *k == name).map(|(_, text)| json!(text)),
    }
}

/// What the parts were that the person changed, where someone else changed
/// them too since.
pub fn overtaken(first: &Parts, now: &Happening) -> Parts {
    let stands = |k: &str, v: &Value| begins(now, k).is_none_or(|is| if k == "when" { change::same_when(&is, v) } else { is == *v });
    first.iter().filter(|(k, v)| !stands(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Turns a line of the card into a field.
pub fn edit(v: &mut Main, what: What, cx: &mut Cx<Main>) -> bool {
    commit(v, cx);
    let Some(c) = &v.card else { return false };
    let (key, h) = (c.key().to_owned(), c.happening().clone());
    if key != NEW
        && let Err(why) = v.copy_for(&h, what.touch())
    {
        v.say_why(&why, &key, cx);
        return false;
    }
    let (field, was) = field(what, v, &h, cx);
    cx.subscribe(&field, |v: &mut Main, e: &TextFieldEvent, cx| match e {
        TextFieldEvent::Entered => entered(v, cx),
        TextFieldEvent::Changed => {
            if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()) {
                e.at = 0;
            }
            // (The week shows a new event's title as it is typed.)
            let title = v.card.as_ref().filter(|c| c.fresh.is_some()).and_then(|c| c.edit.as_ref()).filter(|e| e.what == What::Title).map(|e| e.text(cx));
            if let Some(t) = title {
                v.retitle(&said(What::Title, &t), cx);
            }
            cx.invalidate();
        }
        _ => {}
    });
    field.update(cx, |f, cx| f.caret_to_end(cx));
    field.focus(cx);
    let d = h.first_day();
    let people = if what == What::Guest { typed::people(&v.book) } else { Vec::new() };
    let rooms = if what == What::Room { rooms::account(v, &h).map(|a| places::known(&v.book, &a, &v.now)).unwrap_or_default() } else { Vec::new() };
    let first = v.real(&key).and_then(|i| text_of(what, &i.h.event).map(|(k, text)| (k.to_owned(), json!(text))));
    if let Some(c) = &mut v.card {
        // (One that waits to be sent, or outlived an upgrade, began earlier.)
        if let Some((k, text)) = first {
            c.first.entry(k).or_insert(text);
        }
        c.edit = Some(Edit { what, field, was, month: (d.year().into(), d.month() as u8), people: Rc::new(people), rooms: Rc::new(rooms), instead: None, at: 0 });
    }
    if what == What::Room {
        v.rooms.renew();
        rooms::ask(v, cx);
    }
    v.opens(Opens::Card, cx);
    cx.invalidate();
    true
}

/// Another room in the place of this one.
pub fn another(v: &mut Main, address: &str, cx: &mut Cx<Main>) -> bool {
    if !edit(v, What::Room, cx) {
        return false;
    }
    if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()) {
        e.instead = Some(address.to_owned());
    }
    true
}

/// All events are here, and with them everyone who can be offered.
pub fn know(v: &mut Main) {
    if let Some(c) = v.card.as_ref().filter(|c| c.edit.as_ref().is_some_and(|e| e.what == What::Room)) {
        let all = rooms::account(v, c.happening()).map(|a| places::known(&v.book, &a, &v.now)).unwrap_or_default();
        if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()) {
            e.rooms = Rc::new(all);
        }
    }
    if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()).filter(|e| e.what == What::Guest) {
        e.people = Rc::new(typed::people(&v.book));
    }
}

/// Types into the open field.
pub fn type_in(v: &mut Main, text: &str, cx: &mut Cx<Main>) {
    if let Some(e) = v.card.as_ref().and_then(|c| c.edit.as_ref()) {
        e.field.update(cx, |f, cx| f.insert(text, cx));
    }
}

/// Saves what the open field says, and closes it. Words that can't be
/// read as what they are for change nothing.
pub fn commit(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(e) = v.card.as_mut().and_then(|c| c.edit.take()) else { return };
    save(v, &e, cx);
    ended(v);
}

/// What a text began with counts until it is saved.
fn ended(v: &mut Main) {
    if let Some(c) = &mut v.card {
        c.first.retain(|k, _| c.parts.contains_key(k));
    }
}

fn save(v: &mut Main, e: &Edit, cx: &mut Cx<Main>) {
    if e.field.read(cx).is_focused() {
        v.focus.focus(cx);
    }
    let text = e.field.read(cx).text().trim().to_owned();
    cx.invalidate();
    // (Whoever changes nothing leaves it as it came from Google.)
    if text == e.was.trim() {
        return;
    }
    let text = said(e.what, &text);
    let Some(c) = &v.card else { return };
    let (key, h) = (c.key().to_owned(), c.happening().clone());
    let words = |t: String| if t.is_empty() { Value::Null } else { json!(t) };
    match e.what {
        What::Title => {
            v.edit("Rename", &key, one("summary", json!(text)), cx);
        }
        What::Place if h.event.kind == Kind::Place => {
            if !text.is_empty() {
                v.edit("Change Place", &key, works(&status::place(&text)), cx);
            }
        }
        What::Place => {
            v.edit("Change Place", &key, one("location", words(text)), cx);
        }
        What::Declined => {
            let g = Guard { words: text, ..h.event.guard.clone().unwrap_or_default() };
            v.edit("Change", &key, guarded(h.event.kind, &g), cx);
        }
        What::Notes => {
            v.edit("Change Notes", &key, one("description", words(text)), cx);
        }
        What::When => {
            if let Some((part, _)) = read_when(v, &h, &text) {
                v.edit("Change Time", &key, one("when", part), cx);
            }
        }
        What::Repeat => {
            if let Some((part, _)) = read_repeat(v, &h, &text) {
                v.edit("Change Repeat", &key, one("recurrence", part), cx);
            }
        }
        What::Guest => {
            if typed::is_address(&text) {
                invite(v, &text, "", cx);
            }
        }
        What::Room => {
            if places::is_room(&text) {
                choose(v, &text, e.instead.as_deref(), &e.rooms, cx);
            }
        }
        What::Note => {
            // (Without an answer yet, it goes with that.)
            match h.event.reply {
                Some(Reply::Waiting) | None => {
                    if let Some(c) = &mut v.card {
                        c.note = text;
                    }
                }
                Some(r) => v.reply(&key, r, Some(text), cx),
            }
        }
    }
}

/// Books a room by its address, with the name that is known for it.
fn choose(v: &mut Main, address: &str, instead: Option<&str>, known: &[Room], cx: &mut Cx<Main>) {
    let name = known.iter().find(|r| r.address.eq_ignore_ascii_case(address)).map(|r| r.name.as_str()).unwrap_or_default();
    rooms::book(v, &address.to_lowercase(), name, instead, cx);
}

/// The one that was picked, which closes the field.
fn pick(v: &mut Main, address: &str, cx: &mut Cx<Main>) {
    let Some(e) = v.card.as_ref().and_then(|c| c.edit.as_ref()) else { return };
    let (instead, known) = (e.instead.clone(), e.rooms.clone());
    cancel(v, cx);
    choose(v, address, instead.as_deref(), &known, cx);
}

/// Lets the open field go without saving. False: there is none.
pub fn cancel(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    let open = v.card.as_mut().and_then(|c| c.edit.take()).is_some();
    if open {
        ended(v);
        v.focus.focus(cx);
        cx.invalidate();
    }
    open
}

/// Whether the open field has something that can't be kept as it is: a guest
/// who is only a name so far, or a time that can't be read.
pub fn half(v: &Main, cx: &Cx<Main>) -> bool {
    let Some((c, e)) = v.card.as_ref().and_then(|c| Some((c, c.edit.as_ref()?))) else { return false };
    let text = e.field.read(cx).text().trim().to_owned();
    !text.is_empty()
        && match e.what {
            What::Guest => !typed::is_address(&text),
            What::Room => !places::is_room(&text),
            What::When => read_when(v, c.happening(), &text).is_none(),
            What::Repeat => read_repeat(v, c.happening(), &text).is_none(),
            _ => false,
        }
}

/// Return in the open field.
pub fn entered(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(c) = &v.card else { return };
    let Some(e) = &c.edit else { return };
    let text = e.field.read(cx).text().trim().to_owned();
    match e.what {
        What::Guest => {
            let picked = offers(v, &text).into_iter().nth(e.at);
            let who = picked.map(|p| (p.address, p.name)).or_else(|| typed::is_address(&text).then(|| (text.to_lowercase(), String::new())));
            if let Some((address, name)) = who {
                invite(v, &address, &name, cx);
                clear(v, cx);
            } else if text.is_empty() {
                commit(v, cx);
            }
        }
        What::Room => {
            let picked = rooms::listed(v, &text).into_iter().nth(e.at).map(|r| r.address).or_else(|| places::is_room(&text).then(|| text.clone()));
            match picked {
                Some(address) => pick(v, &address, cx),
                None if text.is_empty() => commit(v, cx),
                None => {}
            }
        }
        // (What can't be read stays, in red.)
        What::When if !text.is_empty() && read_when(v, c.happening(), &text).is_none() => {}
        What::Repeat if !text.is_empty() && read_repeat(v, c.happening(), &text).is_none() => {}
        What::Title => {
            commit(v, cx);
            let ready = v.card.as_ref().and_then(|c| c.fresh.as_ref()).is_some_and(|f| f.touched && !change::has_guests(&f.event));
            if ready {
                v.make(None, cx);
            }
        }
        _ => commit(v, cx),
    }
}

fn clear(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(e) = v.card.as_ref().and_then(|c| c.edit.as_ref()) else { return };
    e.field.update(cx, |f, cx| f.set_text("", cx));
    cx.invalidate();
}

pub fn invite(v: &mut Main, address: &str, name: &str, cx: &mut Cx<Main>) {
    let Some(key) = v.card.as_ref().map(|c| c.key().to_owned()) else { return };
    // (An address that was typed in full may be known.)
    let known = if name.is_empty() { typed::people(&v.book).into_iter().find(|p| p.address.eq_ignore_ascii_case(address)) } else { None };
    let name = known.as_ref().map_or(name, |p| p.name.as_str());
    v.edit("Invite", &key, one("guests", json!({ "add": [change::guest(address, name)], "remove": [] })), cx);
}

/// Takes a guest off the list.
pub fn uninvite(v: &mut Main, address: &str, cx: &mut Cx<Main>) {
    let Some(key) = v.card.as_ref().map(|c| c.key().to_owned()) else { return };
    v.edit("Remove Guest", &key, one("guests", json!({ "add": [], "remove": [{ "email": address }] })), cx);
}

/// Who the typed words could be, without those who are invited.
fn offers(v: &Main, text: &str) -> Vec<Person> {
    let Some(c) = &v.card else { return Vec::new() };
    let Some(e) = &c.edit else { return Vec::new() };
    let there = |p: &Person| c.happening().event.guests.iter().any(|g| g.address.eq_ignore_ascii_case(&p.address));
    typed::matching(&e.people, text).filter(|p| !there(p)).take(OFFERS).cloned().collect()
}

// How a field looks.

/// Bare text in the place of what it changes, with a line round it.
fn bare(e: &Edit, room: f32, cx: &mut Cx<Main>) -> (Element, f32) {
    let z = sized();
    let points = if e.what == What::Title { z.title() } else { z.plain() };
    let line = f32::from(TextField::line_height_for(olo_kit::scale_factor(), points));
    let rows = e.field.read(cx).rows_at(px(room)) as f32;
    let least = if e.what == What::Notes { 3.0 } else { 1.0 };
    let rows = rows.clamp(least, 14.0);
    // (As high as the words it stands for, so that nothing under it moves.)
    let high = (rows * points * style::LINE_HEIGHT).max(rows * line);
    let scale = olo_kit::scale_factor();
    let inset = ((high - rows * line) / 2.0 * scale).floor() / scale;
    let rim = olo_kit::canvas(|g, b| {
        let p = theme::palette();
        g.paint_quad(olo_kit::fill(style::snap(g, b), style::c([0, 0, 0, 0])).border_widths(px(marks::whole(g, 1.0))).border_color(style::c(p.keyboard_navigation)));
    })
    .paint_key(3)
    .absolute()
    .left(px(-5.0))
    .right(px(-5.0))
    .top(px(-3.0))
    .bottom(px(-3.0));
    let left = cx.listener(|v: &mut Main, on: &bool, cx| {
        if !on {
            commit(v, cx);
        }
    });
    (div().relative().w(px(room)).h(px(high)).flex_shrink_0().child(rim).child(div().w_full().h_full().pt(px(inset)).on_focus_changed(left).child(&e.field)).into_element(), high)
}

fn says(text: impl Into<SharedString>, bad: bool) -> Element {
    let p = theme::palette();
    let ink = if bad { style::c(p.hue_text(Hue::Red)) } else { marks::quiet(&p, p.document_background) };
    div().w_full().h(px(SAYS)).flex_shrink_0().flex().items_center().child(StringView::new(text.into()).small(true).cut(true).color(ink)).into_element()
}

fn day(d: Date) -> Day {
    Day::new(d.year().into(), d.month() as u8, d.day() as u8)
}

/// The field with what belongs to it, and how high that is.
pub fn view(v: &Main, room: f32, cx: &mut Cx<Main>) -> Option<(Element, f32)> {
    let c = v.card.as_ref()?;
    let e = c.edit.as_ref()?;
    if e.what.in_place() {
        return Some(bare(e, room, cx));
    }
    let h = c.happening();
    let text = e.field.read(cx).text().trim().to_owned();
    let mut col = div().w(px(room)).flex_shrink_0().flex().flex_col();
    let mut high = m::CONTROL_HEIGHT;
    let read = match e.what {
        What::When => Some(read_when(v, h, &text)),
        What::Repeat => Some(read_repeat(v, h, &text)),
        _ => None,
    };
    let bad = !text.is_empty() && read.as_ref().is_some_and(Option::is_none);
    let taps = cx.listener(|v: &mut Main, k: &KeyDownEvent, cx| {
        let by: isize = match k.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        let Some(text) = v.card.as_ref().and_then(|c| c.edit.as_ref()).map(|e| e.field.read(cx).text().trim().to_owned()) else { return };
        let n = offers(v, &text).len() + rooms::listed(v, &text).len();
        if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()).filter(|_| n > 0) {
            e.at = (e.at as isize + by).clamp(0, n as isize - 1) as usize;
            cx.stop_propagation();
            cx.invalidate();
        }
    });
    let well = TextControl::new(cx, &e.field).width(room).error(bad);
    col = col.child(div().w_full().h(px(high)).flex_shrink_0().capture_key_down(taps).child(well));
    match e.what {
        What::When | What::Repeat => {
            let said: SharedString = match (&read, text.is_empty()) {
                // (What it is now, until there is something else.)
                (_, true) if e.what == What::When => words::when(h, v.today()).into(),
                (_, true) => w("Every so many days, weeks, months or years."),
                (Some(Some((_, said))), _) => said.clone().into(),
                _ if e.what == What::When => w("That isn’t a time Datebook knows."),
                _ if asked_repeat(v, h, &text).is_some() => w(words::BY_DATE),
                _ => w("That isn’t a repeat Datebook knows."),
            };
            col = col.child(says(said, bad));
            high += SAYS;
        }
        What::Declined => {
            col = col.child(says(w("People get this when their invitation is declined."), false));
            high += SAYS;
        }
        What::Room => {
            let z = sized();
            let (list, tall) = rooms::list(&e.rooms, &text, &v.rooms, &rooms::of(&h.event), e.at, &h.start, (room, OFFER), (z.plain(), z.small()), |v: &mut Main, r, cx| pick(v, &r.address, cx), cx);
            col = col.child(list);
            high += tall;
        }
        What::Guest => {
            for (n, p) in offers(v, &text).into_iter().enumerate() {
                let (on, who) = (n == e.at, p.clone());
                let shown = p.clone();
                let row = control(format!("offer-{n}"), room, OFFER, move |g, b, s| {
                    let p = theme::palette();
                    let mut ground = p.document_background;
                    if on || s.hovered {
                        ground = if on { style::selection_ground(&p, ground, true) } else { style::hovered_ground(&p, ground) };
                        style::fill_rect(g, style::snap(g, b), style::c(ground));
                    }
                    let z = sized();
                    let at = style::label_fit(g, b.left() + px(m::TEXT_INSET), b.center().y, style::Align::Left, shown.called().to_owned(), z.plain(), marks::plain(), style::c(p.document_text), b.size.width * 0.6);
                    if !shown.name.is_empty() {
                        let x = at.right() + px(8.0);
                        style::label_on_baseline_fit(g, x, style::baseline_at(g, b.center().y, z.plain()), style::Align::Left, shown.address.clone(), z.small(), marks::plain(), marks::quiet(&p, ground), b.right() - x - px(4.0));
                    }
                })
                .look((&p.address, on))
                .agent("ListItem", say!("Invite {}", p.called()), Some(on))
                .on_click(cx.listener(move |v: &mut Main, _: &olo_kit::ClickEvent, cx| {
                    invite(v, &who.address, &who.name, cx);
                    clear(v, cx);
                }));
                col = col.child(row);
                high += OFFER;
            }
        }
        _ => {}
    }
    if e.what == What::When {
        let (year, mon) = e.month;
        let (first, last) = (h.first_day(), h.last_day());
        let grid = MonthGrid::new(w("Day"), year, mon, day(v.today()))
            .week_start(v.book.week_start().to_monday_zero_offset() as u8)
            .chosen(day(first), day(last))
            .on_turn(cx.listener(|v: &mut Main, to: &(i32, u8), cx| {
                if let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut()) {
                    e.month = *to;
                    cx.invalidate();
                }
            }))
            .on_pick(cx.listener(|v: &mut Main, d: &Day, cx| {
                let Ok(d) = Date::new(d.year as i16, d.month as i8, d.day as i8) else { return };
                let Some(c) = &v.card else { return };
                let (key, h) = (c.key().to_owned(), c.happening().clone());
                v.move_to_day(&key, &h, d, cx);
            }));
        let all = h.all_day;
        let tick = CheckBox::new(w("All day"), all).id("all-day").on_toggle(cx.listener(|v: &mut Main, on: &bool, cx| whole_day(v, *on, cx)));
        col = col.child(div().w_full().h(px(month::HEIGHT)).flex_shrink_0().flex().flex_row().gap(px(m::SPACING)).child(div().w(px(month::WIDTH)).flex_shrink_0().child(grid)).child(div().pt(px(24.0)).child(tick)));
        high += month::HEIGHT;
    }
    Some((col.into_element(), high))
}

/// From hours to whole days, or back to hours.
pub fn whole_day(v: &mut Main, on: bool, cx: &mut Cx<Main>) {
    let Some(c) = &v.card else { return };
    let (key, h) = (c.key().to_owned(), c.happening().clone());
    if h.all_day == on {
        return;
    }
    let (start, end) = if on {
        v.whole_days(h.first_day(), h.last_day())
    } else {
        let (start, end) = hours((h.first_day(), h.last_day()), v.hours_before(&h.event), datebook_core::typed::next_half(&v.now).time(), v.usual_length());
        let there = |at: DateTime| at.to_zoned(v.now.time_zone().clone()).unwrap_or_else(|_| h.start.clone());
        (there(start), there(end))
    };
    let part = when_part(&h.event, &start, &end, on);
    v.edit("Change Time", &key, one("when", part), cx);
}

/// The hours of an event that was of whole days, from the first to the last of
/// them: those it had before, or else from `at` and `usual` minutes long.
fn hours((first, last): (Date, Date), before: Option<(DateTime, DateTime)>, at: Time, usual: i64) -> (DateTime, DateTime) {
    let (from, to) = before.unwrap_or_else(|| (first.to_datetime(at), first.to_datetime(at).saturating_add(usual.minutes())));
    let start = first.to_datetime(from.time());
    // (What ends at midnight ends with the day before.)
    let midnight = to > from && to.time() == Time::midnight();
    let end = if midnight { plus(last, 1) } else { last }.to_datetime(to.time());
    // (From 23:00 to 1:00 on one day is past midnight.)
    let past = end < start || end == start && to > from;
    (start, if past { end.saturating_add(1.day()) } else { end })
}

// Menus.

/// The reminders an event has now, its own or its calendar's.
fn minutes(v: &Main, h: &Happening) -> Vec<i64> {
    h.event.reminders.clone().unwrap_or_else(|| remind::minutes(&v.book, h))
}

/// What an event has written down when it has its calendar's own reminders. That
/// is so elsewhere than at Google, where a server knows no such thing.
pub fn standard<'a>(book: &'a Book, e: &Event, all_day: bool) -> Option<&'a [i64]> {
    book.calendar(&e.calendar).filter(|c| !change::is_google(&c.id)).map(|c| if all_day { &[] } else { &*c.reminders })
}

fn reminder_menu(v: &Main, h: &Happening) -> Menu {
    let has = minutes(v, h);
    let usual: &[i64] = if h.all_day { &[15 * 60, 7 * 60, 39 * 60, 6 * 24 * 60 + 15 * 60] } else { &[0, 5, 10, 15, 30, 60, 120, 24 * 60] };
    let mut all: Vec<i64> = usual.iter().chain(&has).copied().collect();
    all.sort_unstable();
    all.dedup();
    let mut menu = Menu::new(w("Reminder"));
    for n in all {
        let on = has.contains(&n);
        menu = menu.item(crate::card::reminder(h, n), format!("remind:{n}")).checked(on).enabled(on || has.len() < REMINDERS);
    }
    menu.separator()
        .item(w("As the Calendar Has Them"), "remind:usual")
        .english("As the Calendar Has Them")
        .checked(h.event.reminders.is_none() || standard(&v.book, &h.event, h.all_day) == Some(&*has))
        .item(w("No Reminder"), "remind:none")
        .english("No Reminder")
        .checked(has.is_empty())
}

/// The rules that a day offers. Not every month has a 31st or a fifth Friday,
/// so for those it is the last one. (Who does want them can type it.)
fn rules(d: Date) -> Vec<String> {
    let code = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][d.weekday().to_monday_zero_offset() as usize];
    let (nth, left) = ((d.day() - 1) / 7 + 1, d.days_in_month() - d.day());
    let monthly = [
        (d.day() < 31).then(|| "FREQ=MONTHLY".to_owned()),
        (left == 0).then(|| "FREQ=MONTHLY;BYMONTHDAY=-1".to_owned()),
        (nth < 5).then(|| format!("FREQ=MONTHLY;BYDAY={nth}{code}")),
        (left < 7).then(|| format!("FREQ=MONTHLY;BYDAY=-1{code}")),
    ];
    ["FREQ=DAILY".to_owned(), "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR".to_owned(), format!("FREQ=WEEKLY;BYDAY={code}"), format!("FREQ=WEEKLY;INTERVAL=2;BYDAY={code}")]
        .into_iter()
        .chain(monthly.into_iter().flatten())
        .chain(["FREQ=YEARLY".to_owned()])
        .collect()
}

fn repeat_menu(v: &Main, h: &Happening) -> Menu {
    let now = v.series_of(&h.event).map(|s| s.repeat.clone()).unwrap_or_else(|| h.event.repeat.clone());
    let words_of = |lines: &[String]| words::repeat(&h.with(&one("recurrence", json!(lines)), [0; 3]).event, v.today());
    let fits = |rule: &str| status::fits(&h.with(&one("recurrence", json!([format!("RRULE:{rule}")])), [0; 3]).event);
    let is = words_of(&now).filter(|_| !now.is_empty());
    let mut menu = Menu::new(w("Repeat")).item(w("Never"), "repeat:none").english("Never").checked(is.is_none()).separator();
    let mut found = false;
    for r in rules(h.first_day()).into_iter().filter(|r| fits(r)) {
        let said = words_of(&[format!("RRULE:{r}")]).unwrap_or_default();
        let on = is.as_ref() == Some(&said);
        found |= on;
        menu = menu.item(said, format!("repeat:{r}")).checked(on);
    }
    if let Some(said) = is.filter(|_| !found) {
        menu = menu.item(said, "edit:repeat").checked(true);
    }
    menu.separator().item(w("Custom…"), "edit:repeat").english("Custom…")
}

/// The calendars an event can go to, under the names of their accounts.
fn calendars_menu(v: &Main, h: &Happening, fresh: bool) -> Menu {
    let now = &h.event.calendar;
    let mut menu = Menu::new(w("Move to Calendar"));
    for a in &v.book.accounts {
        let of: Vec<_> = v.book.of(&a.account.address).into_iter().filter(|c| c.access >= Access::Write && !c.closed).collect();
        if of.is_empty() {
            continue;
        }
        menu = menu.heading(a.name.clone());
        for c in of {
            let on = c.id == *now;
            // (A room is one of its account.)
            let can = if fresh { v.takes(c) && (c.id.account == now.account || places::of(&h.event).next().is_none()) && (h.event.guests.is_empty() || v.book.invites(&c.id) == Invites::Yes) } else { v.can_move(h, c) };
            menu = menu.item(v.calendar_name(c), format!("into:{}", c.id.key())).swatch(colour_of(c.colour)).checked(on).enabled(on || can);
        }
    }
    menu
}

/// Google's names for an event's own colours, in the order of its API.
const COLOURS: [&str; 11] = ["Lavender", "Sage", "Grape", "Flamingo", "Banana", "Tangerine", "Peacock", "Graphite", "Blueberry", "Basil", "Tomato"];
/// As they stand in Google's own menu.
const ORDER: [usize; 11] = [11, 4, 6, 5, 2, 10, 7, 9, 1, 3, 8];

pub fn colour_menu(v: &Main, h: &Happening) -> Menu {
    let mut menu = Menu::new(w("Colour"));
    for n in ORDER {
        let c = EVENT_COLOURS[n - 1];
        menu = menu.item(w(COLOURS[n - 1]), format!("colour:{n}")).english(COLOURS[n - 1]).swatch(colour_of(c)).checked(h.event.colour == Some(c));
    }
    menu.separator().item(w("The Calendar’s Colour"), "colour:none").english("The Calendar’s Colour").swatch(colour_of(v.colour_in(&h.event.calendar))).checked(h.event.colour.is_none())
}

/// How long before it a new event reminds, in a calendar at a server that has
/// no standard for that.
pub fn standard_reminder(c: &Calendar) -> Menu {
    let key = c.id.key();
    let mut menu = Menu::new(w("Standard Reminder")).item(w("No Reminder"), format!("standard-reminder:none:{key}")).english("No Reminder").checked(c.reminders.is_empty());
    for n in [0, 5, 10, 30, 60] {
        menu = menu.item(words::before(n), format!("standard-reminder:{n}:{key}")).checked(c.reminders == [n]);
    }
    menu.separator().note(w("For new events"))
}

/// The same colours for a calendar.
pub fn calendar_colours(id: &CalId, now: datebook_core::model::Rgb) -> Menu {
    let mut menu = Menu::new(w("Colour"));
    for n in ORDER {
        let c = EVENT_COLOURS[n - 1];
        menu = menu.item(w(COLOURS[n - 1]), format!("calendar-colour:{n}:{}", id.key())).english(COLOURS[n - 1]).swatch(colour_of(c)).checked(now == c);
    }
    if change::is_google(id) { menu } else { menu.separator().note(w("On this computer alone")) }
}

pub fn move_menu(v: &Main, h: &Happening) -> Menu {
    calendars_menu(v, h, false)
}

/// What a calendar is called when it is about who sees it: the account,
/// for its main one.
pub fn seen_in(v: &Main, id: &CalId) -> String {
    match v.book.calendar(id) {
        Some(c) if !c.primary => v.calendar_name(c),
        _ => v.account_name(&id.account),
    }
}

/// The calendars where others can see that the person is busy at this
/// event: the main ones of the other accounts. None: there are none.
pub fn busy_menu(v: &Main, h: &Happening) -> Option<Menu> {
    if !busy::may(&h.event) {
        return None;
    }
    let there = busy::blocks(&v.book, &h.event);
    let on = |c: &CalId| there.iter().any(|b| b.calendar == *c);
    let own = |c: &CalId| h.copies().any(|e| e.block.is_none() && e.calendar == *c);
    let all: Vec<_> = v.book.calendars().filter(|c| on(&c.id) || c.primary && c.access >= Access::Write && !c.closed && !own(&c.id)).collect();
    let mut menu = Menu::new(w("Show as Busy In"));
    for c in &all {
        menu = menu.item(seen_in(v, &c.id), format!("busy:{}", c.id.key())).swatch(colour_of(c.colour)).checked(on(&c.id)).enabled(v.takes(c));
    }
    (!all.is_empty()).then_some(menu)
}

/// Where someone works, with the name that goes with it.
fn works(at: &Work) -> Parts {
    Parts::from_iter([("workingLocationProperties".to_owned(), status::work(at)), ("summary".to_owned(), json!(words::work(at)))])
}

fn guarded(kind: Kind, g: &Guard) -> Parts {
    status::part(kind).map(|name| one(name, status::guard(kind, g))).unwrap_or_default()
}

/// What focus time and an absence do with invitations, or where someone
/// works.
fn status_menu(h: &Happening) -> Menu {
    if let Some(at) = &h.event.work {
        return Menu::new(w("Working Location"))
            .item(w("Home"), "work-at:home")
            .english("Home")
            .checked(*at == Work::Home)
            .item(w("Office"), "work-at:office")
            .english("Office")
            .checked(matches!(at, Work::Office(_)))
            .item(w("Another Place…"), "edit:place")
            .english("Another Place…")
            .checked(matches!(at, Work::Elsewhere(_)));
    }
    let g = h.event.guard.clone().unwrap_or_default();
    let mut menu = Menu::new(w("Invitations"));
    for (n, d) in [Decline::Nothing, Decline::New, Decline::All].into_iter().enumerate() {
        menu = menu.item(words::declines(d), format!("declines:{n}")).checked(g.decline == d);
    }
    menu = menu.separator().item(w("Change Message…"), "edit:declined").english("Change Message…").enabled(g.decline != Decline::Nothing);
    let long = status::is_long(&h.event.start, &h.event.end);
    if h.event.kind == Kind::Focus { menu.separator().item(w("Quiet in Google Chat"), "quiet-chat").english("Quiet in Google Chat").checked(g.quiet).enabled(!long) } else { menu }
}

fn more_menu(v: &Main, h: &Happening) -> Menu {
    let e = &h.event;
    let (rest, guests, seen, own) = (v.may(h, Touch::Rest), v.may(h, Touch::Guests), v.may(h, Touch::Seen), v.may(h, Touch::Own));
    let mut menu = Menu::new(w("Add"));
    let mut add = |english: &'static str, command: &str, on: bool, may: bool| {
        if on && may {
            menu = std::mem::replace(&mut menu, Menu::new("")).item(w(english), command.to_owned()).english(english);
        }
    };
    let takes = |part: &str| status::takes(e.kind, part);
    add("Place", "edit:place", e.place.trim().is_empty() && takes("location"), rest);
    add("Room", "edit:room", true, rooms::account(v, h).is_some());
    add("Guests", "edit:guests", true, guests && !e.more_guests);
    add("Google Meet", "add-meet", e.video.is_none() && !e.meet_comes && takes("conferenceData") && change::is_google(&e.calendar), rest);
    add("Notes", "edit:notes", e.notes.trim().is_empty() && takes("description"), rest);
    if own && minutes(v, h).is_empty() {
        menu = menu.submenu(reminder_menu(v, h));
    }
    if rest && v.series_of(e).is_none() && e.repeat.is_empty() {
        menu = menu.submenu(repeat_menu(v, h));
    }
    if seen && takes("visibility") {
        menu = menu.separator();
        if rest && takes("transparency") {
            menu = menu.item(w("Shown as Free"), "free").english("Shown as Free").checked(e.free);
        }
        menu = menu.item(w("Private"), "private").english("Private").checked(e.private);
    }
    // (Once it does, the card has a line for it.)
    if v.card.as_ref().is_some_and(|c| c.fresh.is_none())
        && !v.read_only()
        && busy::blocks(&v.book, e).is_empty()
        && let Some(busy) = busy_menu(v, h)
    {
        menu = menu.submenu(busy);
    }
    menu
}

/// Opens one of the card's menus.
pub fn menu(v: &mut Main, which: &str, at: Point<Pixels>, cx: &mut Cx<Main>) -> bool {
    commit(v, cx);
    let Some(c) = &v.card else { return false };
    let h = c.happening().clone();
    let menu = match which {
        "reminder" => reminder_menu(v, &h),
        "repeat" => repeat_menu(v, &h),
        "calendar" => calendars_menu(v, &h, c.fresh.is_some()),
        "add" => more_menu(v, &h),
        "status" => status_menu(&h),
        "busy" => match busy_menu(v, &h) {
            Some(menu) => menu,
            None => return false,
        },
        _ => return false,
    };
    v.menu_at(menu, at, cx);
    true
}

/// What the menus of an event do. None: another command.
pub fn act(v: &mut Main, name: &str, rest: &str, cx: &mut Cx<Main>) -> Option<bool> {
    let key = v.on.clone();
    let i = key.as_ref().and_then(|k| v.item(k));
    let mut change = |v: &mut Main, said: &'static str, parts: Parts| key.as_ref().is_some_and(|k| v.edit(said, k, parts, cx));
    let h = i.map(|i| i.h);
    Some(match (name, h) {
        ("remind", Some(h)) => {
            let to = match rest {
                "usual" => None,
                "none" => Some(Vec::new()),
                n => {
                    let n: i64 = n.parse().ok()?;
                    let mut has = minutes(v, &h);
                    if has.contains(&n) { has.retain(|m| *m != n) } else { has.push(n) }
                    has.sort_unstable();
                    Some(has)
                }
            };
            change(v, "Change Reminder", one("reminders", change::reminders(to.as_deref())))
        }
        ("repeat", Some(h)) => {
            let rule = Some(rest).filter(|r| *r != "none");
            let part = recurrence(v, &h, rule);
            change(v, "Change Repeat", one("recurrence", part))
        }
        ("colour", Some(_)) => {
            let to = if rest == "none" { Value::Null } else { json!(rest) };
            change(v, "Change Colour", one("colorId", to))
        }
        ("free", Some(h)) => change(v, "Change", one("transparency", json!(if h.event.free { "opaque" } else { "transparent" }))),
        ("private", Some(h)) => change(v, "Change", one("visibility", if h.event.private { Value::Null } else { json!("private") })),
        ("declines", Some(h)) => {
            let decline = [Decline::Nothing, Decline::New, Decline::All][rest.parse::<usize>().unwrap_or(0).min(2)];
            let was = h.event.guard.clone().unwrap_or_default();
            let words = if was.words.is_empty() { words::declined_words(h.event.kind).into() } else { was.words.clone() };
            change(v, "Change", guarded(h.event.kind, &Guard { decline, words, ..was }))
        }
        ("quiet-chat", Some(h)) => {
            let was = h.event.guard.clone().unwrap_or_default();
            change(v, "Change", guarded(h.event.kind, &Guard { quiet: !was.quiet, ..was }))
        }
        ("work-at", Some(_)) => change(v, "Change Place", works(&if rest == "home" { Work::Home } else { Work::Office(String::new()) })),
        ("add-meet", Some(_)) => change(v, "Add Google Meet", one("meet", json!({ "new": change::new_id() }))),
        ("remove-meet", Some(_)) => change(v, "Remove Google Meet", one("meet", Value::Null)),
        ("all-day", Some(h)) => {
            whole_day(v, !h.all_day, cx);
            true
        }
        ("into", Some(_)) => {
            let (Some(to), Some(key)) = (CalId::parse(rest), key) else { return Some(false) };
            v.move_to_calendar(&key, &to, cx);
            true
        }
        ("remind" | "repeat" | "colour" | "free" | "private" | "add-meet" | "remove-meet" | "all-day" | "into" | "declines" | "quiet-chat" | "work-at", None) => false,
        _ => return None,
    })
}

impl Main {
    /// The calendar of an event that isn't made yet, for its field's hint.
    fn home_of_new(&self, h: &Happening) -> CalId {
        self.card.as_ref().and_then(|c| c.fresh.as_ref()).map_or_else(|| CalId::new("", ""), |_| h.event.calendar.clone())
    }

    /// An event to another day, at the same hour.
    pub fn move_to_day(&mut self, key: &str, h: &Happening, d: Date, cx: &mut Cx<Main>) {
        let by = words::away(d, h.first_day());
        if by == 0 {
            return;
        }
        let zone = self.now.time_zone().clone();
        let there = |z: &jiff::Zoned| plus(z.date(), by.into()).to_datetime(z.time()).to_zoned(zone.clone()).unwrap_or_else(|_| z.clone());
        let part = when_part(&h.event, &there(&h.start), &there(&h.end), h.all_day);
        self.edit("Move", key, one("when", part), cx);
    }
}

/// The time an event would have that begins and ends then.
pub fn at(h: &Happening, start: &jiff::Zoned, end: &jiff::Zoned, all_day: bool) -> Parts {
    one("when", when_part(&h.event, start, end, all_day))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_day_gets_its_hours_back() {
        let (day, at) = (|s: &str| s.parse::<Date>().unwrap(), |s: &str| s.parse::<DateTime>().unwrap());
        let of = |first: &str, last: &str, before: Option<(&str, &str)>, now: &str| {
            let (a, b) = hours((day(first), day(last)), before.map(|(a, b)| (at(a), at(b))), now.parse().unwrap(), 60);
            format!("{a} {b}")
        };
        // As it was, also on another day and over more days.
        let was = Some(("2027-01-13T11:15", "2027-01-13T13:00"));
        assert_eq!(of("2027-01-13", "2027-01-13", was, "14:00"), "2027-01-13T11:15:00 2027-01-13T13:00:00");
        assert_eq!(of("2027-01-20", "2027-01-22", was, "14:00"), "2027-01-20T11:15:00 2027-01-22T13:00:00");
        // Until midnight, past it, and past it on one day.
        assert_eq!(of("2027-01-13", "2027-01-14", Some(("2027-01-13T20:00", "2027-01-15T00:00")), "14:00"), "2027-01-13T20:00:00 2027-01-15T00:00:00");
        let night = Some(("2027-01-13T23:00", "2027-01-14T01:00"));
        assert_eq!(of("2027-01-13", "2027-01-14", night, "14:00"), "2027-01-13T23:00:00 2027-01-14T01:00:00");
        assert_eq!(of("2027-01-13", "2027-01-13", night, "14:00"), "2027-01-13T23:00:00 2027-01-14T01:00:00");
        assert_eq!(of("2027-01-13", "2027-01-13", Some(("2027-01-13T09:00", "2027-01-13T09:00")), "14:00"), "2027-01-13T09:00:00 2027-01-13T09:00:00");
        // One that was never in hours keeps its days, late in the evening too.
        assert_eq!(of("2027-01-14", "2027-01-15", None, "14:00"), "2027-01-14T14:00:00 2027-01-15T15:00:00");
        assert_eq!(of("2027-01-14", "2027-01-14", None, "23:30"), "2027-01-14T23:30:00 2027-01-15T00:30:00");
        assert_eq!(of("2027-01-14", "2027-01-14", None, "23:00"), "2027-01-14T23:00:00 2027-01-15T00:00:00");
    }

    #[test]
    fn no_month_is_skipped_by_what_the_menu_offers() {
        let monthly = |d: &str| rules(d.parse().unwrap()).into_iter().filter_map(|r| r.strip_prefix("FREQ=MONTHLY").map(str::to_owned)).collect::<Vec<_>>();
        assert_eq!(monthly("2027-01-13"), ["", ";BYDAY=2WE"]);
        assert_eq!(monthly("2027-01-26"), ["", ";BYDAY=4TU", ";BYDAY=-1TU"]);
        assert_eq!(monthly("2027-01-29"), ["", ";BYDAY=-1FR"]);
        assert_eq!(monthly("2027-01-31"), [";BYMONTHDAY=-1", ";BYDAY=-1SU"]);
        assert_eq!(monthly("2027-04-30"), ["", ";BYMONTHDAY=-1", ";BYDAY=-1FR"]);
    }

    #[test]
    fn lines_stay_in_notes_and_are_joined_elsewhere() {
        let letter = "Studio Harbour,\n Kade 12 \r\n\n1013 AA\tAmsterdam\u{7}\n";
        assert_eq!(said(What::Place, letter), "Studio Harbour, Kade 12, 1013 AA Amsterdam");
        assert_eq!(said(What::Title, "Summer\nparty, "), "Summer party,");
        assert_eq!(said(What::Notes, "Bring:\n\n- the card\n"), "Bring:\n\n- the card");
        assert_eq!(said(What::When, " fri 9 "), "fri 9");
    }
}
