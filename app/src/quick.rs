//! The New Event window: a line is typed, and the event it makes shows
//! under it and in the week.

use std::{ops::Range, rc::Rc, sync::Arc, time::Duration};

use datebook_core::{
    Book, CalId,
    account::{keeper_name, login},
    change::{self, Act, Draft, Mail, No, Parts},
    days::{Happening, Pick, between, midnight},
    model::{Access, Calendar, Decline, Event, Guard, Kind, Rgb, Work},
    net::{Fault, Mode, READ_ONLY},
    people::{self, Sees, Span},
    queue::Done,
    rooms::{self as places, Question, Room},
    sets::Sets,
    status,
    typed::{self, Named, Person, Typed},
    when::Context,
};
use jiff::{
    ToSpan as _, Zoned,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use olo_calendar::event::When;
use olo_kit::{
    Bounds, Child, ClickEvent, Cx, Element, InteractiveElement as _, IntoElement as _, KeyDownEvent, Menu, Messenger, MouseButton, MouseUpEvent, ParentElement as _, SharedString, Styled as _, View,
    WindowHandle, WindowOptions, agent, canvas, div, metrics as m, open_window, point, px, size, style, theme,
    undo::Purpose,
    widgets::{Button, StringView, TextControl, TextField, TextFieldEvent, button_width, control, text_field},
};
use olo_sync::Mutex;
use olo_theme::Hue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    acts::{self, Acted, TYPED},
    card::Fresh,
    cli,
    draw, fields,
    files::{self, One},
    hub::{Ear, Told, hub},
    marks::{self, Mark, SIGN},
    others::{GREY, about, first_word, seconds},
    plan::unheard,
    rooms::{self, Heard},
    say,
    win::{self, Main, Settings, colour_of},
    words::{self, away, count, plus, w},
};

const WIDE: f32 = 450.0;
const INNER: f32 = WIDE - 2.0 * m::WINDOW_INSET;
const ROW: f32 = 26.0;
/// How wide the names of the rows are at least.
const LABELS: f32 = 74.0;
const STRIP: f32 = 25.0;
/// A guest's part of it.
const LANE: f32 = 19.0;
/// So many guests have one. What the others have at the time of the event
/// is behind their names all the same.
const LANES: usize = 8;
/// So many days are asked about at once, from a week before the event's.
const DAYS: i32 = 21;
/// Rooms are asked for once the line stands still for this long.
const STILL: Duration = Duration::from_millis(250);

/// The width of the rows' names, which takes the longest of them: Dutch
/// has "Uitnodigingen".
fn labels() -> f32 {
    thread_local!(static WIDE: std::cell::Cell<(&'static str, f32)> = const { std::cell::Cell::new(("", LABELS)) });
    let language = words::language();
    if WIDE.get().0 != language {
        let all = [w("Kind"), w("When"), w("Repeat"), w("Calendar"), w("Place"), w("Room"), w("Guests"), w("Invitations"), w("Reminder"), w("Notes")];
        let widest = all.iter().map(|t| style::text_width_app(t, style::PLAIN_SIZE, &marks::plain()).ceil() + 8.0).fold(LABELS, f32::max);
        WIDE.set((language, widest));
    }
    WIDE.get().1
}

/// Where the values begin.
fn values_at() -> f32 {
    labels() + SIGN + 10.0
}

/// What this window tells the main one.
pub enum Told2Main {
    /// The event as it is typed now. None: the window closed without it.
    Shows(Option<Box<Fresh>>),
    /// The one it made is to be opened.
    Open,
}

/// Everything that is known when a line is read.
pub struct Known {
    book: Arc<Book>,
    sets: Sets,
    settings: Settings,
    now: Zoned,
    calendars: Vec<Named>,
    people: Vec<Person>,
}

impl Known {
    pub fn new(book: Arc<Book>, settings: Settings) -> Known {
        let mut known = Known { sets: Sets::read(&book), calendars: typed::calendars(&book, &w("Main calendar")), people: typed::people(&book), now: datebook_core::clock::now(), settings, book };
        let mode = Mode::read(known.book.meta.get(READ_ONLY).map(String::as_str));
        let book = known.book.clone();
        known.calendars.retain(|c| mode == Mode::ReadOnly || mode.takes(&c.id) || book.calendar(&c.id).is_none());
        // (Of two with one name, that of the account in use is meant.)
        if let Some(usual) = known.calendar() {
            known.calendars.sort_by_key(|c| c.id.account != usual.account);
        }
        known
    }

    pub fn context(&self) -> Context {
        fields::context_of(&self.book, &self.now)
    }

    pub fn read(&self, line: &str, plain: &[String]) -> Typed {
        self.read_after(line, 0, plain)
    }

    fn read_after(&self, line: &str, stays: usize, plain: &[String]) -> Typed {
        typed::read_after(line, stays, &self.context(), &self.calendars, &self.people, plain)
    }

    /// What someone is called, by earlier events.
    fn name_of(&self, address: &str) -> String {
        self.people.iter().find(|p| p.address.eq_ignore_ascii_case(address)).map(|p| p.name.clone()).unwrap_or_default()
    }

    pub fn is_mine(&self, address: &str) -> bool {
        self.book.accounts.iter().any(|a| login(&a.account.address).eq_ignore_ascii_case(address))
    }

    /// Where a new event goes in this account. None: nowhere, or it isn't
    /// one of theirs.
    fn calendar_in(&self, account: &str) -> Option<CalId> {
        let a = self.book.accounts.iter().find(|a| login(&a.account.address).eq_ignore_ascii_case(account))?;
        acts::calendar_for(&self.book, &self.sets, &self.settings, Some(&*a.account.address))
    }

    pub fn calendar(&self) -> Option<CalId> {
        acts::calendar_for(&self.book, &self.sets, &self.settings, None)
    }

    pub fn usual(&self) -> i64 {
        acts::usual_length(&self.book)
    }

    pub fn book(&self) -> &Book {
        &self.book
    }

    /// The calendars that take focus time and the like: each account's
    /// own, at an organisation. One that has some already comes first, then
    /// that of `like`.
    fn homes(&self, like: Option<&CalId>) -> Vec<CalId> {
        let mode = Mode::read(self.book.meta.get(READ_ONLY).map(String::as_str));
        let mut all: Vec<CalId> = self.book.accounts.iter().filter_map(|a| status::home(&self.book, &a.account.address)).filter(|c| self.book.calendar(c).is_some_and(|c| acts::takes(&mode, c))).collect();
        all.sort_by_key(|c| (!status::known(&self.book, c), like.is_none_or(|l| l.account != c.account)));
        all
    }

    fn colour(&self, id: &CalId) -> Rgb {
        self.book.calendar(id).map_or([0x61; 3], |c| c.colour)
    }

    /// What a typed line becomes.
    pub fn draft(&self, t: &Typed, from: DateTime) -> Option<Draft> {
        // (Without a word about it, it is at the time that was offered.)
        let zone = self.now.time_zone();
        let offered = || Some((When::Zoned(from.to_zoned(zone.clone()).ok()?), When::Zoned(from.to_zoned(zone.clone()).ok()?.saturating_add(self.usual().minutes()))));
        let (start, end) = typed::span(t, &self.context(), from, self.usual()).or_else(offered)?;
        let mut d = Draft::new(t.calendar.clone().or_else(|| self.calendar())?, start, end);
        d.title.clone_from(&t.title);
        (d.place, d.notes) = typed::link(t);
        d.guests = t.guests.iter().map(|a| (a.clone(), self.name_of(a))).collect();
        d.reminders = (!t.reminders.is_empty()).then(|| t.reminders.clone());
        d.repeat = t.repeat.as_ref().and_then(|r| typed::rule(r, &d.start));
        Some(d)
    }

    pub fn happening(&self, calendar: &CalId, event: &Value) -> Option<Happening> {
        let zone = self.now.time_zone();
        Some(Happening::of(Event::read(calendar, event, Some(zone))?, self.colour(calendar), zone))
    }

    /// Whether anything takes the person's time then.
    fn crossing(&self, h: &Happening) -> Vec<Happening> {
        let shows = |c: &Calendar| self.sets.shows(c);
        let all = between(&self.book, &h.start, &h.end, &Pick { calendar: &shows, declined: false });
        all.into_iter().filter(|o| !o.all_day && !o.event.free && o.overlaps(h) && !places::only(&self.book, o)).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    When,
    Place,
    Room,
    Guests,
}

pub enum Msg {
    /// The copy or a setting changed.
    Told,
    Changed,
    Entered,
    /// Another program asks for another event.
    Instead(Box<Saved>),
    Made(Box<(Result<Option<Done>, No>, bool)>),
    /// When the guests are busy.
    Times(u64, Box<Result<Vec<people::Person>, (String, Fault)>>),
    /// That isn't there yet, and it takes long enough to say so.
    Late(u64),
    /// The same of rooms, and that it is time to ask.
    Rooms(u64, Result<Vec<Option<Vec<Span>>>, Fault>),
    RoomsLate(u64),
    RoomsNow(u64),
}

/// When the guests are busy, as far as it was heard.
#[derive(Default)]
struct Times {
    /// The first of the days that were asked about.
    from: Option<Date>,
    /// Numbers the questions: an old answer is known for old.
    run: u64,
    /// Who was asked about last, and isn't known yet.
    asking: Vec<String>,
    /// Whose server is asked.
    of: String,
    late: bool,
    trouble: Option<(String, Fault)>,
    people: Vec<people::Person>,
}

impl Times {
    fn of(&self, address: &str) -> Option<&people::Person> {
        self.people.iter().find(|p| p.address.eq_ignore_ascii_case(address))
    }
}

/// A guest's part of the strip.
struct Lane {
    name: String,
    /// The same, short enough to stand before it.
    called: String,
    /// What they have that day, in seconds.
    busy: Vec<Span>,
    /// Why that isn't known.
    says: Option<String>,
}

/// What the window has while the app becomes a newer one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    text: String,
    plain: Vec<String>,
    // (Times as jiff writes them.)
    from: Option<String>,
    when: Option<(String, String, bool)>,
    calendar: Option<String>,
    place: Option<String>,
    guests: Vec<(String, String)>,
    /// The rooms that are booked with it: account, address and name.
    rooms: Vec<(String, String, String)>,
    kind: String,
    declines: Option<u8>,
    /// What the line was at first.
    first: Option<String>,
    // What came with it from another program: how much of the line is its
    // title, when it is and whether it takes whole days, who could come, and
    // whose account it is for.
    stays: usize,
    given: Option<(String, bool)>,
    offers: Vec<(String, String)>,
    account: Option<String>,
    /// The event of a calendar file that was opened.
    file: Option<One>,
}

/// The kinds a new event can be, by the word a command has for each.
const KINDS: [(&str, Kind); 4] = [("event", Kind::Ordinary), ("focus", Kind::Focus), ("away", Kind::OutOfOffice), ("place", Kind::Place)];

pub fn kind_of(word: &str) -> Kind {
    KINDS.iter().find(|k| k.0 == word).map_or(Kind::Ordinary, |k| k.1)
}

fn word_of(kind: Kind) -> &'static str {
    KINDS.iter().find(|k| k.1 == kind).map_or("event", |k| k.0)
}

const DECLINES: [Decline; 3] = [Decline::Nothing, Decline::New, Decline::All];

impl Saved {
    pub fn with(text: String) -> Saved {
        Saved { text, ..Saved::default() }
    }

    /// A new one of these kinds, with its usual name typed already.
    pub fn of(kind: Kind) -> Saved {
        let text = if kind == Kind::Place { String::new() } else { words::kind(kind).map_or_else(String::new, |k| format!("{k} ")) };
        Saved { kind: word_of(kind).into(), ..Saved::with(text) }
    }

    /// The event of a file, with nothing of it read as a time or a place.
    pub fn of_file(one: One) -> Saved {
        let text = one.found.title().to_owned();
        Saved { stays: text.len(), file: Some(one), ..Saved::with(text) }
    }

    /// `--new [TEXT]`, or from another program `--new --title TITLE [--at
    /// START] [--account ADDRESS] [--guest PERSON]…`, and what couldn't be used of it. None: it
    /// is another command.
    pub fn asked(args: &[String]) -> Option<Result<(Saved, Vec<String>), String>> {
        let [first, rest @ ..] = args else { return None };
        if first != "--new" {
            return None;
        }
        if !rest.first().is_some_and(|a| ["--title", "--at", "--account", "--guest"].contains(&&**a)) {
            return Some(Ok((Saved::with(rest.first().cloned().unwrap_or_default()), Vec::new())));
        }
        let (mut s, mut odd) = (Saved::default(), Vec::new());
        for pair in rest.chunks(2) {
            let [name, value] = pair else { return Some(Err(format!("{} needs something after it", pair[0]))) };
            match name.as_str() {
                "--title" => s.text = value.split_whitespace().collect::<Vec<_>>().join(" "),
                "--at" => match cli::start(value.trim()) {
                    Some(When::Date(d)) => s.given = Some((d.at(0, 0, 0, 0).to_string(), true)),
                    Some(at) => s.given = Some((at.moment(datebook_core::clock::now().time_zone()).datetime().to_string(), false)),
                    None => return Some(Err(format!("“{value}” isn’t a start: 2027-01-14T09:00:00+01:00, or 2027-01-14"))),
                },
                "--account" => s.account = Some(value.trim().to_owned()).filter(|a| !a.is_empty()),
                "--guest" => match someone(value) {
                    Some(g) if s.offers.iter().any(|o| o.0 == g.0) => {}
                    Some(g) => s.offers.push(g),
                    None => odd.push(value.clone()),
                },
                other => return Some(Err(format!("--new doesn’t know “{other}”"))),
            }
        }
        s.stays = s.text.len();
        Some(Ok((s, odd)))
    }
}

/// “Eva de Wit <eva@example.com>”, or the address alone.
fn someone(text: &str) -> Option<(String, String)> {
    let (name, address) = text.trim().strip_suffix('>').and_then(|t| t.rsplit_once('<')).unwrap_or(("", text));
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let address = address.trim().to_lowercase();
    typed::is_address(&address).then(|| (address, name.trim_matches('"').to_owned()))
}

/// How it is told from the main window's.
#[derive(Serialize, Deserialize)]
struct Kept {
    quick: Saved,
}

pub struct Quick {
    known: Known,
    line: Child<TextField>,
    read: Typed,
    /// Words that are to stay words.
    plain: Vec<String>,
    /// Without a typed time, it is then.
    from: DateTime,
    // What was set in a row, until something else is typed for it.
    when: Option<(When, When)>,
    calendar: Option<CalId>,
    place: Option<String>,
    guests: Vec<(String, String)>,
    /// The rooms that were chosen: account, address and name.
    booked: Vec<(String, String, String)>,
    /// Those that the event's account knows. None: not looked for yet.
    known_rooms: Option<(String, Rc<Vec<Room>>)>,
    heard: Heard,
    /// Which of a list Return takes.
    at: usize,
    /// Numbers the changes, until rooms are asked for.
    still: u64,
    kind: Kind,
    declines: Decline,
    field: Option<(Field, Child<TextField>)>,
    /// The event as it is now, and where.
    draft: Option<Draft>,
    shows: Option<Happening>,
    /// The line as it was read last, and at first.
    was: String,
    first: String,
    /// So much of it is a title from another program, and isn't read.
    stays: usize,
    /// When it is without a word about it, and whether that is a whole day.
    given: Option<(DateTime, bool)>,
    /// Who could be invited. Nobody is by this.
    offers: Vec<(String, String)>,
    /// The account it is for, when another program said so.
    account: Option<String>,
    /// The event of a calendar file, which this one begins as.
    file: Option<One>,
    /// What the event is as it stands now, and its days that are otherwise.
    /// None: it can't be so.
    event: Option<(Value, Vec<(Value, Parts)>)>,
    /// The main window, which shows it too.
    to: Option<Messenger<win::Msg>>,
    trouble: Option<SharedString>,
    times: Times,
    /// It is on its way, or there.
    made: bool,
    _ear: Ear,
}

static OPEN: Mutex<Option<WindowHandle<Quick>>> = Mutex::new(None);

/// One at a time: the one that is open comes forward. `child`: it was asked
/// for in the main window.
pub fn window(saved: Saved, to: Option<Messenger<win::Msg>>, child: bool) {
    let mut open = OPEN.lock().unwrap();
    if olo_kit::raise(open.as_ref()) {
        return;
    }
    let options = WindowOptions { fixed: true, ..WindowOptions::new(w("New Event"), WIDE, 60.0).dialog() };
    let options = if child { options.child() } else { options };
    *open = Some(open_window(options, move |cx| Quick::new(cx, saved, to)));
}

/// Another program asks for it. When the window is there already and nothing
/// was done in it yet, it is for this event now.
pub fn asked(saved: Saved, to: Option<Messenger<win::Msg>>) {
    let open = OPEN.lock().unwrap().as_ref().filter(|w| w.is_open()).map(WindowHandle::messenger);
    if let Some(w) = open.filter(|_| !saved.text.is_empty() || saved.given.is_some() || saved.file.is_some()) {
        w.send(Msg::Instead(Box::new(saved.clone())));
    }
    window(saved, to, false);
}

/// The window of the version this one replaced. False: there was none.
pub fn restore(state: &str, to: Option<Messenger<win::Msg>>) -> bool {
    let windows: Vec<String> = serde_json::from_str(state).unwrap_or_default();
    let Some(k) = windows.iter().find_map(|w| serde_json::from_str::<Kept>(w).ok()) else { return false };
    let child = to.is_some();
    window(k.quick, to, child);
    true
}

/// From the main window: on the day it is at.
pub fn open(v: &mut Main, text: &str, cx: &mut Cx<Main>) -> bool {
    if v.new_calendar(None).is_none() {
        v.begin(&v.now.clone(), &v.now.clone(), false, None, cx);
        return false;
    }
    v.close_card(cx);
    // (Another day than today has no “next half hour”.)
    let from = v.day.filter(|d| *d != v.today()).map(|d| d.at(9, 0, 0, 0));
    window(Saved { from: from.map(|f| f.to_string()), ..Saved::with(text.to_owned()) }, Some(cx.messenger()), true);
    true
}

/// Focus time, an absence or a place to work, from the main window.
pub fn open_kind(v: &mut Main, word: &str, cx: &mut Cx<Main>) -> bool {
    if v.new_status().is_none() {
        return false;
    }
    v.close_card(cx);
    let from = v.day.filter(|d| *d != v.today()).map(|d| d.at(9, 0, 0, 0));
    window(Saved { from: from.map(|f| f.to_string()), ..Saved::of(kind_of(word)) }, Some(cx.messenger()), true);
    true
}

/// The main window hears of the event that is typed.
pub fn typed(v: &mut Main, t: Told2Main, cx: &mut Cx<Main>) {
    match t {
        Told2Main::Shows(Some(_)) if v.plan.is_some() => {}
        Told2Main::Shows(Some(f)) => {
            let Some(h) = v.fresh(&f) else { return };
            let day = h.first_day();
            v.put_ghost(TYPED, h);
            v.here.now();
            if v.in_view(day) {
                v.rework(cx);
            } else {
                v.go(Some(day), cx);
            }
        }
        Told2Main::Shows(None) => {
            v.put_out(TYPED);
            v.rework_here(cx);
        }
        Told2Main::Open => v.go_open = true,
    }
}

impl Quick {
    fn new(cx: &mut Cx<Self>, saved: Saved, to: Option<Messenger<win::Msg>>) -> Quick {
        let Saved { text, plain, from, when, calendar, place, guests, rooms, kind, declines, first, stays, given, offers, account, file } = saved;
        let kind = kind_of(&kind);
        let line = text_field(cx, |f| f.name(w("New Event")).hint(hint(kind)).with_text(text.clone()));
        cx.subscribe(&line, |_: &mut Quick, e: &TextFieldEvent, cx| match e {
            TextFieldEvent::Changed => cx.send(Msg::Changed),
            TextFieldEvent::Entered => cx.send(Msg::Entered),
            _ => {}
        });
        line.update(cx, |f, cx| f.caret_to_end(cx));
        line.focus(cx);
        let me = cx.messenger();
        let ear = hub().listen(move |t| {
            if !matches!(t, Told::Sync) {
                me.send(Msg::Told);
            }
        });
        let known = Known::new(hub().book(), Settings::shared());
        let from = from.and_then(|f| f.parse().ok()).unwrap_or_else(|| typed::next_half(&known.now));
        let mut v = Quick {
            known,
            line,
            read: Typed::default(),
            plain,
            from,
            when: None,
            calendar: None,
            place: None,
            guests,
            booked: rooms,
            known_rooms: None,
            heard: Heard::default(),
            at: 0,
            still: 0,
            kind,
            declines: Decline::Nothing,
            field: None,
            draft: None,
            shows: None,
            first: first.unwrap_or_else(|| text.clone()),
            was: text,
            stays,
            given: None,
            offers,
            account,
            file,
            event: None,
            to,
            trouble: None,
            times: Times::default(),
            made: false,
            _ear: ear,
        };
        v.declines = declines.map_or_else(|| v.usual_declines(), |n| DECLINES[usize::from(n.min(2))]);
        v.give(given);
        v.reread(cx);
        // (After the line, which lets go of what was set for it.)
        if when.is_some() || calendar.is_some() || place.is_some() {
            v.when = when.and_then(|(a, b, all_day)| v.whens((a.parse().ok()?, b.parse().ok()?, all_day)));
            (v.calendar, v.place) = (calendar.and_then(|k| CalId::parse(&k)), place);
            v.work_out(cx);
        }
        v
    }

    /// When it is, as another program said.
    fn give(&mut self, given: Option<(String, bool)>) {
        self.given = given.and_then(|(at, all_day)| Some((at.parse().ok()?, all_day)));
        if let Some((at, all_day)) = self.given {
            self.from = if all_day { at.date().to_datetime(typed::next_half(&self.known.now).time()) } else { at };
        }
    }

    /// Another event in its place, unless something was done here already.
    fn instead(&mut self, s: Saved, cx: &mut Cx<Self>) {
        let set = self.when.is_some() || self.calendar.is_some() || self.place.is_some() || !self.guests.is_empty() || !self.booked.is_empty() || self.field.is_some() || self.kind != Kind::Ordinary;
        if set || self.made || self.line_text(cx) != self.first {
            return;
        }
        self.from = typed::next_half(&self.known.now);
        self.give(s.given);
        (self.stays, self.offers, self.account, self.file, self.plain) = (s.stays, s.offers, s.account, s.file, Vec::new());
        (self.was, self.first) = (s.text.clone(), s.text.clone());
        self.line.update(cx, |f, cx| {
            f.set_text(s.text, cx);
            f.caret_to_end(cx);
        });
        self.line.focus(cx);
        self.reread(cx);
    }

    fn whens(&self, (a, b, all_day): (DateTime, DateTime, bool)) -> Option<(When, When)> {
        let zone = self.known.now.time_zone();
        let of = |d: DateTime| if all_day { Some(When::Date(d.date())) } else { d.to_zoned(zone.clone()).ok().map(When::Zoned) };
        Some((of(a)?, of(b)?))
    }

    fn line_text(&self, cx: &Cx<Self>) -> String {
        self.line.read(cx).text().to_owned()
    }

    /// Reads the line again. What it newly says goes before what was set in
    /// a row.
    fn reread(&mut self, cx: &mut Cx<Self>) {
        let line = self.line_text(cx);
        self.plain.retain(|p| line.contains(p.as_str()));
        self.stays = typed::still(&self.was, &line, self.stays);
        self.was.clone_from(&line);
        let was = std::mem::replace(&mut self.read, self.known.read_after(&line, self.stays, &self.plain));
        let now = &self.read;
        if (was.at, was.minutes, was.until) != (now.at, now.minutes, now.until) {
            self.when = None;
        }
        if was.place != now.place {
            self.place = None;
        }
        if was.calendar != now.calendar {
            self.calendar = None;
        }
        let spans: Rc<Vec<Range<usize>>> = Rc::new(now.marks.iter().map(|m| m.span.clone()).collect());
        self.line.update(cx, |f, cx| {
            let colour = move |_: &str, p: &olo_theme::Palette| spans.iter().map(|s| (s.clone(), style::c(olo_theme::readable(p.control_highlight, p.document_background, 4.5)))).collect();
            f.set_colors(Some(Rc::new(colour)), cx);
        });
        self.work_out(cx);
    }

    fn work_out(&mut self, cx: &mut Cx<Self>) {
        self.trouble = None;
        let usual = self.known.usual();
        let of_file = self.file.as_ref().and_then(|f| files::shown(&f.found)).map(|h| (h.start.datetime(), h.end.datetime(), h.all_day));
        let given = self.given.map(|(at, all_day)| (at, if all_day { at.saturating_add(1.day()) } else { at.saturating_add(usual.minutes()) }, all_day));
        let given = of_file.or(given).and_then(|was| typed::given(&self.read, &self.was, was, usual, &self.known.context()));
        self.draft = self.known.draft(&self.read, self.from).map(|mut d| {
            if let Some((a, b)) = self.when.as_ref().or(given.as_ref()) {
                (d.start, d.end) = (a.clone(), b.clone());
                d.repeat = self.read.repeat.as_ref().and_then(|r| typed::rule(r, &d.start));
            }
            if let Some(c) = self.calendar.clone().or_else(|| self.own_calendar()) {
                d.calendar = c;
            }
            if let Some(f) = self.file.as_ref().map(|f| &f.found) {
                if d.place.is_empty() {
                    f.place().clone_into(&mut d.place);
                }
                d.notes = [f.notes(), &d.notes].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join("\n\n");
            }
            if let Some(p) = &self.place {
                d.place.clone_from(p);
            }
            for g in &self.guests {
                if !d.guests.iter().any(|x| x.0.eq_ignore_ascii_case(&g.0)) {
                    d.guests.push(g.clone());
                }
            }
            // (The name of a room that is booked isn't an address as well.)
            for (_, address, name) in self.booked.iter().filter(|r| *r.0 == *d.calendar.account) {
                let room = Room { address: address.clone(), name: name.clone(), times: 0 };
                if places::named(std::slice::from_ref(&room), &d.place).is_some() {
                    d.place.clear();
                }
                d.guests.push((address.clone(), name.clone()));
            }
            if self.kind != Kind::Ordinary {
                d.guests.clear();
                // (Without a time it is for the whole day, as people say it.)
                if self.read.at.is_none() && self.when.is_none() && self.given.is_none() && self.kind != Kind::Focus {
                    // (A row begins on its first day, which the rule says.)
                    let day = if d.repeat.is_some() { d.start.local().date() } else { self.from.date() };
                    (d.start, d.end) = (When::Date(day), When::Date(plus(day, 1)));
                }
                if let Some(home) = self.known.homes(Some(&d.calendar)).into_iter().next() {
                    d.calendar = home;
                }
                // (An absence has no place. What was typed stays readable.)
                if !status::takes(self.kind, "location") {
                    let place = std::mem::take(&mut d.place);
                    if self.kind == Kind::OutOfOffice && !place.is_empty() {
                        d.title = format!("{}, {place}", d.title);
                    }
                }
                match self.kind {
                    Kind::Place => d.title = words::work(&self.work()),
                    k if d.title.is_empty() => d.title = words::kind(k).unwrap_or_default().into(),
                    _ => {}
                }
            }
            d
        });
        self.event = None;
        if let Some(d) = &self.draft {
            let made = self.file.as_ref().map_or_else(|| Ok((self.event_of(d), Vec::new())), |f| f.found.made(d));
            match made {
                Ok(event) => self.event = Some(event),
                Err(no) => self.trouble = Some(acts::why(&no).into()),
            }
        }
        let event = |d: &Draft| self.event.as_ref().map_or_else(|| d.event(), |e| e.0.clone());
        self.shows = self.draft.as_ref().and_then(|d| self.known.happening(&d.calendar, &event(d)));
        if let Some(to) = self.to.as_ref().filter(|_| !self.made) {
            let f = self.draft.as_ref().map(|d| Box::new(Fresh { calendar: d.calendar.clone(), event: event(d), touched: true, sent: false }));
            to.send(win::Msg::Typed(Box::new(Told2Main::Shows(f))));
        }
        // (The calendar it goes in now has no rooms.)
        if self.home().is_none() && self.field.as_ref().is_some_and(|f| f.0 == Field::Room) {
            self.field = None;
            self.line.focus(cx);
        }
        self.ask(cx);
        self.ask_rooms(self.field.as_ref().is_some_and(|f| f.0 == Field::Room), cx);
        cx.invalidate();
    }

    /// Whose rooms the event can have. None: there are none for it.
    fn home(&self) -> Option<String> {
        let c = &self.draft.as_ref().filter(|_| self.kind == Kind::Ordinary)?.calendar;
        (change::is_google(c) && status::home(&self.known.book, &c.account).is_some()).then(|| c.account.to_string())
    }

    /// The rooms of that account. They are looked for once.
    fn rooms(&mut self) -> Rc<Vec<Room>> {
        let Some(home) = self.home() else { return Rc::default() };
        if self.known_rooms.as_ref().is_none_or(|k| k.0 != home) {
            let all = places::known(&self.known.book, &home, &self.known.now);
            self.known_rooms = Some((home, Rc::new(all)));
        }
        self.known_rooms.as_ref().map(|k| k.1.clone()).unwrap_or_default()
    }

    /// The room that the place is about, when it isn't booked.
    fn offered(&mut self) -> Option<Room> {
        let all = self.rooms();
        let d = self.draft.as_ref()?;
        let room = places::named(&all, &d.place)?;
        (!d.guests.iter().any(|g| g.0.eq_ignore_ascii_case(&room.address))).then(|| room.clone())
    }

    /// Asks when the rooms are taken that show, and those of an open list.
    fn ask_rooms(&mut self, now: bool, cx: &mut Cx<Self>) {
        let (all, offered) = (self.rooms(), self.offered());
        let (Some(home), Some(d), Some(h)) = (self.home(), &self.draft, &self.shows) else { return };
        let mut who: Vec<String> = d.guests.iter().filter(|g| places::is_room(&g.0)).map(|g| g.0.to_lowercase()).chain(offered.map(|r| r.address)).collect();
        if self.field.as_ref().is_some_and(|f| f.0 == Field::Room) {
            for r in all.iter().filter(|r| !who.contains(&r.address)).map(|r| r.address.clone()).collect::<Vec<_>>() {
                who.push(r);
            }
        }
        let q = Question { who, times: places::times(h, &h.event.repeat), ..Question::default() };
        if self.made || self.heard.has(&home, &q) {
            return;
        }
        if !now {
            self.still += 1;
            return cx.after(STILL, Msg::RoomsNow(self.still));
        }
        let Some(run) = self.heard.wants(&home, &q) else { return };
        cx.work(move || places::ask_from(&home, &q), move |r| Msg::Rooms(run, r));
        cx.after(win::LATE, Msg::RoomsLate(run));
    }

    /// The rooms under the field, for what is typed in it.
    fn listed(&self, text: &str) -> Vec<Room> {
        let (Some((_, all)), Some(d)) = (&self.known_rooms, &self.draft) else { return Vec::new() };
        rooms::offers(all, text, &self.heard, &d.guests.iter().map(|g| g.0.clone()).collect::<Vec<_>>()).into_iter().map(|r| r.0).collect()
    }

    /// Books a room with the event.
    fn book(&mut self, address: &str, cx: &mut Cx<Self>) {
        let all = self.rooms();
        let Some(home) = self.home().filter(|_| places::is_room(address)) else { return };
        if !self.booked.iter().any(|b| b.1.eq_ignore_ascii_case(address)) {
            let name = all.iter().find(|r| r.address.eq_ignore_ascii_case(address)).map(|r| r.name.clone()).unwrap_or_default();
            self.booked.push((home, address.to_lowercase(), name));
        }
        self.work_out(cx);
    }

    /// How many people it invites.
    fn invited(&self) -> usize {
        self.draft.as_ref().map_or(0, invited)
    }

    /// Asks when the guests are busy, for those it isn't known of yet.
    fn ask(&mut self, cx: &mut Cx<Self>) {
        // (A room that is only offered has its day in the strip too.)
        let offered = self.offered().map(|r| r.address);
        let Some((d, h)) = self.draft.as_ref().zip(self.shows.as_ref()).filter(|_| !self.made) else { return };
        let t = &mut self.times;
        if t.from.is_none_or(|f| !(0..DAYS).contains(&away(h.first_day(), f))) {
            // (With the days around it, so that another day is there at once.)
            let from = plus(win::week_of(h.first_day(), self.known.book.week_start()), -7);
            *t = Times { from: Some(from), run: t.run, ..Times::default() };
        }
        let missing: Vec<String> = d.guests.iter().map(|g| g.0.clone()).chain(offered).filter(|a| t.of(a).is_none()).collect();
        // (Nor is it asked again right after a server didn't say.)
        if missing.is_empty() || missing == t.asking {
            return;
        }
        // (The event's own account knows its colleagues best.)
        let mut accounts = self.known.book.askable();
        accounts.sort_by_key(|a| **a != *d.calendar.account);
        let (zone, from) = (self.known.now.time_zone(), t.from.unwrap_or_else(|| h.first_day()));
        let within = (seconds(&midnight(from, zone)), seconds(&midnight(plus(from, DAYS.into()), zone)));
        (t.run, t.late, t.trouble) = (t.run + 1, false, None);
        t.of = accounts.first().map(|a| keeper_name(a).to_owned()).unwrap_or_default();
        t.asking.clone_from(&missing);
        let run = t.run;
        let home = d.calendar.account.to_string();
        cx.work(move || people::ask_for(&home, &accounts, &missing, within, None), move |r| Msg::Times(run, Box::new(r)));
        cx.after(win::LATE, Msg::Late(run));
    }

    /// What a guest has at the time of the event, in a word and as a
    /// sentence when it has a name. None: that isn't known, or it is for
    /// whole days.
    fn has(&self, (address, name): &(String, String), h: &Happening) -> Option<(SharedString, Option<String>)> {
        let p = self.times.of(address).filter(|_| !h.all_day)?;
        if p.sees == Sees::Nothing {
            return Some((w("not shared"), None));
        }
        let (from, to) = (seconds(&h.start), seconds(&h.end).max(seconds(&h.start) + 1));
        let mut has = p.busy.iter().filter(|b| b.from < to && from < b.to).peekable();
        if has.peek().is_none() {
            return Some((w("free"), None));
        }
        let called = if name.is_empty() { address } else { name };
        Some((w("busy"), has.find(|b| !b.title.is_empty()).map(|b| say!("{} has “{}”", first_word(called), b.title))))
    }

    /// The guests' parts of the strip.
    fn lanes(&self, guests: &[(String, String)], (from, to): Span) -> Vec<Lane> {
        let t = &self.times;
        let lane = |(address, name): &(String, String)| {
            let known = t.of(address);
            let says = match known {
                Some(p) if p.sees == Sees::Nothing => Some(about(Some(p.sees))),
                Some(_) => None,
                None => Some(match &t.trouble {
                    Some(f) => unheard(f),
                    None if t.late => say!("Asking {}…", t.of),
                    None => String::new(),
                }),
            };
            let busy = known.map(|p| people::together(p.busy.iter().map(|b| (b.from.max(from), b.to.min(to))).collect())).unwrap_or_default();
            let name = if name.is_empty() { address } else { name };
            if places::is_room(address) {
                return Lane { name: places::parts(name).0.to_owned(), called: places::short(name).to_owned(), busy, says };
            }
            // (Two of one name have the rest of it too.)
            let first = first_word(name);
            let alone = guests.iter().filter(|g| first_word(&g.1).eq_ignore_ascii_case(first)).count() < 2;
            Lane { name: name.clone(), called: if alone { first } else { name }.to_owned(), busy, says }
        };
        // (With too many of them, those who share nothing go first.)
        let hides = |n: &usize| t.of(&guests[*n].0).is_some_and(|p| p.sees == Sees::Nothing);
        let mut on: Vec<usize> = (0..guests.len()).collect();
        on.sort_by_key(hides);
        on.truncate(LANES);
        on.sort_unstable();
        on.into_iter().map(|n| lane(&guests[n])).collect()
    }

    /// Who the file names beside the person, by what they are called here.
    fn in_file(&self) -> Vec<String> {
        let all = self.file.iter().flat_map(|f| &f.found.people).filter(|p| !self.known.is_mine(&p.0));
        all.map(|(address, name)| [self.known.name_of(address), name.clone()].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| address.clone())).collect()
    }

    /// The calendar of the account it is for. A name in the line goes before
    /// that.
    fn own_calendar(&self) -> Option<CalId> {
        self.account.as_ref().filter(|_| self.read.calendar.is_none()).and_then(|a| self.known.calendar_in(a))
    }

    /// The event of a draft, of the kind that was chosen.
    fn event_of(&self, d: &Draft) -> Value {
        let mut v = d.event();
        let words = if self.declines == Decline::Nothing { String::new() } else { words::declined_words(self.kind).into() };
        status::shape(&mut v, self.kind, &Guard { decline: self.declines, words, ..status::USUAL }, &self.work(), self.known.now.time_zone());
        v
    }

    fn work(&self) -> Work {
        let place = self.read.place.trim();
        if place.is_empty() { status::place(&self.read.title) } else { status::place(place) }
    }

    /// What the last one of this kind did with invitations.
    fn usual_declines(&self) -> Decline {
        self.known.settings.declines.get(word_of(self.kind)).map_or(Decline::Nothing, |n| DECLINES[usize::from(*n).min(2)])
    }

    /// Something is typed, or it needs no words.
    fn ready(&self, cx: &Cx<Self>) -> bool {
        self.event.is_some() && !self.made && self.no_guests().is_none() && self.shows.as_ref().is_none_or(|h| status::fits(&h.event)) && (self.kind == Kind::Place || !self.line_text(cx).trim().is_empty())
    }

    /// Why the guests can't be invited from the calendar it goes in.
    fn no_guests(&self) -> Option<String> {
        self.draft.as_ref().filter(|d| invited(d) > 0).and_then(|d| acts::no_guests(&self.known.book, &d.calendar))
    }

    fn become_kind(&mut self, kind: Kind, cx: &mut Cx<Self>) {
        self.kind = kind;
        self.declines = self.usual_declines();
        self.line.update(cx, |f, cx| f.set_hint(hint(kind), cx));
        self.work_out(cx);
        self.line.focus(cx);
    }

    /// Adds the event. With guests, `mail` says whether they hear of it.
    fn add(&mut self, mail: Mail, open: bool, cx: &mut Cx<Self>) {
        self.keep(cx);
        let ready = self.ready(cx);
        // (A server that mails by itself does so, whatever it is told.)
        let quiet = |d: &Draft| mail == Mail::Nobody && invited(d) > 0 && acts::mailer(&d.calendar).is_some();
        let Some(d) = self.draft.as_ref().filter(|d| ready && !quiet(d)) else { return };
        let Some((event, days)) = &self.event else { return };
        let act = step(d, event, days, mail);
        let start = self.shows.as_ref().map(|h| h.start.timestamp().as_second());
        self.made = true;
        if self.kind == Kind::Ordinary {
            // (The mail chose it, not the person: their next event goes where
            // theirs went.)
            let all = self.calendar.is_some() || self.own_calendar().is_none();
            remember(&self.known, &d.calendar, all);
        } else if status::guards(self.kind) && self.declines != self.usual_declines() {
            let mut s = Settings::shared();
            s.declines.insert(word_of(self.kind).into(), DECLINES.iter().position(|d| *d == self.declines).unwrap_or(0) as u8);
            s.save();
        }
        if open && let Some(to) = &self.to {
            to.send(win::Msg::Typed(Box::new(Told2Main::Open)));
        }
        let (me, to) = (cx.messenger(), self.to.clone());
        hub().act(
            move |_| Ok(act),
            move |done| {
                // (The main window can take it back.)
                if let (Some(to), Ok(done)) = (&to, &done) {
                    to.send(win::Msg::Acted(Box::new(Acted::new("New Event", TYPED, start, Purpose::Do, Ok(done.clone())))));
                }
                me.send(Msg::Made(Box::new((done, open))));
            },
        );
    }

    // The rows.

    fn edit(&mut self, k: Field, cx: &mut Cx<Self>) {
        self.keep(cx);
        if k == Field::Room && self.home().is_none() {
            return;
        }
        let (name, hint, text) = match k {
            Field::When => (w("When"), w("fri 9-10:30 or for 2 hours"), String::new()),
            Field::Place => (w("Place"), w("A room, an address or a link"), self.draft.as_ref().map(|d| d.place.clone()).unwrap_or_default()),
            Field::Room => (w("Room"), w("A room, or its address"), String::new()),
            Field::Guests => (w("Guest"), w("A name or a mail address"), String::new()),
        };
        let f = text_field(cx, |f| f.name(name).hint(hint).with_text(text));
        cx.subscribe(&f, |v: &mut Quick, e: &TextFieldEvent, cx| {
            if matches!(e, TextFieldEvent::Changed) {
                v.at = 0;
                cx.invalidate();
            }
        });
        f.update(cx, |f, cx| f.caret_to_end(cx));
        f.focus(cx);
        (self.field, self.at) = (Some((k, f)), 0);
        if k == Field::Room {
            self.heard.renew();
            self.ask_rooms(true, cx);
        }
        cx.invalidate();
    }

    /// Return in a row's field: it closes when it could be read.
    fn taken(&mut self, cx: &mut Cx<Self>) {
        let Some((k, f)) = &self.field else { return };
        let text = f.read(cx).text().trim().to_owned();
        if *k == Field::Room {
            let picked = self.listed(&text).into_iter().nth(self.at).map(|r| r.address).or_else(|| Some(text.clone()).filter(|t| places::is_room(t)));
            if picked.is_none() && !text.is_empty() {
                return;
            }
            self.field = None;
            if let Some(address) = picked {
                self.book(&address, cx);
            }
            self.line.focus(cx);
            return cx.invalidate();
        }
        if text.is_empty() || *k == Field::Place || *k == Field::When && self.reads(&text).is_some() || *k == Field::Guests && self.guest(&text).is_some() {
            self.keep(cx);
            self.line.focus(cx);
        }
    }

    fn reads(&self, text: &str) -> Option<(When, When)> {
        let h = self.shows.as_ref()?;
        self.whens(typed::moved(text, (h.start.datetime(), h.end.datetime(), h.all_day), self.known.usual(), &self.known.context())?)
    }

    fn guest(&self, text: &str) -> Option<(String, String)> {
        typed::matching(&self.known.people, text).next().map(|p| (p.address.clone(), p.name.clone())).or_else(|| typed::is_address(text).then(|| (text.to_lowercase(), String::new())))
    }

    /// Keeps what the open field says, and closes it.
    fn keep(&mut self, cx: &mut Cx<Self>) {
        let Some((k, f)) = self.field.take() else { return };
        let text = f.read(cx).text().trim().to_owned();
        match k {
            Field::When if !text.is_empty() => self.when = self.reads(&text).or(self.when.take()),
            Field::Place => self.place = Some(text),
            Field::Room if places::is_room(&text) => return self.book(&text, cx),
            // (The address of a room, among the guests.)
            Field::Guests if places::is_room(&text) => return self.book(&text, cx),
            Field::Guests if !text.is_empty() => {
                if let Some(g) = self.guest(&text) {
                    self.guests.push(g);
                }
            }
            _ => {}
        }
        self.work_out(cx);
    }

    fn kinds(&self) -> Menu {
        let mut menu = Menu::new(w("Kind")).item(w("Event"), "kind:event").checked(self.kind == Kind::Ordinary).separator();
        for (word, k) in &KINDS[1..] {
            menu = menu.item(words::kind(*k).unwrap_or_default(), format!("kind:{word}")).checked(self.kind == *k);
        }
        menu
    }

    fn answers(&self) -> Menu {
        DECLINES.iter().enumerate().fold(Menu::new(w("Invitations")), |m, (n, d)| m.item(words::declines(*d), format!("declines:{n}")).checked(self.declines == *d))
    }

    /// The menu under a row.
    fn menu(&self, which: &str) -> Option<Menu> {
        match which {
            "calendars" => Some(self.calendars()),
            "kinds" => Some(self.kinds()),
            "answers" => Some(self.answers()),
            _ => None,
        }
    }

    fn calendars(&self) -> Menu {
        let homes = (self.kind != Kind::Ordinary).then(|| self.known.homes(None));
        let now = self.draft.as_ref().map(|d| &d.calendar);
        let mode = Mode::read(self.known.book.meta.get(READ_ONLY).map(String::as_str));
        let mut menu = Menu::new(w("Calendar"));
        for a in &self.known.book.accounts {
            let of: Vec<_> = self.known.book.of(&a.account.address).into_iter().filter(|c| c.access >= Access::Write && acts::takes(&mode, c) && homes.as_ref().is_none_or(|h| h.contains(&c.id))).collect();
            if !of.is_empty() {
                menu = menu.heading(a.name.clone());
            }
            for c in of {
                let name = if c.name.is_empty() { w("Main calendar").to_string() } else { c.name.clone() };
                menu = menu.item(name, format!("into:{}", c.id.key())).swatch(colour_of(c.colour)).checked(now == Some(&c.id));
            }
        }
        menu
    }

    fn act(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        let (name, rest) = command.split_once(':').unwrap_or((command, ""));
        match name {
            "close" | "cancel" => cx.close_window(),
            "add" => self.add(Mail::All, rest == "open", cx),
            "add-quietly" => self.add(Mail::Nobody, false, cx),
            "when" => self.edit(Field::When, cx),
            "place" => self.edit(Field::Place, cx),
            "guests" => self.edit(Field::Guests, cx),
            "room" => self.edit(Field::Room, cx),
            "book" => self.book(rest, cx),
            "unbook" => {
                self.booked.retain(|b| b.1 != rest);
                self.work_out(cx);
            }
            // (The one of a file that is there already.)
            "there" => match self.file.as_ref().and_then(|f| f.there.as_ref()) {
                Some((key, ..)) => crate::service::show(key, None),
                None => return false,
            },
            "kind" => self.become_kind(kind_of(rest), cx),
            "declines" => {
                self.declines = DECLINES[rest.parse::<usize>().unwrap_or(0).min(2)];
                self.work_out(cx);
            }
            "into" => {
                self.calendar = CalId::parse(rest);
                self.work_out(cx);
            }
            // (One, or all that are offered.)
            "invite" => {
                for one in rest.split(',') {
                    if places::is_room(one) {
                        self.book(one, cx);
                        continue;
                    }
                    let offered = self.offers.iter().position(|o| o.0 == one).map(|n| self.offers.remove(n));
                    let named = offered.map(|(a, n)| (a.clone(), Some(self.known.name_of(&a)).filter(|k| !k.is_empty()).unwrap_or(n)));
                    self.guests.extend(named.or_else(|| self.guest(one)));
                }
                self.work_out(cx);
            }
            "leave-out" => {
                self.guests.retain(|g| g.0 != rest);
                self.work_out(cx);
            }
            _ => return false,
        }
        true
    }
}

/// The new event, with its days that are otherwise.
fn step(d: &Draft, event: &Value, days: &[(Value, Parts)], mail: Mail) -> Act {
    datebook_core::files::act([(event, days)], &d.calendar, (invited(d) > 0).then_some(mail))
}

/// How many people an event invites. A room isn't one.
fn invited(d: &Draft) -> usize {
    d.guests.iter().filter(|g| !places::is_room(&g.0)).count()
}

/// No more than three names, or two and how many more.
fn shorter(mut names: Vec<String>) -> Vec<String> {
    if names.len() > 3 {
        let more = names.split_off(2).len();
        names.push(count(more, "1 more", "{n} more"));
    }
    names
}

/// What the empty line shows.
fn hint(kind: Kind) -> SharedString {
    match kind {
        Kind::Focus => w("Focus time fri 10-12"),
        Kind::OutOfOffice => w("Out of office mon to wed"),
        Kind::Place => w("home tomorrow, or office every monday"),
        _ => w("Lunch with Mona thu 12:30 at De Kas"),
    }
}

/// The next new event goes to this calendar too: any, or one that is for
/// this account.
pub fn remember(k: &Known, c: &CalId, all: bool) {
    let mut s = Settings::shared();
    let key = c.key();
    let into = || all.then(|| k.sets.now.clone()).into_iter().chain([c.account.to_string()]);
    if into().any(|x| s.new_in.get(&x) != Some(&key)) {
        for x in into() {
            s.new_in.insert(x, key.clone());
        }
        s.save();
    }
}

/// What stands before a row's words.
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Mark(Mark),
    Disc(Rgb),
}

struct Row {
    id: String,
    label: SharedString,
    sign: Sign,
    value: String,
    /// More of it, in quiet words.
    more: String,
    /// The value makes room for those.
    keeps: bool,
    /// They begin after this much at least, so that those of rows under each
    /// other stand in line.
    after: f32,
    /// The value is an offer, not a fact.
    link: bool,
    /// The value says that there is none.
    empty: bool,
    command: String,
    /// A cross at its end does this.
    cross: Option<String>,
}

impl Row {
    fn new(id: &str, label: SharedString, sign: Mark, value: impl Into<String>, command: impl Into<String>) -> Row {
        Row { id: id.into(), label, sign: Sign::Mark(sign), value: value.into(), more: String::new(), keeps: false, after: 0.0, link: false, empty: false, command: command.into(), cross: None }
    }

    fn view(self, cx: &mut Cx<Quick>) -> Element {
        let Row { id, label, sign, value, more, keeps, after, link, empty, command, cross } = self;
        let said = if label.is_empty() { value.clone() } else { format!("{label}: {value}") };
        let sign_key = match sign {
            Sign::Mark(k) => format!("{k:?}"),
            Sign::Disc(c) => format!("{c:?}"),
        };
        let shown = more.clone();
        let look = style::key((&*label, &sign_key, &value, &more, after.to_bits(), link, empty, cross.is_some()));
        let live = !command.is_empty();
        let has_cross = cross.is_some();
        let row = control(format!("row-{id}"), INNER, ROW, move |g, b, s| {
            let p = theme::palette();
            let ground = p.panel_background;
            let quiet = style::secondary_text(&p);
            let cy = b.center().y;
            let level = marks::level(g, cy, style::PLAIN_SIZE);
            style::label(g, b.left(), cy, style::Align::Left, label.clone(), style::PLAIN_SIZE, marks::plain(), quiet);
            let at = point(b.left() + px(labels() + SIGN / 2.0), level);
            match sign {
                Sign::Mark(k) => marks::mark(g, k, at, if empty { quiet } else { style::c(p.panel_text) }),
                Sign::Disc(c) => marks::disc(g, at, 9.0, style::c(draw::colour(c, ground))),
            }
            let accent = style::c(olo_theme::readable(p.control_highlight, ground, 4.5));
            let ink = match () {
                () if link => accent,
                () if empty => quiet,
                () => style::c(p.panel_text),
            };
            let x = b.left() + px(values_at());
            let end = b.right() - px(if has_cross { 22.0 } else { 0.0 });
            let kept = if keeps { px(style::text_width_app(&more, style::PLAIN_SIZE, &marks::plain()).ceil() + 6.0) } else { px(0.0) };
            let at = style::label_fit(g, x, cy, style::Align::Left, value.clone(), style::PLAIN_SIZE, marks::plain(), ink, end - x - kept);
            if live && (s.hovered || s.focused) {
                style::hline(g, at.left(), at.right(), at.bottom(), ink);
            }
            let x = at.right().max(x + px(after).min(end - x - kept)) + px(5.0);
            if !more.is_empty() && end - x > px(20.0) {
                style::label_fit(g, x, cy, style::Align::Left, more.clone(), style::PLAIN_SIZE, marks::plain(), quiet, end - x);
            }
            if has_cross && s.hovered {
                marks::mark(g, Mark::Cross, point(b.right() - px(8.0), level), style::c(p.panel_text));
            }
        })
        .look(look)
        .agent_value("Button", said, shown);
        if !live && cross.is_none() {
            return row.into_element();
        }
        row.focusable()
            .on_click(cx.listener(move |v: &mut Quick, e: &ClickEvent, cx| {
                let b = cx.listener_bounds();
                match &cross {
                    Some(c) if e.position().x > b.right() - px(22.0) => _ = v.act(c, cx),
                    _ if v.menu(&command).is_some() => {
                        let menu = v.menu(&command).unwrap_or_else(|| Menu::new(""));
                        let at = Bounds { origin: point(b.left() + px(values_at() - 6.0), b.top()), size: size(px(200.0), b.size.height) };
                        let view = cx.view_ref();
                        olo_kit::menu::context_menu(cx, menu, point(at.left(), at.bottom()), move |c, cx| {
                            let c = c.to_owned();
                            view.update(cx, move |v: &mut Quick, cx| _ = v.act(&c, cx));
                        });
                    }
                    _ => _ = v.act(&command, cx),
                }
            }))
            .into_element()
    }
}

/// The day of the event, with everything in it, and under it the same day of
/// each guest. `guests`: how many there are.
fn strip(all: Vec<Happening>, mine: Happening, lanes: Vec<Lane>, guests: usize) -> Element {
    let hour = |z: &Zoned| f32::from(z.hour()) + f32::from(z.minute()) / 60.0;
    let day = mine.first_day();
    let part = move |start: &Zoned, end: &Zoned| (if start.date() < day { 0.0 } else { hour(start) }, if end.date() > day { 24.0 } else { hour(end) });
    let zone = mine.start.time_zone().clone();
    let theirs: Vec<Vec<(f32, f32)>> = lanes.iter().map(|l| l.busy.iter().map(|s| part(&moment(s.0, &zone), &moment(s.1, &zone))).collect()).collect();
    let own = all.iter().chain([&mine]).filter(|h| !h.all_day).map(|h| part(&h.start, &h.end));
    // (Eight to ten at night, and more when there is something. What someone
    // else has all night isn't worth that.)
    let hours: Vec<(f32, f32)> = own.chain(theirs.iter().flatten().copied().filter(|(a, z)| *a > 0.0 && *z < 24.0)).collect();
    let from = hours.iter().map(|h| h.0.floor()).fold(8.0_f32, f32::min);
    let to = hours.iter().map(|h| h.1.ceil()).fold(22.0_f32, f32::max);
    let key = style::key((
        all.iter().chain([&mine]).map(|h| (h.start.timestamp().as_second(), h.end.timestamp().as_second(), h.colours.first().copied())).collect::<Vec<_>>(),
        mine.all_day,
        lanes.iter().map(|l| (&l.called, &l.busy, &l.says)).collect::<Vec<_>>(),
        guests,
    ));
    let high = STRIP + LANE * lanes.len() as f32;
    canvas(move |g, b| {
        let p = theme::palette();
        let quiet = style::secondary_text(&p);
        // (With guests each part has a name before it, where the rows have theirs.)
        let left = if lanes.is_empty() { 0.0 } else { labels() };
        let r = style::snap(g, Bounds { origin: point(b.left() + px(left), b.top()), size: size(b.size.width - px(left), px(high)) });
        let line = px(marks::whole(g, 1.0));
        g.paint_quad(olo_kit::fill(r, style::c(p.document_background)).corner_radii(px(3.0)).border_widths(line).border_color(marks::line(&p)));
        let inside = Bounds { origin: point(r.left() + line, r.top() + line), size: size(r.size.width - line * 2.0, r.size.height - line * 2.0) };
        let x = |h: f32| inside.left() + inside.size.width * ((h - from) / (to - from)).clamp(0.0, 1.0);
        let tops: Vec<_> = (0..=lanes.len()).map(|n| style::snap(g, Bounds { origin: point(inside.left(), r.top() + px(STRIP + LANE * n as f32)), size: size(px(1.0), px(1.0)) }).top()).collect();
        let lane = |n: usize| Bounds::from_corners(point(inside.left(), tops[n]), point(inside.right(), if n + 1 == lanes.len() { inside.bottom() } else { tops[n + 1] }));
        // (Where nothing is known it doesn't look free.)
        for (n, _) in lanes.iter().enumerate().filter(|(_, l)| l.says.is_some()) {
            g.paint_quad(olo_kit::fill(lane(n), style::c(p.panel_background)));
        }
        let new = draw::colour(mine.colours.first().copied().unwrap_or([128; 3]), p.document_background);
        let (a, z) = if mine.all_day { (from, to) } else { part(&mine.start, &mine.end) };
        let band = (x(a) + line, if mine.all_day { x(z) - line } else { x(z).max(x(a) + line + px(3.0)) });
        for (n, _) in lanes.iter().enumerate().filter(|(_, l)| l.says.is_none() && !mine.all_day) {
            let r = lane(n);
            let r = Bounds::from_corners(point(band.0, r.top()), point(band.1, r.bottom()));
            g.paint_quad(olo_kit::fill(style::snap(g, r), style::c(olo_theme::mix(p.document_background, new, 0.35))));
        }
        let step = if to - from > 16.0 { 4 } else { 2 };
        for h in (0..=24).step_by(step).filter(|h| (*h as f32) > from && (*h as f32) < to) {
            style::vline(g, x(h as f32), inside.top(), inside.bottom(), marks::rule(&p));
            let named = words::hour(jiff::civil::Time::constant(h as i8 % 24, 0, 0, 0));
            style::label(g, x(h as f32), r.bottom() + px(8.0), style::Align::Center, named, style::DETAIL_SIZE, marks::plain(), quiet);
        }
        for h in all.iter().filter(|h| !h.all_day) {
            let (a, z) = part(&h.start, &h.end);
            let own = draw::colour(h.colours.first().copied().unwrap_or([128; 3]), p.document_background);
            // (A whole day is a line over the day, which stays to be seen.)
            let (top, bottom) = if mine.all_day { (9.0, 4.0) } else { (4.0, 4.0) };
            let left = x(a) + line;
            let r = Bounds::from_corners(point(left, r.top() + px(top)), point(x(z).max(left + px(3.0)), r.top() + px(STRIP - bottom)));
            g.paint_quad(olo_kit::fill(style::snap(g, r), style::c(olo_theme::mix(p.document_background, own, 0.35))).corner_radii(px(2.0)));
        }
        let (top, bottom) = if mine.all_day { (3.0, STRIP - 7.0) } else { (2.0, 2.0) };
        let r_new = Bounds::from_corners(point(band.0, r.top() + px(top)), point(band.1, r.top() + px(STRIP - bottom)));
        g.paint_quad(olo_kit::fill(style::snap(g, r_new), style::c(new)).corner_radii(px(2.0)));

        let names = |g: &mut olo_kit::Painter, cy, name: SharedString| style::label_fit(g, b.left(), cy, style::Align::Left, name, style::PLAIN_SIZE, marks::plain(), quiet, px(labels() - 8.0));
        let said = say!("{}: {}", words::capital(&words::weekday_long(day)), count(all.len(), "1 event", "{n} events"));
        let whole = Bounds { origin: r.origin, size: size(r.size.width, px(STRIP)) };
        g.agent(agent::Node { role: "Label", name: Some(said.into()), bounds: whole, enabled: true, ..Default::default() });
        if !lanes.is_empty() {
            names(g, whole.center().y, w("You"));
        }
        for (n, l) in lanes.iter().enumerate() {
            let r = lane(n);
            style::hline(g, inside.left(), inside.right(), r.top(), marks::rule(&p));
            names(g, r.center().y, l.called.clone().into());
            let grey = olo_theme::mix(p.document_background, draw::colour(GREY, p.document_background), 0.5);
            for (a, z) in theirs[n].iter().filter(|(a, z)| *z > from && *a < to) {
                let left = x(*a) + line;
                let r = Bounds::from_corners(point(left, r.top() + px(4.0)), point(x(*z).max(left + px(3.0)), r.bottom() - px(3.0)));
                g.paint_quad(olo_kit::fill(style::snap(g, r), style::c(grey)).corner_radii(px(2.0)));
            }
            if let Some(says) = l.says.as_ref().filter(|s| !s.is_empty()) {
                // (On one line with the name, which is larger.)
                let cy = r.center().y;
                let cy = cy + (style::baseline_at(g, cy, style::PLAIN_SIZE) - style::baseline_at(g, cy, style::DETAIL_SIZE));
                style::label_fit(g, inside.left() + px(6.0), cy, style::Align::Left, says.clone(), style::DETAIL_SIZE, marks::plain(), quiet, inside.size.width - px(12.0));
            }
            let times: Vec<String> = l.busy.iter().map(|s| say!("{} to {}", words::time(moment(s.0, &zone).time()), words::time(moment(s.1, &zone).time()))).collect();
            let has = l.says.clone().unwrap_or_else(|| if times.is_empty() { w("free").into() } else { words::commas(&times) });
            g.agent(agent::Node { role: "Label", name: Some(say!("{}: {}", l.name, has).into()), bounds: r, enabled: true, ..Default::default() });
        }
        if guests > lanes.len() && !lanes.is_empty() {
            names(g, r.bottom() + px(8.0), count(guests - lanes.len(), "1 more", "{n} more").into());
        }
    })
    .paint_key(key)
    .w_full()
    .h(px(high + 16.0))
    .flex_shrink_0()
}

fn moment(t: i64, zone: &TimeZone) -> Zoned {
    jiff::Timestamp::from_second(t).unwrap_or_default().to_zoned(zone.clone())
}

impl View for Quick {
    type Message = Msg;

    fn message(&mut self, message: Msg, cx: &mut Cx<Self>) {
        match message {
            Msg::Told => {
                self.known = Known::new(hub().book(), Settings::shared());
                self.known_rooms = None;
                if self.times.trouble.is_some() {
                    self.times.asking.clear();
                }
                self.reread(cx);
            }
            Msg::Changed => self.reread(cx),
            Msg::Entered => self.add(Mail::All, false, cx),
            Msg::Instead(s) => self.instead(*s, cx),
            Msg::Times(run, said) if run == self.times.run => {
                match *said {
                    Ok(new) => {
                        self.times.asking.clear();
                        self.times.people.extend(new);
                    }
                    Err(f) => self.times.trouble = Some(f),
                }
                cx.invalidate();
            }
            Msg::Late(run) if run == self.times.run && !self.times.asking.is_empty() => {
                self.times.late = true;
                cx.invalidate();
            }
            Msg::Times(..) | Msg::Late(_) => {}
            Msg::Rooms(run, said) => {
                // (The marked one stays marked, wherever it stands now.)
                let text = self.field.as_ref().map(|f| f.1.read(cx).text().trim().to_owned()).unwrap_or_default();
                let was = self.listed(&text).into_iter().nth(self.at).filter(|_| self.at > 0);
                if self.heard.heard(run, said) {
                    self.at = was.and_then(|w| self.listed(&text).iter().position(|r| r.address == w.address)).unwrap_or(0);
                    cx.invalidate();
                }
            }
            Msg::RoomsLate(run) => {
                if self.heard.is_late(run) {
                    cx.invalidate();
                }
            }
            Msg::RoomsNow(n) => {
                if n == self.still {
                    self.ask_rooms(true, cx);
                }
            }
            Msg::Made(m) => {
                let (done, open) = *m;
                match done {
                    Ok(_) => {
                        // (Without a main window, one opens with the event.)
                        if let Some(h) = self.shows.as_ref().filter(|_| open && self.to.is_none()) {
                            crate::service::show(&h.key(), None);
                        }
                        cx.close_window();
                    }
                    Err(no) => {
                        self.made = false;
                        self.trouble = Some(acts::why(&no).into());
                        cx.invalidate();
                    }
                }
            }
        }
    }

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        self.act(command, cx)
    }

    fn save_state(&mut self, cx: &mut Cx<Self>) -> Option<String> {
        self.keep(cx);
        let h = self.shows.as_ref().filter(|_| self.when.is_some());
        let quick = Saved {
            text: self.line_text(cx),
            plain: self.plain.clone(),
            from: Some(self.from.to_string()),
            when: h.map(|h| (h.start.datetime().to_string(), h.end.datetime().to_string(), h.all_day)),
            calendar: self.calendar.as_ref().map(CalId::key),
            place: self.place.clone(),
            guests: self.guests.clone(),
            rooms: self.booked.clone(),
            kind: word_of(self.kind).into(),
            declines: DECLINES.iter().position(|d| *d == self.declines).map(|n| n as u8),
            first: Some(self.first.clone()),
            stays: self.stays,
            given: self.given.map(|(at, all_day)| (at.to_string(), all_day)),
            offers: self.offers.clone(),
            account: self.account.clone(),
            file: self.file.clone(),
        };
        (!self.made).then(|| serde_json::to_string(&Kept { quick }).ok()).flatten()
    }

    fn window_closing(&mut self, _: &mut Cx<Self>) {
        if let Some(to) = self.to.as_ref().filter(|_| !self.made) {
            to.send(win::Msg::Typed(Box::new(Told2Main::Shows(None))));
        }
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let p = theme::palette();
        let mut col = div().w_full().p(px(m::WINDOW_INSET)).flex().flex_col().on_key_down(cx.listener(|v: &mut Quick, e: &KeyDownEvent, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
                if v.field.take().is_some() {
                    v.line.focus(cx);
                    cx.invalidate();
                } else {
                    cx.close_window();
                }
            }
        }));
        let line = div()
            .w_full()
            .capture_key_down(cx.listener(|v: &mut Quick, e: &KeyDownEvent, cx| {
                if e.keystroke.key == "enter" && e.keystroke.modifiers.platform {
                    cx.stop_propagation();
                    v.add(Mail::All, true, cx);
                }
            }))
            // (A click on a word that was read makes it ordinary text.)
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v: &mut Quick, _: &MouseUpEvent, cx| {
                    let (text, caret) = (v.line_text(cx), v.line.read(cx).selection());
                    let on = v.read.marks.iter().find(|m| caret.is_empty() && m.span.start < caret.start && caret.start < m.span.end);
                    if let Some(word) = on.and_then(|m| text.get(m.span.clone())) {
                        v.plain.push(word.to_owned());
                        v.reread(cx);
                    }
                }),
            )
            .child(TextControl::new(cx, &self.line).width(INNER));
        col = col.child(line);

        let mut rows: Vec<Element> = Vec::new();
        let offered = self.offered();
        let open = self.field.as_ref().map(|f| f.0);
        let field = |v: &Quick, label: SharedString, mark: Mark, cx: &mut Cx<Quick>| -> Element {
            let Some((k, f)) = &v.field else { return div().into_element() };
            let text = f.read(cx).text().trim().to_owned();
            let (said, bad): (Option<SharedString>, bool) = match k {
                Field::When => match v.reads(&text) {
                    Some((a, b)) => {
                        let mut d = Draft::new(CalId::new("", ""), a, b);
                        d.title = "x".into();
                        (v.known.happening(&d.calendar, &d.event()).map(|h| words::when(&h, v.known.now.date()).into()), false)
                    }
                    None if text.is_empty() => (None, false),
                    None => (Some(w("That isn’t a time Datebook knows.")), true),
                },
                Field::Guests if places::is_room(&text) => (Some(say!("Book {}", text).into()), false),
                Field::Guests => match v.guest(&text) {
                    Some((a, n)) if !text.is_empty() => (Some(say!("Return invites {}", if n.is_empty() { a } else { format!("{n}, {a}") }).into()), false),
                    _ => (None, false),
                },
                Field::Place | Field::Room => (None, false),
            };
            let left = cx.listener(|v: &mut Quick, on: &bool, cx| {
                if !on {
                    v.keep(cx);
                }
            });
            let p = theme::palette();
            // (In the field's own box, so that both round in the same way.)
            let names = canvas(move |g, b| {
                let p = theme::palette();
                let cy = b.center().y;
                style::label(g, b.left(), cy, style::Align::Left, label.clone(), style::PLAIN_SIZE, marks::plain(), style::secondary_text(&p));
                marks::mark(g, mark, point(b.left() + px(labels() + SIGN / 2.0), marks::level(g, cy, style::PLAIN_SIZE)), style::c(p.panel_text));
            })
            .paint_key(style::key(mark))
            .absolute()
            .inset_0();
            // (Before the default button has it: Return here closes the
            // field, and adds nothing yet.)
            let taken = cx.listener(|v: &mut Quick, e: &KeyDownEvent, cx| {
                let by: isize = match e.keystroke.key.as_str() {
                    "enter" => {
                        cx.stop_propagation();
                        return v.taken(cx);
                    }
                    "up" => -1,
                    "down" => 1,
                    _ => return,
                };
                let Some(text) = v.field.as_ref().filter(|f| f.0 == Field::Room).map(|f| f.1.read(cx).text().trim().to_owned()) else { return };
                let n = v.listed(&text).len();
                if n > 0 {
                    v.at = (v.at as isize + by).clamp(0, n as isize - 1) as usize;
                    cx.stop_propagation();
                    cx.invalidate();
                }
            });
            let field = div().absolute().left(px(values_at() - 6.0)).right(px(0.0)).top(px(0.0)).bottom(px(0.0)).capture_key_down(taken).on_focus_changed(left).child(TextControl::new(cx, f).width(INNER - values_at() + 6.0).error(bad));
            // (The rooms are a list right under it, without a gap.)
            let under = if *k == Field::Room { 0.0 } else { 1.0 };
            let mut whole = div().w_full().flex_shrink_0().pt(px(1.0)).pb(px(under)).flex().flex_col().child(div().relative().w_full().h(px(m::CONTROL_HEIGHT)).child(names).child(field));
            if let Some(said) = said {
                let line = StringView::new(said).small(true).cut(true);
                whole = whole.child(div().h(px(18.0)).pl(px(values_at())).flex().items_center().child(if bad { line.color(style::c(p.hue_text(Hue::Red))) } else { line.dim(true) }));
            }
            whole.into_element()
        };
        if let (Some(d), Some(h)) = (&self.draft, &self.shows) {
            let special = self.kind != Kind::Ordinary;
            let has = !self.known.homes(None).is_empty();
            if special {
                rows.push(Row::new("kind", w("Kind"), crate::draw::sign(h).unwrap_or(Mark::Day), words::kind(self.kind).unwrap_or_default(), "kinds").view(cx));
            } else if let Some(k) = status::called(&d.title).filter(|_| has && self.file.is_none()) {
                let sign = match k {
                    Kind::Focus => Mark::Focus,
                    Kind::OutOfOffice => Mark::Away,
                    _ => Mark::Home,
                };
                let said = match k {
                    Kind::Focus => w("Make it focus time"),
                    Kind::OutOfOffice => w("Make it out of office"),
                    _ => w("Make it a working location"),
                };
                rows.push(Row { link: true, ..Row::new("kind", w("Kind"), sign, said, format!("kind:{}", word_of(k))) }.view(cx));
            }
            if let Some((_, when, _)) = self.file.as_ref().and_then(|f| f.there.as_ref()) {
                rows.push(Row { link: true, ..Row::new("there", SharedString::default(), Mark::Day, say!("You have this at another time: {}", when), "there") }.view(cx));
            }
            if open == Some(Field::When) {
                rows.push(field(self, w("When"), Mark::Clock, cx));
            } else {
                let mut row = Row::new("when", w("When"), Mark::Clock, words::when(h, self.known.now.date()), "when");
                let crossing = self.known.crossing(h);
                row.more = match crossing.first() {
                    _ if h.all_day => String::new(),
                    None => w("You’re free").into(),
                    Some(o) if crossing.len() == 1 => say!("Overlaps {}", words::title(&o.event)),
                    Some(o) => say!("Overlaps {} and {} more", words::title(&o.event), crossing.len() - 1),
                };
                rows.push(row.view(cx));
            }
            if let Some(r) = words::repeat(&h.event, self.known.now.date()) {
                rows.push(Row::new("repeat", w("Repeat"), Mark::Repeat, r, "").view(cx));
                if !status::fits(&h.event) {
                    let why = StringView::new(w(words::BY_DATE)).small(true).wrap(true).color(style::c(p.hue_text(Hue::Red)));
                    rows.push(div().w_full().flex_shrink_0().pl(px(values_at())).pb(px(m::TIGHT)).child(why).into_element());
                }
            }
            if let Some(c) = self.known.book.calendar(&d.calendar) {
                let account = self.known.book.account(&c.id.account).map_or_else(|| c.id.account.to_string(), |a| a.name.clone());
                let name = if c.name.is_empty() { w("Main calendar").to_string() } else { c.name.clone() };
                let mut row = Row::new("calendar", w("Calendar"), Mark::Day, name.clone(), "calendars");
                row.sign = Sign::Disc(c.colour);
                row.more = if account == name { String::new() } else { account };
                rows.push(row.view(cx));
            }
            if status::guards(self.kind) {
                rows.push(Row::new("answers", w("Invitations"), Mark::People, words::declines(self.declines), "answers").view(cx));
            }
            if !status::takes(self.kind, "location") || special && d.place.trim().is_empty() && open != Some(Field::Place) {
            } else if open == Some(Field::Place) {
                rows.push(field(self, w("Place"), Mark::Pin, cx));
            } else {
                let place = d.place.trim();
                let mut row = Row::new("place", w("Place"), Mark::Pin, if place.is_empty() { w("Add a place").to_string() } else { place.to_owned() }, "place");
                row.empty = place.is_empty();
                rows.push(row.view(cx));
            }
            if let Some(home) = self.home() {
                let mut label = w("Room");
                for (address, name) in d.guests.iter().filter(|g| places::is_room(&g.0)) {
                    let name = if name.is_empty() { address } else { name };
                    let mut row = Row::new(&format!("room-{address}"), std::mem::take(&mut label), Mark::Door, places::parts(name).0, "");
                    row.cross = self.booked.iter().any(|b| b.1 == *address).then(|| format!("unbook:{address}"));
                    row.more = self.heard.of(address).said(&h.start);
                    row.keeps = !row.more.is_empty();
                    rows.push(row.view(cx));
                }
                let named = offered.as_ref();
                if open == Some(Field::Room) {
                    rows.push(field(self, label, Mark::Door, cx));
                    let f = self.field.as_ref().map(|f| f.1.read(cx).text().trim().to_owned()).unwrap_or_default();
                    let there: Vec<String> = d.guests.iter().map(|g| g.0.clone()).collect();
                    let all = self.known_rooms.as_ref().filter(|k| k.0 == home).map(|k| k.1.clone()).unwrap_or_default();
                    let wide = INNER - values_at() + 6.0;
                    let picked = |v: &mut Quick, r: &Room, cx: &mut Cx<Quick>| {
                        v.field = None;
                        v.book(&r.address, cx);
                        v.line.focus(cx);
                    };
                    let (list, _) = rooms::list(&all, &f, &self.heard, &there, self.at, &h.start, (wide, ROW), (style::PLAIN_SIZE, style::DETAIL_SIZE), picked, cx);
                    rows.push(div().w_full().flex_shrink_0().pl(px(values_at() - 6.0)).pb(px(m::TIGHT)).child(list).into_element());
                } else if let Some(r) = named {
                    let mut row = Row { link: true, ..Row::new("book", label, Mark::Door, say!("Book {}", r.called()), format!("book:{}", r.address)) };
                    row.more = self.heard.of(&r.address).said(&h.start);
                    row.keeps = !row.more.is_empty();
                    rows.push(row.view(cx));
                } else if !label.is_empty() {
                    rows.push(Row { empty: true, ..Row::new("room", label, Mark::Door, w("Add a room").to_string(), "room") }.view(cx));
                }
            }
            let people: Vec<(String, String)> = d.guests.iter().filter(|g| !places::is_room(&g.0)).cloned().collect();
            let mut label = w("Guests");
            // (Who a file names is said, and not asked.)
            let named = self.in_file();
            if !named.is_empty() {
                let mut row = Row::new("in-file", std::mem::take(&mut label), Mark::People, words::list(shorter(named)), "");
                (row.more, row.keeps) = (w("not invited").into(), true);
                rows.push(row.view(cx));
            }
            let widest = people.iter().map(|(a, n)| style::text_width_app(if n.is_empty() { a } else { n }, style::PLAIN_SIZE, &marks::plain()).ceil()).fold(0.0, f32::max);
            for (address, name) in &people {
                let mut row = Row::new(&format!("guest-{address}"), std::mem::take(&mut label), Mark::People, if name.is_empty() { address } else { name }.clone(), "");
                row.cross = self.guests.iter().any(|g| g.0 == *address).then(|| format!("leave-out:{address}"));
                let has = self.has(&(address.clone(), name.clone()), h);
                row.after = widest;
                (row.more, row.keeps) = (has.as_ref().map(|h| h.0.to_string()).unwrap_or_default(), has.is_some());
                let row = row.view(cx);
                rows.push(match has.and_then(|h| h.1) {
                    Some(what) => olo_kit::tip::on_row(row, format!("has-{address}"), what),
                    None => row,
                });
            }
            if special || acts::no_guests(&self.known.book, &d.calendar).is_some() {
            } else if open == Some(Field::Guests) {
                rows.push(field(self, label, Mark::Plus, cx));
            } else {
                // (Their names, and then their addresses for the command.)
                let mut offers: Vec<(String, String)> = Vec::new();
                for (address, name) in self.offers.iter().cloned().chain(self.read.offer.as_ref().map(|o| (o.address.clone(), o.name.clone()))) {
                    let there = d.guests.iter().any(|g| g.0.eq_ignore_ascii_case(&address)) || offers.iter().any(|o| o.1.eq_ignore_ascii_case(&address));
                    if !there && !self.known.is_mine(&address) {
                        let called = [self.known.name_of(&address), name].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| address.clone());
                        offers.push((called, address));
                    }
                }
                let (names, addresses): (Vec<String>, Vec<String>) = offers.into_iter().unzip();
                let names = shorter(names);
                let mut row = match names.is_empty() {
                    false => Row { link: true, ..Row::new("offer", label, Mark::Plus, say!("Invite {}", words::list(names)), format!("invite:{}", addresses.join(","))) },
                    true => Row { empty: true, ..Row::new("guests", label, Mark::Plus, w("Add a guest").to_string(), "guests") },
                };
                if row.label.is_empty() && !row.link && !people.is_empty() {
                    row.value = w("Add another").into();
                }
                rows.push(row.view(cx));
            }
            if let Some(r) = d.reminders.as_ref().filter(|r| !r.is_empty()) {
                let said: Vec<String> = r.iter().map(|m| crate::card::reminder(h, *m)).collect();
                rows.push(Row::new("reminder", w("Reminder"), Mark::Bell, words::commas(&said), "").view(cx));
            }
            if !d.notes.is_empty() {
                // (Its first line. The rest is there once the event is.)
                let notes = datebook_core::notes::plain(&d.notes);
                rows.push(Row::new("notes", w("Notes"), Mark::Notes, notes.trim().lines().next().unwrap_or_default(), "").view(cx));
            }
            if let Some(from) = self.file.as_ref().and_then(|f| f.found.from.as_ref()) {
                let said = StringView::new(say!("An invitation from {}. Adding it here doesn’t answer it.", from)).small(true).wrap(true).dim(true);
                rows.push(div().w_full().flex_shrink_0().pl(px(values_at())).pt(px(m::TIGHT)).child(said).into_element());
            }
            col = col.child(div().w_full().pt(px(9.0)).pb(px(9.0)).flex().flex_col().children(rows));
            let day = h.first_day();
            let zone = self.known.now.time_zone();
            let shows = |c: &Calendar| self.known.sets.shows(c);
            let (from, to) = (datebook_core::days::midnight(day, zone), datebook_core::days::midnight(plus(day, 1), zone));
            let mut mine = h.clone();
            mine.colours = vec![self.known.colour(&d.calendar)];
            let all: Vec<Happening> = between(&self.known.book, &from, &to, &Pick { calendar: &shows, declined: false }).into_iter().filter(|h| !h.all_day && !places::only(&self.known.book, h)).collect();
            let others: Vec<(String, String)> = d.guests.iter().cloned().chain(offered.map(|r| (r.address, r.name))).collect();
            let lanes = self.lanes(&others, (seconds(&from), seconds(&to)));
            col = col.child(strip(all, mine, lanes, others.len()));
        } else {
            // (What a file says can be read where nothing can be added.)
            if let Some((f, h)) = self.file.as_ref().and_then(|f| Some((&f.found, crate::files::shown(&f.found)?))) {
                let mut said = vec![Row::new("when", w("When"), Mark::Clock, words::when(&h, self.known.now.date()), "")];
                said.extend(words::repeat(&h.event, self.known.now.date()).map(|r| Row::new("repeat", w("Repeat"), Mark::Repeat, r, "")));
                said.extend(Some(f.place().trim()).filter(|t| !t.is_empty()).map(|t| Row::new("place", w("Place"), Mark::Pin, t, "")));
                let named = self.in_file();
                if !named.is_empty() {
                    said.push(Row::new("in-file", w("Guests"), Mark::People, words::list(shorter(named)), ""));
                }
                let notes = datebook_core::notes::plain(f.notes());
                said.extend(notes.trim().lines().next().map(|n| Row::new("notes", w("Notes"), Mark::Notes, n, "")));
                col = col.child(div().w_full().pt(px(9.0)).flex().flex_col().children(said.into_iter().map(|r| r.view(cx)).collect::<Vec<_>>()));
            }
            let mode = Mode::read(self.known.book.meta.get(READ_ONLY).map(String::as_str));
            let why = match () {
                () if mode == Mode::ReadOnly => w("Changes are off."),
                () if self.known.calendar().is_none() => w("None of your calendars takes new events."),
                () => w("That isn’t a time Datebook knows."),
            };
            col = col.child(div().py(px(m::SPACING)).child(StringView::new(why).dim(true)));
        }
        if let Some(t) = self.trouble.clone().or_else(|| self.no_guests().map(Into::into)) {
            col = col.child(div().pt(px(m::TIGHT)).child(StringView::new(t).small(true).wrap(true).color(style::c(p.hue_text(Hue::Red)))));
        }

        let n = self.invited();
        let verb: SharedString = if n > 0 { count(n, "Invite 1 Person", "Invite {n} People").into() } else { w("Add Event") };
        let ready = self.ready(cx);
        let least = button_width(&w("Cancel"), false).max(button_width(&w("Add Event"), false));
        let mut buttons = div().mt(px(m::SPACING)).flex().justify_end().gap(px(m::SPACING));
        buttons = buttons.child(Button::new(w("Cancel")).id("cancel").min_width(least).on_click(cx.listener(|_: &mut Quick, _: &ClickEvent, cx| cx.close_window())));
        let itself = self.draft.as_ref().filter(|_| n > 0).and_then(|d| acts::mailer(&d.calendar));
        if n > 0 && itself.is_none() {
            buttons = buttons.child(Button::new(w("Save Without Mail")).id("quietly").enabled(ready).on_click(cx.listener(|v: &mut Quick, _: &ClickEvent, cx| v.add(Mail::Nobody, false, cx))));
        }
        let add = Button::new(verb).id("add").default(true).enabled(ready).min_width(least).on_click(cx.listener(|v: &mut Quick, _: &ClickEvent, cx| v.add(Mail::All, false, cx)));
        buttons = match itself {
            Some(who) => buttons.child(olo_kit::tip::on(add.into_element(), "mails-itself", say!("{} mails your guests when this is saved.", who))),
            None => buttons.child(add),
        };
        col.child(buttons).into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(args: &[&str]) -> Option<Result<(Saved, Vec<String>), String>> {
        Saved::asked(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn new_event_is_asked_for_in_two_ways() {
        assert!(asked(&["--show", "today"]).is_none() && asked(&[]).is_none());
        // Words that are read.
        for (args, text) in [(&["--new"][..], ""), (&["--new", "Lunch fri"], "Lunch fri"), (&["--new", "--dash"], "--dash")] {
            let (s, odd) = asked(args).unwrap().unwrap();
            assert_eq!((&*s.text, s.stays, s.given.is_none(), odd.len()), (text, 0, true, 0));
        }
        // And a title that isn't.
        let (s, odd) = asked(&["--new", "--title", " Room\n 12/3 ", "--at", "2027-01-18", "--account", "sam@harbour.example", "--guest", "\"Bos, Eva\" <Eva@elsewhere.example>", "--guest", "eva@elsewhere.example", "--guest", "sam@harbour.example", "--guest", "nobody"]).unwrap().unwrap();
        assert_eq!((&*s.text, s.stays, s.given), ("Room 12/3", 9, Some(("2027-01-18T00:00:00".into(), true))));
        assert_eq!(s.offers, [("eva@elsewhere.example".to_owned(), "Bos, Eva".to_owned()), ("sam@harbour.example".into(), String::new())]);
        assert_eq!((s.account.as_deref(), odd), (Some("sam@harbour.example"), vec!["nobody".to_owned()]));
        for args in [&["--new", "--title"][..], &["--new", "--at", "friday"], &["--new", "--title", "x", "--mail", "y"]] {
            assert!(asked(args).unwrap().is_err(), "{args:?}");
        }
    }
}
