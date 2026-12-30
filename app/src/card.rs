//! The card of one event, beside it. Only lines with something in them
//! show.

use std::{cell::Cell, ops::Range, rc::Rc};

use datebook_core::{
    account::keeper_name,
    busy::{self, Block, Stands},
    CalId,
    change::{self, Parts, Which, has_guests},
    days::Happening,
    model::{Decline, Guest, Kind, Reply},
    notes,
    queue::{Held, Waiting},
    remind,
    rooms as places,
};
use olo_kit::{
    Bounds, Cx, CursorStyle, Element, FontWeight, InteractiveElement as _, IntoElement as _, Menu, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, ScrollHandle,
    SharedString, Size, Styled as _, TextRun, UnderlineStyle, agent, canvas, div, menu::BAR_HEIGHT,
    para::Para,
    person, point, px, style, theme,
    widgets::{Button, ScrollView, button_width, control},
};
use olo_theme::{Hue, Palette};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::fields::{Edit, What, commit, edit, type_in};
use crate::{
    acts::{self, Touch},
    drag,
    draw::{self, Sure},
    fields,
    filled::{self, filled},
    marks::{self, Mark, SIGN},
    motion::{self, Drift},
    plan,
    rooms, say,
    sizes::sized,
    view::{does, does_that, tool, tool_of},
    win::{Item, Main, SEVEN},
    words::{self, count, plus, w},
};

const HEAD: f32 = 32.0;
const FOOT: f32 = 44.0;
const LEFT: f32 = 15.0;
/// Text begins here, after a line's sign.
const TEXT: f32 = LEFT + SIGN + 10.0;
/// More guests than this are folded.
const MANY: usize = 10;
const SOME: usize = 8;
/// Its distance from the event and from the window's edges.
const AWAY: f32 = 8.0;

/// What it leaves free of an event that is as wide as the days.
const TITLE: f32 = 120.0;

/// It comes up from so much nearer to its event.
const COMES: f32 = 8.0;

/// Where the card is, and for what room that was worked out.
type Placed = (Bounds<Pixels>, (f32, f32));

/// The person has the card by its bar.
struct Pull {
    press: Point<Pixels>,
    /// Where the card was then, and whether they had put it there.
    from: Point<Pixels>,
    was: Option<Point<Pixels>>,
    started: bool,
}

/// An event that isn't made yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fresh {
    #[serde(with = "by_key")]
    pub calendar: CalId,
    /// As Google will get it.
    pub event: Value,
    /// Something was filled in.
    pub touched: bool,
    /// It is on its way into the copy.
    pub sent: bool,
}

mod by_key {
    use datebook_core::CalId;
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(c: &CalId, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&c.key())
    }

    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<CalId, D::Error> {
        CalId::parse(&String::deserialize(d)?).ok_or_else(|| D::Error::custom("not a calendar"))
    }
}

pub struct Card {
    item: Item,
    /// What was changed and not sent: others are invited, and the person
    /// says whether they hear of it.
    pub parts: Parts,
    /// What the parts that are being changed were before that.
    pub first: Parts,
    /// Which times of its series these changes are for, once asked.
    pub which: Option<Which>,
    pub fresh: Option<Fresh>,
    pub edit: Option<Edit>,
    /// Words that go with the answer.
    pub note: String,
    /// The other events at the same time.
    crosses: Vec<Item>,
    /// There is one of its series before it, and one after it.
    around: (bool, bool),
    /// All guests show, not only the first.
    all: bool,
    scroll: ScrollHandle,
    /// Where it was put. It stays there while the hours under it scroll.
    at: Cell<Option<Placed>>,
    /// Where the person put it, for as long as it is open.
    pub held: Option<Point<Pixels>>,
    pull: Option<Pull>,
    /// The press that ends now moved it, and is no click.
    slid: bool,
    /// On its way from the side of its event, and from how far to the right
    /// of its place.
    came: Option<Drift>,
    from: Cell<f32>,
}

impl Card {
    pub fn new(item: Item) -> Card {
        Card { item, parts: Parts::new(), first: Parts::new(), which: None, fresh: None, edit: None, note: String::new(), crosses: Vec::new(), around: (false, false), all: false, scroll: ScrollHandle::new(), at: Cell::new(None), held: None, pull: None, slid: false, came: motion::moves().then(|| Drift::from(0.0)), from: Cell::new(0.0) }
    }

    pub fn fresh(item: Item, f: Fresh) -> Card {
        Card { fresh: Some(f), ..Card::new(item) }
    }

    pub fn key(&self) -> &str {
        &self.item.key
    }

    /// It is there at once, in the place of one like it.
    pub fn stands(&mut self) {
        self.came = None;
    }

    /// Where it is, in the window's own box under the menu bar.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.at.get().map(|p| p.0)
    }

    pub fn happening(&self) -> &Happening {
        &self.item.h
    }

    /// The copy has its event now, under this key.
    pub fn landed(&mut self, key: String) {
        self.item.key = key;
        self.fresh = None;
        self.which = None;
    }

    /// Someone moved its event. The changes stay: they go with it.
    pub fn goes_to(&mut self, key: String) {
        self.item.key = key;
    }

    /// Whether closing it asks something first.
    pub fn unsaved(&self) -> bool {
        !self.parts.is_empty() || self.fresh.as_ref().is_some_and(|f| f.touched && !f.sent)
    }

    /// Whether it is of this event, from whichever of its calendars.
    pub fn is(&self, h: &Happening) -> bool {
        self.item.h.start == h.start && self.item.h.event.uid == h.event.uid && !h.event.uid.is_empty()
    }

    /// It is there at once, as when the window opens.
    pub fn stand(&mut self) {
        self.came = None;
    }

    /// It comes up beside its event once more, which went somewhere else.
    /// Where the person put it, it is there at once.
    pub fn again(&mut self) {
        self.at.set(None);
        self.came = (motion::moves() && self.held.is_none()).then(|| Drift::from(0.0));
    }

    /// Goes a step on with it. False: it is where it stands.
    pub fn go_on(&mut self) -> bool {
        motion::step(&mut self.came)
    }

    pub fn unfold(&mut self) {
        self.all = !self.all;
    }
}

/// The event as the copy has it now. One that is gone closes its card.
/// False: changes that weren't sent went with it.
pub fn lay(v: &mut Main) -> bool {
    let Some(mut c) = v.card.take() else { return true };
    let Some(i) = v.item(&c.item.key) else {
        v.on = None;
        v.put_out(&c.item.key);
        return c.parts.is_empty();
    };
    c.item = i;
    c.crosses = crosses(v, &c.item.h);
    let repeats = c.fresh.is_none() && c.item.h.copies().any(|e| e.repeats());
    let there = |after| repeats && v.occurrence(&c.item.h, after).is_some();
    c.around = (there(false), there(true));
    v.card = Some(c);
    true
}

/// The other shown events at the same time that take the person's time.
pub fn crosses(v: &Main, h: &Happening) -> Vec<Item> {
    if h.all_day || h.event.free || h.is_over(&v.now) || draw::sure(h) == Sure::No {
        return Vec::new();
    }
    let all = v.events(h.first_day(), plus(h.last_day(), 1));
    // (What is in a room isn't the person's own time.)
    let own = |o: &Item| !places::only(&v.book, &o.h);
    all.into_iter().filter(|o| !o.h.all_day && !o.h.event.free && o.h.overlaps(h) && own(o) && draw::sure(&o.h) != Sure::No && !(o.h.event.id == h.event.id && o.h.event.calendar == h.event.calendar) && !(o.h.event.uid == h.event.uid && !h.event.uid.is_empty() && o.h.start == h.start)).collect()
}

/// Where a click on words leads.
#[derive(Clone, Copy)]
enum Lead<'a> {
    None,
    /// To a page. They look like it.
    Web(&'a str),
}

/// Some words of a line, and how they stand in it.
struct Run<'a> {
    text: &'a str,
    bold: bool,
    quiet: bool,
    lead: Lead<'a>,
}

impl<'a> Run<'a> {
    fn new(text: &'a str) -> Run<'a> {
        Run { text, bold: false, quiet: false, lead: Lead::None }
    }

    fn quiet(text: &'a str) -> Run<'a> {
        Run { quiet: true, ..Run::new(text) }
    }

    fn web(self, to: Option<&'a str>) -> Run<'a> {
        Run { lead: to.map_or(Lead::None, Lead::Web), ..self }
    }
}

/// A text with the links in it.
struct Words {
    para: Para,
    said: String,
    links: Vec<(Range<usize>, String)>,
}

/// What stands at the right of a line.
#[derive(Clone, Copy, PartialEq)]
enum End {
    None,
    Map,
    /// Finds a time with the guests.
    Time,
}

enum Piece {
    Title { words: Words, command: Option<String> },
    Line { mark: Mark, amber: bool, words: Words, command: Option<String>, end: End },
    /// How often it comes back, close under its time, with the way to the
    /// one before it and the one after it.
    Repeat { words: Words, command: Option<String>, around: (bool, bool) },
    /// A line that is typed in now.
    Field { mark: Option<Mark>, field: Box<Element>, high: f32 },
    /// A change that Google holds up, and what can be done about it.
    Held { words: Words, buttons: Vec<(SharedString, &'static str)> },
    /// A meeting room, and what it said. In amber it needs another one.
    Room { g: Guest, words: Words, sign: Mark, may: bool, amber: bool },
    Join { name: String, may: bool },
    Guest { g: Guest, organiser: bool, may: bool },
    Fold(String),
    Add,
}

const BUTTONS: f32 = 30.0;

impl Piece {
    /// Its height and the room over it.
    fn high(&self) -> (f32, f32) {
        let z = sized();
        match self {
            Piece::Title { words, .. } => (words.para.h, 0.0),
            Piece::Line { words, .. } => (words.para.h, z.card_gap()),
            Piece::Repeat { words, .. } => (words.para.h, 0.0),
            Piece::Field { mark: None, high, .. } => (*high, 0.0),
            Piece::Field { high, .. } => (*high, z.card_gap()),
            Piece::Held { words, .. } => (words.para.h + BUTTONS, z.card_gap()),
            Piece::Room { words, amber, .. } => (words.para.h + if *amber { BUTTONS } else { 0.0 }, z.card_gap()),
            Piece::Join { .. } => (24.0, z.card_gap()),
            Piece::Guest { .. } | Piece::Fold(_) => (z.guest(), 0.0),
            Piece::Add => (z.guest(), z.card_gap() - 3.0),
        }
    }
}

struct Ink<'a> {
    p: &'a Palette,
    room: f32,
}

impl Ink<'_> {
    fn words(&self, runs: &[Run], points: f32, colour: Option<olo_kit::Hsla>) -> Words {
        let (mut said, mut out, mut links) = (String::new(), Vec::new(), Vec::new());
        for r in runs.iter().filter(|r| !r.text.is_empty()) {
            let accent = style::c(olo_theme::readable(self.p.control_highlight, self.p.document_background, 4.5));
            let link = matches!(r.lead, Lead::Web(_));
            let ink = match colour {
                Some(c) => c,
                None if link => accent,
                None if r.quiet => marks::quiet(self.p, self.p.document_background),
                None => style::c(self.p.document_text),
            };
            let span = said.len()..said.len() + r.text.len();
            match r.lead {
                Lead::Web(to) => links.push((span, to.to_owned())),
                Lead::None => {}
            }
            said.push_str(r.text);
            out.push(TextRun {
                len: r.text.len(),
                font: style::ui_font(if r.bold { FontWeight::BOLD } else { FontWeight::NORMAL }),
                color: ink,
                background_color: None,
                underline: link.then(|| UnderlineStyle { thickness: px(1.0), color: Some(accent), ..Default::default() }),
                strikethrough: None,
                size: None,
            });
        }
        Words { para: Para::new(&said, points, &out, self.room, None), said, links }
    }

    fn line(&self, mark: Mark, runs: &[Run], command: Option<&str>) -> Piece {
        Piece::Line { mark, amber: false, words: self.words(runs, sized().plain(), None), command: command.map(str::to_owned), end: End::None }
    }
}

/// “10 minutes before”, and for a whole day “1 day before at 9:00”.
pub fn reminder(h: &Happening, minutes: i64) -> String {
    if !h.all_day || minutes % (24 * 60) == 0 {
        return words::before(minutes);
    }
    let days = minutes / (24 * 60) + 1;
    let left = days * 24 * 60 - minutes;
    let at = jiff::civil::Time::constant((left / 60) as i8, (left % 60) as i8, 0, 0);
    say!("{} at {}", words::before(days * 24 * 60), words::time(at))
}

pub fn is_address(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// What a server holds up, in words.
fn held(v: &Main, w_: &Waiting, h: &Happening) -> Option<(String, Vec<(SharedString, &'static str)>)> {
    let who = keeper_name(&w_.change.calendar.account);
    Some(match w_.held {
        Held::Waits => return None,
        Held::Refused => (say!("{} refused your change: {}", who, w_.why), vec![(w("Discard Change"), "held:discard"), (w("Retry"), "held:retry")]),
        Held::Clash => {
            let theirs: Parts = serde_json::from_str(&w_.why).unwrap_or_default();
            let there = h.with(&theirs, [0; 3]);
            let mut said = vec![say!("This was changed elsewhere too. At {} it says now:", who)];
            for name in theirs.keys() {
                said.push(match name.as_str() {
                    "summary" => words::title(&there.event),
                    "when" => words::when(&there, v.today()),
                    "location" if there.event.place.is_empty() => w("no place").into(),
                    "location" => there.event.place.clone(),
                    "description" => w("other notes").into(),
                    "recurrence" => words::repeat(&there.event, v.today()).unwrap_or_else(|| w("no repeat").into()),
                    _ => continue,
                });
            }
            (said.join("\n"), vec![(w("Keep Theirs"), "held:discard"), (w("Keep Mine"), "held:retry")])
        }
        Held::Asks => {
            let quietly = if acts::mailer(&w_.change.calendar).is_some() { (w("Discard Change"), "held:discard") } else { (w("Send Without Mail"), "held:quiet") };
            (w("This event got guests meanwhile. May they hear of your change?").into(), vec![quietly, (w("Send and Tell"), "held:tell")])
        }
    })
}

/// That an event shows as busy in another calendar, or is what shows so.
fn busy_line(v: &Main, h: &Happening, ink: &Ink, p: &Palette) -> Option<Piece> {
    let e = &h.event;
    let wrong = |said: String| {
        let amber = style::c(p.hue_text(Hue::Yellow));
        Piece::Held { words: ink.words(&[Run::new(&said)], sized().plain(), Some(amber)), buttons: vec![(w("Move the Block"), "busy-correct")] }
    };
    if e.block.is_some() {
        return Some(match busy::stands(&v.book, h) {
            Stands::With(o) => ink.line(Mark::Also, &[Run::new(&say!("Shows an event in {} as busy", fields::seen_in(v, &o.calendar)))], None),
            Stands::Astray(o) => wrong(say!("This shows you as busy for “{}”, which is at another time now.", words::title(&o))),
            Stands::Alone if !v.whole() => return None,
            Stands::Alone => ink.line(Mark::Also, &[Run::new(&w("Shows an event as busy that isn’t in your calendars"))], None),
        });
    }
    let all = busy::blocks(&v.book, e);
    let names = |of: &[Block]| words::commas(&of.iter().map(|b| fields::seen_in(v, &b.calendar)).collect::<Vec<_>>());
    if all.is_empty() {
        return None;
    }
    let astray = busy::astray(&v.book, h);
    if !astray.is_empty() {
        return Some(wrong(say!("{} shows you as busy at another time than this.", names(&astray))));
    }
    Some(ink.line(Mark::Also, &[Run::new(&say!("Shown as busy in {}", names(&all)))], (!v.read_only()).then_some("card-menu:busy")))
}

/// The lines of the card.
fn pieces(v: &Main, c: &Card, wide: f32, p: &Palette, mut field: Option<(What, Element, f32)>) -> Vec<Piece> {
    let (h, e, today) = (&c.item.h, &c.item.h.event, v.today());
    let ink = Ink { p, room: wide - TEXT - LEFT };
    let (rest, time, own) = (v.may(h, Touch::Rest), v.may(h, Touch::Time), v.may(h, Touch::Own));
    let invites = v.may(h, Touch::Guests) && !e.more_guests;
    let mut typed = |what: What, mark: Option<Mark>| field.take_if(|f| f.0 == what).map(|(_, field, high)| Piece::Field { mark, field: Box::new(field), high });
    let mut out = vec![typed(What::Title, None).unwrap_or_else(|| Piece::Title {
        words: Ink { p, room: wide - 2.0 * LEFT }.words(&[Run { bold: true, ..Run::new(&words::title(e)) }], sized().title(), None),
        // (That of a place to work is the place.)
        command: (rest && e.kind != Kind::Place).then(|| "edit:title".into()),
    })];

    let waits = h.copies().find_map(|e| v.book.waits(e)).filter(|_| c.fresh.is_none());
    if let Some((said, buttons)) = waits.and_then(|x| held(v, x, h)) {
        let amber = style::c(p.hue_text(Hue::Yellow));
        out.push(Piece::Held { words: ink.words(&[Run::new(&said)], sized().plain(), Some(amber)), buttons });
    }

    if let Some(f) = typed(What::When, Some(Mark::Clock)) {
        out.push(f);
    } else {
        let mut when = words::when(h, today);
        let mut more = String::new();
        let other = v.settings.other_zone().filter(|_| !h.all_day).and_then(|z| {
            let (a, b) = (h.start.with_time_zone(z.clone()), h.end.with_time_zone(z.clone()));
            (a.offset() != h.start.offset()).then(|| Some(say!("{} to {} in {}", words::time(a.time()), words::time(b.time()), words::place_of(&z)?))).flatten()
        });
        for l in [words::elsewhere(h), other.filter(|o| words::elsewhere(h).as_ref() != Some(o))].into_iter().flatten() {
            more.push('\n');
            more.push_str(&l);
        }
        if e.free && !h.all_day && e.kind != Kind::Place {
            when = say!("{}, shown as free", when);
        }
        out.push(ink.line(Mark::Clock, &[Run::new(&when), Run::quiet(&more)], time.then_some("edit:when")));
        if let Some(r) = words::repeat(e, today).filter(|_| c.edit.as_ref().is_none_or(|e| e.what != What::Repeat)) {
            let room = if c.around == (false, false) { ink.room } else { ink.room - STEPS };
            out.push(Piece::Repeat { words: Ink { p, room }.words(&[Run::quiet(&r)], sized().plain(), None), command: rest.then(|| "card-menu:repeat".into()), around: c.around });
        }
    }
    out.extend(typed(What::Repeat, Some(Mark::Repeat)));

    if let Some(mark) = draw::sign(h) {
        if let Some(f) = typed(What::Declined, Some(mark)) {
            out.push(f);
        } else if let Some(f) = typed(What::Place, Some(mark)).filter(|_| e.kind == Kind::Place) {
            out.push(f);
        } else {
            let kind = words::kind(e.kind).unwrap_or_default();
            let mut more = String::new();
            if let Some(g) = &e.guard {
                more = format!("\n{}", words::declines(g.decline));
                if g.decline != Decline::Nothing && !g.words.is_empty() {
                    more.push_str(&format!(": “{}”", g.words));
                }
                if g.quiet && e.kind == Kind::Focus {
                    more.push('\n');
                    more.push_str(&w("Quiet in Google Chat"));
                }
            }
            out.push(ink.line(mark, &[Run::new(&kind), Run::quiet(&more)], rest.then_some("card-menu:status")));
        }
    }

    if let Some((first, said)) = c.crosses.first().zip(words::overlaps(&c.crosses)) {
        let amber = style::c(p.hue_text(Hue::Yellow));
        out.push(Piece::Line { mark: Mark::Warning, amber: true, words: ink.words(&[Run::new(&said)], sized().plain(), Some(amber)), command: Some(format!("event:{}", first.key)), end: End::None });
    }
    if let Some(video) = &e.video {
        out.push(Piece::Join { name: video.name.clone(), may: rest && video.url.contains("meet.google.com") });
    } else if e.meet_comes {
        let said = w("Google Meet makes a link when this is saved");
        out.push(ink.line(Mark::Video, &[Run::quiet(&said)], None));
    }
    let instead = c.edit.as_ref().and_then(|e| e.instead.clone());
    for g in places::of(e) {
        // (The field for another one stands where it stood.)
        let goes = instead.as_ref().is_some_and(|a| a.eq_ignore_ascii_case(&g.address));
        out.push(goes.then(|| typed(What::Room, Some(Mark::Door))).flatten().unwrap_or_else(|| room(v, c, g, &ink, p)));
    }
    out.extend(typed(What::Room, Some(Mark::Door)));
    let place = fields::own_place(e);
    if let Some(f) = typed(What::Place, Some(Mark::Pin)) {
        out.push(f);
    } else if !place.is_empty() && e.video.as_ref().is_none_or(|v| place != v.url) {
        // (An address of the meeting itself is on the button already.)
        let link = is_address(&place).then_some(place.as_str());
        let run = Run::new(&place).web(link);
        let mut line = if rest { Ink { p, room: ink.room - MAP }.line(Mark::Pin, &[run], Some("edit:place")) } else { ink.line(Mark::Pin, &[run], Some("map")) };
        if let Piece::Line { end, .. } = &mut line {
            *end = if rest { End::Map } else { End::None };
        }
        out.push(line);
    }

    let mut guests: Vec<&Guest> = e.guests.iter().filter(|g| !g.room).collect();
    if guests.len() > 1 || guests.iter().any(|g| !g.me) {
        let leads = |g: &Guest| g.organiser || e.organiser.as_ref().is_some_and(|o| o.address == g.address);
        guests.sort_by_key(|g| (!leads(g), !g.me, [Reply::Yes, Reply::Maybe, Reply::Waiting, Reply::No].iter().position(|r| *r == g.reply)));
        let of = |r: Reply| guests.iter().filter(|g| g.reply == r).count();
        let mut counts = Vec::new();
        for r in [Reply::Yes, Reply::Maybe, Reply::Waiting, Reply::No] {
            let n = of(r);
            if n > 0 && c.fresh.is_none() {
                counts.push(match r {
                    Reply::Yes => count(n, "1 yes", "{n} yes"),
                    Reply::Maybe => count(n, "1 maybe", "{n} maybe"),
                    Reply::Waiting => count(n, "1 waiting", "{n} waiting"),
                    Reply::No => count(n, "1 no", "{n} no"),
                });
            }
        }
        let n = if e.more_guests { say!("More than {} guests", guests.len()) } else { count(guests.len(), "1 guest", "{n} guests") };
        let counts = format!(" {}", words::commas(&counts));
        // (Only for a time that can still be chosen.)
        let finds = !h.is_over(&v.now) && plan::may(v, h);
        let room = if finds { ink.room - find_wide() } else { ink.room };
        let mut line = Ink { p, room }.line(Mark::People, &[Run::new(&n), Run::quiet(&counts)], invites.then_some("edit:guests"));
        if let Piece::Line { end, .. } = &mut line {
            *end = if finds { End::Time } else { End::None };
        }
        out.push(line);
        let some = if guests.len() > MANY && !c.all { SOME } else { guests.len() };
        out.extend(guests.iter().take(some).map(|g| Piece::Guest { g: (*g).clone(), organiser: leads(g), may: rest && invites && !g.me && !leads(g) }));
        if guests.len() > MANY {
            out.push(Piece::Fold(if c.all { w("Show Fewer").into() } else { say!("Show All {} Guests", guests.len()) }));
        }
        // (Under the others, without a sign of its own.)
        out.extend(typed(What::Guest, Some(Mark::Blank)));
    } else if let Some(o) = e.organiser.as_ref().filter(|o| !o.me && !o.address.is_empty() && e.reply.is_some()) {
        out.push(ink.line(Mark::People, &[Run::new(&say!("Invited by {}", o.called()))], None));
    }
    out.extend(typed(What::Guest, Some(Mark::People)));

    let minutes = e.reminders.clone().unwrap_or_else(|| remind::minutes(&v.book, h));
    if !minutes.is_empty() {
        let said: Vec<String> = minutes.iter().map(|m| reminder(h, *m)).collect();
        let off = if v.settings.reminders { String::new() } else { format!("\n{}", w("Reminders are off")) };
        out.push(ink.line(Mark::Bell, &[Run::new(&said.join("\n")), Run::quiet(&off)], own.then_some("card-menu:reminder")));
    }
    let lines = notes::read(&e.notes);
    if let Some(f) = typed(What::Notes, Some(Mark::Notes)) {
        out.push(f);
        if notes::plain(&e.notes) != e.notes && e.notes.contains('<') {
            out.push(ink.line(Mark::Blank, &[Run::quiet(&w("Bold text and named links become plain when you change these notes."))], None));
        }
    } else if lines.iter().any(|l| !l.is_empty()) {
        let mut runs: Vec<Run> = Vec::new();
        for (n, l) in lines.iter().enumerate() {
            if n > 0 {
                runs.push(Run::new("\n"));
            }
            runs.extend(l.iter().map(|s| Run { bold: s.bold, ..Run::new(s.text.as_str()) }.web(s.link.as_deref())));
        }
        out.push(ink.line(Mark::Notes, &runs, rest.then_some("edit:notes")));
    }
    for f in &e.files {
        out.push(ink.line(Mark::File, &[Run::new(if f.name.is_empty() { &f.url } else { &f.name }).web(Some(&f.url))], None));
    }
    if c.fresh.is_none() {
        out.extend(busy_line(v, h, &ink, p));
    }
    let also: Vec<String> = h.also.iter().filter(|e| e.block.is_none()).filter_map(|e| v.book.calendar(&e.calendar)).map(|c| v.calendar_name(c)).collect();
    if !also.is_empty() {
        out.push(ink.line(Mark::Also, &[Run::new(&say!("Also in {}", words::commas(&also)))], None));
    }
    if e.private {
        out.push(ink.line(Mark::Lock, &[Run::new(&w("Private"))], None));
    }
    if (rest || invites || own && minutes.is_empty()) && c.edit.as_ref().is_none_or(|e| e.what == What::Title) {
        out.push(Piece::Add);
    }
    out
}

/// The line of a meeting room: its name with what it said, or in amber that it
/// said no, or is taken at a time that isn't sent yet.
fn room(v: &Main, c: &Card, g: &Guest, ink: &Ink, p: &Palette) -> Piece {
    let h = &c.item.h;
    let e = &h.event;
    let may = change::is_google(&e.calendar) && v.may(h, Touch::Guests) && !e.more_guests;
    let another = may && !h.is_over(&v.now) && rooms::account(v, h).is_some();
    let called = places::parts(g.called()).0;
    let alone = !places::of(e).any(|o| o.reply != Reply::No);
    // (At a new time what it said was about the old one.)
    let moved = c.fresh.is_some() || c.parts.contains_key("when") || c.parts.contains_key("recurrence");
    let unsent = rooms::unsent(v) && (moved || g.reply == Reply::Waiting);
    let wrong = match () {
        () if !another => None,
        () if unsent => rooms::taken(called, v.rooms.of(&g.address), &h.start),
        () if g.reply == Reply::No && alone => Some(say!("{} said no", called)),
        () => None,
    };
    if let Some(said) = wrong {
        let amber = style::c(p.hue_text(Hue::Yellow));
        let words = Ink { p, room: ink.room - SIGN - 8.0 }.words(&[Run::new(&said)], sized().plain(), Some(amber));
        return Piece::Room { g: g.clone(), words, sign: Mark::Blank, may, amber: true };
    }
    let has = rooms::has(g.called());
    let has = if has.is_empty() { has } else { format!("  {has}") };
    let sign = match g.reply {
        _ if c.fresh.is_some() => Mark::Blank,
        _ if moved => Mark::Waiting,
        Reply::Yes => Mark::Yes,
        Reply::Maybe => Mark::Maybe,
        Reply::Waiting => Mark::Waiting,
        Reply::No => Mark::No,
    };
    let name = if g.reply == Reply::No && !moved { Run::quiet(called) } else { Run::new(called) };
    let words = Ink { p, room: ink.room - SIGN - 8.0 }.words(&[name, Run::quiet(&has)], sized().plain(), None);
    Piece::Room { g: g.clone(), words, sign, may, amber: false }
}

/// The room a place leaves for the button with the map.
const MAP: f32 = 28.0;
/// And what a repeating event leaves for its two arrows, which stand under
/// the two buttons at the top.
const STEPS: f32 = 48.0;

/// Words that can be clicked: a link leads where it says, the rest does
/// what the line is for.
fn block(id: String, words: Words, mark: Option<(Mark, olo_kit::Hsla)>, command: Option<String>, high: f32, cx: &mut Cx<Main>) -> Element {
    let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let words = Rc::new(words);
    let (seen, shown) = (area.clone(), words.clone());
    let left = if mark.is_some() { TEXT } else { LEFT };
    let role = if mark.is_some() { "Label" } else { "Heading" };
    let live = command.is_some() || !words.links.is_empty();
    let points = sized().plain();
    let cursor = match command.as_deref() {
        Some("edit:title" | "edit:place" | "edit:notes") => CursorStyle::IBeam,
        Some(_) => CursorStyle::PointingHand,
        None => CursorStyle::Arrow,
    };
    let paint = canvas(move |g, b| {
        seen.set(b);
        if let Some((k, ink)) = mark {
            let cy = b.top() + px(shown.para.lh / 2.0);
            marks::mark(g, k, point(b.left() + px(LEFT + SIGN / 2.0), marks::level(g, cy, points)), ink);
        }
        shown.para.paint(g, point(b.left() + px(left), b.top()));
        g.agent(agent::Node { role, name: Some(shown.said.clone().into()), bounds: b, enabled: true, clickable: live, ..Default::default() });
    })
    .paint_key(style::key((&id, &words.said, words.para.w.to_bits(), high.to_bits(), points.to_bits())))
    .w_full()
    .h(px(high));
    div()
        .w_full()
        .flex_shrink_0()
        .cursor(cursor)
        .child(paint)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| {
                cx.stop_propagation();
                let b = area.get();
                let at = words.para.index_at(point(e.position.x - b.left() - px(left), e.position.y - b.top()));
                if let Some((_, to)) = at.and_then(|i| words.links.iter().find(|l| l.0.contains(&i))) {
                    olo_kit::links::open_with_policy(to, olo_kit::links::Policy::WebOnly);
                    return;
                }
                match command.clone() {
                    Some(c) if c.starts_with("card-menu:") => _ = fields::menu(v, &c["card-menu:".len()..], e.position, cx),
                    Some(c) => {
                        commit(v, cx);
                        v.command_later(c, cx);
                    }
                    None => commit(v, cx),
                }
            }),
        )
        .into_element()
}

/// Why the mail to someone couldn't go, by the number that the server says
/// it with (RFC 6638, section 3.2.9).
fn unreached(n: &str) -> SharedString {
    match n {
        "3.7" => w("The server says that this address isn’t right."),
        "3.8" => w("The server doesn’t let you invite this address."),
        _ => w("The server couldn’t deliver mail to this address."),
    }
}

/// A guest: letter, name, what they said and how they answered. One that
/// can be taken off the list has a cross under the pointer.
fn guest(g: Guest, organiser: bool, may: bool, new: bool, (wide, high): (f32, f32), cx: &mut Cx<Main>) -> Element {
    let key = style::key((&g.address, &g.name, format!("{:?}", g.reply), &g.note, (organiser, g.me, g.optional), &g.unreached, may, new, sized().text()));
    let lost = g.unreached.as_deref().map(unreached);
    let address = g.address.clone();
    let name: SharedString = g.called().to_owned().into();
    let answer = match g.reply {
        Reply::Yes => w("yes"),
        Reply::Maybe => w("maybe"),
        Reply::Waiting => w("not answered"),
        Reply::No => w("no"),
    };
    let note: String = match () {
        () if lost.is_some() => w("not reached").into(),
        () if !g.note.is_empty() => format!("“{}”", g.note),
        () if organiser => w("organiser").into(),
        () if g.me => w("you").into(),
        () if g.optional => w("optional").into(),
        () => String::new(),
    };
    let value = if note.is_empty() { answer.to_string() } else { format!("{answer}, {note}") };
    let row = control(format!("guest-{}", g.address), wide, high, move |gr, b, s| {
        let p = theme::palette();
        let z = sized();
        let cy = b.center().y;
        let name = g.called().to_owned();
        let across = z.grown(18.0, 1.0);
        let who = person::Someone { handle: name.clone().into(), name: name.clone().into(), tip: if g.name.is_empty() { name.clone().into() } else { format!("{name}, {}", g.address).into() } };
        person::mark(gr, point(b.left() + px(TEXT + across / 2.0), cy), across, &who, p.document_background);
        let quiet = marks::quiet(&p, p.document_background);
        let (k, ink) = match g.reply {
            _ if may && s.hovered => (Mark::Cross, style::c(p.document_text)),
            Reply::Yes => (Mark::Yes, style::c(p.hue_text(Hue::Green))),
            Reply::Maybe => (Mark::Maybe, quiet),
            Reply::Waiting if new => (Mark::Blank, quiet),
            Reply::Waiting => (Mark::Waiting, quiet),
            Reply::No => (Mark::No, quiet),
        };
        marks::mark(gr, k, point(b.right() - px(LEFT + SIGN / 2.0), marks::level(gr, cy, z.plain())), ink);
        let end = b.right() - px(LEFT + SIGN + 8.0);
        let x = b.left() + px(TEXT + across + 8.0);
        let room = f32::from(end - x);
        let full = style::text_width_app(&name, z.plain(), &marks::plain());
        // (The name goes first: what is left is for the note.)
        let left = (room - full - 12.0).max(room * 0.35);
        let whole = style::text_width_app(&note, z.event(), &marks::plain());
        let wide = whole.min(left);
        if !note.is_empty() {
            let ink = if g.unreached.is_some() { style::c(p.hue_text(Hue::Yellow)) } else { quiet };
            let at = style::label_fit(gr, end - px(wide), cy, style::Align::Left, note.clone(), z.event(), marks::plain(), ink, px(wide + 1.0));
            // (A mail that didn't arrive has its reason in the tip of the row.)
            if whole > left && g.unreached.is_none() {
                olo_kit::cut::note(gr, note.clone().into(), at);
            }
        }
        let ink = if g.reply == Reply::No { quiet } else { style::c(p.document_text) };
        style::label_fit(gr, x, cy, style::Align::Left, name.clone(), z.plain(), marks::plain(), ink, px(room - if note.is_empty() { 0.0 } else { wide + 12.0 }));
    })
    .look(key)
    .agent_value("ListItem", name.clone(), value);
    let gone = address.clone();
    let row = if may {
        // (Only on the cross itself.)
        row.on_click(cx.listener(move |v: &mut Main, e: &olo_kit::ClickEvent, cx| {
            let right = v.card.as_ref().and_then(|c| c.at.get()).map(|(b, _)| b.right());
            if right.is_some_and(|r| e.position().x > r - px(LEFT + SIGN + 8.0)) {
                fields::uninvite(v, &gone, cx);
            }
        }))
    } else {
        row
    };
    let row = match lost {
        Some(why) => olo_kit::tip::on_row(row.into_element(), format!("lost-{address}"), why),
        None => row.into_element(),
    };
    div()
        .w_full()
        .flex_shrink_0()
        .child(row)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| {
                cx.stop_propagation();
                let mut menu = Menu::new(name.clone()).item(w("Copy Address"), format!("copy:{address}")).english("Copy Address");
                if may {
                    menu = menu.separator().item(w("Remove Guest"), format!("uninvite:{address}")).english("Remove Guest");
                }
                v.menu_at(menu, e.position, cx);
            }),
        )
        .into_element()
}

/// A line of a room. The cross under the pointer takes it off the event.
fn room_line(g: &Guest, words: Words, sign: Mark, may: bool, amber: bool, wide: f32, cx: &mut Cx<Main>) -> Element {
    let points = sized().plain();
    let (high, said) = (words.para.h, words.said.trim().to_owned());
    let look = style::key((&g.address, &said, sign, may, amber, wide.to_bits(), high.to_bits(), points.to_bits()));
    let answer = match sign {
        Mark::Yes => w("yes"),
        Mark::Maybe => w("maybe"),
        Mark::Waiting => w("not answered"),
        Mark::No => w("no"),
        _ => SharedString::default(),
    };
    let para = Rc::new(words);
    let row = control(format!("room-{}", g.address), wide, high, move |gr, b, s| {
        let p = theme::palette();
        let quiet = marks::quiet(&p, p.document_background);
        let level = marks::level(gr, b.top() + px(points * style::LINE_HEIGHT / 2.0), points);
        let (door, ink) = if amber { (Mark::Warning, style::c(p.hue_text(Hue::Yellow))) } else { (Mark::Door, quiet) };
        marks::mark(gr, door, point(b.left() + px(LEFT + SIGN / 2.0), level), ink);
        para.para.paint(gr, point(b.left() + px(TEXT), b.top()));
        let (k, ink) = match sign {
            _ if may && s.hovered => (Mark::Cross, style::c(p.document_text)),
            Mark::Yes => (sign, style::c(p.hue_text(Hue::Green))),
            _ => (sign, quiet),
        };
        marks::mark(gr, k, point(b.right() - px(LEFT + SIGN / 2.0), level), ink);
    })
    .look(look)
    .agent_value("ListItem", said, answer);
    let (gone, address) = (g.address.clone(), g.address.clone());
    let name: SharedString = places::parts(g.called()).0.to_owned().into();
    let row = if may {
        // (Only on the cross itself.)
        row.on_click(cx.listener(move |v: &mut Main, e: &olo_kit::ClickEvent, cx| {
            let right = v.card.as_ref().and_then(|c| c.at.get()).map(|(b, _)| b.right());
            commit(v, cx);
            if right.is_some_and(|r| e.position().x > r - px(LEFT + SIGN + 8.0)) {
                rooms::remove(v, &gone, cx);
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
                cx.stop_propagation();
                let mut menu = Menu::new(name.clone()).item(w("Copy Address"), format!("copy:{address}")).english("Copy Address");
                if may {
                    menu = menu.separator().item(w("Remove Room"), format!("remove-room:{address}")).english("Remove Room");
                }
                v.menu_at(menu, e.position, cx);
            }),
        )
        .into_element()
}

/// Where the card goes: beside its event, at the side with more room. It
/// comes from there.
fn place(v: &Main, c: &Card, (wide, high): (f32, f32), (w, h): (f32, f32)) -> Bounds<Pixels> {
    // (Its own box begins under the menu bar.)
    let event = v.place_of(&c.item.key);
    let (l, r, t) = match event {
        Some(e) => (f32::from(e.left()), f32::from(e.right()), f32::from(e.top()) - BAR_HEIGHT),
        None => (wide / 2.0, wide / 2.0, high / 4.0),
    };
    let right = wide - r >= l;
    // (One as wide as the days has no side: over its end, so that its title
    // stays in view.)
    let over = (wide - r).max(l) < w + 2.0 * AWAY && r - l >= w + TITLE;
    let x = if over { r - AWAY - w } else if right { r + AWAY } else { l - AWAY - w };
    c.from.set(if event.is_none() || over { 0.0 } else if right { -COMES } else { COMES });
    let least = if h + crate::view::HEADER + AWAY <= high { crate::view::HEADER + 4.0 } else { AWAY };
    let y = (t - 12.0).min(high - AWAY - h).max(least);
    Bounds { origin: point(px(x.min(wide - AWAY - w).max(AWAY).round()), px(y.round())), size: olo_kit::size(px(w), px(h)) }
}

/// A press on its bar, `free` of the buttons at the end. Twice puts it back
/// beside its event.
fn grab(v: &mut Main, e: &MouseDownEvent, free: f32, cx: &mut Cx<Main>) {
    let Some(c) = &mut v.card else { return };
    c.slid = false;
    let Some(b) = c.bounds().filter(|b| e.position.x < b.left() + px(free)) else { return };
    // (A field that is open stays open while the card moves.)
    cx.stop_propagation();
    if e.click_count == 2 && c.held.take().is_some() {
        c.again();
        cx.invalidate();
    } else {
        c.pull = Some(Pull { press: e.position, from: b.origin, was: c.held, started: false });
    }
}

fn pulled(v: &mut Main, e: &MouseMoveEvent, cx: &mut Cx<Main>) {
    let Some(c) = &mut v.card else { return };
    let Some(p) = &mut c.pull else { return };
    let by = e.position - p.press;
    if !p.started && f64::from(f32::from(by.x)).hypot(f64::from(f32::from(by.y))) < drag::STILL {
        return;
    }
    p.started = true;
    c.held = Some(p.from + by);
    c.came = None;
    cx.invalidate();
}

/// As near to there as the window has room for all of it.
fn inside(at: Point<Pixels>, size: Size<Pixels>, (wide, high): (f32, f32), scale: f32) -> Bounds<Pixels> {
    let within = |at: Pixels, long: Pixels, all: f32| px((f32::from(at).min(all - AWAY - f32::from(long)).max(AWAY) * scale).round() / scale);
    Bounds { origin: point(within(at.x, size.width, wide), within(at.y, size.height, high)), size }
}

/// It stays where the pointer leaves it. A press that didn't move is a click
/// on it.
fn let_go(v: &mut Main, e: &MouseUpEvent, cx: &mut Cx<Main>) {
    let Some(p) = v.card.as_mut().and_then(|c| c.pull.take()) else { return };
    if !p.started {
        return commit(v, cx);
    }
    if let Some(c) = &mut v.card {
        c.slid = true;
        // (The last moves needn't have been drawn yet.)
        c.held = c.at.get().map(|(b, window)| inside(p.from + (e.position - p.press), b.size, window, cx.scale_factor()).origin);
        cx.invalidate();
    }
}

/// Escape while the person has it: back to where it was. False: they don't.
pub fn put_back(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    let Some(c) = &mut v.card else { return false };
    let Some(p) = c.pull.take_if(|p| p.started) else { return false };
    c.slid = true;
    c.held = p.was;
    c.at.set(None);
    cx.invalidate();
    true
}

/// Whether it fills a window this wide.
pub fn fills(wide: f32) -> bool {
    wide < SEVEN
}

/// What is left to do with the event in the card or in Find a Time: the words
/// of the filled button there, its command, and whether it can be done now.
/// ⌘Return does it.
pub fn last(v: &Main) -> Option<(SharedString, &'static str, bool)> {
    let (c, plans) = (v.card.as_ref(), v.plan.is_some());
    let n = v.book.told(&if plans { v.about()?.h } else { c?.item.h.clone() }.event);
    let changed = c.is_some_and(|c| !c.parts.is_empty());
    Some(match c.and_then(|c| c.fresh.as_ref()) {
        Some(f) if n > 0 && (plans || has_guests(&f.event)) => (count(n, "Invite 1 Person", "Invite {n} People").into(), "send:mail", true),
        Some(_) => (w("Add Event"), "add-event", true),
        None if plans && (c.is_none() || n == 0) => (w("Save"), "plan:done", changed),
        None if plans || changed => (w("Send Changes"), "send:mail", changed),
        None => return None,
    })
}

/// The buttons at the foot. None: there is nothing to decide.
fn foot(v: &Main, c: &Card, cx: &mut Cx<Main>) -> Option<Element> {
    let small = |said: SharedString, id: &'static str, command: &str, cx: &mut Cx<Main>| Button::new(said).id(id).small().beside(style::PLAIN_SIZE).on_click(does_that(cx, command.to_owned()));
    let quietly = |cx: &mut Cx<Main>| olo_kit::tip::on(small(w("Save Without Mail"), "card-quietly", "send:quiet", cx).into_element(), "quietly", w("Guests who don’t use Google may not see the change."));
    let row = div().relative().w_full().h(px(FOOT)).flex_shrink_0().px(px(LEFT)).flex().flex_row().items_center().gap(px(8.0));
    let space = || div().flex_1().min_w_0();
    let e = &c.item.h.event;
    if let Some((said, command, _)) = last(v) {
        let mails = command == "send:mail";
        let main = filled(if mails { "card-send" } else { "card-add-event" }, said, filled::Size::Beside, 0.0, does(cx, command)).into_element();
        let itself = v.mails_itself().filter(|_| mails);
        let main = match &itself {
            Some(who) => olo_kit::tip::on(main, "mails-itself", say!("{} mails your guests when this is saved.", who)),
            None => main,
        };
        let row = if c.fresh.is_some() { row.child(space()).child(small(w("Cancel"), "card-cancel", "discard", cx)) } else { row.child(small(w("Revert"), "card-revert", "revert", cx)).child(space()) };
        return Some(if mails && itself.is_none() { row.child(quietly(cx)) } else { row }.child(main).into_element());
    }
    let now = c.item.h.copies().find_map(|e| e.reply)?;
    let may = c.item.h.copies().any(|e| e.reply.is_some() && v.why_not(e, Touch::Answer).is_none());
    // (Whoever made it needn't say so. They can still.)
    if e.organiser.as_ref().is_some_and(|o| o.me) || !may {
        return None;
    }
    let mut row = row.child(div().pr(px(2.0)).child(olo_kit::widgets::StringView::new(w("Going?")).size(style::PLAIN_SIZE)));
    for (r, said, id, command) in [(Reply::Yes, "Yes", "card-yes", "reply:yes"), (Reply::Maybe, "Maybe", "card-maybe", "reply:maybe"), (Reply::No, "No", "card-no", "reply:no")] {
        row = row.child(small(w(said), id, command, cx).pushed(now == r));
    }
    // (Only Google has a place for a few words with it.)
    if !c.item.h.copies().find(|e| e.reply.is_some()).is_some_and(|e| change::is_google(&e.calendar)) {
        return Some(row.into_element());
    }
    let mine = e.guests.iter().find(|g| g.me).map(|g| g.note.as_str()).unwrap_or_default();
    let has = !mine.is_empty() || !c.note.is_empty();
    let said = if has { w("Change note") } else { w("Add a note") };
    let wide = style::text_width_app(&said, style::PLAIN_SIZE, &marks::plain()).ceil() + 2.0;
    Some(row.child(space()).child(link("card-note", said, (wide, 20.0), style::PLAIN_SIZE, "edit:note", cx)).into_element())
}

fn find_wide() -> f32 {
    style::text_width_app(&w("Find a Time"), sized().plain(), &marks::plain()).ceil() + 2.0
}

/// How high a button is that stays within one line of words, so that a click
/// on the line over or under it isn't its own, and how far under the top.
fn within(points: f32) -> (f32, f32) {
    let line = points * style::LINE_HEIGHT;
    (line.floor().min(24.0), (line - line.floor().min(24.0)) / 2.0)
}

/// Words that do something, in the colour of a link.
fn link(id: &'static str, said: SharedString, (wide, high): (f32, f32), points: f32, command: &'static str, cx: &mut Cx<Main>) -> Element {
    let shown = said.clone();
    control(id, wide, high, move |g, b, s| {
        let p = theme::palette();
        let ink = style::c(olo_theme::readable(p.control_highlight, p.panel_background, 4.5));
        let at = style::label(g, b.left(), b.center().y, style::Align::Left, shown.clone(), points, marks::plain(), ink);
        if s.hovered || s.focused {
            style::hline(g, at.left(), at.right(), at.bottom(), ink);
        }
    })
    .look((said.to_string(), points.to_bits()))
    .pointing()
    .focusable()
    .agent("Button", said, None)
    .on_click(does(cx, command))
    .into_element()
}

pub fn view(v: &mut Main, wide: f32, high: f32, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let Some(c) = &v.card else { return div().into_element() };
    let fills = fills(wide);
    // (In the panel beside one day it has all of the height, and the days
    // stay free.)
    let docked = v.docked();
    let w_ = if fills { wide } else if docked { v.list_width(v.main_width(wide)) } else { sized().card().min(wide - 2.0 * AWAY) };
    let what = c.edit.as_ref().map(|e| e.what);
    let room = w_ - LEFT - if matches!(what, Some(What::Title | What::Note)) { LEFT } else { TEXT };
    let mut field = what.zip(fields::view(v, room, cx)).map(|(what, (el, high))| (what, el, high));
    let note = field.take_if(|f| f.0 == What::Note);
    let all = pieces(v, c, w_, &p, field);
    let e = c.item.h.event.clone();
    let buttons = foot(v, c, cx);
    let under = note.as_ref().map_or(0.0, |n| n.2 + 10.0);
    let foot = if buttons.is_some() { FOOT + under } else { 0.0 };
    let body: f32 = 11.0 + all.iter().map(|x| x.high().0 + x.high().1).sum::<f32>() + 13.0;
    let h = if fills { high } else if docked { v.high - crate::view::HEADER } else { (HEAD + body + foot).min(high - 2.0 * AWAY) };
    let size = olo_kit::size(px(w_), px(h));
    let at = match c.at.get() {
        _ if fills => Bounds { origin: point(px(0.0), px(0.0)), size: olo_kit::size(px(wide), px(high)) },
        _ if docked => Bounds { origin: point(px(wide - w_), px(crate::view::HEADER)), size },
        _ if c.held.is_some() => inside(c.held.unwrap_or_default(), size, (wide, high), cx.scale_factor()),
        Some((b, window)) if window == (wide, high) && b.size == size => b,
        // (It grows where it stands.)
        Some((b, window)) if window == (wide, high) && b.size.width == size.width => Bounds { origin: point(b.left(), b.top().min(px(high - AWAY - h)).max(px(AWAY))), size },
        _ => place(v, c, (wide, high), (w_, h)),
    };
    c.at.set(Some((at, (wide, high))));
    // (It is solid well before it stands: its words don't mix with those
    // under it.)
    let (left, shown) = match &c.came {
        Some(way) if !fills && !docked => (px(motion::mixed(c.from.get(), 0.0, way.far())), (way.far() * 1.5).min(1.0)),
        _ => (px(0.0), 1.0),
    };
    let left = at.left() + px((f32::from(left) * cx.scale_factor()).round() / cx.scale_factor());
    let scroll = c.scroll.clone();
    let key = c.item.key.clone();
    let new = c.fresh.is_some();
    let title = words::title(&e);

    // Its calendar and account. A click moves it to another.
    let calendar = v.book.calendar(&e.calendar).cloned();
    let name = calendar.as_ref().map(|c| v.calendar_name(c)).unwrap_or_default();
    let account = v.account_name(&e.calendar.account);
    let colour = c.item.h.colours.first().copied().unwrap_or([128; 3]);
    let moves = v.may(&c.item.h, Touch::Rest);
    let said = style::key((&name, &account, colour, sized().text(), moves));
    let whole = say!("{}, {}", name, account);
    // (No wider than its words: beside them the bar is free.)
    let bar = w_ - LEFT - 6.0 - 2.0 * (24.0 + olo_kit::metrics::TIGHT);
    let long = |s: &str| style::text_width_app(s, sized().plain(), &marks::plain()).ceil();
    let words = 17.0 + long(&name) + if account != name { 7.0 + long(&account) } else { 0.0 } + if moves { 18.0 } else { 1.0 };
    let whose = control("card-calendar", words.min(bar), HEAD, move |g, b, s| {
        let p = theme::palette();
        olo_kit::review::own_grid(g, b);
        let (cy, points) = (b.center().y, sized().plain());
        marks::disc(g, point(b.left() + px(4.5), marks::level(g, cy, points)), 9.0, style::c(draw::colour(colour, p.panel_background)));
        let x = b.left() + px(17.0);
        let end = b.right() - px(if moves { 16.0 } else { 0.0 });
        let mut at = style::label_fit(g, x, cy, style::Align::Left, name.clone(), points, marks::plain(), style::c(p.panel_text), end - x);
        let x = at.right() + px(7.0);
        if account != name && end - x > px(30.0) {
            at = style::label_fit(g, x, cy, style::Align::Left, account.clone(), points, marks::plain(), style::secondary_text(&p), end - x);
        }
        if moves {
            let ink = if s.hovered || s.focused { style::c(p.panel_text) } else { style::secondary_text(&p) };
            marks::mark_of(g, Mark::Down, point(at.right() + px(10.0), marks::level(g, cy, points)), 9.0, ink);
        }
    })
    .look(said)
    .shrinks()
    .agent(if moves { "Button" } else { "Label" }, whole, None);
    let whose = if moves {
        whose.focusable().on_click(cx.listener(|v: &mut Main, e: &olo_kit::ClickEvent, cx| {
            // (It was a handle, and not a button.)
            let slid = v.card.as_mut().is_some_and(|c| std::mem::take(&mut c.slid));
            if !slid || e.mouse_position().is_none() {
                fields::menu(v, "calendar", e.position(), cx);
            }
        }))
    } else {
        whose
    };
    let whose = div().flex_1().min_w_0().h_full().child(whose.into_element().keeps_focus());
    let more = tool(
        "card-more",
        w("More"),
        Mark::More,
        cx.listener(move |v: &mut Main, e: &olo_kit::ClickEvent, cx| {
            let at = e.position();
            v.event_menu(&key, at, cx);
        }),
    );
    let line = |top: bool| {
        canvas(move |g, b| {
            let p = theme::palette();
            style::fill_rect(g, style::snap(g, b), style::c(p.panel_background));
            if top {
                style::hline(g, b.left(), b.right(), b.top(), marks::line(&p));
            } else {
                style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&p));
            }
        })
        .paint_key(top as u64)
        .absolute()
        .inset_0()
    };
    let head = div()
        .relative()
        .w_full()
        .h(px(HEAD))
        .flex_shrink_0()
        .pl(px(LEFT))
        .pr(px(6.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(olo_kit::metrics::TIGHT))
        .child(line(false));
    let head = if fills || docked {
        head
    } else {
        head.keeps_focus()
            .on_mouse_down(MouseButton::Left, cx.listener(move |v: &mut Main, e: &MouseDownEvent, cx| grab(v, e, LEFT + bar, cx)))
            .on_drag_move(cx.listener(pulled))
            .on_mouse_up(MouseButton::Left, cx.listener(let_go))
            .on_mouse_up_out(MouseButton::Left, cx.listener(let_go))
    };
    let head = head
        .child(whose)
        .children((!new).then_some(more))
        .child(tool("card-close", w("Close"), Mark::Cross, does(cx, "close-card")));

    let mut col = div().w_full().pt(px(11.0)).pb(px(13.0)).flex().flex_col();
    for (n, x) in all.into_iter().enumerate() {
        let (high, over) = x.high();
        let id = format!("card-{n}");
        let quiet = marks::quiet(&p, p.document_background);
        let made = match x {
            Piece::Title { words, command } => block(id, words, None, command, high, cx),
            Piece::Line { mark, amber, words, command, end } => {
                let ink = if amber { style::c(p.hue_text(Hue::Yellow)) } else { quiet };
                let line = block(id, words, Some((mark, ink)), command, high, cx);
                match end {
                    End::None => line,
                    End::Map => {
                        let button = tool("card-map", w("Show on the Map"), Mark::Map, does(cx, "map"));
                        div().relative().w_full().child(div().w_full().pr(px(LEFT + 19.0)).child(line)).child(div().absolute().right(px(LEFT - 8.0)).top(px((sized().plain() * style::LINE_HEIGHT - 24.0) / 2.0)).child(button)).into_element()
                    }
                    End::Time => {
                        let wide = find_wide();
                        let (high, top) = within(sized().plain());
                        let link = link("card-find", w("Find a Time"), (wide, high), sized().plain(), "find-time", cx);
                        div().relative().w_full().child(div().w_full().pr(px(LEFT + wide)).child(line)).child(div().absolute().right(px(LEFT)).top(px(top)).child(link)).into_element()
                    }
                }
            }
            Piece::Repeat { words, command, around } => {
                let line = block(id, words, Some((Mark::Blank, quiet)), command, high, cx);
                if around == (false, false) {
                    line
                } else {
                    let (high, top) = within(sized().plain());
                    let back = tool_of(high, "card-before", w("Previous Occurrence"), Mark::Left, does(cx, "occurrence:back")).enabled(around.0);
                    let next = tool_of(high, "card-after", w("Next Occurrence"), Mark::Right, does(cx, "occurrence:next")).enabled(around.1);
                    let steps = div().absolute().right(px(LEFT - 8.0)).top(px(top)).flex().flex_row().gap(px(olo_kit::metrics::TIGHT)).child(back).child(next);
                    div().relative().w_full().child(div().w_full().pr(px(LEFT + STEPS)).child(line)).child(steps).into_element()
                }
            }
            Piece::Field { mark, field, high } => {
                let points = sized().plain();
                // (A field with a well is higher than a line.)
                let level = if matches!(what, Some(What::Place | What::Notes)) { points * style::LINE_HEIGHT } else { olo_kit::metrics::CONTROL_HEIGHT };
                let sign = mark.map(|k| {
                    canvas(move |g, b| {
                        let cy = b.top() + px(level / 2.0);
                        marks::mark(g, k, point(b.left() + px(LEFT + SIGN / 2.0), marks::level(g, cy, points)), quiet);
                    })
                    .paint_key(style::key((k, level.to_bits())))
                    .w(px(TEXT))
                    .h(px(high))
                    .flex_shrink_0()
                });
                let left = if sign.is_some() { 0.0 } else { LEFT };
                div().w_full().h(px(high)).flex_shrink_0().pl(px(left)).flex().flex_row().children(sign).child(*field).on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, cx| cx.stop_propagation()).into_element()
            }
            Piece::Held { words, buttons } => {
                let text = words.para.h;
                let amber = style::c(p.hue_text(Hue::Yellow));
                let mut row = div().w_full().h(px(BUTTONS)).flex_shrink_0().pl(px(TEXT)).flex().flex_row().items_end().gap(px(8.0));
                for (said, command) in buttons {
                    row = row.child(Button::new(said).id(command).small().beside(style::PLAIN_SIZE).on_click(does(cx, command)));
                }
                div().w_full().flex_shrink_0().flex().flex_col().child(block(id, words, Some((Mark::Warning, amber)), None, text, cx)).child(row).into_element()
            }
            Piece::Room { g, words, sign, may, amber } => {
                let line = room_line(&g, words, sign, may, amber, w_, cx);
                if !amber {
                    line
                } else {
                    let button = Button::new(w("Choose Another")).id(format!("another-{}", g.address)).small().beside(style::PLAIN_SIZE).on_click(does_that(cx, format!("another-room:{}", g.address)));
                    let row = div().w_full().h(px(BUTTONS)).flex_shrink_0().pl(px(TEXT)).flex().flex_row().items_end().child(button);
                    div().w_full().flex_shrink_0().flex().flex_col().child(line).child(row).into_element()
                }
            }
            Piece::Add => {
                let add = control("card-add", w_ - LEFT, high, move |g, b, s| {
                    let p = theme::palette();
                    let ink = if s.hovered || s.focused { style::c(p.document_text) } else { marks::quiet(&p, p.document_background) };
                    let (cy, points) = (b.center().y, sized().plain());
                    marks::mark(g, Mark::Plus, point(b.left() + px(LEFT + SIGN / 2.0), marks::level(g, cy, points)), ink);
                    style::label(g, b.left() + px(TEXT), cy, style::Align::Left, w("Add"), points, marks::plain(), ink);
                })
                .look(sized().text())
                .focusable()
                .agent("Button", w("Add"), None)
                .on_click(cx.listener(|v: &mut Main, e: &olo_kit::ClickEvent, cx| _ = fields::menu(v, "add", e.position(), cx)));
                div().child(add).into_element()
            }
            Piece::Join { name, may } => {
                let said: SharedString = say!("Join {}", name).into();
                let sign = canvas(move |g, b| marks::mark(g, Mark::Video, point(b.left() + px(LEFT + SIGN / 2.0), b.center().y), quiet)).paint_key(7).w(px(TEXT)).h_full().flex_shrink_0();
                let least = button_width(&said, false);
                div()
                    .w_full()
                    .h(px(high))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(sign)
                    .child(Button::new(said).id("card-join").min_width(least).on_click(does(cx, "join")))
                    .child(div().pl(px(olo_kit::metrics::TIGHT)).child(tool("card-copy", w("Copy Meeting Link"), Mark::Copy, does(cx, "copy-video"))))
                    .children(may.then(|| tool("card-unmeet", w("Remove Google Meet"), Mark::Cross, does(cx, "remove-meet"))))
                    .into_element()
            }
            Piece::Guest { g, organiser, may } => guest(g, organiser, may, new, (w_, high), cx),
            Piece::Fold(said) => {
                let shown = said.clone();
                let fold = control("card-guests", w_ - TEXT - LEFT, high, move |g, b, s| {
                    let p = theme::palette();
                    let ink = style::c(olo_theme::readable(p.control_highlight, p.document_background, 4.5));
                    let at = style::label(g, b.left() + px(sized().grown(18.0, 1.0) + 8.0), b.center().y, style::Align::Left, shown.clone(), sized().plain(), marks::plain(), ink);
                    if s.hovered || s.focused {
                        style::hline(g, at.left(), at.right(), at.bottom(), ink);
                    }
                })
                .look((&said, sized().text()))
                .focusable()
                .agent("Button", said, None)
                .on_click(does(cx, "card-guests"));
                div().pl(px(TEXT)).child(fold).into_element()
            }
        };
        col = col.child(div().w_full().flex_shrink_0().pt(px(over)).child(made));
    }
    let mut face = div()
        .size_full()
        .flex()
        .flex_col()
        .bg(style::c(p.document_background))
        .child(head)
        .child(div().w_full().flex_1().min_h_0().child(ScrollView::new(&scroll).border(false).auto_hide(true).background(p.document_background).child(col)));
    if let Some(row) = buttons {
        let mut under = div().relative().w_full().h(px(foot)).flex_shrink_0().flex().flex_col().child(line(true)).child(row);
        if let Some((_, el, high)) = note {
            let field = div().w_full().h(px(high)).flex_shrink_0().pl(px(LEFT)).child(el).on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, cx| cx.stop_propagation());
            under = under.child(field);
        }
        face = face.child(under);
    }
    let rim = canvas(move |g, b| {
        let p = theme::palette();
        if docked {
            style::vline(g, b.left(), b.top(), b.bottom(), marks::line(&p));
        } else {
            style::frame_rect(g, style::snap(g, b), style::c(olo_theme::mix(p.panel_background, p.panel_text, 0.45)));
        }
    })
    .paint_key(if docked { 10 } else { 9 })
    .absolute()
    .inset_0();
    let shadow = canvas(|g, b| style::soft_shadow(g, style::snap(g, b), &theme::palette())).paint_key(8).absolute().inset_0();
    div()
        .agent("Dialog", title)
        .agent_clickable(false)
        .absolute()
        .left(left)
        .top(at.top())
        .opacity(shown)
        .w(at.size.width)
        .h(at.size.height)
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v: &mut Main, _: &MouseDownEvent, cx| {
                cx.stop_propagation();
                commit(v, cx);
            }),
        )
        .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, cx| cx.stop_propagation())
        .children((!fills && !docked).then_some(shadow))
        .child(face)
        .children((!fills).then_some(rim))
        .into_element()
}

/// The event in words, for a message to someone.
pub fn as_text(v: &Main, h: &Happening) -> String {
    let e = &h.event;
    let mut out = vec![words::title(e)];
    let (first, last) = (h.first_day(), h.last_day());
    let day = |d| format!("{} {}", words::weekday_long(d), words::date_year(d));
    let begins = words::capital(&day(first));
    out.push(match (h.all_day, first == last) {
        (true, true) => begins,
        (true, false) => say!("{0} to {1}", begins, day(last)),
        (false, true) => say!("{}, {}", begins, words::times(h)),
        (false, false) => say!("{}, {} to {}, {}", begins, words::time(h.start.time()), day(h.end.date()), words::time(h.end.time())),
    });
    out.extend(words::repeat(e, v.today()));
    if !e.place.trim().is_empty() {
        out.push(e.place.trim().to_owned());
    }
    out.extend(e.video.as_ref().map(|v| v.url.clone()));
    let notes = notes::plain(&e.notes);
    if !notes.trim().is_empty() {
        out.push(String::new());
        out.push(notes.trim().to_owned());
    }
    out.join("\n")
}

/// The page with a place on the map, or the place's own when it is one.
pub fn map(place: &str) -> String {
    let place = place.trim();
    if is_address(place) {
        return place.to_owned();
    }
    let mut out = String::from("https://www.google.com/maps/search/?api=1&query=");
    for b in place.split_whitespace().collect::<Vec<_>>().join(" ").bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place with an ampersand or an accent stays one search.
    #[test]
    fn a_place_becomes_a_search_on_the_map() {
        assert_eq!(map("Café Noord & Co,\nKade 12"), "https://www.google.com/maps/search/?api=1&query=Caf%C3%A9%20Noord%20%26%20Co%2C%20Kade%2012");
        assert_eq!(map(" https://maps.example/x?y=1 "), "https://maps.example/x?y=1");
    }

    /// All of a card stays in the window, on whole device pixels. One that
    /// is too big for it still shows its bar.
    #[test]
    fn a_card_stays_in_the_window() {
        let at = |x: f32, y: f32, high: f32, scale| {
            let b = inside(point(px(x), px(y)), olo_kit::size(px(336.0), px(high)), (1000.0, 700.0), scale);
            (f32::from(b.origin.x), f32::from(b.origin.y))
        };
        assert_eq!(at(100.0, 50.0, 300.0, 2.0), (100.0, 50.0));
        assert_eq!(at(-900.0, -900.0, 300.0, 1.0), (AWAY, AWAY));
        assert_eq!(at(3000.0, 3000.0, 300.0, 1.0), (1000.0 - AWAY - 336.0, 700.0 - AWAY - 300.0));
        assert_eq!(at(100.3, 50.2, 300.0, 2.0), (100.5, 50.0));
        assert_eq!(at(100.0, 50.0, 900.0, 1.0), (100.0, AWAY));
    }
}
