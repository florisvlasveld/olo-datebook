//! Other people's time: how a person's column looks, and the colleagues
//! that the person keeps beside their own days. In the week each has a
//! lane at the right of every day, and in one day a column of their own.

use datebook_core::{
    account::{Keeper, keeper, login},
    CalId, Event,
    colleagues::{self, Colleague, Colleagues},
    days::{Happening, midnight},
    net::Fault,
    people::{self, Busy, Hours, Person, Sees, Span},
    rooms,
};
use jiff::{Timestamp, Zoned, civil::Date};
use olo_kit::{Bounds, Cx, Menu, Painter, Pixels, agent, person, point, px, style, theme};
use olo_theme::{Palette, Rgba, mix, readable};
use serde_json::json;

use crate::{
    acts::NEW,
    draw,
    hub::hub,
    marks::{self, Mark},
    say,
    sizes::sized,
    win::{Item, Main, Msg, Shape, week_of},
    words::{self, away, count, plus, w},
};

/// Google is asked for this many days at once, from a week before the
/// ones that show.
const DAYS: i64 = 35;
/// An answer is this good for so many seconds. Then the next round of the
/// sync asks again.
const GOOD: i64 = 5 * 60;
/// Someone's busy time, which has no calendar.
pub const GREY: [u8; 3] = [0x76; 3];

/// Someone in a column of their own.
pub struct Who {
    /// Empty: the person themselves.
    pub address: String,
    pub name: String,
    /// None: Google wasn't heard yet.
    pub sees: Option<Sees>,
    pub busy: Vec<Busy>,
    pub hours: Hours,
    /// What the column says under the name.
    pub about: String,
}

impl Who {
    pub fn mark(&self) -> person::Someone {
        let tip = if self.address.is_empty() || self.name == self.address { self.name.clone() } else { format!("{}, {}", self.name, self.address) };
        person::Someone { handle: self.name.clone().into(), name: self.name.clone().into(), tip: tip.into() }
    }

    pub fn is_room(&self) -> bool {
        rooms::is_room(&self.address)
    }

    /// Their letter, or a door for a room.
    pub fn paint(&self, g: &mut Painter, middle: olo_kit::Point<Pixels>, across: f32, someone: &person::Someone, ground: Rgba, p: &Palette) {
        if self.is_room() {
            marks::mark(g, Mark::Door, middle, marks::quiet(p, ground));
        } else {
            person::mark(g, middle, across, someone, ground);
        }
    }

    /// What is in the way between two moments: something they have, or the
    /// hours they don't work.
    pub fn why(&self, (from, to): Span) -> String {
        let has: Vec<&Busy> = self.busy.iter().filter(|b| b.from < to && from < b.to).collect();
        let you = self.address.is_empty();
        let name = first_word(&self.name);
        match has.iter().find(|b| !b.title.is_empty()).or(has.first()) {
            Some(b) if you && !b.title.is_empty() => say!("You have “{}”", b.title),
            Some(_) if you => w("You are busy").into(),
            _ if self.is_room() => say!("{} is taken", self.name),
            Some(b) if !b.title.is_empty() => say!("{} has “{}”", name, b.title),
            Some(_) => say!("{} is busy", name),
            None if you => w("You don’t work then").into(),
            None => say!("{} doesn’t work then", name),
        }
    }
}

/// What someone is called in a few words. (“Bos, Eva” is Eva.)
pub fn first_word(name: &str) -> &str {
    let given = name.split_once(", ").map_or(name, |n| n.1);
    if name.contains('@') { name } else { given.split_whitespace().next().unwrap_or(name) }
}

pub fn at(v: &Main, t: i64) -> Zoned {
    Timestamp::from_second(t).unwrap_or_default().to_zoned(v.now.time_zone().clone())
}

pub fn seconds(z: &Zoned) -> i64 {
    z.timestamp().as_second()
}

/// What the column of someone says under their name.
pub fn about(sees: Option<Sees>) -> String {
    match sees {
        Some(Sees::Details) => w("shares details with you").into(),
        Some(Sees::Busy) => w("shares busy times").into(),
        Some(Sees::Nothing) => w("doesn’t share busy times").into(),
        None => String::new(),
    }
}

/// The key of someone's busy time, which can't be opened.
pub fn is_theirs(key: &str) -> bool {
    key.starts_with("busy:")
}

pub fn key(n: usize, b: &Busy) -> String {
    format!("busy:{n}:{}", b.from)
}

/// Someone's busy time as an event.
pub fn taken(v: &Main, b: &Busy, n: usize) -> Option<Happening> {
    let (from, to) = (at(v, b.from), at(v, b.to));
    let when = |z: &Zoned| if b.all_day { json!({ "date": z.date().to_string() }) } else { json!({ "dateTime": z.timestamp().to_string() }) };
    let title = if b.title.is_empty() { w("Busy").to_string() } else { b.title.clone() };
    let said = json!({ "id": format!("busy{n}"), "summary": title, "start": when(&from), "end": when(&to), "status": if b.maybe { "tentative" } else { "confirmed" } });
    let zone = v.now.time_zone();
    Some(Happening::of(Event::read(&CalId::new("busy", &n.to_string()), &said, Some(zone))?, GREY, zone))
}

/// What the others have on a day, each with their place among those who
/// show.
pub fn items(v: &Main, day: Date) -> Vec<(usize, Item)> {
    let zone = v.now.time_zone();
    let (from, to) = (seconds(&midnight(day, zone)), seconds(&midnight(plus(day, 1), zone)));
    let all = shown(v).iter().enumerate().skip(1);
    all.flat_map(|(n, who)| who.busy.iter().filter(|b| b.from < to && b.to > from).filter_map(move |b| Some((n, Item { key: key(n, b), h: taken(v, b, n)? })))).collect()
}

// The colleagues.

/// What was heard of the colleagues.
#[derive(Default)]
pub struct Others {
    pub list: Colleagues,
    /// Numbers the questions: an old answer is known for old.
    run: u64,
    /// The first day that was asked about last, and for whom.
    asked: Option<(Date, Vec<String>)>,
    /// When the last answer came.
    heard: i64,
    pub trouble: Option<(String, Fault)>,
    seen: Vec<Person>,
    /// Those with a column or a lane now, the person themselves first.
    /// Empty: nobody is shown beside them.
    who: Vec<Who>,
}

impl Others {
    /// What can be seen of someone.
    pub fn sees(&self, address: &str) -> Option<Sees> {
        self.seen.iter().find(|p| p.address.eq_ignore_ascii_case(address)).map(|p| p.sees)
    }
}

/// Everyone who has a column now, or a lane.
pub fn shown(v: &Main) -> &[Who] {
    v.plan.as_ref().map_or(&v.others.who, |p| &p.who)
}

/// Works out who shows, and asks Google when it wasn't heard of these days.
pub fn lay(v: &mut Main, cx: &mut Cx<Main>) {
    v.others.list = Colleagues::read(&v.book);
    v.others.who.clear();
    let on: Vec<Colleague> = v.others.list.shown().cloned().collect();
    let days = v.columns();
    let (Some(first), Some(last)) = (days.first().copied(), days.last().copied()) else { return };
    if on.is_empty() || v.plan.is_some() || v.shape != Shape::Hours {
        return;
    }
    let you = Who { address: String::new(), name: w("You").into(), sees: Some(Sees::Details), busy: Vec::new(), hours: v.hours.clone(), about: words::list(v.book.accounts.iter().map(|a| a.name.clone()).collect()) };
    let theirs = on.iter().map(|c| {
        let known = v.others.seen.iter().find(|p| p.address == c.address);
        Who {
            address: c.address.clone(),
            name: c.called().to_owned(),
            sees: known.map(|k| k.sees),
            busy: known.map(|k| k.busy.clone()).unwrap_or_default(),
            hours: known.and_then(|k| k.hours.clone()).unwrap_or_else(|| Hours::clone(&v.hours)),
            about: about(known.map(|k| k.sees)),
        }
    });
    v.others.who = std::iter::once(you).chain(theirs).collect();

    let covers = |(from, who): &(Date, Vec<String>)| away(first, *from) >= 0 && away(last, *from) < DAYS as i32 && on.iter().all(|c| who.contains(&c.address));
    if v.others.asked.as_ref().is_some_and(covers) {
        return;
    }
    let from = plus(week_of(first, v.book.week_start()), -7);
    let who: Vec<String> = on.into_iter().map(|c| c.address).collect();
    let accounts = v.book.askable();
    let zone = v.now.time_zone();
    let span: Span = (seconds(&midnight(from, zone)), seconds(&midnight(plus(from, DAYS), zone)));
    let o = &mut v.others;
    o.run += 1;
    o.asked = Some((from, who.clone()));
    let run = o.run;
    cx.work(move || people::ask_from(&accounts, &who, span, None), move |r| Msg::Others(run, r));
}

pub fn heard(v: &mut Main, run: u64, said: Result<Vec<Person>, (String, Fault)>, cx: &mut Cx<Main>) {
    if v.others.run != run {
        return;
    }
    let o = &mut v.others;
    match said {
        Ok(new) => (o.seen, o.heard, o.trouble) = (new, datebook_core::clock::seconds(), None),
        // (What was heard before still shows.)
        Err(f) => o.trouble = Some(f),
    }
    v.rework(cx);
}

/// A round of the sync is over: what was heard a while ago is asked again.
pub fn after_round(v: &mut Main, cx: &mut Cx<Main>) {
    if !v.others.who.is_empty() && datebook_core::clock::seconds() - v.others.heard >= GOOD {
        v.others.asked = None;
        lay(v, cx);
    }
}

/// The person asked for a round: whatever was heard is old.
pub fn forget(v: &mut Main) {
    v.others.heard = 0;
}

fn change(v: &mut Main, f: impl FnOnce(&mut Colleagues), cx: &mut Cx<Main>) {
    let mut list = v.others.list.clone();
    f(&mut list);
    let text = list.write();
    // (Shown at once, and written down behind it.)
    let mut book = (*v.book).clone();
    book.meta.insert(colleagues::KEY.into(), text.clone());
    v.book = std::sync::Arc::new(book);
    hub().write(move |s| s.set_meta(colleagues::KEY, &text));
    v.week.placed = false;
    v.refresh_width();
    v.rework(cx);
}

/// The commands for colleagues. None: it isn't one.
pub fn act(v: &mut Main, name: &str, rest: &str, cx: &mut Cx<Main>) -> Option<bool> {
    let there = v.others.list.has(rest);
    match name {
        "colleague" if rest.is_empty() => crate::forms::colleague(v, cx),
        "colleague" if there => change(v, |l| _ = l.turn(rest), cx),
        "remove-colleague" if there => change(v, |l| _ = l.remove(rest), cx),
        "add-colleague" if datebook_core::typed::is_address(rest) => {
            let name = datebook_core::typed::people(&v.book).into_iter().find(|p| p.address.eq_ignore_ascii_case(rest)).map(|p| p.name).unwrap_or_default();
            // (The list shows where they went.)
            v.settings.calendars = true;
            v.save();
            change(v, |l| l.add(rest, &name), cx);
        }
        "colleague" | "remove-colleague" | "add-colleague" => return Some(false),
        _ => return None,
    }
    Some(true)
}

/// What can be done with one of them.
pub fn menu(v: &Main, address: &str) -> Option<Menu> {
    let c = v.others.list.all().iter().find(|c| c.address == address)?;
    let first = first_word(c.called()).to_owned();
    let menu = Menu::new(c.called().to_owned())
        .item(say!("New Event with {}…", first), format!("new-event:{address} "))
        .english("New Event with Them…")
        .enabled(!v.read_only())
        .separator()
        .item(w("Remove from the List"), format!("remove-colleague:{address}"))
        .english("Remove from the List");
    Some(menu)
}

/// Whether the list of calendars has a place for colleagues: they are in
/// it, or an account is one of an organisation.
pub fn wanted(v: &Main) -> bool {
    let shared = ["@gmail.com", "@googlemail.com", "@fastmail.com", "@fastmail.fm"];
    let own = |a: &str| !shared.iter().any(|s| a.ends_with(s));
    !v.others.list.all().is_empty() || v.book.accounts.iter().any(|a| keeper(&a.account.address) == Keeper::Google && own(&a.account.address)) || v.book.askable().iter().any(|a| own(a))
}

// How they look.

/// A person's colour, as their mark has it.
fn colour(name: &str, p: &Palette) -> Rgba {
    p.hue(person::hue_of(name))
}

/// Someone in the list under the calendars. Their round mark is ticked, so
/// to say, when it is filled.
pub fn paint_row(v: &Main, g: &mut Painter, r: Bounds<Pixels>, n: usize, (left, right): (f32, f32), ground: Rgba, p: &Palette) {
    let Some(c) = v.others.list.all().get(n) else { return };
    let (z, cy) = (sized(), r.center().y);
    let quiet = marks::quiet(p, ground);
    let name = c.called().to_owned();
    let middle = point(r.left() + px(left + 6.0), marks::level(g, cy, z.plain()));
    if c.on {
        let someone = person::Someone { handle: name.clone().into(), name: name.clone().into(), tip: "".into() };
        person::mark(g, middle, 14.0, &someone, ground);
    } else {
        marks::ring(g, middle, 13.0, style::c(draw_colour(&name, ground, p)));
    }
    let mut end = r.right() - px(right);
    let sees = v.others.sees(&c.address).filter(|_| c.on);
    match sees {
        // (As a calendar that says no more than that.)
        Some(Sees::Busy) => {
            marks::mark_of(g, Mark::Lock, point(end - px(6.0), cy), 12.0, quiet);
            end -= px(18.0);
        }
        Some(Sees::Nothing) => {
            let on = style::baseline_at(g, cy, z.plain());
            end = style::label_on_baseline(g, end, on, style::Align::Right, w("not shared"), z.small(), marks::plain(), quiet).left() - px(6.0);
        }
        _ => {}
    }
    let x = r.left() + px(left + 21.0);
    let ink = if c.on { style::c(p.panel_text) } else { quiet };
    style::label_fit(g, x, cy, style::Align::Left, name.clone(), z.plain(), marks::plain(), ink, end - x);
    let about = match v.others.trouble.as_ref().filter(|_| c.on) {
        Some((who, _)) => say!("{} can’t be reached.", who),
        None => about(sees),
    };
    let tip = [name.as_str(), if name == c.address { "" } else { &c.address }, &about].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    olo_kit::cut::note(g, tip.into(), r);
    g.agent(agent::Node { role: "CheckBox", name: Some(name.into()), value: Some(about.into()), bounds: r, enabled: true, clickable: true, checked: Some(c.on), ..Default::default() });
}

/// Someone's busy time in their lane of a day: their letter, on their
/// colour.
#[allow(clippy::too_many_arguments)]
pub fn paint_lane(v: &Main, g: &mut Painter, r: Bounds<Pixels>, n: usize, b: &Busy, ground: Rgba, p: &Palette) {
    let Some(who) = shown(v).get(n) else { return };
    let r = style::snap(g, r);
    let own = draw_colour(&who.name, ground, p);
    let over = b.to <= v.now.timestamp().as_second();
    let fill = mix(ground, own, if over { 0.2 } else if p.is_dark() { 0.5 } else { 0.38 });
    let round = px((f32::from(r.size.width) / 3.0).min(draw::ROUND));
    if b.maybe {
        let line = px(marks::whole(g, 1.0));
        g.paint_quad(olo_kit::fill(r, style::c([0, 0, 0, 0])).corner_radii(round).border_widths(line).border_color(style::c(fill)));
    } else {
        g.paint_quad(olo_kit::fill(r, style::c(fill)).corner_radii(round));
    }
    let small = sized().small() - 1.0;
    if r.size.width >= px(10.0) && r.size.height >= px(sized().block_first() * 2.0) {
        let on = if b.maybe { ground } else { fill };
        let ink = style::c(readable(mix(on, own, if over { 0.7 } else { 1.0 }), on, if over { 3.0 } else { 4.5 }));
        // (On the line of the titles beside it.)
        let on = style::baseline_at(g, r.top() + px(sized().block_first()), sized().event());
        style::label_on_baseline(g, r.center().x, on, style::Align::Center, person::letter_of(&who.name).to_string(), small, marks::bold(), ink);
    }
    let title = if b.title.is_empty() { w("Busy").to_string() } else { b.title.clone() };
    let when = if b.all_day { w("all day").to_string() } else { say!("{} to {}", words::time(at(v, b.from).time()), words::time(at(v, b.to).time())) };
    let said = say!("{}: {}, {}", who.name, title, when);
    olo_kit::cut::note(g, said.clone().into(), r);
    g.agent(agent::Node { role: "ListItem", name: Some(said.into()), bounds: r, enabled: true, ..Default::default() });
}

fn draw_colour(name: &str, ground: Rgba, p: &Palette) -> Rgba {
    readable(colour(name, p), ground, 2.0)
}

/// The account of the same organisation as someone: what is planned with
/// them goes in there.
pub fn account_with(v: &Main, address: &str) -> Option<String> {
    let host = |a: &str| a.split_once('@').map(|(_, h)| h.to_lowercase());
    let of = host(address).filter(|h| h != "gmail.com" && h != "googlemail.com")?;
    v.book.accounts.iter().map(|a| a.account.address.clone()).find(|a| host(login(a)).as_ref() == Some(&of) && v.new_calendar(Some(a)).is_some())
}

/// A new event that was drawn in someone's column is with them.
pub fn invite(v: &mut Main, address: &str, cx: &mut Cx<Main>) {
    if v.card.as_ref().is_some_and(|c| c.key() == NEW) {
        crate::fields::invite(v, address, "", cx);
    }
}

/// A column's name: the person's letter, their name, and what of their time
/// can be seen.
pub fn paint_name(v: &Main, g: &mut olo_kit::Painter, b: Bounds<olo_kit::Pixels>, n: usize) {
    let all = shown(v);
    let Some(who) = all.get(n) else { return };
    let p = theme::palette();
    let z = sized();
    let cy = b.center().y;
    let across = z.grown(18.0, 1.0);
    let wide = f32::from(b.size.width);
    let mut someone = who.mark();
    if n == 0 {
        // (Their own letter: that of the main account.)
        someone.handle = v.book.accounts.first().map_or_else(String::new, |a| login(&a.account.address).to_owned()).into();
    }
    if wide < across * 2.0 + 24.0 {
        who.paint(g, b.center(), across, &someone, p.document_background, &p);
    } else {
        let x = b.left() + px(8.0);
        who.paint(g, point(x + px(across / 2.0), cy), across, &someone, p.document_background, &p);
        let x = x + px(across + 6.0);
        let room = b.right() - px(4.0) - x;
        let half = px(z.agenda_second() / 2.0);
        let quiet = marks::quiet(&p, p.document_background);
        let fits = |t: &str, points: f32, font| style::text_width_app(t, points, &font) <= f32::from(room);
        // (Your accounts by name, or how many there are.)
        let about = |n: usize, who: &Who| if n == 0 && !fits(&who.about, z.small(), marks::plain()) { count(v.book.accounts.len(), "1 account", "{n} accounts") } else { who.about.clone() };
        // (The names stand level: all of them have a second line, or none.)
        let two = all.iter().enumerate().all(|(n, w)| fits(&about(n, w), z.small(), marks::plain()));
        let about = about(n, who);
        let y = if two && !about.is_empty() { cy - half } else { cy };
        let name = if fits(&who.name, z.plain(), marks::bold()) { who.name.as_str() } else if who.is_room() { rooms::short(&who.name) } else { first_word(&who.name) };
        style::label_fit(g, x, y, style::Align::Left, name.to_owned(), z.plain(), marks::bold(), style::c(p.document_text), room);
        if two {
            style::label_fit(g, x, cy + half, style::Align::Left, about, z.small(), marks::plain(), quiet, room);
        }
    }
    g.agent(agent::Node { role: "Heading", name: Some(who.name.clone().into()), value: Some(who.about.clone().into()), bounds: b, enabled: true, ..Default::default() });
}

/// How high the names over the columns are.
pub fn names_high() -> f32 {
    let z = sized();
    z.grown(20.0, 1.5) + z.agenda_second() + 8.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_go_by_their_first_name() {
        for (name, first) in [("Eva Bos", "Eva"), ("Bos, Eva", "Eva"), ("Bos, Eva Maria", "Eva"), ("Eva", "Eva"), ("eva@elsewhere.example", "eva@elsewhere.example"), ("Bos,", "Bos,"), ("Bos, ", "Bos, "), ("", "")] {
            assert_eq!(first_word(name), first, "{name}");
        }
    }
}
