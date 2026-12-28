//! Calendar files that are opened: one event becomes a New Event, several
//! stand in a list to choose from, and one that is there already shows
//! itself. Nothing is added before the person says so, and nobody who is
//! named in a file is invited.

use std::path::{Path, PathBuf};

use datebook_core::{
    Book, CalId, account,
    change::{Mail, No},
    clock,
    days::Happening,
    files::{self, Found, Nothing},
    model::{Access, Event},
    net::{Mode, READ_ONLY},
    queue::Done,
};
use jiff::tz::TimeZone;
use olo_kit::{
    Bounds, ClickEvent, Cx, Element, FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, Messenger, MouseButton, MouseDownEvent, MouseMoveEvent, Painter, ParentElement as _, Pixels,
    ScrollHandle, SharedString, Styled as _, View, WindowHandle, WindowOptions, agent, div, metrics as m, open_window, point, px, size, style, theme,
    undo::Purpose,
    widgets::{Button, MenuField, ScrollView, StringView, button_width, buttons::check_box_look},
};
use olo_sync::Mutex;
use olo_theme::Hue;
use serde::{Deserialize, Serialize};

use crate::{
    acts::{self, Acted, TYPED},
    draw,
    hub::{Ear, Told, hub},
    marks::{self, Mark},
    quick::{self, Known},
    say,
    win::{self, Settings},
    words::{self, count, w},
};

/// The files that a launch names, which it does before anything else.
/// None: it asks for something else.
pub fn named(args: &[String]) -> Option<Vec<PathBuf>> {
    let first = args.first()?;
    if first.is_empty() || first.starts_with('-') {
        return None;
    }
    let one = |a: &String| if a.starts_with("file:") { olo_kit::files::uri_list_paths(a) } else { vec![std::path::absolute(a).unwrap_or_else(|_| a.into())] };
    Some(args.iter().filter(|a| !a.is_empty()).flat_map(one).collect())
}

/// Where the person has one of these already: its key, when that is, and
/// whether the file has it at the same time.
type There = (String, String, bool);

/// An event from a file, as a window has it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct One {
    pub found: Found,
    pub there: Option<There>,
}

/// What was in some files.
pub struct Ready {
    /// What they are called.
    name: String,
    events: Result<Vec<One>, Why>,
}

enum Why {
    Nothing(Nothing),
    /// It can't be read at all.
    Closed,
}

/// Reads them on a thread of its own. The app hears of it as a `Ready`.
pub fn open(paths: Vec<PathBuf>) {
    let to = olo_kit::proxy();
    std::thread::spawn(move || to.send(read(&paths)));
}

fn read(paths: &[PathBuf]) -> Ready {
    let called = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match paths {
        [one] => called(one),
        all => count(all.len(), "1 file", "{n} files"),
    };
    let events = || {
        let mut texts = Vec::new();
        for p in paths {
            let bytes = olo_xdg::reference::read_bytes(p, files::LARGEST).ok_or(Why::Closed)?;
            texts.push(files::decode(&bytes));
        }
        let now = clock::now();
        let found = files::read(&texts, now.time_zone()).map_err(Why::Nothing)?;
        // (Without a copy that can be used there is nothing to compare
        // with. The window says that.)
        let accounts: Vec<_> = account::all().into_iter().filter(|a| a.allowed).collect();
        let (all, at) = (found.clone(), now.clone());
        let there = hub().wait(move |s| files::known(s, &accounts, &all, &at)).unwrap_or_else(|e| {
            tracing::warn!("what is there of a file: {e}");
            Vec::new()
        });
        let there = there.into_iter().map(|t| t.map(|t| (t.h.key(), words::when_short(&t.h, now.date()), t.same))).chain(std::iter::repeat(None));
        Ok(found.into_iter().zip(there).map(|(found, there)| One { found, there }).collect())
    };
    Ready { events: events(), name }
}

/// What comes of it.
pub enum Next {
    /// The event of this key, in the main window.
    Show(String),
    New(Box<quick::Saved>),
    Choose(Box<Saved>),
    Say(String),
}

impl Ready {
    pub fn next(self) -> Next {
        let name = self.name;
        let mut events = match self.events {
            Ok(events) => events,
            Err(why) => {
                return Next::Say(match why {
                    Why::Closed => say!("“{}” can’t be opened.", name),
                    Why::Nothing(Nothing::Unreadable) => say!("“{}” isn’t a calendar file that Datebook can read.", name),
                    Why::Nothing(Nothing::Empty) => say!("There are no events in “{}”.", name),
                    Why::Nothing(Nothing::Answer) => say!("“{}” is an answer to an invitation. There is no event in it to add.", name),
                    Why::Nothing(Nothing::Cancelled) => say!("“{}” says that its event is cancelled. Nothing was changed in your calendars.", name),
                });
            }
        };
        if events.len() > files::MOST {
            let mut said = say!("There are {} events in “{}”, too many to add one by one.", events.len(), name);
            if account::all().iter().any(|a| account::keeper(&a.address) == account::Keeper::Google) {
                said = format!("{said} {}", w("On the web, Google Calendar can import them into a calendar of their own."));
            }
            return Next::Say(said);
        }
        if events.len() > 1 {
            // (In their own order, whatever that of the file is.)
            events.sort_by_cached_key(|e| shown(&e.found).map(|h| h.start.timestamp()));
            let off = events.iter().enumerate().filter(|(_, e)| e.there.is_some()).map(|(n, _)| n).collect();
            return Next::Choose(Box::new(Saved { name, events, off, calendar: None }));
        }
        match events.pop() {
            Some(One { there: Some((key, _, true)), .. }) => Next::Show(key),
            Some(one) => Next::New(Box::new(quick::Saved::of_file(one))),
            None => Next::Say(say!("There are no events in “{}”.", name)),
        }
    }
}

/// An event of a file as it would stand in the days.
pub fn shown(f: &Found) -> Option<Happening> {
    let now = clock::now();
    let zone: &TimeZone = now.time_zone();
    // (It has no ID before it is somewhere.)
    let mut v = f.event.clone();
    v["id"] = "new".into();
    Some(Happening::of(Event::read(&CalId::new("", ""), &v, Some(zone))?, [0x61; 3], zone))
}

/// Says why a file can't be opened, whether a window is there or not.
pub fn say(why: &str) {
    olo_kit::widgets::open_app_alert("Datebook", crate::APP_ID, why, &[&w("OK")], |_| {});
}

// Several events.

const WIDE: f32 = 460.0;
const INNER: f32 = WIDE - 2.0 * m::WINDOW_INSET;
const ROW: f32 = 24.0;
/// So many show at once.
const ROWS: usize = 12;

/// What the window has while the app becomes a newer one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    name: String,
    events: Vec<One>,
    /// Those without a tick.
    off: Vec<usize>,
    calendar: Option<String>,
}

/// How it is told from the other windows'.
#[derive(Serialize, Deserialize)]
struct Kept {
    files: Saved,
}

/// How an event stands in the list.
struct Row {
    title: String,
    when: String,
    repeats: bool,
}

pub enum Msg {
    /// The copy or a setting changed.
    Told,
    /// Another file is opened.
    Instead(Box<Saved>),
    Made(Box<Result<Option<Done>, No>>),
}

pub struct List {
    known: Known,
    name: String,
    events: Vec<One>,
    rows: Vec<Row>,
    on: Vec<bool>,
    calendar: Option<CalId>,
    at: usize,
    hover: Option<usize>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// The keys go to the list now.
    focused: bool,
    /// The main window, which can take it back.
    to: Option<Messenger<win::Msg>>,
    trouble: Option<SharedString>,
    /// They are on their way, or there.
    made: bool,
    _ear: Ear,
}

static OPEN: Mutex<Option<WindowHandle<List>>> = Mutex::new(None);

/// One at a time: another file takes the place of the one that is open.
pub fn window(saved: Saved, to: Option<Messenger<win::Msg>>) {
    let mut open = OPEN.lock().unwrap();
    if let Some(w) = open.as_ref().filter(|w| w.is_open()) {
        w.messenger().send(Msg::Instead(Box::new(saved.clone())));
        if olo_kit::raise(open.as_ref()) {
            return;
        }
    }
    let options = WindowOptions { fixed: true, ..WindowOptions::new(w("Add Events"), WIDE, 60.0).dialog() };
    *open = Some(open_window(options, move |cx| List::new(cx, saved, to)));
}

/// The window of the version this one replaced. False: there was none.
pub fn restore(state: &str, to: Option<Messenger<win::Msg>>) -> bool {
    let windows: Vec<String> = serde_json::from_str(state).unwrap_or_default();
    let Some(k) = windows.iter().find_map(|w| serde_json::from_str::<Kept>(w).ok()) else { return false };
    window(k.files, to);
    true
}

impl List {
    fn new(cx: &mut Cx<Self>, saved: Saved, to: Option<Messenger<win::Msg>>) -> List {
        let me = cx.messenger();
        let ear = hub().listen(move |t| {
            if !matches!(t, Told::Sync) {
                me.send(Msg::Told);
            }
        });
        let focus = FocusHandle::new();
        focus.focus(cx);
        let mut v = List {
            known: Known::new(hub().book(), Settings::shared()),
            name: String::new(),
            events: Vec::new(),
            rows: Vec::new(),
            on: Vec::new(),
            calendar: None,
            at: 0,
            hover: None,
            scroll: ScrollHandle::new(),
            focus,
            focused: true,
            to,
            trouble: None,
            made: false,
            _ear: ear,
        };
        v.take(saved);
        v
    }

    fn take(&mut self, s: Saved) {
        let today = clock::now().date();
        let row = |e: &One| {
            let h = shown(&e.found);
            Row { title: h.as_ref().map(|h| words::title(&h.event)).unwrap_or_default(), when: h.map(|h| words::when_short(&h, today)).unwrap_or_default(), repeats: e.found.repeats() }
        };
        self.rows = s.events.iter().map(row).collect();
        self.on = (0..s.events.len()).map(|n| !s.off.contains(&n)).collect();
        (self.name, self.events) = (s.name, s.events);
        self.calendar = s.calendar.and_then(|k| CalId::parse(&k)).or(self.calendar.take());
        (self.at, self.hover, self.trouble) = (0, None, None);
    }

    fn chosen(&self) -> usize {
        self.on.iter().filter(|on| **on).count()
    }

    /// Where they go.
    fn goes_in(&self) -> Option<CalId> {
        let fits = |c: &CalId| self.known.takers().iter().any(|a| a == c);
        self.calendar.clone().filter(fits).or_else(|| self.known.calendar())
    }

    fn turn(&mut self, n: usize, cx: &mut Cx<Self>) {
        if let Some(on) = self.on.get_mut(n) {
            *on = !*on;
            cx.invalidate();
        }
    }

    /// All of them, or none when all are.
    fn turn_all(&mut self, cx: &mut Cx<Self>) {
        let on = self.chosen() < self.on.len();
        self.on.fill(on);
        cx.invalidate();
    }

    fn step(&mut self, to: usize, cx: &mut Cx<Self>) {
        self.at = to.min(self.rows.len().saturating_sub(1));
        self.scroll.reveal_span(px(self.at as f32 * ROW), px((self.at + 1) as f32 * ROW));
        cx.invalidate();
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Cx<Self>) -> bool {
        let last = self.rows.len().saturating_sub(1);
        match e.keystroke.key.as_str() {
            "a" if e.keystroke.modifiers.platform => self.turn_all(cx),
            _ if e.keystroke.modifiers.platform => return false,
            "up" => self.step(self.at.saturating_sub(1), cx),
            "down" => self.step(self.at + 1, cx),
            "pageup" => self.step(self.at.saturating_sub(ROWS - 1), cx),
            "pagedown" => self.step(self.at + ROWS - 1, cx),
            "home" => self.step(0, cx),
            "end" => self.step(last, cx),
            "space" => self.turn(self.at, cx),
            _ => return false,
        }
        true
    }

    /// Adds those with a tick, as one step.
    fn add(&mut self, cx: &mut Cx<Self>) {
        let Some(calendar) = self.goes_in().filter(|_| !self.made && self.chosen() > 0) else { return };
        self.made = true;
        let all = || self.events.iter().zip(&self.on).filter(|(_, on)| **on).map(|(e, _)| &e.found);
        let start = all().filter_map(shown).map(|h| h.start.timestamp().as_second()).next();
        let act = files::act(all().map(|f| (&f.event, &*f.days)), &calendar, None::<Mail>);
        quick::remember(&self.known, &calendar, true);
        let (me, to) = (cx.messenger(), self.to.clone());
        hub().act(
            move |_| Ok(act),
            move |done| {
                if let (Some(to), Ok(done)) = (&to, &done) {
                    to.send(win::Msg::Acted(Box::new(Acted::new("Add Events", TYPED, start, Purpose::Do, Ok(done.clone())))));
                }
                me.send(Msg::Made(Box::new(done)));
            },
        );
    }

    fn paint(&self, g: &mut Painter, b: Bounds<Pixels>) {
        olo_kit::review::own_grid(g, b);
        let p = theme::palette();
        let (seen, active) = (g.visible_bounds(), self.focused);
        for (n, r) in self.rows.iter().enumerate() {
            let b = Bounds { origin: point(b.left(), b.top() + px(ROW * n as f32)), size: size(b.size.width, px(ROW)) };
            if !b.intersects(&seen) {
                continue;
            }
            let (at, on, there) = (n == self.at && active, self.on[n], self.events[n].there.is_some());
            let mut ground = p.document_background;
            if at {
                ground = style::selection_ground(&p, ground, true);
            } else if self.hover == Some(n) {
                ground = style::hovered_ground(&p, ground);
            }
            if ground != p.document_background {
                style::fill_rect(g, style::snap(g, b), style::c(ground));
            }
            let quiet = if at { style::c(style::selection_text(&p, p.document_text, true)) } else { marks::quiet(&p, ground) };
            let ink = if on && !at { style::c(p.document_text) } else { quiet };
            let cy = b.center().y;
            let well = Bounds { origin: point(b.left() + px(8.0), cy - px(m::MARK_SIZE / 2.0)), size: size(px(m::MARK_SIZE), px(m::MARK_SIZE)) };
            check_box_look(g, style::snap(g, well), &p, on);
            let when = style::label(g, b.right() - px(8.0), cy, style::Align::Right, r.when.clone(), style::PLAIN_SIZE, marks::plain(), quiet);
            let mut end = when.left() - px(m::STACK);
            if r.repeats {
                marks::mark(g, Mark::Repeat, point(end - px(3.0), marks::level(g, cy, style::PLAIN_SIZE)), quiet);
                end -= px(16.0);
            }
            let left = well.right() + px(8.0);
            style::label_fit(g, left, cy, style::Align::Left, r.title.clone(), style::PLAIN_SIZE, marks::plain(), ink, end - left);
            let value = if there { say!("{}, in your calendar already", r.when) } else { r.when.clone() };
            g.agent(agent::Node { role: "CheckBox", name: Some(r.title.clone().into()), value: Some(value.into()), bounds: b, enabled: true, clickable: true, checked: Some(on), selected: Some(n == self.at), ..Default::default() });
        }
    }

    fn row_at(&self, y: Pixels) -> Option<usize> {
        let y = f32::from(y - self.scroll.bounds().top() - self.scroll.offset().y);
        (y >= 0.0).then_some((y / ROW) as usize).filter(|n| *n < self.rows.len())
    }

    /// The calendars they can go in, under their accounts.
    fn calendars(&self, now: &CalId, cx: &mut Cx<Self>) -> Element {
        let (all, book, p) = (self.known.takers(), self.known.book(), theme::palette());
        let mut headings: Vec<(usize, SharedString)> = Vec::new();
        let mut names: Vec<SharedString> = Vec::new();
        let mut swatches = Vec::new();
        for (n, c) in all.iter().filter_map(|id| book.calendar(id)).enumerate() {
            if n == 0 || all[n - 1].account != c.id.account {
                headings.push((n, account_name(book, &c.id).into()));
            }
            let name: SharedString = if c.name.is_empty() { w("Main calendar") } else { c.name.clone().into() };
            swatches.push(Some((draw::colour(c.colour, p.panel_background), name.clone())));
            names.push(name);
        }
        let at = all.iter().position(|c| c == now).unwrap_or(0);
        // (Two accounts can have a calendar with the same name.)
        let said = names.get(at).map(|n| say!("{}, {}", n, account_name(book, now))).filter(|_| headings.len() > 1);
        let mut field = MenuField::new("calendar", names, at).label(w("Calendar")).headings(headings).swatches(swatches).on_change(cx.listener(move |v: &mut List, n: &usize, cx| {
            v.calendar = v.known.takers().get(*n).cloned();
            cx.invalidate();
        }));
        if let Some(said) = said {
            field = field.said(said);
        }
        field.into_element()
    }
}

fn account_name(book: &Book, c: &CalId) -> String {
    book.account(&c.account).map_or_else(|| c.account.to_string(), |a| a.name.clone())
}

impl Known {
    /// Every calendar that takes new events, account by account.
    pub fn takers(&self) -> Vec<CalId> {
        let book = self.book();
        let mode = Mode::read(book.meta.get(READ_ONLY).map(String::as_str));
        book.accounts.iter().flat_map(|a| book.of(&a.account.address)).filter(|c| c.access >= Access::Write && acts::takes(&mode, c)).map(|c| c.id.clone()).collect()
    }
}

impl View for List {
    type Message = Msg;

    fn message(&mut self, message: Msg, cx: &mut Cx<Self>) {
        match message {
            Msg::Told => self.known = Known::new(hub().book(), Settings::shared()),
            Msg::Instead(s) if !self.made => {
                self.take(*s);
                self.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(0.0)));
            }
            Msg::Instead(_) => {}
            Msg::Made(done) => match *done {
                Ok(_) => cx.close_window(),
                Err(no) => {
                    self.made = false;
                    self.trouble = Some(acts::why(&no).into());
                }
            },
        }
        cx.invalidate();
    }

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        match command {
            "close" | "cancel" => cx.close_window(),
            "add" => self.add(cx),
            "all" => self.turn_all(cx),
            _ => return false,
        }
        true
    }

    fn save_state(&mut self, _: &mut Cx<Self>) -> Option<String> {
        let off = self.on.iter().enumerate().filter(|(_, on)| !**on).map(|(n, _)| n).collect();
        let files = Saved { name: self.name.clone(), events: self.events.clone(), off, calendar: self.calendar.as_ref().map(CalId::key) };
        (!self.made).then(|| serde_json::to_string(&Kept { files }).ok()).flatten()
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let p = theme::palette();
        let (all, n, into) = (self.events.len(), self.chosen(), self.goes_in());
        let mut said = vec![say!("{} in “{}”.", count(all, "1 event", "{n} events"), self.name)];
        let there = self.events.iter().filter(|e| e.there.is_some()).count();
        if there > 0 {
            said.push(count(there, "1 of them is in your calendar already.", "{n} of them are in your calendar already."));
        }
        if self.events.iter().any(|e| e.found.people.iter().any(|p| !self.known.is_mine(&p.0))) {
            said.push(w("Nobody who is named in it is invited.").into());
        }
        self.focused = self.focus.is_focused(cx) && cx.is_window_active();
        let key = |v: &List| style::key((&v.name, &v.on, v.at, v.hover, v.focused, v.rows.len()));
        let rows = olo_kit::view_canvas::<List>(|v, g, b| v.paint(g, b)).key_by::<List>(key).absolute().inset_0();
        let rows = div().relative().w_full().h(px(all as f32 * ROW)).child(rows);
        let list = div()
            .w_full()
            .h(px(all.min(ROWS) as f32 * ROW + 4.0))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v: &mut List, e: &KeyDownEvent, cx| {
                if v.key(e, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|v: &mut List, e: &MouseMoveEvent, cx| {
                let over = v.row_at(e.position.y);
                if v.hover != over {
                    v.hover = over;
                    cx.invalidate();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v: &mut List, e: &MouseDownEvent, cx| {
                    v.focus.focus(cx);
                    if let Some(n) = v.row_at(e.position.y) {
                        v.at = n;
                        v.turn(n, cx);
                    }
                }),
            )
            .child(ScrollView::new(&self.scroll).auto_hide(true).background(p.document_background).child(rows));
        let mut col = div().w_full().p(px(m::WINDOW_INSET)).flex().flex_col().gap(px(m::SPACING)).on_key_down(cx.listener(|_: &mut List, e: &KeyDownEvent, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
                cx.close_window();
            }
        }));
        col = col.child(div().w(px(INNER)).child(StringView::new(said.join(" ").replace("。 ", "。")).wrap(true))).child(list);
        col = match &into {
            Some(c) => {
                let field = self.calendars(c, cx);
                col.child(div().flex().flex_row().child(field))
            }
            None => {
                let off = Mode::read(self.known.book().meta.get(READ_ONLY).map(String::as_str)) == Mode::ReadOnly;
                col.child(StringView::new(if off { w("Changes are off.") } else { w("None of your calendars takes new events.") }).dim(true).wrap(true))
            }
        };
        if let Some(t) = &self.trouble {
            col = col.child(StringView::new(t.clone()).small(true).wrap(true).color(style::c(p.hue_text(Hue::Red))));
        }
        let verb: SharedString = if n == 0 { w("Add Events") } else { count(n, "Add 1 Event", "Add {n} Events").into() };
        let least = button_width(&w("Cancel"), false).max(button_width(&verb, false));
        let least = if 2.0 * least + m::SPACING <= INNER { least } else { 0.0 };
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(m::SPACING))
            .child(Button::new(w("Cancel")).id("cancel").min_width(least).on_click(cx.listener(|_: &mut List, _: &ClickEvent, cx| cx.close_window())))
            .child(Button::new(verb).id("add").default(true).enabled(n > 0 && into.is_some() && !self.made).min_width(least).on_click(cx.listener(|v: &mut List, _: &ClickEvent, cx| v.add(cx))));
        col.child(buttons).into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_names_files_or_asks_something_else() {
        let named = |args: &[&str]| super::named(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert!(named(&[]).is_none() && named(&["--new", "/a.ics"]).is_none() && named(&[""]).is_none());
        assert_eq!(named(&["/a b.ics", "file:///media/sam/caf%C3%A9.ics"]).unwrap(), [PathBuf::from("/a b.ics"), "/media/sam/café.ics".into()]);
        assert_eq!(named(&["a.ics"]).unwrap(), [std::env::current_dir().unwrap().join("a.ics")]);
    }

    #[test]
    fn an_event_of_a_file_has_its_time() {
        let text = "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nSUMMARY:Fair\nDTSTART:20270115T090000Z\nDTEND:20270115T100000Z\nEND:VEVENT\nEND:VCALENDAR";
        let f = files::read(&[text.to_owned()], &TimeZone::UTC).unwrap().remove(0);
        let h = shown(&f).unwrap();
        assert_eq!((h.start.timestamp().to_string(), h.end.timestamp().to_string()), ("2027-01-15T09:00:00Z".into(), "2027-01-15T10:00:00Z".into()));
    }
}
