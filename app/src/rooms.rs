//! Meeting rooms in the windows: when they are taken, as far as that was
//! asked, and the list under a field that a room is chosen from.

use std::collections::HashMap;

use datebook_core::{
    account::keeper_name,
    change::{self, Which},
    days::Happening,
    model::{Event, Kind, Reply},
    net::Fault,
    people::Span,
    rooms::{self, Free, Question, Room},
    status,
};
use jiff::Zoned;
use olo_kit::{Cx, Element, IntoElement as _, ParentElement as _, SharedString, Styled as _, View, div, metrics as m, px, style, theme, widgets::{StringView, control}};
use serde_json::{Value, json};

use crate::{
    acts::{Touch, one},
    fields::What,
    marks, say,
    win::{LATE, Main, Msg},
    words::{self, count, w},
};

/// So many of them are listed for what was typed.
const LISTED: usize = 6;
/// An answer is this good, in seconds, when a list opens.
const GOOD: i64 = 60;

/// How a room stands with the times it is wanted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// That wasn't heard yet.
    Unknown,
    /// The account can't see it.
    Hidden,
    Is(Free),
}

impl Stands {
    /// Those that are free first, then those that aren't.
    fn rank(self) -> u8 {
        match self {
            Stands::Unknown | Stands::Is(Free::Yes) => 0,
            Stands::Is(_) => 1,
            Stands::Hidden => 2,
        }
    }

    /// “free”, “taken until 14:30”. Nothing when it isn't known.
    pub fn said(self, near: &Zoned) -> String {
        match self {
            Stands::Unknown => String::new(),
            Stands::Hidden => w("not shared").into(),
            Stands::Is(Free::Yes) => w("free").into(),
            Stands::Is(Free::Until(t)) => say!("taken until {}", moment(t, near)),
            Stands::Is(Free::Some(n, of)) => say!("taken {} of {} times", n, of),
        }
    }
}

/// A time of the day of `near`, and of another day with that day.
fn moment(t: i64, near: &Zoned) -> String {
    let z = jiff::Timestamp::from_second(t).unwrap_or_default().to_zoned(near.time_zone().clone());
    if z.date() == near.date() { words::time(z.time()) } else { say!("{}, {}", words::date_short(z.date()), words::time(z.time())) }
}

/// The amber line of one that is taken. None: it isn't, as far as is known.
pub fn taken(name: &str, s: Stands, near: &Zoned) -> Option<String> {
    match s {
        Stands::Is(Free::Until(t)) => Some(say!("{} is taken until {}", name, moment(t, near))),
        Stands::Is(Free::Some(n, of)) => Some(say!("{} is taken {} of {} times", name, n, of)),
        _ => None,
    }
}

/// What a name tells beside itself: “8 people, Screen”.
pub fn has(name: &str) -> String {
    let (_, seats, has) = rooms::parts(name);
    let seats = seats.map(|n| count(n as usize, "1 person", "{n} people"));
    words::commas(&seats.into_iter().chain((!has.is_empty()).then(|| has.to_owned())).collect::<Vec<_>>())
}

/// When rooms are taken, as far as that was heard.
#[derive(Default)]
pub struct Heard {
    /// Numbers the questions: an old answer is known for old.
    run: u64,
    account: String,
    asked: Question,
    at: i64,
    waits: bool,
    late: bool,
    trouble: Option<(String, Fault)>,
    said: HashMap<String, Option<Vec<Span>>>,
}

impl Heard {
    pub fn of(&self, address: &str) -> Stands {
        match self.said.get(&address.to_lowercase()) {
            None => Stands::Unknown,
            Some(None) => Stands::Hidden,
            Some(Some(busy)) => Stands::Is(rooms::free(busy, &self.asked.times)),
        }
    }

    fn same(&self, account: &str, q: &Question) -> bool {
        self.account == account && (&self.asked.times, &self.asked.own, &self.asked.with) == (&q.times, &q.own, &q.with)
    }

    /// Whether the answer to this is there, or on its way.
    pub fn has(&self, account: &str, q: &Question) -> bool {
        q.who.is_empty() || self.same(account, q) && q.who.iter().all(|a| self.asked.who.contains(a))
    }

    /// Whether this has to be asked, and with which number.
    pub fn wants(&mut self, account: &str, q: &Question) -> Option<u64> {
        if self.has(account, q) {
            return None;
        }
        // (What isn't known never looks free.)
        if !self.same(account, q) {
            self.said.clear();
        }
        (self.run, self.waits, self.late, self.trouble) = (self.run + 1, true, false, None);
        (self.account, self.asked) = (account.to_owned(), q.clone());
        Some(self.run)
    }

    /// False: it is the answer to an older question.
    pub fn heard(&mut self, run: u64, said: Result<Vec<Option<Vec<Span>>>, Fault>) -> bool {
        if run != self.run {
            return false;
        }
        self.waits = false;
        match said {
            Ok(all) => {
                self.at = datebook_core::clock::seconds();
                self.said = self.asked.who.iter().map(|a| a.to_lowercase()).zip(all).collect();
            }
            Err(f) => self.trouble = Some((keeper_name(&self.account).to_owned(), f)),
        }
        true
    }

    pub fn is_late(&mut self, run: u64) -> bool {
        self.late |= run == self.run && self.waits;
        run == self.run && self.waits
    }

    /// A list opens: what was heard a while ago, or went wrong, is asked again.
    pub fn renew(&mut self) {
        if self.trouble.is_some() || datebook_core::clock::seconds() - self.at > GOOD {
            self.asked = Question::default();
        }
    }
}

/// The rooms that the typed words could be, without those that are taken
/// already: those that are free first.
pub fn offers(all: &[Room], typed: &str, heard: &Heard, without: &[String]) -> Vec<(Room, Stands)> {
    let there = |r: &Room| without.iter().any(|a| a.eq_ignore_ascii_case(&r.address));
    let mut found: Vec<(Room, Stands)> = rooms::matching(all, typed).filter(|r| !there(r)).map(|r| (r.clone(), heard.of(&r.address))).collect();
    found.sort_by_key(|(_, s)| s.rank());
    found.truncate(LISTED);
    found
}

/// The list under the field, or why there is none, and how high it is.
/// `near`: when the event begins. `pick`: the person chose this one.
#[allow(clippy::too_many_arguments)]
pub fn list<V: View>(all: &[Room], typed: &str, heard: &Heard, without: &[String], at: usize, near: &Zoned, (wide, high): (f32, f32), points: (f32, f32), pick: impl Fn(&mut V, &Room, &mut Cx<V>) + Clone + 'static, cx: &mut Cx<V>) -> (Element, f32) {
    let found = offers(all, typed, heard, without);
    let mut col = div().w(px(wide)).flex_shrink_0().flex().flex_col();
    let mut tall = 0.0;
    for (n, (room, stands)) in found.iter().enumerate() {
        let on = n == at;
        let (called, has) = (room.called().to_owned(), has(&room.name));
        let stands = match stands {
            Stands::Unknown if heard.late && heard.waits => "…".to_owned(),
            s => s.said(near),
        };
        let said = if has.is_empty() { called.clone() } else { format!("{called}, {has}") };
        let look = style::key((&called, &has, &stands, on, points.0.to_bits(), wide.to_bits()));
        let (told, picked, pick) = (stands.clone(), room.clone(), pick.clone());
        let row = control(format!("offer-{n}"), wide, high, move |g, b, s| {
            let p = theme::palette();
            let mut ground = p.document_background;
            if on || s.hovered {
                ground = if on { style::selection_ground(&p, ground, true) } else { style::hovered_ground(&p, ground) };
            }
            style::fill_rect(g, style::snap(g, b), style::c(ground));
            let quiet = marks::quiet(&p, ground);
            let base = style::baseline_at(g, b.center().y, points.0);
            let (left, right) = (b.left() + px(m::TEXT_INSET), b.right() - px(m::TEXT_INSET));
            // (Whether it is free has all of its room, then its name.)
            let free = if stands.is_empty() { 0.0 } else { style::text_width_app(&stands, points.1, &marks::plain()).ceil() + 12.0 };
            style::label_on_baseline(g, right, base, style::Align::Right, stands.clone(), points.1, marks::plain(), quiet);
            let end = right - px(free);
            let at = style::label_fit(g, left, b.center().y, style::Align::Left, called.clone(), points.0, marks::plain(), style::c(p.document_text), end - left);
            let x = at.right() + px(8.0);
            if !has.is_empty() && end - x > px(24.0) {
                style::label_on_baseline_fit(g, x, base, style::Align::Left, has.clone(), points.1, marks::plain(), quiet, end - x);
            }
        })
        .look(look)
        .agent_value("ListItem", said, told)
        .on_click(cx.listener(move |v: &mut V, _: &olo_kit::ClickEvent, cx| pick(v, &picked, cx)));
        col = col.child(row);
        tall += high;
    }
    let says: Option<SharedString> = match &heard.trouble {
        _ if all.is_empty() => Some(w("No room is known yet. In Google Calendar you can add one with Other calendars ▸ Browse resources, or paste its address here.")),
        _ if found.is_empty() && !typed.is_empty() && !rooms::is_room(typed) => Some(w("None of your rooms is called that. The address of another one can be pasted here.")),
        Some(f) if !found.is_empty() => Some(crate::plan::unheard(f).into()),
        _ => None,
    };
    if let Some(said) = says {
        let p = theme::palette();
        let rows = olo_kit::para::Para::new(&said, points.1, &[olo_kit::TextRun { len: said.len(), font: marks::plain(), color: marks::quiet(&p, p.document_background), background_color: None, underline: None, strikethrough: None, size: None }], wide, None).h;
        let line = rows.ceil() + 6.0;
        col = col.child(div().w_full().h(px(line)).flex_shrink_0().pt(px(3.0)).child(StringView::new(said).size(points.1).wrap(true).dim(true)));
        tall += line;
    }
    (col.into_element(), tall)
}

/// Whose rooms an event can have. None: there are none for it. Only an
/// organisation's account at Google has them.
pub fn account(v: &Main, h: &Happening) -> Option<String> {
    let on = v.copy_for(h, Touch::Guests).ok()?.event;
    let of = &on.calendar;
    (change::is_google(of) && on.kind == Kind::Ordinary && !on.more_guests && status::home(&v.book, &of.account).is_some()).then(|| of.account.to_string())
}

/// The lines of the series that an event is of, as it is now.
fn repeat(v: &Main, h: &Happening) -> Vec<String> {
    let c = v.card.as_ref();
    let changed = c.is_some_and(|c| c.parts.contains_key("recurrence"));
    match c.and_then(|c| c.which) {
        Some(Which::This) => Vec::new(),
        _ if changed || !h.event.repeat.is_empty() => h.event.repeat.clone(),
        _ => v.series_of(&h.event).map(|s| s.repeat.clone()).unwrap_or_default(),
    }
}

/// Whether the time of the card's event, or its rooms, wait to be sent.
pub fn unsent(v: &Main) -> bool {
    v.card.as_ref().is_some_and(|c| c.fresh.as_ref().is_some_and(|f| !f.sent) || ["when", "recurrence", "guests"].iter().any(|k| c.parts.contains_key(*k)))
}

/// Asks when the rooms of the card's event are taken, while its time isn't sent
/// yet, and when those are that can be chosen.
pub fn ask(v: &mut Main, cx: &mut Cx<Main>) {
    let Some(c) = &v.card else { return };
    let h = c.happening().clone();
    let open = c.edit.as_ref().filter(|e| e.what == What::Room);
    if open.is_none() && !unsent(v) || h.is_over(&v.now) {
        return;
    }
    let mut who: Vec<String> = rooms::of(&h.event).map(|g| g.address.to_lowercase()).collect();
    who.extend(open.into_iter().flat_map(|e| e.rooms.iter().map(|r| r.address.clone())));
    let mut seen = std::collections::HashSet::new();
    who.retain(|a| seen.insert(a.clone()));
    let Some(account) = account(v, &h).filter(|_| !who.is_empty()) else { return };
    let real = v.real(c.key()).map(|i| i.h);
    let has = real.as_ref().map(|r| (rooms::times(r, &v.series_of(&r.event).map(|s| s.repeat.clone()).unwrap_or_default()), rooms::of(&r.event).filter(|g| g.reply != Reply::No).map(|g| g.address.clone()).collect()));
    let (own, with) = has.unwrap_or_default();
    let q = Question { who, times: rooms::times(&h, &repeat(v, &h)), own, with };
    let Some(run) = v.rooms.wants(&account, &q) else { return };
    cx.work(move || rooms::ask_from(&account, &q), move |r| Msg::Rooms(run, r));
    cx.after(LATE, Msg::RoomsLate(run));
}

pub fn heard(v: &mut Main, run: u64, said: Result<Vec<Option<Vec<Span>>>, Fault>, cx: &mut Cx<Main>) {
    // (The marked one stays marked, wherever it stands now.)
    let marked = |v: &Main| {
        let e = v.card.as_ref()?.edit.as_ref().filter(|e| e.what == What::Room && e.at > 0)?;
        Some(listed(v, &e.text(cx)).into_iter().map(|r| r.address).collect::<Vec<_>>())
    };
    let was = marked(v);
    if !v.rooms.heard(run, said) {
        return;
    }
    let now = marked(v);
    if let (Some(was), Some(now)) = (was, now)
        && let Some(e) = v.card.as_mut().and_then(|c| c.edit.as_mut())
    {
        e.at = was.get(e.at).and_then(|a| now.iter().position(|b| a == b)).unwrap_or(0);
    }
    cx.invalidate();
}

/// The rooms under the card's field, for what is typed in it.
pub fn listed(v: &Main, typed: &str) -> Vec<Room> {
    let Some((h, e)) = v.card.as_ref().and_then(|c| Some((c.happening(), c.edit.as_ref()?))) else { return Vec::new() };
    offers(&e.rooms, typed.trim(), &v.rooms, &of(&h.event)).into_iter().map(|r| r.0).collect()
}

/// The addresses of an event's rooms.
pub fn of(e: &Event) -> Vec<String> {
    rooms::of(e).map(|g| g.address.clone()).collect()
}

/// Books a room for the card's event, in the place of another when there is one.
pub fn book(v: &mut Main, address: &str, name: &str, instead: Option<&str>, cx: &mut Cx<Main>) {
    let Some((key, h)) = v.card.as_ref().map(|c| (c.key().to_owned(), c.happening().clone())) else { return };
    let known = if name.is_empty() { account(v, &h).map(|a| rooms::known(&v.book, &a, &v.now)).unwrap_or_default() } else { Vec::new() };
    let name = known.iter().find(|r| r.address.eq_ignore_ascii_case(address)).map_or(name, |r| r.name.as_str());
    let gone: Vec<Value> = instead.into_iter().map(|a| json!({ "email": a })).collect();
    if of(&h.event).iter().any(|a| a.eq_ignore_ascii_case(address)) {
        return;
    }
    let (said, part) = (if gone.is_empty() { "Add Room" } else { "Change Room" }, json!({ "add": [change::guest(address, name)], "remove": gone }));
    v.edit(said, &key, one("guests", part), cx);
}

pub fn remove(v: &mut Main, address: &str, cx: &mut Cx<Main>) {
    let Some(key) = v.card.as_ref().map(|c| c.key().to_owned()) else { return };
    v.edit("Remove Room", &key, one("guests", json!({ "add": [], "remove": [{ "email": address }] })), cx);
}
