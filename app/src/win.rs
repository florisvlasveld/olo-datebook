//! The main window: what it shows, where it is, and what every command
//! does. How it is drawn is in `view`, `side`, `week`, `month`, `strip`
//! and `card`.

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use datebook_core::{
    Book, CalId,
    account::{Keeper, keeper},
    change,
    days::{self, Happening, Pick, between, neighbour},
    model::{Access, Calendar, Id, Reply},
    net::Fault,
    people::{Hours, Person, Span},
    sets::Sets,
    store::Trouble,
    templates::{self, Templates},
    video,
    whole::Turn,
};
use jiff::{ToSpan as _, Zoned, civil::Date, tz::TimeZone};
use olo_kit::{
    Child, Cx, Element, FocusHandle, KeyDownEvent, Menu, SharedString, View, WindowHandle, WindowOptions,
    due::Due as Alarm,
    open_window,
    search::{SearchEvent, SearchField, search_field},
    style,
    widgets::SidePane,
};
use olo_sync::Mutex;
use serde::{Deserialize, Serialize};

use crate::{
    acts::{self, Acted, Touch, one},
    card::{self, What},
    drag, draw, fields, forms,
    hub::{Ear, Told, hub},
    keys, month,
    motion::{self, Here},
    opens::{self, Where},
    others, plan, quick, rooms, say, shows, side,
    sizes::{self, Sizes, Spacing, sized},
    strip, tasks,
    update::{self, Update},
    view, week, year,
    words::{self, plus, w},
};

pub const MIN: (f32, f32) = (346.0, 220.0);
/// The sidebar stands beside the week from this width on.
pub const WIDE: f32 = 900.0;
/// Seven days fit from here on, and three under it.
pub const SEVEN: f32 = 640.0;
/// What one day keeps for its hours beside a panel.
const HOURS: f32 = 300.0;
/// Under this the week is a strip of days with a list.
pub const NARROW: f32 = 480.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Day,
    Week,
    Month,
    Year,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Day, Kind::Week, Kind::Month, Kind::Year];

    pub fn word(self) -> &'static str {
        match self {
            Kind::Day => "day",
            Kind::Week => "week",
            Kind::Month => "month",
            Kind::Year => "year",
        }
    }

    fn of(word: &str) -> Option<Kind> {
        Self::ALL.into_iter().find(|k| k.word() == word)
    }
}

/// What this computer keeps about the windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub sidebar: bool,
    pub sidebar_width: Option<f32>,
    /// The sidebar's second tab, the calendars, is the one in front.
    pub calendars: bool,
    pub view: String,
    pub days: u8,
    pub from_today: bool,
    pub hide_weekends: bool,
    pub declined: bool,
    /// Tickbox's tasks beside the events.
    pub tasks: bool,
    pub side_by_side: bool,
    /// Another time zone beside the hours.
    pub zone: Option<String>,
    pub text_size: u8,
    pub spacing: String,
    /// How many times its usual height an hour is.
    pub hour: f32,
    pub reminders: bool,
    /// Reminders and the sync go on with no window open.
    pub background: bool,
    /// The person has seen the page with the accounts.
    pub welcomed: bool,
    /// New invitations are told of.
    pub invitations: bool,
    /// The keys that open New Event everywhere, as `keys::CHOICES` has
    /// them. Empty: none.
    pub new_key: String,
    /// Where the last new event went, for each set and each account.
    pub new_in: BTreeMap<String, String>,
    /// What the last focus time and the last absence did with invitations.
    pub declines: BTreeMap<String, u8>,
    /// Booking pages the person made at Google: a name and a link.
    pub booking: Vec<(String, String)>,
    /// What changes moves to its place.
    pub animations: bool,
    /// Whether calendar files open here is looked at when a window opens.
    pub ask_files: bool,
    /// Look for a new version of Datebook once a day.
    pub updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sidebar: true,
            sidebar_width: None,
            calendars: false,
            view: Kind::Week.word().into(),
            days: 7,
            from_today: false,
            hide_weekends: false,
            declined: false,
            tasks: false,
            side_by_side: false,
            zone: None,
            text_size: sizes::USUAL_TEXT,
            spacing: Spacing::Standard.word().into(),
            hour: 1.0,
            reminders: true,
            background: true,
            welcomed: false,
            invitations: true,
            new_key: String::new(),
            new_in: BTreeMap::new(),
            declines: BTreeMap::new(),
            booking: Vec::new(),
            animations: true,
            ask_files: true,
            updates: true,
        }
    }
}

pub fn settings_path() -> PathBuf {
    olo_xdg::user_config_home().unwrap_or_else(|| PathBuf::from("/nonexistent")).join("datebook").join("settings.json")
}

static SHARED: Mutex<Option<Settings>> = Mutex::new(None);

impl Settings {
    /// As the file has them.
    pub fn load() -> Settings {
        olo_kit::store::load(&settings_path()).unwrap_or_default()
    }

    /// As this program's windows have them.
    pub fn shared() -> Settings {
        SHARED.lock().unwrap().get_or_insert_with(Settings::load).clone()
    }

    pub fn save(&self) {
        *SHARED.lock().unwrap() = Some(self.clone());
        olo_kit::store::save(settings_path(), self);
        hub().settings();
    }

    fn sizes(&self) -> Sizes {
        Sizes::new(self.text_size, Spacing::of(&self.spacing).unwrap_or(Spacing::Standard), self.hour)
    }

    pub fn kind(&self) -> Kind {
        Kind::of(&self.view).unwrap_or(Kind::Week)
    }

    /// The second time zone, if this computer knows it.
    pub fn other_zone(&self) -> Option<TimeZone> {
        TimeZone::get(self.zone.as_deref()?).ok()
    }
}

/// An event at one of its times, and what it is called in commands.
#[derive(Debug, Clone)]
pub struct Item {
    pub h: Happening,
    pub key: String,
}

impl Item {
    pub fn all(list: Vec<Happening>) -> Vec<Item> {
        list.into_iter().map(|h| Item { key: h.key(), h }).collect()
    }
}

/// How the main part of the window is laid out: the view the person
/// chose, as far as the window has room for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    Hours,
    Month,
    Year,
    /// A strip of days over the agenda, with the small month open or not.
    Strip,
}

pub enum Msg {
    Told(Told),
    Command(String),
    SearchChanged,
    Found(u64, datebook_core::find::Hits),
    /// The clock, the language or the look changed.
    Tick,
    Service(bool),
    /// Where calendar files open, and why that couldn't be changed.
    Files(Where, Option<String>),
    Update(update::Heard),
    /// Whether Tickbox was opened, for the task of this key.
    Opened(bool, String),
    /// A step is in the queue, or couldn't be.
    Acted(Box<Acted>),
    /// A name for a calendar.
    NameCalendar(CalId, String),
    /// A whole calendar shows as busy in another from now on.
    Shows(Turn),
    /// The New Event window: what it has so far, or what to add.
    Typed(Box<quick::Told2Main>),
    /// When the guests of the event that is planned are busy.
    Planned(u64, Result<Vec<Person>, (String, Fault)>),
    /// The same of the colleagues beside the person's days.
    Others(u64, Result<Vec<Person>, (String, Fault)>),
    /// When the rooms that were asked are taken, and that this takes long.
    Rooms(u64, Result<Vec<Option<Vec<Span>>>, Fault>),
    RoomsLate(u64),
}

/// What a search found.
#[derive(Default)]
pub struct Found {
    /// Numbers the searches: an old answer is known for old.
    run: u64,
    /// It isn't a search: the invitations that wait for an answer.
    pub asks: bool,
    pub words: String,
    pub to_come: Vec<Item>,
    pub were: Vec<Item>,
    /// Every event and series with the words, and of which search that is.
    /// The others are faint in the days. None: nothing is known yet.
    ids: Option<(u64, HashSet<Id>)>,
    pub done: bool,
}

impl Found {
    pub fn listed(&self) -> impl Iterator<Item = &Item> {
        self.to_come.iter().chain(&self.were)
    }

    /// Whether an event is in the days without having the words.
    fn lacks(&self, i: &Item) -> bool {
        self.ids.as_ref().is_some_and(|(_, ids)| !i.h.copies().any(|e| ids.contains(&e.id)))
    }
}

type Later = Box<dyn FnOnce(&mut Main, &mut Cx<Main>)>;

/// Before this nothing says that it waits: most often it needn't.
pub const LATE: Duration = Duration::from_millis(500);

/// A field that opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    Search,
    /// The one in the card or in Find a Time.
    Card,
}

pub struct Main {
    pub book: Arc<Book>,
    pub sets: Sets,
    pub loaded: bool,
    /// Since when something in view waits for the copy to be read.
    waits: Option<Instant>,
    /// What waits until all of the copy is read.
    later: Vec<Later>,
    pub trouble: Option<Trouble>,
    pub running: bool,
    pub now: Zoned,
    pub settings: Settings,
    /// The page with the accounts, asked for from the menu.
    page: bool,
    pub page_scroll: olo_kit::ScrollHandle,
    /// The sizes this window was last laid out in.
    sizes: Sizes,

    pub pane: SidePane,
    /// In a window without room for it, the sidebar lies over the week.
    pub over: bool,
    /// The day the person went to. None: today.
    pub day: Option<Date>,
    /// Other days than the week's own, after a swipe or a drag in the small
    /// month.
    pub run: Option<Run>,
    pub wide: f32,
    pub high: f32,
    pub shape: Shape,

    pub week: week::State,
    pub month: month::State,
    pub year: year::State,
    pub tasks: std::sync::Arc<tasks::Beside>,
    pub side: side::State,
    pub strip: strip::State,
    pub card: Option<card::Card>,
    /// The chosen event, by its key.
    pub on: Option<String>,
    /// The meeting that begins soon, for the header.
    pub next: Option<Item>,
    /// The person's own working hours.
    pub hours: Hours,
    /// A time is being found for the card's event.
    pub plan: Option<plan::Plan>,
    pub others: others::Others,
    /// When the rooms of the card are taken.
    pub rooms: rooms::Heard,

    pub search: Child<SearchField>,
    /// The last words that were searched for, and how many searches there
    /// were.
    sought: String,
    searches: u64,
    pub found: Option<Found>,

    pub focus: FocusHandle,
    pub focused: bool,
    pub picker: Option<forms::Closer>,
    alarm: Alarm,
    active: bool,
    /// The service that rings reminders. None until it was looked for.
    pub service: Option<bool>,
    /// Where calendar files open.
    pub files: Where,
    /// Not Now was said about that.
    pub not_now: bool,
    pub update: Update,
    _ear: Ear,
    /// The event to open once the copy is read.
    starting: Option<String>,
    /// The room that it needs another one for.
    starting_room: Option<String>,
    pub acts: acts::State,
    pub drag: Option<drag::Drag>,
    /// Where an event was just clicked, for as long as a second click can
    /// follow.
    pub second: Option<(olo_kit::Point<olo_kit::Pixels>, olo_kit::TimerId)>,
    /// The field that was just opened, until it has the keyboard.
    opening: Option<Opens>,
    /// The next event that lands opens its card.
    pub go_open: bool,
    /// What the version this one replaced had open.
    kept: Option<Kept>,

    /// Something was changed in this window a moment ago.
    pub here: Here,
    /// The person went to other days: they slide there.
    pub turned: bool,
    /// Keys that an event had, and what it has now.
    pub same: Vec<(String, String)>,
    /// The chosen event that was deleted: it looks chosen until it is gone.
    pub going: Option<String>,
    /// The event that is lit, and since when.
    lit: Option<(String, Instant)>,
}

/// What was typed or changed in a card and not saved yet.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Kept {
    parts: datebook_core::change::Parts,
    first: datebook_core::change::Parts,
    fresh: Option<card::Fresh>,
    note: String,
    /// The open field, and what it says.
    field: Option<(String, String)>,
    /// A time was being found for it.
    plan: Option<plan::Was>,
}

/// Days in a row that show in place of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub first: Date,
    pub count: usize,
    /// Exactly these, picked in the small month: a weekend among them shows,
    /// also when weekends are hidden.
    pub picked: bool,
}

/// It as it is written down.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedRun(String, usize, #[serde(default)] bool);

impl SavedRun {
    pub fn of(r: Run) -> SavedRun {
        SavedRun(r.first.to_string(), r.count, r.picked)
    }

    pub fn read(&self) -> Option<Run> {
        Some(Run { first: self.0.parse().ok()?, count: self.1.clamp(1, 14), picked: self.2 })
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Saved {
    day: Option<String>,
    run: Option<SavedRun>,
    on: Option<String>,
    card: bool,
    find: Option<String>,
    /// The invitations stood in the place of the agenda.
    asks: bool,
    over: bool,
    not_now: bool,
    kept: Option<Kept>,
}

/// The day a week with `d` in it begins on.
pub fn week_of(d: Date, start: jiff::civil::Weekday) -> Date {
    plus(d, -i64::from(d.weekday().since(start)))
}

fn weekend(d: Date) -> bool {
    d.weekday().to_monday_zero_offset() >= 5
}

/// The day `n` days on from `d`, or back when below zero. `skips`: weekends
/// don't count, and it is never in one.
fn further(d: Date, n: i64, skips: bool) -> Date {
    if !skips {
        return plus(d, n);
    }
    let (mut d, mut left) = (d, n.abs());
    while left > 0 {
        d = plus(d, n.signum());
        left -= i64::from(!weekend(d));
    }
    d
}

/// The kit shows a colour, so a calendar's needs no name.
pub fn colour_of(c: datebook_core::model::Rgb) -> olo_kit::Hsla {
    style::c([c[0], c[1], c[2], 255])
}

/// The sidebar: as wide as it was drawn, and else as the text needs.
fn side_pane(s: &Settings) -> SidePane {
    SidePane::new(sized().wide(208.0), 176.0).first(olo_kit::widgets::side_pane::Front::Rest).restored(s.sidebar_width, !s.sidebar)
}

impl Main {
    pub fn new(cx: &mut Cx<Main>, saved: Saved) -> Main {
        let settings = Settings::shared();
        sizes::set(settings.sizes());
        motion::set(settings.animations);
        let search = search_field(cx, w("Find"));
        cx.subscribe(&search, |_: &mut Main, e: &SearchEvent, cx| match e {
            SearchEvent::Changed => cx.send(Msg::SearchChanged),
            SearchEvent::Entered => cx.send(Msg::Command("found:first".into())),
        });
        olo_kit::app_menu::on_about(cx, forms::about);
        let to = cx.messenger();
        let ear = hub().listen(move |t| _ = to.send(Msg::Told(t)));
        let to = cx.messenger();
        olo_kit::settings::watch(move |_| _ = to.send(Msg::Tick));
        let h = hub();
        let pane = side_pane(&settings);
        let date = |s: &str| s.parse::<Date>().ok();
        let mut v = Main {
            book: h.book(),
            sets: Sets::default(),
            loaded: h.loaded(),
            waits: None,
            later: Vec::new(),
            trouble: h.trouble(),
            running: h.running(),
            now: datebook_core::clock::now(),
            settings,
            page: false,
            page_scroll: olo_kit::ScrollHandle::new(),
            sizes: sized(),
            pane,
            over: saved.over,
            day: saved.day.as_deref().and_then(date),
            run: saved.run.as_ref().and_then(SavedRun::read),
            wide: 0.0,
            high: 0.0,
            shape: Shape::Hours,
            week: week::State::default(),
            month: month::State::default(),
            year: year::State::default(),
            tasks: h.beside(),
            side: side::State::default(),
            strip: strip::State::default(),
            card: None,
            on: saved.on.clone(),
            next: None,
            hours: Hours::default(),
            plan: None,
            others: others::Others::default(),
            rooms: rooms::Heard::default(),
            search,
            sought: String::new(),
            searches: 0,
            found: None,
            focus: FocusHandle::new(),
            focused: false,
            picker: None,
            alarm: Alarm::default(),
            active: false,
            service: None,
            files: Where::default(),
            not_now: saved.not_now,
            update: Update::default(),
            _ear: ear,
            starting: saved.on.filter(|_| saved.card),
            starting_room: None,
            acts: acts::State::default(),
            drag: None,
            second: None,
            opening: None,
            go_open: false,
            kept: saved.kept,
            here: Here::default(),
            turned: false,
            same: Vec::new(),
            going: None,
            lit: None,
        };
        v.focus.focus(cx);
        if let Some(words) = saved.find {
            v.find(&words, cx);
        } else if saved.asks {
            v.found = Some(Found { asks: true, done: true, ..Found::default() });
        }
        v.rework(cx);
        v.look_for_service(cx);
        if v.settings.ask_files {
            v.look_for_files(false, cx);
        }
        update::consider(&mut v, cx);
        hub().tasks(v.settings.tasks);
        v
    }

    // What there is.

    pub fn today(&self) -> Date {
        self.now.date()
    }

    pub fn shows(&self, c: &Calendar) -> bool {
        self.sets.shows(c)
    }

    /// What happens in the calendars that show, from the start of one day
    /// to the start of another.
    pub fn between(&self, from: Date, to: Date) -> Vec<Item> {
        let mut all = self.events(from, to);
        let tasks = tasks::between(self, from, to);
        if !tasks.is_empty() {
            all.extend(tasks);
            acts::in_order(&mut all);
        }
        all
    }

    /// The same without tasks.
    pub fn events(&self, from: Date, to: Date) -> Vec<Item> {
        let zone = self.now.time_zone();
        let shows = |c: &Calendar| self.shows(c);
        // (Of days that aren't all here yet nothing shows, or they would
        // look as if they were.)
        let known = self.book.since().map_or(from, |s| from.max(s)).min(to);
        let (from, known, to) = (days::midnight(from, zone), days::midnight(known, zone), days::midnight(to, zone));
        let all = if known < to { Item::all(between(&self.book, &known, &to, &Pick { calendar: &shows, declined: self.settings.declined })) } else { Vec::new() };
        self.with_ghosts(all, &from, &to)
    }

    /// Everything in the copy is here.
    pub fn whole(&self) -> bool {
        self.loaded && self.book.since().is_none()
    }

    /// Everything on this day is here.
    pub fn knows(&self, d: Date) -> bool {
        self.loaded && self.book.since().is_none_or(|s| d >= s)
    }

    /// The first day in view.
    fn first_in_view(&self) -> Date {
        match self.shape {
            Shape::Hours => self.columns().first().copied(),
            Shape::Month => self.month.first_shown(),
            Shape::Year => Some(self.at().first_of_year()),
            Shape::Strip => None,
        }
        .unwrap_or_else(|| self.at())
    }

    /// Days in view wait for the copy, and it takes long enough to say so.
    pub fn loading(&self) -> bool {
        self.late() && !self.knows(self.first_in_view())
    }

    pub fn late(&self) -> bool {
        self.waits.is_some_and(|t| t.elapsed() >= LATE)
    }

    /// Says that something waits, once it does for a while.
    fn look_late(&mut self, cx: &mut Cx<Self>) {
        let search = || self.found.as_ref().is_some_and(|f| !f.asks && !f.words.is_empty());
        let waits = self.trouble.is_none() && !self.whole() && (!self.knows(self.first_in_view()) || search());
        if waits && self.waits.is_none() {
            self.waits = Some(Instant::now());
            cx.after_do(LATE + Duration::from_millis(5), |v: &mut Main, cx| {
                side::lay(v);
                cx.invalidate();
            });
        } else if !waits {
            self.waits = None;
        }
    }

    /// Does this now, or as soon as the whole copy is read: what looks at
    /// all days of a series, say.
    pub fn once_whole(&mut self, cx: &mut Cx<Self>, f: impl FnOnce(&mut Main, &mut Cx<Main>) + 'static) {
        if self.whole() { f(self, cx) } else { self.later.push(Box::new(f)) }
    }

    /// Something was asked for that waits until then.
    pub fn puts_off(&self) -> bool {
        !self.later.is_empty()
    }

    /// The event of a key as it shows, also when its calendar doesn't.
    pub fn item(&self, key: &str) -> Option<Item> {
        self.ghost(key).or_else(|| self.real(key)).or_else(|| tasks::find(self, key))
    }

    /// The event of a key as the copy has it.
    pub fn real(&self, key: &str) -> Option<Item> {
        let (calendar, id, start) = days::parse_key(key)?;
        let at = jiff::Timestamp::from_second(start).ok()?.to_zoned(self.now.time_zone().clone());
        let (from, to) = (at.checked_sub(1.second()).ok()?, at.checked_add(1.second()).ok()?);
        let shows = |c: &Calendar| self.shows(c) || c.id == calendar;
        let all = between(&self.book, &from, &to, &Pick { calendar: &shows, declined: true });
        let h = all.into_iter().find(|h| h.start.timestamp().as_second() == start && h.copies().any(|e| e.calendar == calendar && *e.id == id))?;
        Some(Item { h, key: key.to_owned() })
    }

    /// Whether this event is the chosen one. (The same event may have come
    /// from another of its calendars.)
    pub fn is_on(&self, i: &Item) -> bool {
        self.on.as_ref().is_some_and(|k| *k == i.key || self.card.as_ref().is_some_and(|c| c.is(&i.h))) || self.going.as_ref() == Some(&i.key)
    }

    pub fn state(&self, i: &Item) -> draw::State {
        let new = matches!(i.key.as_str(), acts::NEW | acts::TYPED | drag::DRAWN);
        let dim = !new && self.found.as_ref().is_some_and(|f| f.lacks(i));
        draw::State { over: i.h.is_over(&self.now) && !new, dim, on: self.is_on(i) && !new, hover: false, active: self.focused, new, moving: self.drag.as_ref().is_some_and(|d| d.moves(&i.key)), task: tasks::is(i) }
    }

    pub fn account_name(&self, address: &str) -> String {
        self.book.account(address).map_or_else(|| address.to_owned(), |a| a.name.clone())
    }

    pub fn calendar_name(&self, c: &Calendar) -> String {
        if c.name.is_empty() { w("Main calendar").into() } else { c.name.clone() }
    }

    /// The page with the accounts shows: at first, and as long as there is
    /// nothing else to show.
    pub fn welcomes(&self) -> bool {
        self.loaded && self.trouble.is_none() && (self.page || !self.settings.welcomed || self.book.accounts.is_empty())
    }

    // Which days show.

    /// The day everything is about.
    pub fn at(&self) -> Date {
        self.day.unwrap_or_else(|| self.today())
    }

    /// How many days the person asked for.
    fn wanted(&self) -> usize {
        match (self.settings.kind(), self.run) {
            (Kind::Day, _) => 1,
            (_, Some(r)) => r.count,
            _ => self.settings.days.clamp(1, 14) as usize,
        }
    }

    /// Whether weekends are left out of `n` days beside each other. That is
    /// for the week alone.
    fn skips(&self, n: usize) -> bool {
        self.settings.hide_weekends && self.settings.kind() == Kind::Week && n > 1 && !self.run.is_some_and(|r| r.picked)
    }

    /// `n` days from `first` on, without the weekends when those are
    /// hidden. A whole number of weeks loses its weekends. Any other number
    /// goes on after them.
    fn days_from(&self, first: Date, n: usize) -> Vec<Date> {
        if !self.skips(n) {
            return (0..n as i64).map(|i| plus(first, i)).collect();
        }
        if n % 7 == 0 {
            return (0..n as i64).map(|i| plus(first, i)).filter(|d| !weekend(*d)).collect();
        }
        (0..).map(|i| plus(first, i)).filter(|d| !weekend(*d)).take(n).collect()
    }

    fn first_of(&self, d: Date, n: usize) -> Date {
        if n > 1 && n % 7 == 0 && !self.settings.from_today { week_of(d, self.book.week_start()) } else { d }
    }

    /// The days in view, as many of the wanted ones as fit.
    pub fn columns(&self) -> Vec<Date> {
        let wanted = self.wanted();
        let n = week::fitting(self.week.wide, wanted);
        if self.plan.is_some() {
            return vec![self.at()];
        }
        if let Some(r) = self.run.filter(|_| self.settings.kind() != Kind::Day) {
            return self.days_from(r.first, n);
        }
        // (Three days of a week begin at the day itself.)
        let first = if n == wanted { self.first_of(self.at(), n) } else { self.at() };
        self.days_from(first, n)
    }

    pub fn go(&mut self, d: Option<Date>, cx: &mut Cx<Self>) {
        self.uncover(cx);
        self.turned = true;
        self.day = d.filter(|d| *d != self.today());
        self.run = None;
        self.month.aim(self.day.unwrap_or_else(|| self.today()));
        self.year.aim = true;
        self.strip.top();
        self.close_card(cx);
        self.rework(cx);
    }

    /// Back or forward by what shows: a day, a week, a month.
    fn turn(&mut self, forward: bool, cx: &mut Cx<Self>) {
        let sign = if forward { 1 } else { -1 };
        self.uncover(cx);
        self.close_card(cx);
        self.turned = true;
        match self.shape {
            Shape::Month => {
                let from = self.month.named(self.today());
                let to = first_of_month(from).checked_add((sign as i32).months()).unwrap_or(from);
                self.day = Some(to).filter(|d| (d.year(), d.month()) != (self.today().year(), self.today().month()));
                self.month.aim(to);
            }
            Shape::Strip => self.day = Some(plus(self.at(), 7 * sign)),
            Shape::Year => self.day = Some(year::turn(self.at(), sign as i32)).filter(|d| *d != self.today()),
            Shape::Hours => {
                let days = self.columns();
                // (As many on as show, from the first that does.)
                let first = days.first().copied().unwrap_or_else(|| self.at());
                let on = further(first, days.len() as i64 * sign, self.skips(days.len()));
                if let Some(r) = self.run.filter(|_| self.settings.kind() == Kind::Week) {
                    self.run = Some(Run { first: on, ..r });
                } else {
                    let whole = self.wanted() as i64;
                    let to = if whole % 7 == 0 && self.wanted() == week::fitting(self.week.wide, self.wanted()) { plus(self.at(), whole * sign) } else { on };
                    self.day = Some(to).filter(|d| *d != self.today());
                }
            }
        }
        self.rework(cx);
    }

    /// The columns go one day on, after a swipe.
    pub fn slide(&mut self, by: i64, cx: &mut Cx<Self>) {
        if self.plan.is_some() {
            return plan::go(self, plus(self.at(), by), cx);
        }
        self.close_card(cx);
        self.turned = true;
        match (self.shape, self.settings.kind()) {
            (Shape::Hours, Kind::Day) | (Shape::Strip, _) => self.day = Some(plus(self.at(), by)).filter(|d| *d != self.today()),
            (Shape::Hours, _) => {
                let days = self.columns();
                let first = days.first().copied().unwrap_or_else(|| self.at());
                let picked = self.run.is_some_and(|r| r.picked);
                self.run = Some(Run { first: further(first, by, self.skips(days.len())), count: self.wanted(), picked });
            }
            (Shape::Month | Shape::Year, _) => return,
        }
        self.rework(cx);
    }

    // Working it out.

    /// Works out everything that shows, after the copy, the days, the time
    /// or a setting changed.
    pub fn rework(&mut self, cx: &mut Cx<Self>) {
        self.sets = Sets::read(&self.book);
        self.pane.set_collapsed(!self.settings.sidebar);
        self.hours = self.book.hours();
        self.reghost();
        plan::lay(self, cx);
        others::lay(self, cx);
        week::begin_again(self);
        match self.shape {
            Shape::Hours => week::lay(self),
            Shape::Month => month::lay(self),
            Shape::Year => year::lay(self),
            Shape::Strip => {}
        }
        side::lay(self);
        self.next = side::next_meeting(self);
        self.moved();
        self.find_again(cx);
        if self.starting.as_deref().is_some_and(|k| self.finds(k))
            && let Some(key) = self.starting.take()
        {
            self.take_up(&key, cx);
            if let Some(room) = self.starting_room.take() {
                fields::another(self, &room, cx);
            }
        }
        if !card::lay(self) {
            self.say_at(&w("This event was deleted elsewhere, and your changes to it with it."), self.top(), cx);
        }
        rooms::ask(self, cx);
        self.wake(cx);
        cx.invalidate();
    }

    /// Whether the event of a key is here, if it still exists.
    fn finds(&self, key: &str) -> bool {
        let day = || Some(jiff::Timestamp::from_second(days::parse_key(key)?.2).ok()?.to_zoned(self.now.time_zone().clone()).date());
        // (A new one needs only a calendar to stand in.)
        !self.book.accounts.is_empty() && (key == acts::NEW || day().map_or(self.whole(), |d| self.knows(d)))
    }

    /// Only what is in the main part: an event is being dragged over it.
    pub fn relay(&mut self, cx: &mut Cx<Self>) {
        match self.shape {
            Shape::Hours => week::lay(self),
            Shape::Month => month::lay(self),
            Shape::Year => year::lay(self),
            Shape::Strip => {}
        }
        self.moved();
        cx.invalidate();
    }

    /// What was changed or gone to is laid out.
    fn moved(&mut self) {
        self.turned = false;
        self.same.clear();
    }

    /// The same after a change that was made here: what it moves is seen to
    /// move.
    pub fn rework_here(&mut self, cx: &mut Cx<Self>) {
        self.here.now();
        self.rework(cx);
    }

    /// Which of the events that went were declined here just now. Those
    /// fade.
    pub fn said_no(&self, was: &[Item], now: &[Item]) -> HashSet<String> {
        if !self.here.is() {
            return HashSet::new();
        }
        let stays: HashSet<&str> = now.iter().map(|i| i.key.as_str()).collect();
        let went = was.iter().filter(|i| i.h.event.reply.is_some() && !stays.contains(i.key.as_str()));
        went.filter(|i| self.item(&i.key).is_some_and(|i| i.h.event.reply == Some(Reply::No))).map(|i| i.key.clone()).collect()
    }

    /// Goes a step on with everything that moves, once for each frame.
    fn animate(&mut self, cx: &mut Cx<Self>) {
        let goes = self.week.go_on() | self.month.go_on() | self.card.as_mut().is_some_and(card::Card::go_on);
        // (A frame can come before the copy without it does.)
        if !goes && self.going.as_ref().is_some_and(|k| !self.here.is() || self.real(k).is_none()) {
            self.going = None;
        }
        let more = goes | self.lit.as_ref().is_some_and(|l| motion::light_moves(l.1));
        if more {
            let me = cx.view_ref();
            cx.on_next_frame(move |cx| me.update(cx, |_: &mut Main, cx| cx.invalidate()));
        }
    }

    /// "Here it is": lights an event for a moment, once something brought
    /// the person to it.
    fn light_up(&mut self, key: &str, cx: &mut Cx<Self>) {
        if !motion::lights() {
            return;
        }
        let since = Instant::now();
        self.lit = Some((key.to_owned(), since));
        cx.after_do(motion::light_goes(since), |_: &mut Main, cx| cx.invalidate());
        cx.invalidate();
    }

    /// How strongly an event is lit.
    pub fn light_on(&self, key: &str) -> f32 {
        self.lit.as_ref().filter(|l| l.0 == key).map_or(0.0, |l| motion::lit(l.1))
    }

    /// The search that makes events faint, for the key of a drawing.
    pub fn faint(&self) -> Option<u64> {
        self.found.as_ref()?.ids.as_ref().map(|i| i.0)
    }

    /// The light, for the key of a drawing.
    pub fn light(&self) -> Option<(&str, u32)> {
        self.lit.as_ref().map(|l| (l.0.as_str(), motion::lit(l.1).to_bits())).filter(|l| l.1 != 0)
    }

    /// Sleeps until something that shows begins or ends, the next meeting
    /// comes near, or the day turns.
    fn wake(&mut self, cx: &mut Cx<Self>) {
        let now = self.now.timestamp().as_second();
        let midnight = days::midnight(plus(self.today(), 1), self.now.time_zone()).timestamp().as_second();
        let all = self.week.items().iter().chain(&self.month.items).chain(self.side.today());
        let next = all.flat_map(|i| [(&i.h.start, 0), (&i.h.end, 0), (&i.h.start, -side::SOON), (&i.h.start, side::LATE)]).map(|(z, by)| z.timestamp().as_second() + by).filter(|t| *t > now).min();
        let at = next.map_or(midnight, |n| n.min(midnight));
        self.alarm.at(Some(Instant::now() + Duration::from_secs((at - now).max(1) as u64)), cx, |v: &mut Main, cx| v.tick(cx));
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.now = datebook_core::clock::now();
        self.rework(cx);
    }

    /// The room the window has. What shows depends on it.
    pub fn fit(&mut self, wide: f32, high: f32, cx: &mut Cx<Self>) {
        let main = self.main_width(wide);
        let shape = match self.settings.kind() {
            _ if self.plan.is_some() => Shape::Hours,
            Kind::Day => Shape::Hours,
            Kind::Year => Shape::Year,
            _ if wide < NARROW => Shape::Strip,
            Kind::Week => Shape::Hours,
            Kind::Month => Shape::Month,
        };
        let same = (self.wide, self.high, self.shape) == (wide, high, shape) && (self.week.wide - self.hours_width(main)).abs() < 0.5;
        if same {
            return;
        }
        if shape == Shape::Month && self.shape != Shape::Month {
            self.month.aim(self.at());
        }
        self.year.aim |= shape != self.shape;
        (self.wide, self.high, self.shape) = (wide, high, shape);
        self.week.wide = self.hours_width(main);
        self.month.wide = main;
        self.year.wide = main;
        self.rework(cx);
    }

    /// Whether the sidebar has a place of its own.
    pub fn beside(&self, wide: f32) -> bool {
        wide >= WIDE && self.settings.sidebar
    }

    /// What stands at the left of the main part: Find a Time or the
    /// sidebar.
    fn left(&self, wide: f32) -> f32 {
        match () {
            () if self.plan.is_some() => plan::wide(wide),
            () if self.beside(wide) => self.pane.width(),
            () => 0.0,
        }
    }

    /// The room between that and a list of what was found, at the right.
    pub fn main_width(&self, wide: f32) -> f32 {
        wide - self.left(wide) - if self.found.is_some() { view::found_width(self, wide) } else { 0.0 }
    }

    /// Without a place beside the days, what was found lies over them.
    pub fn covered(&self) -> bool {
        self.found.is_some() && !self.beside(self.wide) && view::found_width(self, self.wide) == 0.0
    }

    /// One day has a panel at its right when there is room for both: with
    /// the event that is open, or else with a list of that day, when the
    /// agenda beside it doesn't say the same.
    pub fn list_width(&self, main: f32) -> f32 {
        if self.plan.is_some() || self.found.is_some() && !self.beside(self.wide) {
            return 0.0;
        }
        let one = self.settings.kind() == Kind::Day && !self.settings.side_by_side && self.others.list.shown().next().is_none();
        let agenda = main < self.wide && !self.settings.calendars && self.found.is_none();
        let panel = sized().card();
        if one && main >= SEVEN && main - panel >= HOURS && (self.card.is_some() || !agenda) { panel } else { 0.0 }
    }

    /// Whether the card stands in the panel beside one day.
    pub fn docked(&self) -> bool {
        self.card.is_some() && self.list_width(self.main_width(self.wide)) > 0.0
    }

    fn hours_width(&self, main: f32) -> f32 {
        main - self.list_width(main)
    }

    // Choosing and opening.

    /// The events that arrows go through, in their order.
    fn in_order(&self) -> Vec<(String, Date)> {
        let of = |l: &[Item]| l.iter().map(|i| (i.key.clone(), i.h.first_day())).collect();
        match self.shape {
            Shape::Hours => of(self.week.items()),
            Shape::Month => of(&self.month.items),
            Shape::Year => Vec::new(),
            Shape::Strip => self.side.shown().map(|i| (i.key.clone(), i.h.first_day())).collect(),
        }
    }

    pub fn choose(&mut self, key: Option<String>, cx: &mut Cx<Self>) {
        if key.is_none() || self.card.as_ref().is_some_and(|c| Some(c.key()) != key.as_deref()) {
            self.close_card(cx);
        }
        self.on = key;
        cx.invalidate();
    }

    /// Up and down go through a day's events, left and right to the days
    /// beside it.
    fn step(&mut self, key: &str, cx: &mut Cx<Self>) -> bool {
        let all = self.in_order();
        if all.is_empty() {
            return false;
        }
        let at = self.on.as_ref().and_then(|k| all.iter().position(|x| x.0 == *k));
        let to = match (key, at) {
            (_, None) => {
                // (The first that isn't over, on the first day in view.)
                let now = self.now.date();
                Some(all.iter().position(|x| x.1 >= now).unwrap_or(0))
            }
            ("up", Some(i)) => i.checked_sub(1),
            ("down", Some(i)) => Some(i + 1).filter(|i| *i < all.len()),
            ("left", Some(i)) => {
                let day = all[..i].iter().rev().find(|x| x.1 < all[i].1).map(|x| x.1);
                day.and_then(|d| all.iter().position(|x| x.1 == d))
            }
            (_, Some(i)) => all.iter().position(|x| x.1 > all[i].1),
        };
        if let Some(i) = to {
            let key = all[i].0.clone();
            self.on = Some(key.clone());
            self.reveal(&key, cx);
            if self.card.is_some() {
                self.open(&key, cx);
            }
        }
        cx.invalidate();
        true
    }

    /// Scrolls to an event of what shows.
    pub fn reveal(&mut self, key: &str, cx: &mut Cx<Self>) {
        match self.shape {
            Shape::Hours => week::reveal(self, key, cx),
            Shape::Month => month::reveal(self, key, cx),
            Shape::Year => {}
            Shape::Strip => side::reveal(self, key, cx),
        }
    }

    /// Goes to an event's day if that isn't in view, and opens its card.
    pub fn open(&mut self, key: &str, cx: &mut Cx<Self>) -> bool {
        if self.card.as_ref().is_some_and(|c| c.key() == key) {
            return true;
        }
        self.close_card(cx);
        let Some(i) = self.item(key) else { return false };
        if tasks::is(&i) {
            tasks::open(self, &i, cx);
            return true;
        }
        self.bring(&i, cx);
        self.card = Some(card::Card::new(i));
        card::lay(self);
        cx.invalidate();
        true
    }

    /// Opens an event that the person sees elsewhere: in a list, a
    /// reminder or a search. It is lit where it stands.
    pub fn open_lit(&mut self, key: &str, cx: &mut Cx<Self>) -> bool {
        let did = self.open(key, cx);
        if did {
            self.light_up(key, cx);
        }
        did
    }

    /// The one of its series before or after this one, if there is one that
    /// shows.
    pub fn occurrence(&self, h: &Happening, after: bool) -> Option<String> {
        neighbour(&self.book, h, after, self.settings.declined).map(|h| h.key())
    }

    /// Goes to it, with its card open when this one's was.
    fn occur(&mut self, after: bool, cx: &mut Cx<Self>) -> bool {
        let Some(i) = self.about().filter(|i| i.key != acts::NEW && i.h.copies().any(|e| e.repeats())) else { return false };
        if !self.whole() {
            self.once_whole(cx, move |v, cx| _ = v.occur(after, cx));
            return true;
        }
        let Some(key) = self.occurrence(&i.h, after) else {
            self.say_why(&if after { w("This is the last one.") } else { w("This is the first one.") }, &i.key, cx);
            return true;
        };
        if self.card.is_none() {
            let Some(i) = self.item(&key) else { return false };
            self.bring(&i, cx);
            self.light_up(&key, cx);
            return true;
        }
        let held = self.card.as_ref().and_then(|c| c.held);
        let did = self.open_lit(&key, cx);
        if let Some(c) = &mut self.card {
            c.stands();
            c.held = held;
        }
        did
    }

    pub fn in_view(&self, day: Date) -> bool {
        match self.shape {
            Shape::Hours => self.columns().contains(&day),
            Shape::Month => self.month.has(day),
            Shape::Year => day.year() == self.at().year(),
            Shape::Strip => true,
        }
    }

    /// Chooses an event, and goes to its day if that isn't in view.
    pub fn bring(&mut self, i: &Item, cx: &mut Cx<Self>) {
        let key = i.key.as_str();
        let day = i.h.first_day();
        let there = self.in_view(day) || self.shape == Shape::Hours && self.columns().iter().any(|d| (day..=i.h.last_day()).contains(d));
        if !there {
            self.day = Some(day).filter(|d| *d != self.today());
            self.run = None;
            self.month.aim(day);
            self.on = Some(key.to_owned());
            self.turned = true;
            self.rework(cx);
        }
        self.on = Some(key.to_owned());
        self.reveal(key, cx);
        cx.invalidate();
    }

    /// Opens what the version before this one had open, as it was.
    fn take_up(&mut self, key: &str, cx: &mut Cx<Self>) {
        let kept = self.kept.take().unwrap_or_default();
        if let Some(f) = kept.fresh {
            let Some(h) = self.fresh(&f) else { return };
            self.on = Some(acts::NEW.into());
            self.card = Some(card::Card::fresh(Item { key: acts::NEW.into(), h }, f));
        } else if !self.open(key, cx) {
            return;
        }
        if let Some(c) = &mut self.card {
            (c.parts, c.first, c.note) = (kept.parts, kept.first, kept.note);
            c.stand();
        }
        self.reghost();
        card::lay(self);
        if let Some((what, text)) = kept.field.and_then(|(w, t)| Some((What::of(&w)?, t))) {
            fields::take_up(self, what, text, cx);
        }
        if let Some(was) = kept.plan {
            plan::open(self, Some(was), cx);
        }
    }

    /// The top of the main part, for a tip about the window.
    fn top(&self) -> olo_kit::Bounds<olo_kit::Pixels> {
        olo_kit::Bounds { origin: self.origin(), size: olo_kit::size(olo_kit::px(self.week.wide.max(1.0)), olo_kit::px(1.0)) }
    }

    /// The event a command is about: the open one, or the chosen one.
    pub fn about(&self) -> Option<Item> {
        // (No command here is about a task.)
        self.item(self.on.as_ref()?).filter(|i| !tasks::is(i))
    }

    // Search.

    pub fn find(&mut self, words: &str, cx: &mut Cx<Self>) {
        self.close_card(cx);
        self.search.update(cx, |f, cx| f.set_text(words, cx));
        if !self.beside(self.wide) {
            self.over = false;
        }
        self.search.update(cx, |f, cx| f.focus(cx));
        self.opens(Opens::Search, cx);
        // (A field in the header has its list only while it has words.)
        if words.trim().is_empty() && view::has_field(self, self.wide) {
            self.found = None;
        } else if self.found.as_ref().is_none_or(|f| f.asks) {
            self.found = Some(Found::default());
        }
        self.look(cx);
        cx.invalidate();
    }

    /// A new field has the keyboard once the window is laid out with it.
    /// What is typed until then comes to the days (on a busy computer, or
    /// by quick fingers), where every letter is a command. It is for the
    /// field.
    pub fn opens(&mut self, what: Opens, cx: &mut Cx<Self>) {
        self.opening = Some(what);
        let view = cx.view_ref();
        cx.after_flush(move |cx| view.update(cx, |v: &mut Main, _| v.opening = None));
    }

    /// The words in the field changed.
    fn typed(&mut self, cx: &mut Cx<Self>) {
        let words = self.search.read(cx).text(cx).trim().to_owned();
        if view::has_field(self, self.wide) {
            if words.is_empty() {
                self.found = None;
            } else if self.found.as_ref().is_none_or(|f| f.asks) {
                self.close_card(cx);
                self.found = Some(Found::default());
            }
        }
        self.look(cx);
    }

    fn look(&mut self, cx: &mut Cx<Self>) {
        let words = self.search.read(cx).text(cx).trim().to_owned();
        let Some(f) = self.found.as_mut().filter(|f| !f.asks) else { return };
        self.searches += 1;
        f.run = self.searches;
        f.words = words.clone();
        if words.is_empty() {
            *f = Found { run: f.run, done: true, ..Found::default() };
            return;
        }
        f.done = false;
        let (run, book, now) = (f.run, self.book.clone(), self.now.clone());
        cx.work(move || datebook_core::find::find(&book, &words, &now, 60), move |hits| Msg::Found(run, hits));
    }

    /// The copy changed: what was found may have too.
    fn find_again(&mut self, cx: &mut Cx<Self>) {
        if self.found.as_ref().is_some_and(|f| !f.words.is_empty()) {
            self.look(cx);
        }
    }

    /// What was found and lies over the days goes when the person asks for
    /// other days.
    fn uncover(&mut self, cx: &mut Cx<Self>) {
        if self.covered() {
            self.let_go(cx);
        }
    }

    /// The search is over, and its field empty.
    pub fn let_go(&mut self, cx: &mut Cx<Self>) -> bool {
        let words = self.search.read(cx).text(cx).to_owned();
        if !words.is_empty() {
            self.search.update(cx, |f, cx| f.set_text("", cx));
            self.sought = words;
        }
        self.found.take().is_some()
    }

    /// The keys of the field that go to what was found: up and down through
    /// it, with the days along.
    pub fn search_key(&mut self, key: &str, cx: &mut Cx<Self>) -> bool {
        let down = match key {
            "escape" => {
                // (With nothing to end, the days have the keyboard again.)
                if self.found.is_none() && self.card.is_none() {
                    self.focus.focus(cx);
                    cx.invalidate();
                } else {
                    self.escape(cx);
                }
                return true;
            }
            "up" => false,
            "down" => true,
            _ => return false,
        };
        let Some(f) = self.found.as_ref().filter(|f| !f.asks) else { return false };
        let at = f.listed().position(|i| self.on.as_ref() == Some(&i.key));
        let to = match (at, down) {
            (None, _) => 0,
            (Some(n), true) => n + 1,
            (Some(n), false) => n.saturating_sub(1),
        };
        let next = f.listed().nth(to).cloned();
        if let Some(i) = next {
            // (A card that closes takes the keyboard along.)
            if self.close_card(cx) {
                self.search.update(cx, |f, cx| f.field().focus(cx));
            }
            self.bring(&i, cx);
        }
        true
    }

    fn stop_finding(&mut self, cx: &mut Cx<Self>) -> bool {
        if !self.let_go(cx) {
            return false;
        }
        self.focus.focus(cx);
        cx.invalidate();
        true
    }

    // Settings.

    pub fn save(&mut self) {
        self.settings.save();
    }

    fn resize(&mut self, to: Sizes, cx: &mut Cx<Self>) {
        if to != sized() {
            sizes::set(to);
            (self.settings.text_size, self.settings.spacing, self.settings.hour) = (to.text(), to.spacing.word().into(), to.zoom());
            self.refit(cx);
            self.save();
        }
    }

    /// Shows everything in the sizes now in force, with the same hours under
    /// the pointer or in the middle.
    fn refit(&mut self, cx: &mut Cx<Self>) {
        let to = sized();
        let was = std::mem::replace(&mut self.sizes, to);
        if was.text() != to.text() && self.settings.sidebar_width.is_none() {
            self.pane = side_pane(&self.settings);
        }
        if was == to {
            return;
        }
        // (Only the hours' own height is something to follow.)
        let hours = (was.text(), was.spacing) == (to.text(), to.spacing);
        week::refit(self, was, self.week.pointer, hours, cx);
        self.month.refit();
        self.rework(cx);
        cx.refresh();
    }

    /// An hour gets another height, and what is at `at` in the window
    /// stays there.
    pub fn zoom(&mut self, by: f32, at: olo_kit::Point<olo_kit::Pixels>, last: bool, cx: &mut Cx<Self>) {
        let was = sized();
        let to = was.zoomed(was.zoom() * by);
        if to != was {
            sizes::set(to);
            self.sizes = to;
            self.settings.hour = to.zoom();
            week::refit(self, was, Some(at), false, cx);
            self.rework(cx);
        }
        if last {
            self.save();
        }
    }

    pub fn change_sets(&mut self, f: impl FnOnce(&mut Sets, &Book)) {
        f(&mut self.sets, &self.book);
        let text = self.sets.write();
        // (Shown at once, and written down behind it.)
        let mut book = (*self.book).clone();
        book.meta.insert(datebook_core::sets::KEY.into(), text.clone());
        self.book = Arc::new(book);
        hub().write(move |s| s.set_meta(datebook_core::sets::KEY, &text));
    }

    pub fn set_name(&self, set: &str) -> String {
        match set.split_once(':') {
            Some(("account", a)) => self.account_name(a),
            Some((_, name)) => name.to_owned(),
            None => w("Everything").into(),
        }
    }

    fn look_for_service(&mut self, cx: &mut Cx<Self>) {
        if !self.settings.background || !self.settings.welcomed {
            return;
        }
        let to = cx.messenger();
        std::thread::spawn(move || {
            crate::service::keep_running();
            to.send(Msg::Service(crate::service::running()));
        });
    }

    /// Looks where calendar files open. `ours`: in Datebook, from now on.
    fn look_for_files(&mut self, ours: bool, cx: &mut Cx<Self>) {
        let to = cx.messenger();
        std::thread::spawn(move || {
            let trouble = if ours { opens::choose().err() } else { None };
            to.send(Msg::Files(opens::look(), trouble));
        });
    }

    // Keys and commands.

    fn escape(&mut self, cx: &mut Cx<Self>) -> bool {
        if drag::cancel(self, cx) || card::put_back(self, cx) {
            return true;
        }
        if self.plan.is_some() {
            return fields::cancel(self, cx) || plan::cancel(self, cx);
        }
        // (A new event goes, as with Cancel, unless another line of it is
        // being typed in.)
        let title = self.card.as_ref().and_then(|c| c.edit.as_ref()).is_none_or(|e| e.what == What::Title);
        let new = self.card.as_ref().is_some_and(|c| c.fresh.as_ref().is_some_and(|f| !f.sent));
        if new && title {
            fields::cancel(self, cx);
            self.delete(acts::NEW, cx);
            return true;
        }
        if fields::cancel(self, cx) {
            return true;
        }
        let did = self.close_card(cx) || self.stop_finding(cx) || std::mem::take(&mut self.strip.month) || std::mem::take(&mut self.over) || self.on.take().is_some() || {
            let run = self.run.take().is_some();
            if run {
                self.rework(cx);
            }
            run
        };
        cx.invalidate();
        did
    }

    pub fn key(&mut self, e: &KeyDownEvent, cx: &mut Cx<Self>) -> bool {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if key == "escape" {
            return self.escape(cx);
        }
        if let Some(to) = self.opening.filter(|_| !m.control && !m.alt && !m.platform) {
            // (A key that types nothing does nothing: Delete is not for the
            // event now either.)
            match (e.keystroke.key_char.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)), to) {
                (Some(typed), Opens::Search) => self.search.update(cx, |f, cx| f.field().update(cx, |f, cx| f.insert(typed, cx))),
                (Some(typed), Opens::Card) => card::type_in(self, typed, cx),
                (None, _) => {}
            }
            return true;
        }
        // (What Olo makes of ⌘[ and ⌘] for the apps that aren't its own.)
        if m.alt && !m.control && !m.platform && !m.shift && matches!(key, "left" | "right") && !self.welcomes() && self.trouble.is_none() {
            return self.command(if key == "left" { "back" } else { "next" }, cx);
        }
        // (And of ⌘ with an arrow: Home and End. ⌥ with one comes as Control
        // with it. A field takes all of these first, for its caret.)
        if !m.alt && !m.platform && !m.shift && self.opening.is_none() && !self.welcomes() && self.trouble.is_none() {
            match (key, m.control) {
                ("home", false) => return self.command("back", cx),
                ("end", false) => return self.command("next", cx),
                // (A month and a year don't go by a day.)
                ("left" | "right", true) if matches!(self.shape, Shape::Hours | Shape::Strip) => {
                    self.uncover(cx);
                    return self.command(if key == "left" { "slide:-1" } else { "slide:1" }, cx);
                }
                _ => {}
            }
        }
        if m.control || m.alt || m.platform || !self.focus.is_focused(cx) || self.welcomes() {
            return false;
        }
        let typed = e.keystroke.key_char.as_deref().unwrap_or(key);
        match (typed, key) {
            _ if self.plan.is_some() && plan::key(self, key, cx) => true,
            (_, "up" | "down" | "left" | "right") if self.shape == Shape::Year => {
                year::step(self, key, cx);
                true
            }
            (_, "enter") if self.shape == Shape::Year => self.command(&format!("open-week:{}", self.at()), cx),
            (_, "up" | "down" | "left" | "right") => self.step(key, cx),
            (_, "enter") | ("e", _) => self.command("open-event", cx),
            (_, "delete" | "backspace") => self.command("delete", cx),
            ("c" | "n", _) => self.command("new-event", cx),
            ("z", _) => self.command("undo", cx),
            ("t", _) => self.command("today", cx),
            ("j", _) => self.command("next", cx),
            ("k", _) => self.command("back", cx),
            ("d", _) => self.command("view:day", cx),
            ("w", _) => self.command("view:week", cx),
            ("m", _) => self.command("view:month", cx),
            ("y", _) => self.command("view:year", cx),
            ("g", _) => self.command("go-to", cx),
            ("/", _) => self.command("find", cx),
            ("r", _) => self.command("sync", cx),
            ("f", _) => self.command("find-time", cx),
            ("i", _) => self.command("asked", cx),
            ("?", _) => self.command("letters", cx),
            _ => false,
        }
    }

    /// The keys that open New Event whatever app is in front.
    fn keys_menu(&self) -> Menu {
        let now = &self.settings.new_key;
        let mut menu = Menu::new(w("New Event from Anywhere")).item(w("Off"), "new-key:off").english("Off").checked(now.is_empty()).separator();
        for (n, (keys, said)) in keys::CHOICES.iter().enumerate() {
            menu = menu.item(*said, format!("new-key:{}", n + 1)).checked(now == keys);
        }
        let state = self.book.meta.get(keys::STATE).and_then(|s| s.strip_prefix(now.as_str())).map(str::trim).filter(|_| !now.is_empty());
        match state {
            Some(keys::NO) => menu.separator().note(w("You said no to these keys. Choose them again to be asked again.")),
            Some(keys::TAKEN) => menu.separator().note(w("Another app has these keys.")),
            _ => menu,
        }
    }

    /// The booking pages: a click copies the link. None: there are none.
    fn booking_menu(&self) -> Option<Menu> {
        let all = &self.settings.booking;
        if all.is_empty() {
            return None;
        }
        let (mut menu, mut less) = (Menu::new(w("Copy Booking Link")), Menu::new(w("Remove")));
        for (n, (name, _)) in all.iter().enumerate() {
            menu = menu.item(name.clone(), format!("booking:{n}"));
            less = less.item(name.clone(), format!("booking-remove:{n}"));
        }
        Some(menu.separator().item(w("Add a Page…"), "booking").english("Add a Page…").submenu(less))
    }

    pub fn templates(&self) -> Templates {
        Templates::read(self.book.meta.get(templates::KEY).map(String::as_str))
    }

    fn templates_menu(&self) -> Option<Menu> {
        let all = self.templates();
        let (mut menu, mut less) = (Menu::new(w("New From Template")), Menu::new(w("Remove")));
        for name in all.names() {
            menu = menu.item(name.to_owned(), format!("template:{name}"));
            less = less.item(name.to_owned(), format!("template-remove:{name}"));
        }
        all.names().next().is_some().then(|| menu.separator().submenu(less))
    }

    /// The sets of calendars, the one in use ticked.
    pub fn sets_menu(&self) -> Menu {
        let mut sets = Menu::new(w("Sets"));
        for (n, set) in self.sets.all(&self.book).into_iter().enumerate() {
            sets = sets.item(self.set_name(&set), format!("set:{set}")).checked(self.sets.now == set);
            if n < 9 {
                // (Not ⌃: Olo goes to a workspace with that.)
                let key = olo_kit::keys::evdev(&(n + 1).to_string());
                sets = sets.shortcut(olo_kit::keys::Shortcut { key, shift: false, command: true, alt: true });
            }
        }
        let sets = sets.separator().item(w("New Set…"), "new-set").english("New Set…");
        sets.item(w("Remove This Set"), "remove-set").english("Remove This Set").enabled(self.sets.now.starts_with("set:"))
    }

    pub fn menus(&self) -> Vec<Menu> {
        let add = |m: Menu, english: &'static str, command: &str| m.item(w(english), command.to_owned()).english(english);
        let plans = self.plan.is_some();
        let days = !self.welcomes() && self.trouble.is_none();
        // (While a time is found, there is one thing to do.)
        let ready = days && !plans;
        let s = &self.settings;
        // (The kit names About after the app's id, and says the app is a
        // part of Olo.)
        let app = Menu::new(w("Calendar"))
            .item(say!("About {}", "Datebook"), olo_kit::app_menu::ABOUT)
            .english("About Datebook");
        // (A build that never looks says nothing about it.)
        let app = if update::updates().is_some() {
            let app = add(app, "Check for Updates…", "check-updates");
            add(app, "Check for Updates Automatically", "updates").checked(s.updates)
        } else {
            app
        };
        let app = app
            .separator()
            .item(say!("{}…", w("Keyboard Shortcuts")), olo_kit::app_menu::SHORTCUTS)
            .english("Keyboard Shortcuts…");
        let app = add(app, "Single Keys…", "letters").separator();
        let some = self.new_calendar(None).is_some();
        let app = add(app, "New Event…", "new-event").key("n").enabled(ready && some);
        let app = if self.new_status().is_some() {
            let mut of = Menu::new(w("New Status"));
            for (said, word) in [("Focus Time…", "focus"), ("Out of Office…", "away"), ("Working Location…", "place")] {
                of = add(of, said, &format!("new-status:{word}"));
            }
            app.submenu(of.enabled(ready))
        } else {
            app
        };
        let app = match self.templates_menu() {
            Some(menu) => app.submenu(menu.enabled(ready && some)),
            None => app,
        };
        let app = add(app, "New Calendar…", "new-calendar").enabled(ready && self.book.accounts.iter().any(|a| keeper(&a.account.address) == Keeper::Google)).separator();
        let app = match self.booking_menu() {
            Some(menu) => app.submenu(menu),
            None => add(app, "Copy Booking Link…", "booking"),
        };
        let app = add(app, "Sync Now", "sync").key("r").enabled(!self.book.accounts.is_empty());
        let app = add(app, "Accounts…", "accounts").separator();
        let app = add(app, "Reminders", "reminders").checked(s.reminders);
        let app = add(app, "Invitations", "invitations").checked(s.invitations);
        let app = app.submenu(self.keys_menu());
        let files = add(Menu::new(w("Calendar Files")), "Use Datebook", "calendar-files").checked(self.files == Where::Here).enabled(self.files != Where::Here).separator();
        let app = app.submenu(add(files, "Check When Datebook Opens", "ask-files").checked(s.ask_files));
        let app = add(app, "Read-only", "read-only").checked(self.read_only()).enabled(self.loaded).separator();
        let app = add(app, "Close", "close").key("w").item(w("Quit"), "quit").english("Quit").key("q");

        let one = self.about();
        let has = one.is_some() && ready;
        let may = |t: Touch| ready && one.as_ref().is_some_and(|i| i.key != acts::NEW && self.may(&i.h, t));
        let edit = self.acts.history.edit_items(Menu::new(w("Edit"))).separator();
        let edit = edit.item(w("Copy"), "copy-text").english("Copy").key("c").enabled(has);
        let edit = add(edit, "Duplicate", "duplicate").key("d").enabled(has && !self.read_only());
        let edit = add(edit, "Delete…", "delete").key("backspace").enabled(may(Touch::Away)).separator();
        let edit = add(edit, "Find…", "find").key("f").enabled(ready);

        let link = one.as_ref().is_some_and(|i| !i.h.event.link.is_empty());
        let video = one.as_ref().is_some_and(|i| i.h.event.video.is_some());
        let fresh = one.as_ref().is_some_and(|i| i.key == acts::NEW);
        let event = add(Menu::new(w("Event")), "Open", "open-event").key("o").enabled(has);
        let event = add(event, "Join", "join").key("j").enabled(ready && (video || self.next.as_ref().is_some_and(|n| n.h.event.video.is_some()))).separator();
        // (What the filled button does.)
        let event = match card::last(self).filter(|_| days) {
            Some((said, _, may)) => event.item(said, "finish").key("enter").enabled(may).separator(),
            None => event,
        };
        let finds = days && !plans && one.as_ref().is_some_and(|i| plan::may(self, &i.h));
        let mut event = add(event, "Find a Time…", "find-time").enabled(finds);
        if let Some(i) = one.as_ref().filter(|_| ready) {
            if i.key != acts::NEW && i.h.copies().any(|e| e.repeats()) {
                event = add(event, "Previous Occurrence", "occurrence:back").shift_key("[");
                event = add(event, "Next Occurrence", "occurrence:next").shift_key("]").separator();
            }
            if let Some(now) = i.h.copies().find_map(|e| e.reply).filter(|_| may(Touch::Answer)) {
                let mut reply = Menu::new(w("Reply"));
                for (said, r) in [("Yes", Reply::Yes), ("Maybe", Reply::Maybe), ("No", Reply::No)] {
                    reply = add(reply, said, &format!("reply:{}", said.to_lowercase())).checked(now == r);
                }
                event = event.submenu(reply);
            }
            if may(Touch::Rest) {
                event = event.submenu(fields::move_menu(self, &i.h));
            }
            // (Only Google has a colour for one event.)
            if may(Touch::Own) && self.copy_for(&i.h, Touch::Own).is_ok_and(|h| change::is_google(&h.event.calendar)) {
                event = event.submenu(fields::colour_menu(self, &i.h));
            }
            if let Some(menu) = fields::busy_menu(self, &i.h).filter(|_| i.key != acts::NEW) {
                event = event.submenu(menu.enabled(!self.read_only()));
            }
            event = event.separator();
        }
        let event = add(event, "Save as Template…", "template-save").enabled(has && !fresh);
        let event = add(event, "Copy Link", "copy-link").enabled(has && link);
        let event = add(event, "Copy as Text", "copy-text").enabled(has);
        let event = add(event, "Open in Google Calendar", "google").enabled(has && link);

        let go = add(Menu::new(w("Go")), "Today", "today").key("t").enabled(days);
        // (Not ⌘ with an arrow, which does the same: Olo makes Home and End
        // of those, but for its own apps, and a menu's keys are those that
        // arrive. `key` has them.)
        let go = add(go, "Back", "back").key("[").enabled(days);
        let go = add(go, "Forward", "next").key("]").enabled(days);
        let go = add(go, "Go to Date…", "go-to").shift_key("t").enabled(ready).separator();
        let go = add(go, "Next Meeting", "next-meeting").enabled(ready);
        let go = add(go, "Unanswered Invitations", "asked").checked(self.found.as_ref().is_some_and(|f| f.asks)).enabled(ready);
        let waiting = self.side.asks.len();
        let go = if waiting > 0 { go.detail(waiting.to_string()) } else { go };
        let go = if plans { add(go, "Next Free Time", "next-free") } else { go };

        let kind = s.kind();
        let look = Menu::new(w("View"));
        let look = add(look, "Day", "view:day").key("1").checked(kind == Kind::Day).enabled(ready);
        let look = add(look, "Week", "view:week").key("2").checked(kind == Kind::Week).enabled(ready);
        let look = add(look, "Month", "view:month").key("3").checked(kind == Kind::Month).enabled(ready);
        let look = add(look, "Year", "view:year").key("4").checked(kind == Kind::Year).enabled(ready).separator();
        let mut days = Menu::new(w("Days"));
        for n in 1..=14u8 {
            days = days.item(words::count(n as usize, "1 Day", "{n} Days"), format!("days:{n}")).checked(kind == Kind::Week && s.days == n && self.run.is_none());
        }
        let look = look.submenu(days.enabled(ready));
        let look = add(look, "Start on Today", "from-today").checked(s.from_today).enabled(ready);
        // (The other views always have them.)
        let week = kind == Kind::Week;
        let look = add(look, "Hide Weekends", "weekends").checked(s.hide_weekends && week).enabled(ready && week);
        let look = add(look, "Declined Events", "declined").checked(s.declined).enabled(ready);
        let look = if self.tasks.here { add(look, "Tasks from Tickbox", "tasks").checked(s.tasks).enabled(ready) } else { look };
        let look = add(look, "Side by Side", "side-by-side").checked(s.side_by_side).enabled(ready && self.book.accounts.len() > 1);
        let look = add(look, "Colleague…", "colleague").enabled(ready);
        let look = add(look, "Time Zone…", "zone").checked(s.zone.is_some()).enabled(ready).separator();
        let z = sized();
        let mut text = Menu::new(w("Text Size"));
        text = add(text, "Bigger Text", "bigger").key("+").enabled(z.text() < sizes::MOST_TEXT);
        text = add(text, "Smaller Text", "smaller").key("-").enabled(z.text() > sizes::LEAST_TEXT);
        text = add(text, "Usual Text Size", "usual-text").key("0").enabled(z.text() != sizes::USUAL_TEXT).separator();
        for n in sizes::LEAST_TEXT..=sizes::MOST_TEXT {
            text = text.item(say!("{} Points", n), format!("text-size:{n}")).checked(z.text() == n);
        }
        let look = look.submenu(text);
        let mut spacing = Menu::new(w("Spacing"));
        for (name, s) in [("Compact", Spacing::Compact), ("Standard", Spacing::Standard), ("Roomy", Spacing::Roomy)] {
            spacing = add(spacing, name, &format!("spacing:{}", s.word())).checked(z.spacing == s);
        }
        let look = look.submenu(spacing);
        let hours = add(Menu::new(w("Hour Height")), "Taller Hours", "hours:taller").enabled(z.zoomed(z.zoom() * 1.01) != z);
        let hours = add(hours, "Shorter Hours", "hours:shorter").enabled(z.zoomed(z.zoom() * 0.99) != z).separator();
        let hours = add(hours, "Usual Hour Height", "hours:usual").enabled(z.zoom() != 1.0);
        // (Olo's Reduce motion goes before it.)
        let still = olo_kit::reduce_motion();
        let look = add(look.submenu(hours), "Animations", "animations").checked(s.animations && !still).enabled(!still).separator();
        let look = look.submenu(self.sets_menu().enabled(ready)).separator();
        let side = if self.beside(self.wide) || self.wide == 0.0 { s.sidebar } else { self.over };
        let look = add(look, "Show Sidebar", "sidebar").key("s").checked(side).enabled(ready);
        vec![app, edit, event, go, look]
    }

    fn toggle(&mut self, f: impl FnOnce(&mut Settings) -> &mut bool, cx: &mut Cx<Self>) {
        let on = f(&mut self.settings);
        *on = !*on;
        self.save();
        self.week.placed = false;
        self.refresh_width();
        self.rework(cx);
    }

    /// The widths are worked out again when the window is next drawn.
    pub fn refresh_width(&mut self) {
        self.wide = 0.0;
    }

    fn set_kind(&mut self, k: Kind, cx: &mut Cx<Self>) {
        self.uncover(cx);
        self.close_card(cx);
        if self.settings.kind() != k {
            // (A month was scrolled: its day comes along.)
            if self.shape == Shape::Month {
                let named = self.month.named(self.today());
                if !self.month.has(self.at()) {
                    self.day = Some(first_of_month(named));
                }
            }
            self.settings.view = k.word().into();
            self.week.placed = false;
            self.save();
        }
        self.run = None;
        self.refresh_width();
        self.rework(cx);
    }

    /// ⌘Return: what the filled button does. What is only half typed goes
    /// first, as with Return, or a guest would miss the mail.
    fn finish(&mut self, cx: &mut Cx<Self>) -> bool {
        let Some((_, command, true)) = card::last(self) else { return false };
        if fields::half(self, cx) {
            fields::entered(self, cx);
            return true;
        }
        self.act(command, cx)
    }

    fn act(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        let (name, rest) = command.split_once(':').unwrap_or((command, ""));
        let rest = rest.to_owned();
        if !matches!(name, "about" | "letters" | "sync" | "accounts" | "turn-on" | "integrations" | "welcomed" | "close" | "quit" | "reminders" | "invitations" | "new-key" | "read-only" | "show" | "room-for" | "check" | "calendar-files" | "calendar-files-later" | "ask-files" | "check-updates" | "updates" | "update-install" | "update-stop" | "update-page" | "update-sure" | "update-later") && (self.welcomes() || !self.loaded) {
            return false;
        }
        if name == "finish" {
            return self.finish(cx);
        }
        if let Some(did) = plan::act(self, name, &rest, cx) {
            return did;
        }
        if let Some(did) = others::act(self, name, &rest, cx) {
            return did;
        }
        if let Some(did) = fields::act(self, name, &rest, cx) {
            return did;
        }
        if let Some(did) = update::act(self, name, cx) {
            return did;
        }
        if let Some(did) = shows::act(self, name, &rest, cx) {
            return did;
        }
        match name {
            "new-event" => return quick::open(self, &rest, cx),
            "new-status" => return quick::open_kind(self, &rest, cx),
            // (“2027-01-14T12:30+60”: then, for so many minutes.)
            "new-at" => {
                let Some((at, n)) = rest.split_once('+').and_then(|(d, n)| Some((d.parse::<jiff::civil::DateTime>().ok()?, n.parse::<i64>().ok()?))) else { return false };
                let Ok(start) = at.to_zoned(self.now.time_zone().clone()) else { return false };
                let end = start.saturating_add(n.clamp(1, 7 * 24 * 60).minutes());
                self.begin(&start, &end, false, None, cx);
            }
            "new-calendar" => return follow(Some(NEW_CALENDAR)),
            "template" => return self.use_template(&rest, cx),
            "template-save" => return forms::template(self, cx),
            "template-keep" => return self.keep_template(&rest),
            "template-remove" => {
                hub().write(move |s| {
                    let mut all = Templates::read(s.meta(templates::KEY)?.as_deref());
                    all.remove(&rest);
                    s.set_meta(templates::KEY, &all.write())
                });
            }
            "booking" if rest.is_empty() => forms::booking(self, cx),
            "booking" => match rest.parse::<usize>().ok().and_then(|n| self.settings.booking.get(n)) {
                Some((_, link)) => view::copy(link.clone()),
                None => return false,
            },
            "booking-add" => {
                let Some((name, link)) = forms::booking_page(&rest, &self.settings.booking) else { return false };
                view::copy(link.clone());
                self.settings.booking.push((name, link));
                self.save();
            }
            "booking-remove" => {
                let Some(n) = rest.parse::<usize>().ok().filter(|n| *n < self.settings.booking.len()) else { return false };
                self.settings.booking.remove(n);
                self.save();
            }
            "add-event" => {
                card::commit(self, cx);
                self.make(None, cx);
            }
            "discard" => {
                fields::cancel(self, cx);
                self.delete(acts::NEW, cx);
            }
            "revert" => self.revert(cx),
            "send" => self.send_changes(if rest == "mail" { datebook_core::change::Mail::All } else { datebook_core::change::Mail::Nobody }, cx),
            "edit" => {
                let Some(what) = What::of(&rest) else { return false };
                if self.card.is_none() {
                    let Some(key) = self.on.clone() else { return false };
                    self.open(&key, cx);
                }
                return card::edit(self, what, cx);
            }
            "card-menu" => {
                let Some(b) = self.card.as_ref().and_then(card::Card::bounds) else { return false };
                let at = olo_kit::point(b.left(), b.top() + olo_kit::px(olo_kit::menu::BAR_HEIGHT));
                return fields::menu(self, &rest, at, cx);
            }
            "invite" => fields::invite(self, &rest, "", cx),
            "uninvite" => fields::uninvite(self, &rest, cx),
            // (A room by its address: booked, off the list, or another for it.)
            "room" => rooms::book(self, &rest, "", None, cx),
            "remove-room" => {
                card::commit(self, cx);
                rooms::remove(self, &rest, cx);
            }
            "another-room" => {
                if self.card.is_none() {
                    let Some(key) = self.on.clone() else { return false };
                    self.open(&key, cx);
                }
                return fields::another(self, &rest, cx);
            }
            "copy" => view::copy(rest),
            "reply" => {
                let Some(answer) = answer_of(&rest) else { return false };
                card::commit(self, cx);
                let Some(key) = self.on.clone() else { return false };
                let note = self.card.as_mut().map(|c| std::mem::take(&mut c.note)).filter(|n| !n.is_empty());
                self.reply(&key, answer, note, cx);
            }
            "delete" | "duplicate" => {
                card::commit(self, cx);
                let Some(key) = self.on.clone() else { return false };
                if name == "delete" { self.delete(&key, cx) } else { self.duplicate(&key, None, cx) }
            }
            // (“1+0”: a day later. “0+-15”: a quarter earlier.)
            "nudge" => {
                let Some((d, m)) = rest.split_once('+').and_then(|(d, m)| Some((d.parse().ok()?, m.parse().ok()?))) else { return false };
                return drag::nudge(self, d, m, cx);
            }
            "undo" | "redo" => return self.undo(name == "redo", cx),
            "held" => return self.held(&rest),
            "busy" => return CalId::parse(&rest).is_some_and(|c| self.show_busy(&c, cx)),
            "busy-correct" => return self.correct_busy(cx),
            "read-only" => {
                let on = if rest.is_empty() { !self.read_only() } else { rest == "yes" };
                self.set_read_only(on, cx);
            }
            "calendar-colour" => {
                let Some((n, id)) = rest.split_once(':').and_then(|(n, id)| Some((n.parse::<usize>().ok()?, CalId::parse(id)?))) else { return false };
                let Some(c) = n.checked_sub(1).and_then(|n| datebook_core::model::EVENT_COLOURS.get(n)) else { return false };
                let hex = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
                self.change_calendar("Change Colour", &id, one("backgroundColor", serde_json::json!(hex)), cx);
            }
            "standard-reminder" => {
                let Some((n, id)) = rest.split_once(':').and_then(|(n, id)| Some((n.parse::<i64>().ok(), CalId::parse(id)?))) else { return false };
                let to: Vec<_> = n.iter().map(|n| serde_json::json!({ "method": "popup", "minutes": n })).collect();
                self.change_calendar("Change Reminder", &id, one("defaultReminders", serde_json::json!(to)), cx);
            }
            "rename-calendar" => forms::rename_calendar(self, &rest, cx),
            "new-here" => {
                let Some(id) = CalId::parse(&rest) else { return false };
                self.used(&id);
            }
            "today" => {
                self.week.placed = false;
                self.go(None, cx);
            }
            "back" => self.turn(false, cx),
            "next" => self.turn(true, cx),
            "slide" => match rest.parse() {
                Ok(n) => self.slide(n, cx),
                Err(_) => return false,
            },
            "goto" => match words::read_day(&rest, self.today()) {
                Some(d) => self.go(Some(d), cx),
                None => return false,
            },
            "days-shown" => {
                // (“2027-01-12+3”: exactly these.)
                let Some((d, n)) = rest.split_once('+').and_then(|(d, n)| Some((d.parse().ok()?, n.parse::<usize>().ok()?))) else { return false };
                self.close_card(cx);
                self.run = Some(Run { first: d, count: n.clamp(1, 14), picked: true });
                if self.settings.kind() != Kind::Week {
                    self.settings.view = Kind::Week.word().into();
                    self.save();
                }
                self.refresh_width();
                self.rework(cx);
            }
            "go-to" => forms::go_to(self, cx),
            "view" => match Kind::of(&rest) {
                Some(k) => self.set_kind(k, cx),
                None => return false,
            },
            "days" => {
                let Some(n) = rest.parse::<u8>().ok().filter(|n| (1..=14).contains(n)) else { return false };
                self.settings.days = n;
                self.settings.view = Kind::Week.word().into();
                self.run = None;
                self.save();
                self.refresh_width();
                self.rework(cx);
            }
            "from-today" => self.toggle(|s| &mut s.from_today, cx),
            "tasks" => tasks::turn(self, cx),
            "task" => return tasks::show(self, &rest, cx),
            "weekends" => self.toggle(|s| &mut s.hide_weekends, cx),
            "declined" => self.toggle(|s| &mut s.declined, cx),
            "side-by-side" => {
                self.toggle(|s| &mut s.side_by_side, cx);
                if self.settings.side_by_side && self.settings.kind() != Kind::Day {
                    self.set_kind(Kind::Day, cx);
                }
            }
            "reminders" => {
                self.settings.reminders = !self.settings.reminders;
                self.save();
            }
            "invitations" => {
                self.settings.invitations = !self.settings.invitations;
                self.save();
            }
            "calendar-files" => self.look_for_files(true, cx),
            "calendar-files-later" => self.not_now = true,
            "ask-files" => {
                self.not_now = false;
                self.settings.ask_files = rest != "no" && !self.settings.ask_files;
                self.save();
                if self.settings.ask_files {
                    self.look_for_files(false, cx);
                }
            }
            "animations" => {
                self.settings.animations = !self.settings.animations;
                motion::set(self.settings.animations);
                self.save();
            }
            "new-key" => {
                let n = rest.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                let Some(keys) = n.map_or((rest == "off").then_some(""), |n| Some(keys::CHOICES.get(n)?.0)) else { return false };
                // (Chosen again, the desktop asks again.)
                hub().write(|s| s.set_meta(keys::STATE, ""));
                self.settings.new_key = keys.into();
                self.save();
            }
            "held-show" => self.show_held(cx),
            "gone-drop" => self.drop_gone(cx),
            "zone" if rest.is_empty() => forms::zone(self, cx),
            "zone" => {
                self.settings.zone = (rest != "none").then_some(rest).filter(|z| TimeZone::get(z).is_ok());
                self.save();
                self.week.placed = false;
                self.rework(cx);
            }
            "bigger" | "smaller" | "usual-text" | "text-size" => {
                let now = sized().text();
                let to = match name {
                    "bigger" => now + 1,
                    "smaller" => now - 1,
                    "usual-text" => sizes::USUAL_TEXT,
                    _ => match rest.parse() {
                        Ok(n) => n,
                        Err(_) => return false,
                    },
                };
                self.resize(Sizes::new(to, sized().spacing, sized().zoom()), cx);
            }
            "spacing" => match Spacing::of(&rest) {
                Some(s) => self.resize(Sizes::new(sized().text(), s, sized().zoom()), cx),
                None => return false,
            },
            "hours" => {
                let z = sized();
                let to = match rest.as_str() {
                    "taller" => z.zoom() * 1.25,
                    "shorter" => z.zoom() / 1.25,
                    "usual" => 1.0,
                    n => match n.parse() {
                        Ok(n) => n,
                        Err(_) => return false,
                    },
                };
                self.resize(z.zoomed(to), cx);
            }
            "set" => {
                let all = self.sets.all(&self.book);
                let Some(to) = rest.parse::<usize>().ok().and_then(|n| all.get(n.checked_sub(1)?)).or_else(|| all.iter().find(|s| **s == rest)).cloned() else { return false };
                self.change_sets(|s, _| s.now = to);
                self.rework(cx);
            }
            "new-set" if rest.is_empty() => forms::new_set(self, cx),
            "new-set" => {
                self.change_sets(|s, b| _ = s.add(b, &rest));
                self.rework(cx);
            }
            "remove-set" => {
                self.change_sets(|s, _| _ = s.remove());
                self.rework(cx);
            }
            "calendar" => {
                let Some(id) = CalId::parse(&rest) else { return false };
                let Some(on) = self.book.calendar(&id).map(|c| self.shows(c)) else { return false };
                self.change_sets(|s, _| s.tick(&id, !on));
                self.rework(cx);
            }
            "only" => {
                let Some(id) = CalId::parse(&rest) else { return false };
                self.change_sets(|s, b| s.only(b, &[id]));
                self.rework(cx);
            }
            "calendar-reminds" => {
                let Some(id) = CalId::parse(&rest) else { return false };
                let Some(on) = self.book.calendar(&id).map(|c| c.reminds) else { return false };
                hub().write(move |s| s.set_own(&id, "reminds", serde_json::Value::Bool(!on)));
            }
            "rename-account" => forms::rename_account(self, &rest, cx),
            "sidebar" => {
                if self.wide >= WIDE {
                    self.settings.sidebar = !self.settings.sidebar;
                    self.save();
                    self.refresh_width();
                } else {
                    self.close_card(cx);
                    self.over = !self.over;
                }
                self.rework(cx);
            }
            "tab" => {
                self.settings.calendars = rest == "calendars";
                self.stop_finding(cx);
                self.save();
            }
            "strip-month" => self.strip.month = !self.strip.month,
            "find" => {
                // (Where the field comes with the list, the last search comes
                // back, to go on with or to type over.)
                let words = match self.search.read(cx).text(cx) {
                    _ if !rest.is_empty() => rest,
                    "" if !view::has_field(self, self.wide) => self.sought.clone(),
                    now => now.to_owned(),
                };
                self.find(&words, cx);
            }
            "found" => {
                // (The one that the arrows chose, or else the first.)
                let chosen = |f: &Found| f.listed().find(|i| self.on.as_ref() == Some(&i.key)).or(f.listed().next()).map(|i| i.key.clone());
                let Some(key) = self.found.as_ref().filter(|f| !f.asks).and_then(chosen) else { return false };
                return self.open_lit(&key, cx);
            }
            "stop-finding" => return self.stop_finding(cx),
            "asked" => {
                self.close_card(cx);
                self.let_go(cx);
                self.found = Some(Found { asks: true, done: true, ..Found::default() });
                if !self.beside(self.wide) {
                    self.over = false;
                }
                self.rework(cx);
            }
            "answer" => {
                let Some((answer, key)) = rest.split_once(':').and_then(|(a, k)| Some((answer_of(a)?, k.to_owned()))) else { return false };
                if self.item(&key).is_none() {
                    return false;
                }
                self.on = Some(key.clone());
                self.reply(&key, answer, None, cx);
            }
            "select" => self.choose(Some(rest), cx),
            "event" => return self.open_lit(&rest, cx),
            "open-event" => match self.on.clone() {
                Some(k) => return self.open(&k, cx),
                None => return false,
            },
            "occurrence" => return self.occur(rest == "next", cx),
            "close-card" => return self.close_card(cx),
            "card-guests" => match &mut self.card {
                Some(c) => c.unfold(),
                None => return false,
            },
            "join" => {
                let Some(i) = self.about().filter(|i| i.h.event.video.is_some()).or_else(|| self.next.clone()) else { return false };
                return follow(video::join(&self.book, &i.h).as_deref());
            }
            "join-next" => return follow(self.next.as_ref().and_then(|i| video::join(&self.book, &i.h)).as_deref()),
            "copy-video" => match self.about().and_then(|i| i.h.event.video.clone()) {
                Some(v) => view::copy(v.url),
                None => return false,
            },
            "copy-link" => match self.about().filter(|i| !i.h.event.link.is_empty()) {
                Some(i) => view::copy(i.h.event.link.clone()),
                None => return false,
            },
            "copy-text" => match self.about() {
                Some(i) => view::copy(card::as_text(self, &i.h)),
                None => return false,
            },
            "google" => return follow(self.about().and_then(|i| video::page(&i.h.event)).as_deref()),
            "map" => {
                let Some(place) = self.about().map(|i| fields::own_place(&i.h.event)).filter(|p| !p.is_empty()) else { return false };
                return follow(Some(&card::map(&place)));
            }
            "next-meeting" => {
                let Some(key) = side::coming(self) else { return false };
                return self.open_lit(&key, cx);
            }
            "sync" | "check" => {
                others::forget(self);
                hub().sync_now();
            }
            "accounts" => {
                self.close_card(cx);
                self.page = true;
                self.over = false;
            }
            "welcomed" => {
                self.page = false;
                self.settings.welcomed = true;
                self.save();
                self.look_for_service(cx);
                self.focus.focus(cx);
                self.refresh_width();
                self.rework(cx);
            }
            // (Each account has a project of its own at Google.)
            "turn-on" => {
                let off = self.book.accounts.iter().find(|a| if rest.is_empty() { a.state.why == Some(datebook_core::sync::Why::ApiOff) } else { a.account.address == rest });
                let Some(a) = off else { return false };
                return follow(Some(&datebook_core::account::enable_page(&a.account.address, &a.state.project)));
            }
            "integrations" => olo_kit::app_menu::open_settings("integrations"),
            "start-service" => self.look_for_service(cx),
            "letters" => forms::letters(&mut self.picker),
            "about" => forms::about(cx),
            // From another launch: an event, or a day.
            // (From a notification: ADDRESS/KEY.)
            "room-for" => {
                let Some((room, key)) = rest.split_once('/') else { return false };
                if !self.finds(key) {
                    (self.starting, self.starting_room) = (Some(key.to_owned()), Some(room.to_owned()));
                    return true;
                }
                return self.open_lit(key, cx) && fields::another(self, room, cx);
            }
            "show" => {
                if rest.contains('/') {
                    if !self.finds(&rest) {
                        self.starting = Some(rest);
                        return true;
                    }
                    return self.open_lit(&rest, cx);
                }
                let Some(d) = words::read_day(&rest, self.today()) else { return false };
                self.go(Some(d), cx);
            }
            "close" => cx.request_close(),
            "quit" => {
                if self.may_close(true, cx) {
                    olo_kit::quit();
                }
            }
            _ => return false,
        }
        cx.invalidate();
        true
    }

    /// Reminders of a meeting that begins soon, by who said yes to it.
    pub fn sure_of(h: &Happening) -> u8 {
        match h.event.reply {
            Some(Reply::Yes) | None => 0,
            Some(Reply::Maybe) => 1,
            Some(Reply::Waiting) => 2,
            Some(Reply::No) => 3,
        }
    }

    /// The right click's menu for an event.
    pub fn event_menu(&mut self, key: &str, at: olo_kit::Point<olo_kit::Pixels>, cx: &mut Cx<Self>) {
        if let Some(i) = self.item(key).filter(tasks::is) {
            return tasks::open(self, &i, cx);
        }
        self.choose(Some(key.to_owned()), cx);
        let mut all = self.menus();
        let add = |m: Menu, english: &'static str, command: &str, on: bool| m.item(w(english), command.to_owned()).english(english).enabled(on);
        let i = self.about();
        let gone = i.as_ref().is_some_and(|i| self.may(&i.h, Touch::Away));
        let menu = add(all.remove(2).separator(), "Duplicate", "duplicate", !self.read_only());
        let mut menu = add(menu, "Delete…", "delete", gone);
        menu.keys_from(&self.menus());
        self.menu_at(menu, at, cx);
    }

    /// The right click's menu for a calendar.
    pub fn calendar_menu(&mut self, id: &CalId, at: olo_kit::Point<olo_kit::Pixels>, cx: &mut Cx<Self>) {
        let Some(c) = self.book.calendar(id).cloned() else { return };
        let (key, google) = (id.key(), change::is_google(id));
        // (What is kept here changes nothing for anyone.)
        let may = !google || self.mode().takes(id);
        let menu = Menu::new(self.calendar_name(&c))
            .item(w("Show Only This"), format!("only:{key}"))
            .english("Show Only This")
            .separator()
            .item(w("Reminders"), format!("calendar-reminds:{key}"))
            .english("Reminders")
            .checked(c.reminds)
            .enabled(c.access > Access::Busy)
            .item(w("New Events Go Here"), format!("new-here:{key}"))
            .english("New Events Go Here")
            .checked(self.new_calendar(Some(&c.id.account)).is_some_and(|n| n == c.id))
            .enabled(self.takes(&c));
        let menu = if google { menu } else { menu.submenu(fields::standard_reminder(&c).enabled(self.takes(&c))) };
        let menu = match shows::menu(self, &c) {
            Some(m) => menu.submenu(m),
            None => menu,
        };
        let menu = menu
            .separator()
            .item(w("Rename…"), format!("rename-calendar:{key}"))
            .english("Rename…")
            .enabled(may)
            .submenu(fields::calendar_colours(&c.id, c.colour).enabled(may));
        self.menu_at(menu, at, cx);
    }

    /// Does a command once what is going on now is over.
    pub fn command_later(&mut self, command: String, cx: &mut Cx<Self>) {
        cx.send(Msg::Command(command));
    }

    /// Where the main part begins, under the header.
    pub fn origin(&self) -> olo_kit::Point<olo_kit::Pixels> {
        olo_kit::point(olo_kit::px(self.left(self.wide)), olo_kit::px(olo_kit::menu::BAR_HEIGHT + view::HEADER))
    }

    /// How high the main part is, between the header and the foot.
    pub fn room_high(&self) -> f32 {
        self.high - view::HEADER
    }

    pub fn menu_at(&mut self, menu: Menu, at: olo_kit::Point<olo_kit::Pixels>, cx: &mut Cx<Self>) {
        let view = cx.view_ref();
        olo_kit::menu::context_menu(cx, menu, at, move |cmd, cx| {
            let cmd = cmd.to_owned();
            view.update(cx, move |v: &mut Main, cx| _ = v.command(&cmd, cx));
        });
    }

    /// A day's events, in a menu: those that had no room.
    pub fn day_menu(&mut self, day: Date, keys: Option<Vec<String>>, at: olo_kit::Point<olo_kit::Pixels>, cx: &mut Cx<Self>) {
        let mut menu = Menu::new(words::day_heading(day, self.today()));
        for i in self.between(day, plus(day, 1)).iter().filter(|i| keys.as_ref().is_none_or(|k| k.contains(&i.key))) {
            let c = i.h.colours.first().copied().unwrap_or([128; 3]);
            let time: SharedString = if i.h.all_day || i.h.first_day() != day { w("all day") } else { words::hour(i.h.start.time()).into() };
            menu = menu.item(words::title(&i.h.event), format!("event:{}", i.key)).swatch(colour_of(c)).detail(time);
        }
        menu = menu.separator().item(w("Open Day"), format!("open-day:{day}")).english("Open Day");
        self.menu_at(menu, at, cx);
    }

    pub fn open_day(&mut self, day: Date, cx: &mut Cx<Self>) {
        self.day = Some(day).filter(|d| *d != self.today());
        self.set_kind(Kind::Day, cx);
    }
}

/// An answer as commands have it.
fn answer_of(word: &str) -> Option<Reply> {
    match word {
        "yes" => Some(Reply::Yes),
        "maybe" => Some(Reply::Maybe),
        "no" => Some(Reply::No),
        _ => None,
    }
}

pub fn first_of_month(d: Date) -> Date {
    d.first_of_month()
}

/// Opens a web page in the browser. Nothing else is ever opened.
pub fn follow(url: Option<&str>) -> bool {
    let Some(url) = url.filter(|u| u.starts_with("https://") || u.starts_with("http://")) else { return false };
    olo_kit::links::open_with_policy(url, olo_kit::links::Policy::WebOnly);
    true
}

/// Google's own page for it: Datebook would need to ask for more rights.
const NEW_CALENDAR: &str = "https://calendar.google.com/calendar/r/settings/createcalendar";

/// The main window.
pub fn main(saved: Saved) -> WindowHandle<Main> {
    open_window(WindowOptions::new("Datebook", 1180.0, 780.0).min_size(MIN.0, MIN.1).keep_size("main"), |cx| Main::new(cx, saved))
}

/// A window begins at today. A month shows some weeks before it, and one
/// looks back.
const BEFORE: i64 = 45;

/// From which day on a window needs the copy when it opens.
pub fn needs() -> Date {
    let today = datebook_core::clock::now().date();
    plus(if Settings::shared().kind() == Kind::Year { today.first_of_year() } else { today }, -BEFORE)
}

/// The window of the version this one replaced.
pub fn restore(state: &str) -> Option<WindowHandle<Main>> {
    let windows: Vec<String> = serde_json::from_str(state).ok()?;
    // (New Event has a state of its own, and so has a file's list.)
    let is_main = |w: &&String| serde_json::from_str::<serde_json::Value>(w).is_ok_and(|v| v.get("quick").is_none() && v.get("files").is_none());
    windows.iter().filter(is_main).find_map(|w| serde_json::from_str(w).ok()).map(main)
}

impl View for Main {
    type Message = Msg;

    fn message(&mut self, message: Msg, cx: &mut Cx<Self>) {
        match message {
            Msg::Told(Told::Book(b)) => {
                let h = hub();
                (self.book, self.loaded, self.trouble) = (b, h.loaded(), h.trouble());
                self.now = datebook_core::clock::now();
                let to = self.landed();
                self.go_after();
                self.rework(cx);
                if let Some((key, open)) = to.filter(|_| self.plan.is_none()) {
                    if open {
                        self.open_lit(&key, cx);
                    } else if let Some(i) = self.item(&key) {
                        self.bring(&i, cx);
                    }
                }
                if self.whole() {
                    fields::know(self);
                    for f in std::mem::take(&mut self.later) {
                        f(self, cx);
                    }
                    self.close_after(cx);
                }
                self.go_on(cx);
            }
            Msg::NameCalendar(id, name) => self.change_calendar("Rename Calendar", &id, one("summaryOverride", serde_json::json!(name)), cx),
            Msg::Shows(t) => self.turn_to("Show as Busy", t, cx),
            Msg::Acted(a) => self.acted(*a, cx),
            Msg::Planned(run, said) => plan::heard(self, run, said, cx),
            Msg::Others(run, said) => others::heard(self, run, said, cx),
            Msg::Rooms(run, said) => rooms::heard(self, run, said, cx),
            Msg::RoomsLate(run) => {
                if self.rooms.is_late(run) {
                    cx.invalidate();
                }
            }
            Msg::Typed(t) => quick::typed(self, *t, cx),
            Msg::Told(Told::Sync) => {
                let was = std::mem::replace(&mut self.running, hub().running());
                if was && !self.running {
                    others::after_round(self, cx);
                }
            }
            Msg::Told(Told::Tasks(t)) => {
                self.tasks = t;
                self.rework(cx);
            }
            Msg::Told(Told::Settings) => {
                self.settings = Settings::shared();
                sizes::set(self.settings.sizes());
                motion::set(self.settings.animations);
                self.refit(cx);
            }
            Msg::Command(c) => _ = self.command(&c, cx),
            Msg::SearchChanged => self.typed(cx),
            Msg::Found(run, hits) => {
                let whole = self.whole();
                if let Some(f) = self.found.as_mut().filter(|f| f.run == run) {
                    // (Before all is read there may be more.)
                    (f.to_come, f.were, f.ids, f.done) = (Item::all(hits.to_come), Item::all(hits.were), Some((run, hits.ids)), whole);
                    side::found(self);
                }
            }
            Msg::Tick => self.tick(cx),
            Msg::Service(on) => self.service = Some(on),
            Msg::Files(opens, trouble) => {
                self.files = opens;
                if let Some(why) = trouble {
                    let said = say!("Datebook couldn’t be chosen for calendar files: {}", why);
                    olo_kit::widgets::open_alert(cx, &w("Calendar Files"), "stop", &said, &[&w("OK")], |_, _| {});
                }
            }
            Msg::Update(said) => update::heard(self, said, cx),
            Msg::Opened(did, key) => tasks::opened(self, did, &key, cx),
        }
        cx.invalidate();
    }

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if let Some(d) = command.strip_prefix("open-day:").and_then(|d| d.parse().ok()) {
            self.open_day(d, cx);
            return true;
        }
        for (name, kind) in [("open-week:", Kind::Week), ("open-month:", Kind::Month)] {
            if let Some(d) = command.strip_prefix(name).and_then(|d| d.parse().ok()) {
                self.day = Some(d).filter(|d| *d != self.today());
                self.set_kind(kind, cx);
                return true;
            }
        }
        self.act(command, cx)
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        self.animate(cx);
        self.look_late(cx);
        view::body(self, cx)
    }

    fn window_activated(&mut self, active: bool, cx: &mut Cx<Self>) {
        if self.active != active {
            self.active = active;
            hub().front(active);
        }
        if active {
            // (Back from the page where the API is turned on.)
            if self.welcomes() && self.book.accounts.iter().any(|a| a.state.why.is_some()) {
                hub().sync_now();
            }
            // (Chosen elsewhere meanwhile, the offer goes.)
            if matches!(self.files, Where::Elsewhere(_)) && self.settings.ask_files && !self.not_now {
                self.look_for_files(false, cx);
            }
            update::consider(self, cx);
            self.tick(cx);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>) -> bool {
        self.may_close(false, cx)
    }

    fn window_closing(&mut self, _: &mut Cx<Self>) {
        if std::mem::take(&mut self.active) {
            hub().front(false);
        }
    }

    fn save_state(&mut self, cx: &mut Cx<Self>) -> Option<String> {
        serde_json::to_string(&Saved {
            day: self.day.map(|d| d.to_string()),
            run: self.run.map(SavedRun::of),
            on: self.on.clone(),
            // (One that waited for the copy still does.)
            card: self.card.is_some() || self.starting.is_some(),
            asks: self.found.as_ref().is_some_and(|f| f.asks),
            find: self.found.as_ref().is_some_and(|f| !f.asks).then(|| self.search.read(cx).text(cx).to_owned()),
            over: self.over,
            not_now: self.not_now,
            kept: self.card.as_ref().filter(|c| c.unsaved() || c.fresh.is_some() || c.edit.is_some() || !c.note.is_empty() || self.plan.is_some()).map(|c| Kept {
                parts: c.parts.clone(),
                first: c.first.clone(),
                fresh: c.fresh.clone().filter(|f| !f.sent),
                note: c.note.clone(),
                field: c.edit.as_ref().map(|e| (e.what.word().to_owned(), e.text(cx))),
                plan: self.plan.as_ref().map(|p| p.was.clone()),
            }).or_else(|| self.kept.take()),
        })
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn a_day_further_is_a_working_day_when_weekends_are_hidden() {
        let d = |day| date(2027, 1, day);
        assert_eq!(further(d(15), 1, true), d(18));
        assert_eq!(further(d(18), -1, true), d(15));
        assert_eq!(further(d(11), 5, true), d(18));
        // (Also from a weekend, which showed until it was hidden.)
        assert_eq!(further(d(16), 1, true), d(18));
        assert_eq!(further(d(17), -1, true), d(15));
        assert_eq!(further(d(15), 1, false), d(16));
    }

    /// What the version before this one had open: it didn't say whether the
    /// days were picked.
    #[test]
    fn the_days_of_an_older_version_are_read() {
        let old: Saved = serde_json::from_str(r#"{ "run": ["2027-01-12", 7] }"#).unwrap();
        let run = Run { first: date(2027, 1, 12), count: 7, picked: false };
        assert_eq!(old.run.and_then(|r| r.read()), Some(run));
        let new = serde_json::to_string(&SavedRun::of(Run { picked: true, ..run })).unwrap();
        assert_eq!(serde_json::from_str::<SavedRun>(&new).unwrap().read(), Some(Run { picked: true, ..run }));
    }
}
