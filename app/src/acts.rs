//! Everything that changes something. A step asks first what it has to
//! ask, shows at once, goes into the queue, and can be taken back.

use datebook_core::{
    Book, CalId, Store,
    account::keeper_name,
    book::Invites,
    busy::{self, Block},
    change::{self, Act, Do, Mail, No, Parts, Spot, Which},
    days::{self, Happening, Pick, between},
    model::{self, Access, Calendar, Event, Guest, Id, Kind, Reply, Rgb, Status},
    net::{Mode, READ_ONLY},
    queue::{Done, Held},
    sets::Sets,
    status,
    store::Trouble,
    templates::{self, Template, Templates},
    whole::{self, Turn},
};
use jiff::{
    ToSpan as _, Zoned,
    civil::{Date, DateTime},
};
use olo_calendar::event::When;
use olo_kit::{
    Bounds, Cx, SharedString,
    undo::{History, Purpose},
    widgets::open_alert,
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

use crate::{
    card::{self, Card, Fresh},
    drag, fields,
    hub::hub,
    month, say, side, week,
    win::{Item, Main, Msg, Settings, Shape},
    words::{self, count, w},
};

/// The key of an event that a card is filling in.
pub const NEW: &str = "new";
/// The key of the one in the New Event window.
pub const TYPED: &str = "typed";
/// The key of a copy, until it is there.
pub const COPY: &str = "copy";
/// How long a tip says why something can't be done.
const SAID: Duration = Duration::from_secs(4);

/// An event as it is about to be. It shows in the place of the copy's own.
struct Ghost {
    key: String,
    h: Happening,
    /// The next copy has it.
    gone: bool,
}

/// The event of a step, to be found again: its key says when it begins.
struct Seek {
    key: String,
    of: Vec<(CalId, String)>,
    start: Option<i64>,
    /// Choose it, and go to its day.
    show: bool,
}

/// What a step brings back when it can't be written down.
pub enum Back {
    Nothing,
    Fresh(Box<Fresh>),
    Parts(Parts),
    Step(Done),
}

/// A step that is in the queue now, or couldn't be.
pub struct Acted {
    name: String,
    key: String,
    start: Option<i64>,
    purpose: Purpose,
    back: Back,
    done: Result<Option<Done>, No>,
}

impl Acted {
    pub fn new(name: &'static str, key: &str, start: Option<i64>, purpose: Purpose, done: Result<Option<Done>, No>) -> Acted {
        Acted { name: w(name).into(), key: key.to_owned(), start, purpose, back: Back::Nothing, done }
    }
}

/// Whether a calendar takes new events.
pub fn takes(mode: &Mode, c: &Calendar) -> bool {
    c.access >= Access::Write && !c.closed && mode.takes(&c.id)
}

/// Why nobody can be invited to an event in a calendar. None: they can.
pub fn no_guests(book: &Book, c: &CalId) -> Option<String> {
    let who = keeper_name(&c.account);
    match book.invites(c) {
        Invites::Yes => None,
        Invites::Never => Some(say!("{} doesn’t send invitations.", who)),
        Invites::NotOwn => Some(say!("{} only sends invitations from your own calendars.", who)),
        Invites::Unknown => Some(say!("Datebook doesn’t know yet whether {} sends invitations.", who)),
    }
}

/// Why an event with guests can't be changed in a calendar, where nobody
/// can be invited.
fn no_meetings(book: &Book, c: &CalId) -> Option<String> {
    let who = keeper_name(&c.account);
    match book.invites(c) {
        Invites::Never => Some(say!("{} doesn’t tell guests about a change.", who)),
        Invites::NotOwn => Some(say!("{} only tells guests about a change in your own calendars.", who)),
        _ => no_guests(book, c),
    }
}

/// Whoever mails the guests by itself once an event in this calendar is
/// saved. None: Google, which does as it is told.
pub fn mailer(c: &CalId) -> Option<&str> {
    (!change::is_google(c)).then(|| keeper_name(&c.account))
}

/// The calendar a new event goes in: the one used last with the calendars
/// that show now, or in this account.
pub fn calendar_for(book: &Book, sets: &Sets, settings: &Settings, account: Option<&str>) -> Option<CalId> {
    let mode = Mode::read(book.meta.get(READ_ONLY).map(String::as_str));
    let fits = |c: &Calendar| takes(&mode, c) && account.is_none_or(|a| *c.id.account == *a);
    let last = settings.new_in.get(account.unwrap_or(&sets.now)).and_then(|k| CalId::parse(k));
    if let Some(c) = last.and_then(|id| book.calendar(&id)).filter(|c| fits(c) && (account.is_some() || sets.shows(c))) {
        return Some(c.id.clone());
    }
    let all = || book.calendars().filter(|c| fits(c));
    all().find(|c| c.primary && sets.shows(c)).or_else(|| all().find(|c| sets.shows(c))).or_else(|| all().next()).map(|c| c.id.clone())
}

/// How long a new event is, in minutes: as Google's settings have it.
pub fn usual_length(book: &Book) -> i64 {
    book.setting("defaultEventLength").and_then(|s| s.parse().ok()).filter(|n| (5..=24 * 60).contains(n)).unwrap_or(60)
}

/// Why a step couldn't be made, for the person.
pub fn why(no: &No) -> String {
    match no {
        No::Gone => w("This event isn’t there any more.").into(),
        No::Rule => w("This event repeats in a way that can’t follow to that day.").into(),
        No::Guests => w("Google didn’t send all guests of this event, so they can’t be changed here.").into(),
        No::Meeting => w("This event has guests, or one of its days does, so it can’t go to another account.").into(),
        No::Room => w("This event has a room, or one of its days does, so it can’t go to another account.").into(),
        No::Off => w("Changes are off.").into(),
        No::Store(Trouble::DiskFull) => w("The disk is full. Nothing was changed.").into(),
        No::Store(e) => say!("Nothing was changed: {}", e),
    }
}

type Answer = Box<dyn FnOnce(&mut Main, usize, &mut Cx<Main>)>;

#[derive(Default)]
pub struct State {
    pub history: History<Done>,
    ghosts: Vec<Ghost>,
    /// What events of whole days were in hours, since they were made one here.
    hours: HashMap<Id, Hours>,
    seek: Option<Seek>,
    /// What an open question's answer does, and which question it is.
    asking: Option<Answer>,
    asked: u64,
    /// A card that was closed with changes that guests haven't got.
    unsent: Option<Card>,
    /// Changes to an event that was still on its way into the copy.
    later: Vec<(&'static str, Parts)>,
    /// The window closes once nothing is asked any more, and the program
    /// with it or not.
    closing: Option<bool>,
}

/// What a change is to an event, as far as who may make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// The person's alone: colour and reminders.
    Own,
    Time,
    Guests,
    /// Whether others can see what it is.
    Seen,
    Rest,
    Answer,
    Away,
}

pub fn one(name: &str, to: Value) -> Parts {
    Parts::from_iter([(name.to_owned(), to)])
}

fn touch(parts: &Parts) -> Touch {
    let only = |name: &str| parts.keys().all(|k| k == name);
    match () {
        () if parts.keys().all(|k| change::is_private(k)) => Touch::Own,
        () if only("guests") => Touch::Guests,
        () if only("visibility") => Touch::Seen,
        // (Whole days are free time and hours aren't, and they have other
        // reminders.)
        () if parts.contains_key("when") && parts.keys().all(|k| matches!(k.as_str(), "when" | "transparency" | "reminders")) => Touch::Time,
        () => Touch::Rest,
    }
}

/// What someone is called to the person: a first name, or the whole name
/// of a calendar.
pub fn first_name(g: &Guest) -> &str {
    let name = g.called();
    if g.room || g.name.is_empty() || g.address.ends_with("calendar.google.com") { name } else { name.split_whitespace().next().unwrap_or(name) }
}

/// An event as it was before it became one of whole days.
struct Hours {
    start: DateTime,
    end: DateTime,
    free: bool,
    reminders: Option<Vec<i64>>,
    /// The reminders that it got instead.
    then: Option<Vec<i64>>,
}

/// The time of an event as a part of it, on the clock it has.
pub fn when_part(e: &Event, start: &Zoned, end: &Zoned, all_day: bool) -> Value {
    // (Google keeps focus time and an absence in hours: midnight to midnight.)
    if all_day && !status::guards(e.kind) {
        return change::span(&When::Date(start.date()), &When::Date(end.date()));
    }
    let on = |z: &Zoned, was: &When| match was {
        When::Zoned(of) => When::Zoned(z.with_time_zone(of.time_zone().clone())),
        _ => When::Zoned(z.clone()),
    };
    change::span(&on(start, &e.start), &on(end, &e.end))
}

/// How many times a series can be meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Often {
    Any,
    /// A rule is for more than one day.
    NotOne,
    /// An answer is for one day or for all.
    OneOrAll,
}

/// The person's change, of an event that was like `first` when they began and
/// is at the time `now` since.
fn altered(s: &Store, spot: &Spot, parts: &Parts, which: Which, mail: Option<Mail>, (first, now): &(Parts, Value)) -> Result<Act, No> {
    let mut act = change::alter(s, spot, parts.clone(), which, mail)?;
    change::began_with(&mut act, first, now);
    Ok(act)
}

/// Whether an event begins at another time with these parts.
fn moves(h: &Happening, parts: &Parts) -> bool {
    let new = h.with(parts, [0; 3]);
    (&new.start, new.all_day) != (&h.start, h.all_day)
}

/// By when they begin, the longest first, and tasks after events.
pub fn in_order(all: &mut [Item]) {
    all.sort_by(|a, b| a.h.start.timestamp().cmp(&b.h.start.timestamp()).then(b.h.end.timestamp().cmp(&a.h.end.timestamp())).then((a.h.event.kind == Kind::Task).cmp(&(b.h.event.kind == Kind::Task))).then_with(|| a.h.event.title.cmp(&b.h.event.title)).then_with(|| a.key.cmp(&b.key)));
}

impl Main {
    // What may be changed.

    pub fn mode(&self) -> Mode {
        Mode::read(self.book.meta.get(READ_ONLY).map(String::as_str))
    }

    pub fn read_only(&self) -> bool {
        self.mode() == Mode::ReadOnly
    }

    /// Whether a calendar takes new events.
    pub fn takes(&self, c: &Calendar) -> bool {
        takes(&self.mode(), c)
    }

    /// Why this can't be done to an event. None: it can.
    pub fn why_not(&self, e: &Event, t: Touch) -> Option<String> {
        if e.kind == Kind::Task {
            return Some(w("Tasks are changed in Tickbox.").into());
        }
        let c = self.book.calendar(&e.calendar)?;
        match self.mode() {
            Mode::ReadOnly => return Some(w("Changes are off.").into()),
            mode if !mode.takes(&c.id) => return Some(w("Changes are off for this calendar.").into()),
            _ => {}
        }
        if c.access < Access::Write || c.closed {
            return Some(say!("You can only read {}.", self.calendar_name(c)));
        }
        if e.kind == Kind::Birthday {
            return Some(w("Birthdays come from your contacts.").into());
        }
        // (One's own reminders are nobody's business. And where nobody ever
        // hears of anything, a meeting can go: docs/DESIGN.md, section 14e.)
        let alone = t == Touch::Own || t == Touch::Away && self.book.invites(&e.calendar) == Invites::Never;
        if !alone && let Some(no) = no_guests(&self.book, &e.calendar) {
            if self.book.meets(e) {
                return no_meetings(&self.book, &e.calendar);
            }
            if t == Touch::Guests {
                return Some(no);
            }
        }
        if matches!(t, Touch::Own | Touch::Answer | Touch::Away) {
            return None;
        }
        if e.locked {
            return Some(w("Google keeps this event as it is.").into());
        }
        if e.from_email {
            return (t != Touch::Seen).then(|| w("Google made this event from an email, and keeps it as it is. You can change a duplicate.").into());
        }
        if t == Touch::Guests && status::is(e.kind) {
            return Some(w("This is yours alone, without guests.").into());
        }
        let o = e.kept_by()?;
        match t {
            Touch::Guests if e.guests_invite => None,
            Touch::Time => Some(say!("Only {} can move this.", first_name(o))),
            _ => Some(say!("Only {} can change this.", first_name(o))),
        }
    }

    /// The event in the calendar where this can be done, or why it can't.
    pub fn copy_for(&self, h: &Happening, t: Touch) -> Result<Happening, String> {
        // (A block that stands for it isn't the event.)
        let mut all: Vec<&Arc<Event>> = h.copies().filter(|e| e.block.is_none() || e.id == h.event.id).collect();
        if t == Touch::Away {
            // (Its own calendar before one it was sent to.)
            all.sort_by_key(|e| e.kept_by().is_some());
        }
        let mut why = None;
        for e in all {
            match self.why_not(e, t) {
                None => return Ok(Happening { event: e.clone(), also: Vec::new(), ..h.clone() }),
                Some(w) => _ = why.get_or_insert(w),
            }
        }
        Err(why.unwrap_or_default())
    }

    /// The blocks that go along with an event.
    fn blocks(&self, e: &Event) -> Vec<Block> {
        let mut all = busy::blocks(&self.book, e);
        all.retain(|b| self.book.calendar(&b.calendar).is_some_and(|c| self.takes(c)));
        all
    }

    /// Shows an event as busy in another calendar, or no longer.
    pub fn show_busy(&mut self, into: &CalId, cx: &mut Cx<Self>) -> bool {
        let Some(i) = self.on.as_ref().and_then(|k| self.real(k)).filter(|i| busy::may(&i.h.event)) else { return false };
        let start = Some(i.h.start.timestamp().as_second());
        if let Some(b) = self.blocks(&i.h.event).into_iter().find(|b| b.calendar == *into) {
            self.perform("Stop Showing as Busy", &i.key, start, Back::Nothing, move |s| busy::remove(s, &b, datebook_core::clock::seconds()), cx);
            return true;
        }
        if !self.book.calendar(into).is_some_and(|c| self.takes(c)) {
            return false;
        }
        let (spot, into, title) = (Spot::of(&i.h), into.clone(), w("Busy").to_string());
        // (Its whole calendar shows as busy there, and this one was left out.)
        if let Some(act) = i.h.copies().find_map(|e| whole::again(&self.book, e, &into, &title, &self.now)) {
            self.perform("Show as Busy", &i.key, start, Back::Nothing, move |_| Ok(act), cx);
            return true;
        }
        self.perform("Show as Busy", &i.key, start, Back::Nothing, move |s| busy::make(s, &spot, &into, &title, datebook_core::clock::seconds()), cx);
        true
    }

    /// Puts the blocks of an event, or the one that is chosen, at the
    /// event's own time.
    pub fn correct_busy(&mut self, cx: &mut Cx<Self>) -> bool {
        let Some(i) = self.on.as_ref().and_then(|k| self.real(k)) else { return false };
        let (h, wrong) = match i.h.event.block {
            None => (i.h.clone(), busy::astray(&self.book, &i.h)),
            Some(_) => {
                let busy::Stands::Astray(e) = busy::stands(&self.book, &i.h) else { return false };
                let h = Happening::of(Event::clone(&e), [0; 3], self.now.time_zone());
                let all = busy::blocks(&self.book, &e);
                (h, all.into_iter().filter(|b| b.calendar == i.h.event.calendar).collect())
            }
        };
        let may = self.blocks(&h.event);
        let (spot, start) = (Spot::of(&h), h.start.timestamp().as_second());
        for b in wrong.into_iter().filter(|b| may.contains(b)) {
            let spot = spot.clone();
            self.perform("Move Block", &i.key, Some(start), Back::Nothing, move |s| busy::correct(s, &spot, &b, datebook_core::clock::seconds()), cx);
        }
        true
    }

    pub fn may(&self, h: &Happening, t: Touch) -> bool {
        self.copy_for(h, t).is_ok()
    }

    /// The series an event is a day of, if that is here.
    pub fn series_of(&self, e: &Event) -> Option<&Arc<Event>> {
        let id = e.series.as_ref().or((!e.repeat.is_empty()).then_some(&e.id))?;
        self.book.event(&e.calendar, id).filter(|s| s.status != Status::Cancelled)
    }

    pub fn colour_in(&self, c: &CalId) -> Rgb {
        self.book.calendar(c).map_or([0x61; 3], |c| c.colour)
    }

    pub fn new_calendar(&self, account: Option<&str>) -> Option<CalId> {
        calendar_for(&self.book, &self.sets, &self.settings, account)
    }

    /// A calendar that takes focus time and the like, if there is one.
    pub fn new_status(&self) -> Option<CalId> {
        self.book.accounts.iter().filter_map(|a| status::home(&self.book, &a.account.address)).find(|c| self.book.calendar(c).is_some_and(|c| self.takes(c)))
    }

    /// Remembers where a new event went.
    pub fn used(&mut self, c: &CalId) {
        let key = c.key();
        let into = [self.sets.now.clone(), c.account.to_string()];
        if into.iter().any(|k| self.settings.new_in.get(k) != Some(&key)) {
            for k in into {
                self.settings.new_in.insert(k, key.clone());
            }
            self.save();
        }
    }

    pub fn usual_length(&self) -> i64 {
        usual_length(&self.book)
    }

    // What shows meanwhile.

    /// Puts the events that are about to change in the place of the
    /// copy's.
    pub fn with_ghosts(&self, mut all: Vec<Item>, from: &Zoned, to: &Zoned) -> Vec<Item> {
        if self.acts.ghosts.is_empty() {
            return all;
        }
        all.retain(|i| !self.acts.ghosts.iter().any(|g| g.key == i.key));
        let here = |h: &Happening| h.start < *to && (h.end > *from || h.start == h.end && h.start >= *from);
        all.extend(self.acts.ghosts.iter().filter(|g| here(&g.h)).map(|g| Item { key: g.key.clone(), h: g.h.clone() }));
        in_order(&mut all);
        all
    }

    pub fn ghost(&self, key: &str) -> Option<Item> {
        self.acts.ghosts.iter().find(|g| g.key == key).map(|g| Item { key: g.key.clone(), h: g.h.clone() })
    }

    pub fn put_ghost(&mut self, key: &str, h: Happening) {
        self.put_out(key);
        self.acts.ghosts.push(Ghost { key: key.to_owned(), h, gone: false });
    }

    pub fn put_out(&mut self, key: &str) {
        self.acts.ghosts.retain(|g| g.key != key);
    }

    /// An event that isn't made yet, as it will be.
    pub fn fresh(&self, f: &Fresh) -> Option<Happening> {
        let zone = self.now.time_zone();
        let e = Event::read(&f.calendar, &f.event, Some(zone))?;
        Some(Happening::of(e, self.colour_in(&f.calendar), zone))
    }

    /// The card's own changes show where the event is.
    pub fn reghost(&mut self) {
        let Some(c) = &self.card else { return };
        let key = c.key().to_owned();
        let h = match &c.fresh {
            // (On its way: it stays as it was sent.)
            Some(f) if f.sent => return,
            Some(f) => self.fresh(f),
            None if c.parts.is_empty() => return,
            None => self.real(&key).map(|i| i.h.with(&c.parts, self.colour_in(&i.h.event.calendar))),
        };
        if let Some(h) = h {
            self.put_ghost(&key, h);
        }
    }

    /// Where an event is in the window.
    pub fn place_of(&self, key: &str) -> Option<Bounds<olo_kit::Pixels>> {
        let shown = match self.shape {
            // (Of those that lie over the days or take the agenda's place, the
            // row. Beside a list of its own the event itself.)
            _ if self.found.is_some() && crate::view::found_width(self, self.wide) == 0.0 => side::place_of(self, key),
            Shape::Hours => week::place_of(self, key),
            Shape::Month => month::place_of(self, key),
            Shape::Year | Shape::Strip => None,
        };
        shown.or_else(|| side::place_of(self, key))
    }

    // Asking and telling.

    /// Asks something over the window. The first answer is also what
    /// Escape gives, and the last what Return does.
    pub fn ask(&mut self, title: &str, message: &str, buttons: &[SharedString], cx: &mut Cx<Self>, then: impl FnOnce(&mut Main, usize, &mut Cx<Main>) + 'static) {
        // (One question at a time: an older one is let go.)
        if let Some(old) = self.acts.asking.take() {
            old(self, 0, cx);
        }
        self.acts.asked += 1;
        self.acts.asking = Some(Box::new(then));
        let (view, mine) = (cx.view_ref(), self.acts.asked);
        let names: Vec<&str> = buttons.iter().map(AsRef::as_ref).collect();
        let opened = open_alert(cx, title, "warning", message, &names, move |n: &Option<usize>, cx| {
            let n = n.unwrap_or(0);
            view.update(cx, move |v: &mut Main, cx| {
                if v.acts.asked == mine
                    && let Some(then) = v.acts.asking.take()
                {
                    then(v, n, cx);
                    v.answered(n, cx);
                }
            });
        });
        if opened.is_none()
            && let Some(then) = self.acts.asking.take()
        {
            then(self, 0, cx);
        }
    }

    /// Says why something isn't done, at the event it is about.
    pub fn say_why(&mut self, why: &str, key: &str, cx: &mut Cx<Self>) {
        let at = self.place_of(key).unwrap_or_else(|| Bounds { origin: self.origin(), size: olo_kit::size(olo_kit::px(1.0), olo_kit::px(1.0)) });
        self.say_at(why, at, cx);
    }

    pub fn say_at(&mut self, why: &str, at: Bounds<olo_kit::Pixels>, cx: &mut Cx<Self>) {
        olo_kit::tip::show_now(cx, "why", why.to_owned(), at);
        cx.after_do(SAID, |_: &mut Main, cx| olo_kit::tip::hide(cx));
    }

    /// Says that a step couldn't be made.
    fn tell(&mut self, no: &No, cx: &mut Cx<Self>) {
        open_alert(cx, &w("Not Changed"), "warning", &why(no), &[&w("OK")], |_, _| ());
    }

    /// The question about a series. Its new end takes the days after it
    /// that were changed by themselves, and a series that `moves` takes
    /// all of them: that is said before it happens.
    fn which_to_change(&self, h: &Happening, moves: bool) -> String {
        let question = say!("“{}” repeats. Which of them do you want to change?", words::title(&h.event));
        let (zone, Some((_, this))) = (self.now.time_zone(), Spot::of(h).day) else { return question };
        let (this, series) = (this.moment(zone), self.series_of(&h.event).map(|s| s.id.clone()));
        let own = |e: &Event| e.series == series && e.status != Status::Cancelled && e.original.as_ref().is_some_and(|o| moves || o.moment(zone) > this);
        match self.book.events(&h.event.calendar).map_or(0, |c| c.all.values().filter(|e| own(e)).count()) {
            0 => question,
            // (Google keeps them only while the series has their time.)
            n if moves => format!("{question}\n\n{}", words::count(n, "1 day was changed by itself. If it moves along, it becomes like the others again.", "{n} days were changed by themselves. Those that move along become like the others again.")),
            n => format!("{question}\n\n{}", words::count(n, "1 later day was changed by itself. “This and Following” makes it like the others again.", "{n} later days were changed by themselves. “This and Following” makes them like the others again.")),
        }
    }

    /// Asks how much of a series is meant, once for each card. `then` gets
    /// None when nothing is to change after all.
    fn which(&mut self, key: &str, h: &Happening, o: Often, message: impl FnOnce(&Main) -> String + 'static, cx: &mut Cx<Self>, then: impl FnOnce(&mut Main, Option<Which>, &mut Cx<Main>) + 'static) {
        // (The question counts the days of a series that were changed, and
        // what follows takes blocks along, wherever they are.)
        if !self.whole() {
            let (key, h) = (key.to_owned(), h.clone());
            return self.once_whole(cx, move |v, cx| v.which(&key, &h, o, message, cx, then));
        }
        let Some(series) = self.series_of(&h.event) else { return then(self, Some(Which::This), cx) };
        if let Some(which) = self.card.as_ref().filter(|c| c.key() == key).and_then(|c| c.which).filter(|x| match o {
            Often::Any => true,
            Often::NotOne => *x != Which::This,
            Often::OneOrAll => *x != Which::Following,
        }) {
            return then(self, Some(which), cx);
        }
        let zone = self.now.time_zone();
        let first = Spot::of(h).day.is_some_and(|(_, original)| original.moment(zone) == series.start.moment(zone));
        let mut of: Vec<(SharedString, Option<Which>)> = vec![(w("Cancel"), None), (w("All Events"), Some(Which::All))];
        // (Someone else's series only they can end or split.)
        let theirs = h.event.organiser.as_ref().is_some_and(|o| !o.me) && h.event.reply.is_some();
        if o != Often::OneOrAll && !first && !theirs {
            of.push((w("This and Following"), Some(Which::Following)));
        }
        if o != Often::NotOne {
            of.push((w("This Event"), Some(Which::This)));
        }
        let names: Vec<SharedString> = of.iter().map(|b| b.0.clone()).collect();
        let key = key.to_owned();
        let message = message(self);
        self.ask(&w("Repeating Event"), &message, &names, cx, move |v, n, cx| {
            let which = of.get(n).and_then(|b| b.1);
            if let Some(c) = v.card.as_mut().filter(|c| c.key() == key) {
                c.which = which;
            }
            then(v, which, cx);
        });
    }

    // Steps.

    /// Hands a step to the queue. The event of `key` shows it already, and
    /// begins at `start` after it.
    fn perform(&mut self, name: &'static str, key: &str, start: Option<i64>, back: Back, f: impl FnOnce(&Store) -> Result<Act, No> + Send + 'static, cx: &mut Cx<Self>) {
        let (to, name, key) = (cx.messenger(), w(name).to_string(), key.to_owned());
        self.here.now();
        hub().act(f, move |done| _ = to.send(Msg::Acted(Box::new(Acted { name, key, start, purpose: Purpose::Do, back, done }))));
    }

    /// A whole calendar shows as busy in another from now on, or no longer.
    pub fn turn_to(&mut self, name: &'static str, turn: Turn, cx: &mut Cx<Self>) {
        let (to, name) = (cx.messenger(), w(name).to_string());
        hub().turn(turn, move |done| _ = to.send(Msg::Acted(Box::new(Acted { name, key: String::new(), start: None, purpose: Purpose::Do, back: Back::Nothing, done }))));
    }

    pub fn acted(&mut self, a: Acted, cx: &mut Cx<Self>) {
        let Acted { name, key, start, purpose, back, done } = a;
        match done {
            Ok(Some(done)) => {
                // (The next copy has it. Until then the ghost stays.)
                for g in self.acts.ghosts.iter_mut().filter(|g| g.key == key) {
                    g.gone = true;
                }
                self.here.now();
                // (A whole calendar that shows as busy is no event to go to.)
                if done.turn.is_none() {
                    self.acts.seek = Some(seek(&done.act, key, start, purpose != Purpose::Do));
                }
                self.acts.history.record(purpose, name, done);
            }
            Ok(None) => {
                self.put_out(&key);
                self.rework_here(cx);
            }
            Err(no) => {
                self.going = None;
                match back {
                    Back::Fresh(f) => {
                        // (What was typed is still there to try again.)
                        if self.card.as_ref().is_none_or(|c| c.fresh.is_some())
                            && let Some(h) = self.fresh(&f)
                        {
                            self.card = Some(Card::fresh(Item { key: NEW.into(), h }, *f));
                        }
                    }
                    Back::Parts(parts) => {
                        self.put_out(&key);
                        if let Some(c) = self.card.as_mut().filter(|c| c.key() == key) {
                            c.parts = parts;
                        }
                    }
                    Back::Step(done) => self.acts.history.put_back(purpose, name, done),
                    Back::Nothing => self.put_out(&key),
                }
                self.rework_here(cx);
                self.tell(&no, cx);
            }
        }
    }

    /// A new copy came: what was about to be is in it. Gives back the
    /// event to go to.
    /// Its card opens when the second part says so.
    pub fn landed(&mut self) -> Option<(String, bool)> {
        self.acts.ghosts.retain(|g| !g.gone);
        let s = self.acts.seek.take()?;
        let found = self.find_it(&s);
        let mine = self.card.as_ref().is_some_and(|c| c.key() == s.key);
        match &found {
            Some(key) => {
                self.same.push((s.key.clone(), key.clone()));
                if self.on.as_ref() == Some(&s.key) || s.show || s.key == COPY || s.key == TYPED && self.card.is_none() {
                    self.on = Some(key.clone());
                }
                if mine && let Some(c) = &mut self.card {
                    c.landed(key.clone());
                }
            }
            // (It went to a calendar that doesn't show, or away.)
            None if mine && s.key == NEW => self.card = None,
            None => {}
        }
        let open = s.key == TYPED && std::mem::take(&mut self.go_open);
        found.filter(|_| s.show || open).map(|k| (k, open))
    }

    /// What waited for the event of the card to be in the copy.
    pub fn go_on(&mut self, cx: &mut Cx<Self>) {
        let ready = self.card.as_ref().filter(|c| c.fresh.is_none()).map(|c| c.key().to_owned());
        if let Some(key) = ready {
            for (name, parts) in std::mem::take(&mut self.acts.later) {
                self.edit(name, &key, parts, cx);
            }
        }
    }

    /// Whether the window can go now. If not, it closes itself once the
    /// person has said what is to happen.
    pub fn may_close(&mut self, quit: bool, cx: &mut Cx<Self>) -> bool {
        self.close_card(cx);
        if self.acts.asking.is_none() && !self.puts_off() {
            return true;
        }
        self.acts.closing = Some(quit);
        false
    }

    /// A question was answered. The first answer is to stay.
    fn answered(&mut self, n: usize, cx: &mut Cx<Self>) {
        if n == 0 {
            self.acts.closing = None;
        }
        self.close_after(cx);
    }

    /// Closes the window, if that waited for what is done now.
    pub fn close_after(&mut self, cx: &mut Cx<Self>) {
        if self.acts.asking.is_none() && !self.puts_off() {
            match self.acts.closing.take() {
                Some(true) => olo_kit::quit(),
                Some(false) => cx.close_window(),
                None => {}
            }
        }
    }

    /// The key of a step's event in the copy as it is now.
    fn find_it(&self, s: &Seek) -> Option<String> {
        let zone = self.now.time_zone();
        let own = |(c, id): &(CalId, String)| {
            let e = self.book.event(c, id).filter(|e| e.status != Status::Cancelled && e.repeat.is_empty())?;
            Some(e.start.moment(zone).timestamp().as_second())
        };
        let start = s.of.iter().find_map(own).filter(|_| s.show).or(s.start)?;
        let at = jiff::Timestamp::from_second(start).ok()?.to_zoned(zone.clone());
        let (from, to) = (at.checked_sub(1.second()).ok()?, at.checked_add(1.second()).ok()?);
        let shows = |c: &Calendar| self.shows(c) || s.of.iter().any(|o| o.0 == c.id);
        let is = |e: &Event| s.of.iter().any(|(c, id)| *c == e.calendar && (*e.id == **id || e.series.as_deref() == Some(id)));
        let all = between(&self.book, &from, &to, &Pick { calendar: &shows, declined: true });
        all.into_iter().find(|h| h.start.timestamp().as_second() == start && h.copies().any(|e| is(e))).map(|h| h.key())
    }

    pub fn undo(&mut self, redo: bool, cx: &mut Cx<Self>) -> bool {
        // What isn't sent yet goes first.
        if !redo && let Some(c) = &self.card {
            if c.fresh.as_ref().is_some_and(|f| !f.sent) {
                self.card = None;
                self.put_out(NEW);
                self.rework_here(cx);
                return true;
            }
            if !c.parts.is_empty() {
                self.revert(cx);
                return true;
            }
        }
        self.going = None;
        let step = if redo { self.acts.history.take_redo() } else { self.acts.history.take_undo() };
        let Some(step) = step else { return false };
        let (name, done) = (step.name, step.change);
        if let Some(said) = self.mails_again(&done).filter(|_| !redo) {
            self.ask(&w("Undo"), &said, &[w("Cancel"), w("Undo")], cx, move |v, n, cx| {
                if n != 1 {
                    return v.acts.history.put_back(Purpose::Undo, name, done);
                }
                v.take_back(name, done, false, cx);
            });
            return true;
        }
        self.take_back(name, done, redo, cx);
        true
    }

    fn take_back(&mut self, name: String, mut done: Done, redo: bool, cx: &mut Cx<Self>) {
        let (to, old) = (cx.messenger(), done.clone());
        let purpose = if redo { Purpose::Redo } else { Purpose::Undo };
        // (What a server deleted without a word only comes back with one. To
        // do it again is as quiet as it was.)
        let was: Vec<Option<Mail>> = done.act.iter().map(|c| c.mail).collect();
        if !redo {
            done.act.iter_mut().filter(|c| matches!(c.what, Do::Delete { .. }) && mailer(&c.calendar).is_some() && c.mail.is_some()).for_each(|c| c.mail = Some(Mail::All));
        }
        let as_it_was = move |mut d: Done| {
            d.act.iter_mut().zip(&was).for_each(|(c, m)| c.mail = *m);
            d
        };
        let then = move |done: Result<Option<Done>, No>| _ = to.send(Msg::Acted(Box::new(Acted { name, key: String::new(), start: None, purpose, back: Back::Step(old), done: done.map(|d| d.map(as_it_was)) })));
        if redo { hub().redo(done, then) } else { hub().undo(done, then) }
    }

    /// What others get in the mail when a deletion is undone that a server
    /// already told them of. (Google is told whether to mail with each step.)
    fn mails_again(&self, done: &Done) -> Option<String> {
        done.went(&self.book.waiting).find_map(|c| {
            let (who, Do::Delete { title, reply, .. }) = (mailer(&c.calendar)?, &c.what) else { return None };
            c.mail?;
            let title = if title.trim().is_empty() { w("(No title)") } else { title.clone().into() };
            match reply {
                None => Some(say!("“{}” comes back, and {} invites its guests again.", title, who)),
                Some(r) if r["responseStatus"] == "needsAction" => None,
                Some(_) => Some(say!("“{}” comes back, and {} tells the organiser your answer again.", title, who)),
            }
        })
    }

    /// Changes parts of an event: at once, after a question about its
    /// series, or, when others are invited, once the person says who may
    /// hear of it.
    pub fn edit(&mut self, name: &'static str, key: &str, mut parts: Parts, cx: &mut Cx<Self>) -> bool {
        if self.item(key).is_some_and(|i| !status::fits(&i.h.with(&parts, [0; 3]).event)) {
            self.say_why(&w(words::BY_DATE), key, cx);
            return false;
        }
        if key == NEW {
            if let Some(i) = self.item(key) {
                self.turn_over(&i.h, &i.h.event, &mut parts);
            }
            return self.fill(name, parts, cx);
        }
        let Some(real) = self.real(key) else { return false };
        let t = touch(&parts);
        let on = match self.copy_for(&real.h, t) {
            Ok(h) => h,
            Err(why) => {
                self.say_why(&why, key, cx);
                return false;
            }
        };
        let colour = self.colour_in(&on.event.calendar);
        let now = self.item(key).map_or_else(|| real.h.clone(), |i| i.h);
        self.turn_over(&now, if self.ghost(key).is_some() { &now.event } else { &on.event }, &mut parts);
        let new = now.with(&parts, colour);
        if new == now {
            return true;
        }
        // (While a time is found, a change waits for its foot.)
        if t != Touch::Own && (self.plan.is_some() || self.book.told(&on.event) > 0 || new.event.others().next().is_some()) {
            self.gather(key, parts.clone(), cx);
            self.go_along(key, &parts, cx);
            return true;
        }
        let start = new.start.timestamp().as_second();
        self.put_ghost(key, new);
        self.rework_here(cx);
        self.go_along(key, &parts, cx);
        let often = if parts.contains_key("recurrence") { Often::NotOne } else { Often::Any };
        let (was, all) = (real.h.clone(), moves(&real.h, &parts));
        let (k, first) = (key.to_owned(), self.overtaken(key, &on));
        self.which(key, &on.clone(), often, move |v| v.which_to_change(&was, all), cx, move |v, which, cx| {
            let Some(which) = which else {
                v.put_out(&k);
                return v.rework_here(cx);
            };
            let (spot, blocks) = (Spot::of(&on), v.blocks(&on.event));
            v.perform(name, &k, Some(start), Back::Nothing, move |s| busy::follow(s, altered(s, &spot, &parts, which, None, &first)?, &spot, &blocks, &parts, which), cx);
        });
        true
    }

    /// What goes along when an event is of whole days from now on, or of hours:
    /// whether it takes the person's time, and its reminders. `e`: the one of
    /// its copies that changes.
    fn turned(&self, e: &Event, was: bool) -> Parts {
        if e.kind != Kind::Ordinary {
            return Parts::new();
        }
        let mut to = change::turned(!was, e.reminders.as_deref());
        // (Those of its calendar stay those of its calendar.)
        if e.reminders.is_some() && fields::standard(&self.book, e, was) == e.reminders.as_deref() {
            to.insert("reminders".into(), change::reminders(fields::standard(&self.book, e, !was)));
        }
        to
    }

    /// The same, and on the way back it is what it was before.
    fn turn_over(&mut self, now: &Happening, e: &Event, parts: &mut Parts) {
        let Some(new) = parts.get("when").map(|at| now.with(&one("when", at.clone()), [0; 3])).filter(|n| n.all_day != now.all_day) else { return };
        let mut to = self.turned(e, now.all_day);
        if new.all_day {
            let then = if to.contains_key("reminders") { now.with(&to, [0; 3]).event.reminders.clone() } else { e.reminders.clone() };
            self.acts.hours.insert(e.uid.clone(), Hours { start: now.start.datetime(), end: now.end.datetime(), free: e.free, reminders: e.reminders.clone(), then });
        } else if let Some(had) = self.acts.hours.get(&e.uid).filter(|_| e.kind == Kind::Ordinary) {
            if had.free {
                to.insert("transparency".into(), json!("transparent"));
            }
            // (Not over what was chosen for the whole day.)
            if had.then == e.reminders && had.reminders != e.reminders {
                to.insert("reminders".into(), change::reminders(had.reminders.as_deref()));
            }
        }
        for (k, v) in to {
            parts.entry(k).or_insert(v);
        }
    }

    /// The hours that an event of whole days had, if it was made one here.
    pub fn hours_before(&self, e: &Event) -> Option<(DateTime, DateTime)> {
        self.acts.hours.get(&e.uid).map(|h| (h.start, h.end))
    }

    /// Goes along with an event that moves to a day that isn't in view.
    fn go_along(&mut self, key: &str, parts: &Parts, cx: &mut Cx<Self>) {
        if parts.contains_key("when")
            && self.plan.is_none()
            && let Some(i) = self.item(key)
            && !self.in_view(i.h.first_day())
        {
            self.bring(&i, cx);
        }
    }

    /// Keeps changes in the card until the person sends them.
    fn gather(&mut self, key: &str, parts: Parts, cx: &mut Cx<Self>) {
        if self.card.as_ref().is_none_or(|c| c.key() != key) {
            self.open(key, cx);
        }
        let real = self.real(key);
        let Some(c) = &mut self.card else { return };
        for (name, to) in parts {
            if let Some(was) = real.as_ref().and_then(|r| fields::begins(&r.h, &name)) {
                c.first.entry(name.clone()).or_insert(was);
            }
            let to = match c.parts.get("guests").filter(|_| name == "guests") {
                Some(old) => change::joined(old, &to),
                None => to,
            };
            c.parts.insert(name, to);
        }
        // (Back as it was: nothing to send.)
        if let Some(r) = real
            && r.h.with(&c.parts, r.h.colours.first().copied().unwrap_or_default()).event == r.h.event
        {
            c.parts.clear();
            self.put_out(key);
        }
        self.rework_here(cx);
    }

    /// Fills in the event that a card makes.
    fn fill(&mut self, name: &'static str, mut parts: Parts, cx: &mut Cx<Self>) -> bool {
        let Some(f) = self.card.as_mut().and_then(|c| c.fresh.as_mut()) else { return false };
        if f.sent {
            self.acts.later.push((name, parts));
            return true;
        }
        status::along(&f.event, &mut parts);
        for (name, to) in &parts {
            change::lay(&mut f.event, name, to);
        }
        f.touched = true;
        self.rework_here(cx);
        self.go_along(NEW, &parts, cx);
        true
    }

    /// The title of an event that isn't made yet, as it is typed.
    pub fn retitle(&mut self, text: &str, cx: &mut Cx<Self>) {
        let Some(f) = self.card.as_mut().and_then(|c| c.fresh.as_mut()).filter(|f| !f.sent) else { return };
        f.event["summary"] = json!(text);
        f.touched = true;
        self.reghost();
        self.relay(cx);
    }

    /// Lets the card's changes go.
    pub fn revert(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &mut self.card else { return };
        c.parts.clear();
        c.first.clear();
        c.edit = None;
        let key = c.key().to_owned();
        self.put_out(&key);
        self.focus.focus(cx);
        self.rework_here(cx);
    }

    /// Sends the card's changes, and tells the guests or doesn't.
    pub fn send_changes(&mut self, mail: Mail, cx: &mut Cx<Self>) {
        card::commit(self, cx);
        // (It mails, whatever it is told. So quietly isn't one of the ways.)
        if mail == Mail::Nobody && self.mails_itself().is_some() && self.about().is_some_and(|i| self.book.told(&i.h.event) > 0) {
            return;
        }
        let Some(c) = &self.card else { return };
        let (key, parts) = (c.key().to_owned(), c.parts.clone());
        if c.fresh.is_some() {
            return self.make(Some(mail), cx);
        }
        self.send_parts(&key, parts, mail, cx);
    }

    /// Whoever mails the guests by itself once what is in the card is saved.
    pub fn mails_itself(&self) -> Option<String> {
        let c = self.card.as_ref()?;
        let to = match &c.fresh {
            Some(f) => f.calendar.clone(),
            None => self.copy_for(&self.real(c.key())?.h, touch(&c.parts)).ok()?.event.calendar.clone(),
        };
        mailer(&to).map(str::to_owned)
    }

    /// What the person's change began with, where that isn't there any more,
    /// and when the event is now.
    fn overtaken(&self, key: &str, now: &Happening) -> (Parts, Value) {
        let first = self.card.as_ref().filter(|c| c.key() == key).map(|c| fields::overtaken(&c.first, now)).unwrap_or_default();
        (first, fields::when_of(now))
    }

    /// Someone else moved the event of the card. The card goes along, with
    /// what the person was typing or hadn't sent.
    pub fn go_after(&mut self) {
        let Some(c) = self.card.as_ref().filter(|c| c.fresh.is_none()) else { return };
        let key = c.key().to_owned();
        // (One whose change is on its way is found by that.)
        if self.real(&key).is_some() || c.parts.is_empty() && self.ghost(&key).is_some() {
            return;
        }
        let Some((id, _, start)) = days::parse_key(&key).filter(|k| self.whole() && self.book.calendar(&k.0).is_some()) else { return };
        let Ok(start) = jiff::Timestamp::from_second(start) else { return };
        let start = start.to_zoned(self.now.time_zone().clone());
        let of = c.happening().copies().find(|e| e.calendar == id).cloned();
        let to = of.and_then(|e| days::moved(&self.book, &e, &start)).map(|h| h.key());
        // (Gone, or moved: what was laid over it has no place any more.)
        self.put_out(&key);
        let Some(to) = to else { return };
        if self.on.as_ref() == Some(&key) {
            self.on = Some(to.clone());
        }
        self.same.push((key, to.clone()));
        if let Some(c) = &mut self.card {
            c.goes_to(to);
        }
    }

    fn send_parts(&mut self, key: &str, parts: Parts, mail: Mail, cx: &mut Cx<Self>) {
        let Some(real) = self.real(key).filter(|_| !parts.is_empty()) else { return };
        let on = match self.copy_for(&real.h, touch(&parts)) {
            Ok(h) => h,
            Err(why) => return self.say_why(&why, key, cx),
        };
        let start = on.with(&parts, [0; 3]).start.timestamp().as_second();
        let often = if parts.contains_key("recurrence") { Often::NotOne } else { Often::Any };
        let (was, all) = (real.h.clone(), moves(&real.h, &parts));
        let (k, first) = (key.to_owned(), self.overtaken(key, &on));
        self.which(key, &on.clone(), often, move |v| v.which_to_change(&was, all), cx, move |v, which, cx| {
            let Some(which) = which else { return };
            if let Some(c) = v.card.as_mut().filter(|c| c.key() == k) {
                c.parts.clear();
                c.first.clear();
            }
            let (spot, blocks, back) = (Spot::of(&on), v.blocks(&on.event), Back::Parts(parts.clone()));
            v.perform("Change", &k, Some(start), back, move |s| busy::follow(s, altered(s, &spot, &parts, which, Some(mail), &first)?, &spot, &blocks, &parts, which), cx);
        });
    }

    // New events.

    /// Begins an event in its card, with the title ready to type.
    pub fn begin(&mut self, start: &Zoned, end: &Zoned, all_day: bool, account: Option<&str>, cx: &mut Cx<Self>) {
        self.close_card(cx);
        let Some(calendar) = self.new_calendar(account) else {
            let why = if self.read_only() { w("Changes are off.") } else { w("None of your calendars takes new events.") };
            let at = Bounds { origin: self.origin(), size: olo_kit::size(olo_kit::px(self.week.wide), olo_kit::px(1.0)) };
            return self.say_at(&why, at, cx);
        };
        let of = |z: &Zoned| if all_day { When::Date(z.date()) } else { When::Zoned(z.clone()) };
        let draft = change::Draft::new(calendar.clone(), of(start), of(end));
        let f = Fresh { calendar, event: draft.event(), touched: false, sent: false };
        let Some(h) = self.fresh(&f) else { return };
        self.on = Some(NEW.into());
        // (It may have been drawn with the pointer: then it is there.)
        self.same.push((drag::DRAWN.into(), NEW.into()));
        self.card = Some(Card::fresh(Item { key: NEW.into(), h }, f));
        self.rework_here(cx);
        card::edit(self, card::What::Title, cx);
    }

    /// Fills in a card from a template, on the day the window is at. Its
    /// day and time are ready to type.
    pub fn use_template(&mut self, name: &str, cx: &mut Cx<Self>) -> bool {
        let Some(t) = self.templates().get(name).cloned() else { return false };
        self.close_card(cx);
        let event = t.event(self.at(), self.now.time_zone());
        // (One with guests goes where they can be invited.)
        let guests = change::has_guests(&event);
        let fits = |c: &CalId| (!guests || self.book.invites(c) == Invites::Yes) && self.book.calendar(c).is_some_and(|c| self.takes(c));
        let own = CalId::parse(&t.calendar).filter(fits);
        let calendar = match t.kind() {
            Kind::Ordinary => own.or_else(|| self.new_calendar(None).filter(fits)).or_else(|| self.book.calendars().map(|c| c.id.clone()).find(fits)),
            _ => own.or_else(|| self.new_status()),
        };
        let Some(calendar) = calendar else { return false };
        let f = Fresh { calendar, event, touched: true, sent: false };
        let Some(h) = self.fresh(&f) else { return false };
        let item = Item { key: NEW.into(), h };
        self.card = Some(Card::fresh(item.clone(), f));
        self.rework_here(cx);
        self.bring(&item, cx);
        card::edit(self, card::What::When, cx);
        true
    }

    /// Keeps the chosen event as a template with this name.
    pub fn keep_template(&mut self, name: &str) -> bool {
        let Some(i) = self.on.as_ref().and_then(|k| self.real(k)).filter(|_| !name.is_empty()) else { return false };
        let (spot, name) = (Spot::of(&i.h), name.to_owned());
        hub().write(move |s| {
            let Ok(event) = spot.read(s) else { return Ok(()) };
            let mut all = Templates::read(s.meta(templates::KEY)?.as_deref());
            all.put(Template::of(&name, &i.h, &event));
            s.set_meta(templates::KEY, &all.write())
        });
        true
    }

    /// How an event would look that isn't made yet.
    pub fn sketch(&self, start: &Zoned, end: &Zoned, all_day: bool, account: Option<&str>) -> Option<Happening> {
        let calendar = self.new_calendar(account)?;
        let of = |z: &Zoned| if all_day { When::Date(z.date()) } else { When::Zoned(z.clone()) };
        let event = change::Draft::new(calendar.clone(), of(start), of(end)).event();
        self.fresh(&Fresh { calendar, event, touched: false, sent: false })
    }

    /// Makes the event that the card fills in.
    pub fn make(&mut self, mail: Option<Mail>, cx: &mut Cx<Self>) {
        let Some(f) = self.card.as_mut().and_then(|c| c.fresh.as_mut()).filter(|f| !f.sent) else { return };
        f.sent = true;
        let f = f.clone();
        self.make_it(f, mail, cx);
    }

    fn make_it(&mut self, f: Fresh, mail: Option<Mail>, cx: &mut Cx<Self>) {
        self.used(&f.calendar);
        let start = self.fresh(&f).map(|h| h.start.timestamp().as_second());
        let act = change::make(&f.calendar, f.event.clone(), mail);
        self.perform("New Event", NEW, start, Back::Fresh(Box::new(Fresh { sent: false, ..f })), move |_| Ok(act), cx);
    }

    /// Another calendar for the event that a card fills in.
    pub fn move_to_calendar(&mut self, key: &str, to: &CalId, cx: &mut Cx<Self>) {
        if key == NEW {
            if let Some(f) = self.card.as_mut().and_then(|c| c.fresh.as_mut()) {
                f.calendar = to.clone();
                f.touched = true;
                self.rework_here(cx);
            }
            return;
        }
        let Some(real) = self.real(key) else { return };
        let on = match self.copy_for(&real.h, Touch::Rest) {
            Ok(h) => h,
            Err(why) => return self.say_why(&why, key, cx),
        };
        if on.event.calendar == *to {
            return;
        }
        let n = on.event.others().count();
        let (spot, blocks, start, to, k) = (Spot::of(&on), self.blocks(&on.event), on.start.timestamp().as_second(), to.clone(), key.to_owned());
        let go = move |v: &mut Main, mail: Option<Mail>, cx: &mut Cx<Main>| v.perform("Move to Calendar", &k, Some(start), Back::Nothing, move |s| busy::moved(s, change::transfer(s, &spot, &to, mail)?, &blocks, &to, datebook_core::clock::seconds()), cx);
        if n == 0 {
            return go(self, None, cx);
        }
        let name = self.book.calendar(&spot_calendar(&on)).map(|c| self.calendar_name(c)).unwrap_or_default();
        let said = count(n, "This event has 1 guest. Tell them that it moves out of {}?", "This event has {n} guests. Tell them that it moves out of {}?").replace("{}", &name);
        self.ask(&w("Move to Calendar"), &said, &[w("Cancel"), w("Move Without Mail"), w("Move and Tell")], cx, move |v, n, cx| match n {
            1 => go(v, Some(Mail::Nobody), cx),
            2 => go(v, Some(Mail::All), cx),
            _ => {}
        });
    }

    /// Whether an event can go to that calendar: not to another account
    /// when it has guests, who would get a cancellation, or a room.
    pub fn can_move(&self, h: &Happening, to: &Calendar) -> bool {
        self.takes(to) && self.copy_for(h, Touch::Rest).is_ok_and(|on| on.event.kind == Kind::Ordinary && (change::is_one_move(&on.event.calendar, &to.id) || on.event.others().next().is_none() && datebook_core::rooms::of(&on.event).next().is_none() && self.book.told(&on.event) == 0))
    }

    /// The same event again: beside it, or at another time.
    pub fn duplicate(&mut self, key: &str, at: Option<Value>, cx: &mut Cx<Self>) {
        let Some(i) = self.real(key) else { return };
        let into = if self.book.calendar(&i.h.event.calendar).is_some_and(|c| self.takes(c)) { Some(i.h.event.calendar.clone()) } else { self.new_calendar(None) };
        let Some(into) = into else {
            let why = self.why_not(&i.h.event, Touch::Rest).unwrap_or_default();
            return self.say_why(&why, key, cx);
        };
        self.close_card(cx);
        let mut new = i.h.clone();
        let mut to = at.map(|at| one("when", at)).unwrap_or_default();
        if !to.is_empty() {
            if new.with(&to, [0; 3]).all_day != new.all_day {
                to.extend(self.turned(&new.event, new.all_day));
            }
            new = new.with(&to, [0; 3]);
        }
        let start = new.start.timestamp().as_second();
        self.put_ghost(COPY, new);
        self.rework_here(cx);
        let spot = Spot::of(&i.h);
        self.perform("Duplicate", COPY, Some(start), Back::Nothing, move |s| change::copy(s, &spot, &to, &into), cx);
    }

    pub fn delete(&mut self, key: &str, cx: &mut Cx<Self>) {
        if key == NEW {
            self.card = None;
            self.on = None;
            self.put_out(NEW);
            return self.rework_here(cx);
        }
        let Some(i) = self.real(key) else { return };
        let on = match self.copy_for(&i.h, Touch::Away) {
            Ok(h) => h,
            Err(why) => return self.say_why(&why, key, cx),
        };
        let title = words::title(&on.event);
        let message = say!("“{}” repeats. Which of them do you want to delete?", title);
        let k = key.to_owned();
        self.which(key, &on.clone(), Often::Any, |_| message, cx, move |v, which, cx| {
            let Some(which) = which else { return };
            let n = v.book.told(&on.event);
            let kept = on.event.kept_by().map(|o| first_name(o).to_owned());
            let itself = mailer(&on.event.calendar).is_some();
            let (spot, blocks) = (Spot::of(&on), v.blocks(&on.event));
            // (The server says No for them, or is asked not to. That is only
            // for what goes as a whole.)
            let theirs = kept.as_ref().filter(|_| itself).map(|_| {
                let whole = which == Which::All || !on.event.repeats();
                (whole && on.event.reply.is_some(), on.event.reply.is_some_and(|r| r != Reply::No))
            });
            let go = move |v: &mut Main, mail: Option<Mail>, cx: &mut Cx<Main>| {
                if v.card.as_ref().is_some_and(|c| c.key() == k) {
                    v.card = None;
                }
                v.put_out(&k);
                v.going = v.on.take();
                v.perform("Delete", "", None, Back::Nothing, move |s| {
                    let now = datebook_core::clock::seconds();
                    busy::away(s, change::delete(s, &spot, which, mail, now)?, &spot, &blocks, which, now)
                }, cx);
                v.rework_here(cx);
            };
            match kept {
                // (Nobody hears of it there.)
                _ if itself && n == 0 => go(v, None, cx),
                Some(who) if theirs == Some((true, true)) => {
                    let said = say!("Remove “{}” from your calendar and tell {} that you aren’t coming?", title, who);
                    v.ask(&w("Remove"), &said, &[w("Cancel"), w("Remove Without Mail"), w("Remove and Tell")], cx, move |v, n, cx| match n {
                        1 => go(v, Some(Mail::Nobody), cx),
                        2 => go(v, Some(Mail::All), cx),
                        _ => {}
                    });
                }
                Some(who) => {
                    // (Who said No before says nothing new.)
                    let mail = if theirs == Some((true, false)) { Mail::Nobody } else { Mail::All };
                    let said = if on.event.reply.is_some_and(|r| r != Reply::No) {
                        say!("Remove “{}” from your calendar? {} hears that you aren’t coming.", title, who)
                    } else {
                        say!("Remove “{}” from your calendar?", title)
                    };
                    v.ask(&w("Remove"), &said, &[w("Cancel"), w("Remove")], cx, move |v, n, cx| {
                        if n == 1 {
                            go(v, Some(mail), cx);
                        }
                    });
                }
                None if n > 0 => {
                    let said = count(n, "Delete “{}” and tell 1 guest?", "Delete “{}” and tell {n} guests?").replace("{}", &title);
                    if itself {
                        return v.ask(&w("Delete"), &said, &[w("Cancel"), w("Delete and Tell")], cx, move |v, n, cx| {
                            if n == 1 {
                                go(v, Some(Mail::All), cx);
                            }
                        });
                    }
                    v.ask(&w("Delete"), &said, &[w("Cancel"), w("Delete Without Mail"), w("Delete and Tell")], cx, move |v, n, cx| match n {
                        1 => go(v, Some(Mail::Nobody), cx),
                        2 => go(v, Some(Mail::All), cx),
                        _ => {}
                    });
                }
                None => go(v, None, cx),
            }
        });
    }

    /// The person's answer to an invitation. `note` goes with it. Without
    /// one, what was said before stays.
    pub fn reply(&mut self, key: &str, answer: Reply, note: Option<String>, cx: &mut Cx<Self>) {
        let Some(i) = self.real(key) else { return };
        let Some(e) = i.h.copies().find(|e| e.reply.is_some()).cloned() else { return };
        if let Some(why) = self.why_not(&e, Touch::Answer) {
            return self.say_why(&why, key, cx);
        }
        let old = e.guests.iter().find(|g| g.me).map(|g| g.note.clone()).unwrap_or_default();
        let words = note.unwrap_or(old);
        let on = Happening { event: e, also: Vec::new(), ..i.h.clone() };
        let to = json!({ "responseStatus": match answer { Reply::Yes => "accepted", Reply::Maybe => "tentative", Reply::No => "declined", Reply::Waiting => "needsAction" }, "comment": words });
        let now = self.item(key).map_or(i.h, |i| i.h);
        self.put_ghost(key, now.with(&one("reply", to), [0; 3]));
        self.rework_here(cx);
        let message = say!("“{}” repeats. Which of them do you answer?", words::title(&on.event));
        let (k, start) = (key.to_owned(), on.start.timestamp().as_second());
        self.which(key, &on.clone(), Often::OneOrAll, |_| message, cx, move |v, which, cx| {
            let Some(which) = which else {
                v.put_out(&k);
                return v.rework_here(cx);
            };
            // (Who doesn't come isn't busy.)
            let (spot, blocks) = (Spot::of(&on), if answer == Reply::No { v.blocks(&on.event) } else { Vec::new() });
            v.perform("Reply", &k, Some(start), Back::Nothing, move |s| busy::away(s, change::reply(s, &spot, answer, &words, which)?, &spot, &blocks, which, datebook_core::clock::seconds()), cx);
        });
    }

    /// A calendar's own name or colour, for this account alone.
    pub fn change_calendar(&mut self, name: &'static str, id: &CalId, parts: Parts, cx: &mut Cx<Self>) {
        let id = id.clone();
        self.perform(name, "", None, Back::Nothing, move |s| change::list_entry(s, &id, parts), cx);
    }

    /// Turns changes on or off, for every window and the service.
    pub fn set_read_only(&mut self, on: bool, cx: &mut Cx<Self>) {
        let write = move || hub().write(move |s| s.set_meta(READ_ONLY, if on { "yes" } else { "no" }));
        if on {
            return write();
        }
        self.ask(&w("Read-only"), &w("Turn changes on? What you change here then changes in your accounts too."), &[w("Cancel"), w("Turn On")], cx, move |_, n, _| {
            if n == 1 {
                write();
            }
        });
    }

    /// What the person says to a change that Google holds up.
    pub fn held(&mut self, what: &str) -> bool {
        let of = self.on.as_ref().and_then(|k| self.real(k)).and_then(|i| i.h.copies().find_map(|e| self.book.waits(e)).cloned());
        let Some(n) = of.map(|w| w.n) else { return false };
        match what {
            "retry" => hub().write(move |s| s.retry(n, None)),
            "discard" => hub().write(move |s| s.discard(n)),
            "tell" => hub().write(move |s| s.retry(n, Some(Mail::All))),
            "quiet" => hub().write(move |s| s.retry(n, Some(Mail::Nobody))),
            _ => return false,
        }
        true
    }

    /// Opens the event of a change that Google holds up. One that shows
    /// nowhere is asked about here.
    pub fn show_held(&mut self, cx: &mut Cx<Self>) {
        let Some(w_) = self.book.waiting.iter().find(|w| w.held != Held::Waits && !w.change.own).cloned() else { return };
        let c = &w_.change;
        let start = self.book.event(&c.calendar, &c.event).map(|e| e.start.moment(self.now.time_zone()).timestamp().as_second());
        let s = seek(&vec![c.clone()], String::new(), start, true);
        if let Some(key) = self.find_it(&s) {
            self.open_lit(&key, cx);
            return;
        }
        let who = keeper_name(&c.calendar.account);
        let said = if w_.held == Held::Refused { say!("{} says: {}", who, w_.why) } else { w("It was changed elsewhere too.").into() };
        let n = w_.n;
        self.ask(&say!("“{}” isn’t changed at {}", self.about_change(&w_.change), who), &said, &[w("Cancel"), w("Discard Change"), w("Retry")], cx, move |_, answer, _| match answer {
            1 => hub().write(move |s| s.discard(n)),
            2 => hub().write(move |s| s.retry(n, None)),
            _ => {}
        });
    }

    /// The changes that wait for an account that left Olo.
    pub fn gone(&self) -> Vec<i64> {
        self.book.waiting.iter().filter(|w| self.book.account(&w.change.calendar.account).is_none()).map(|w| w.n).collect()
    }

    pub fn drop_gone(&mut self, cx: &mut Cx<Self>) {
        let gone = self.gone();
        if gone.is_empty() {
            return;
        }
        let title = words::count(gone.len(), "Discard 1 change?", "Discard {n} changes?");
        self.ask(&title, &w("They were made for an account that left Olo, and were never sent. Sign in to that account again under Integrations to send them."), &[w("Cancel"), w("Discard")], cx, move |_, answer, _| {
            if answer == 1 {
                for n in gone {
                    hub().write(move |s| s.discard(n));
                }
            }
        });
    }

    /// What a change is about, by name.
    pub fn about_change(&self, c: &change::Change) -> String {
        let named = |v: &Value| v["summary"].as_str().map(str::to_owned);
        let title = match &c.what {
            Do::List { .. } => self.book.calendar(&c.calendar).map(|c| c.name.clone()),
            Do::Delete { title, .. } | Do::Move { title, .. } => Some(title.clone()),
            Do::Make { event } => named(event),
            Do::Edit { .. } => self.book.event(&c.calendar, &c.event).map(|e| words::title(e)),
        };
        title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| w("(No title)").into())
    }

    // Closing the card.

    /// Closes the card. What it changed is saved, or asked about when
    /// others are to hear of it.
    pub fn close_card(&mut self, cx: &mut Cx<Self>) -> bool {
        if self.card.is_none() {
            return false;
        }
        if self.plan.take().is_some() {
            self.refresh_width();
        }
        card::commit(self, cx);
        let itself = self.mails_itself().is_some();
        let Some(c) = self.card.take() else { return true };
        self.focus.focus(cx);
        cx.invalidate();
        let guests = match &c.fresh {
            Some(f) if f.sent => return true,
            Some(f) if !f.touched => {
                if self.on.as_deref() == Some(NEW) {
                    self.on = None;
                }
                self.put_out(NEW);
                self.rework_here(cx);
                return true;
            }
            Some(f) if !change::has_guests(&f.event) => {
                let f = f.clone();
                self.make_it(f, None, cx);
                return true;
            }
            Some(f) => Event::read(&f.calendar, &f.event, None).map_or(0, |e| e.others().count()),
            None if c.parts.is_empty() => return true,
            None => 0,
        };
        // Changes that guests are to hear of.
        let new = c.fresh.is_some();
        let title = if new && c.happening().event.title.is_empty() { w("New Event").to_string() } else { words::title(&c.happening().event) };
        let (said, send) = if new {
            (say!("“{}” isn’t made yet.", title), count(guests, "Invite 1 Person", "Invite {n} People").into())
        } else {
            (say!("Your changes to “{}” aren’t sent yet.", title), w("Send Changes"))
        };
        self.acts.unsent = Some(c);
        let go = if new { w("Discard") } else { w("Revert") };
        let mut buttons = vec![w("Keep Editing"), go, w("Save Without Mail"), send];
        if itself {
            buttons.remove(2);
        }
        self.ask(&title, &said, &buttons, cx, move |v, n, cx| {
            let Some(c) = v.acts.unsent.take() else { return };
            let key = c.key().to_owned();
            let mail = if n == 2 && !itself { Mail::Nobody } else { Mail::All };
            match (n, &c.fresh) {
                (0, _) => {
                    // (Another card may be open by now.)
                    v.close_card(cx);
                    v.on = Some(key);
                    v.card = Some(c);
                    v.rework_here(cx);
                }
                (1, _) => {
                    v.put_out(&key);
                    v.rework_here(cx);
                }
                (_, Some(f)) => {
                    let f = f.clone();
                    v.make_it(f, Some(mail), cx);
                }
                (_, None) => v.send_parts(&key, c.parts.clone(), mail, cx),
            }
        });
        true
    }

    /// The days between which an event of whole days lies, from the first
    /// and the last.
    pub fn whole_days(&self, from: Date, to: Date) -> (Zoned, Zoned) {
        let zone = self.now.time_zone();
        let (a, b) = (from.min(to), from.max(to));
        (datebook_core::days::midnight(a, zone), datebook_core::days::midnight(words::plus(b, 1), zone))
    }
}

fn spot_calendar(h: &Happening) -> CalId {
    h.event.calendar.clone()
}

/// The events an act is about, wherever it puts them.
fn seek(act: &Act, key: String, start: Option<i64>, show: bool) -> Seek {
    let (mut of, mut start) = (Vec::new(), start);
    for c in act {
        of.push((c.calendar.clone(), c.event.clone()));
        match &c.what {
            Do::Move { to, .. } => of.push((CalId::new(&c.calendar.account, to), c.event.clone())),
            Do::Edit { day: Some(d), .. } => {
                of.push((c.calendar.clone(), d.series.clone()));
                start = start.or_else(|| model::when(Some(&d.original), None).map(|o| o.moment(&jiff::tz::TimeZone::UTC).timestamp().as_second()));
            }
            _ => {}
        }
    }
    Seek { key, of, start, show }
}
