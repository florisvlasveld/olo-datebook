//! The small windows: go to a date, a time zone, a set's and an account's
//! name, and the single keys.

use datebook_core::{CalId, typed};
use jiff::{civil::Date, tz::TimeZone};
use olo_kit::{
    Bounds, Child, ClickEvent, Cx, Element, InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Painter, ParentElement as _, Pixels, ScrollHandle,
    SharedString, Styled as _, View, WindowOptions, agent, div, metrics as m, open_window, point, px, size, style, theme,
    widgets::{Button, ScrollView, StringView, TextControl, TextField, TextFieldEvent, button_width, open_alert, text_field},
};

use crate::{
    hub::hub,
    marks, say,
    win::{Main, Msg},
    words::{self, w},
};

/// Closes the small window a view has open.
pub type Closer = Box<dyn Fn()>;

/// A small window as tall as what it shows.
fn small(title: impl Into<SharedString>, wide: f32) -> WindowOptions {
    WindowOptions { fixed: true, ..WindowOptions::new(title, wide, 60.0).dialog() }
}

/// Opens a small window. One that was open closes.
pub fn open<V: View>(kept: &mut Option<Closer>, title: impl Into<SharedString>, wide: f32, build: impl FnOnce(&mut Cx<V>) -> V + Send + 'static) {
    if let Some(close) = kept.take() {
        close();
    }
    let window = open_window(small(title, wide).child(), build);
    *kept = Some(Box::new(move || window.with(|cx| cx.close_window())));
}

/// The frame of a form: its inset, its gaps, and Escape.
pub fn form<V: View>(cx: &mut Cx<V>) -> Element {
    div().w_full().p(px(m::WINDOW_INSET)).flex().flex_col().gap(px(m::STACK)).on_key_down(cx.listener(|_: &mut V, e: &KeyDownEvent, cx| {
        if e.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.close_window();
        }
    }))
}

type Reads = Box<dyn Fn(&str) -> Result<(String, String), String> + Send>;

/// The words of such a window: its field's name and example, the line under
/// it and its button.
struct Said {
    name: SharedString,
    hint: SharedString,
    note: SharedString,
    verb: SharedString,
}

/// The width of most of these windows. None is narrower.
const NARROW: f32 = 320.0;

/// One field: what it says of the words, and the command they become.
pub struct Ask {
    field: Child<TextField>,
    /// The command and a line under the field, or what is wrong. An empty
    /// text has neither.
    reads: Reads,
    note: SharedString,
    verb: SharedString,
    done: Box<dyn Fn(String)>,
}

impl Ask {
    fn new(cx: &mut Cx<Ask>, said: Said, text: String, reads: Reads, done: impl Fn(String) + 'static) -> Ask {
        let Said { name, hint, note, verb } = said;
        let field = text_field(cx, |f| f.name(name).hint(hint));
        if !text.is_empty() {
            field.update(cx, |f, cx| {
                f.set_text(&text, cx);
                f.select_all_text(cx);
            });
        }
        cx.subscribe(&field, |v: &mut Ask, e: &TextFieldEvent, cx| match e {
            TextFieldEvent::Entered => v.done(cx),
            TextFieldEvent::Changed => cx.invalidate(),
            _ => {}
        });
        field.focus(cx);
        Ask { field, reads, note, verb, done: Box::new(done) }
    }

    fn done(&mut self, cx: &mut Cx<Self>) {
        let text = self.field.read(cx).text().trim().to_owned();
        if let Ok((command, _)) = (self.reads)(&text) {
            (self.done)(command);
            cx.close_window();
        }
    }
}

impl View for Ask {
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
        let p = theme::palette();
        let text = self.field.read(cx).text().trim().to_owned();
        let read = (self.reads)(&text);
        let (said, bad) = match &read {
            Ok((_, said)) if !said.is_empty() => (said.clone().into(), false),
            Err(why) if !text.is_empty() && !why.is_empty() => (why.clone().into(), true),
            _ => (self.note.clone(), false),
        };
        let line = StringView::new(said).small(true).wrap(true);
        let line = if bad { line.color(style::c(p.hue_text(olo_theme::Hue::Red))) } else { line.dim(true) };
        let (no, yes) = (button_width(&w("Cancel"), false), button_width(&self.verb, false));
        // (As wide as each other, where the window has the room.)
        let least = if 2.0 * no.max(yes) + m::SPACING <= NARROW - 2.0 * m::WINDOW_INSET { no.max(yes) } else { 0.0 };
        let buttons = div()
            .mt(px(m::TIGHT))
            .flex()
            .justify_end()
            .gap(px(m::SPACING))
            .child(Button::new(w("Cancel")).id("cancel").min_width(least).on_click(cx.listener(|_: &mut Ask, _: &ClickEvent, cx| cx.close_window())))
            .child(Button::new(self.verb.clone()).id("done").default(true).enabled(read.is_ok()).min_width(least).on_click(cx.listener(|v: &mut Ask, _: &ClickEvent, cx| v.done(cx))));
        form(cx).child(TextControl::new(cx, &self.field)).child(div().min_h(px(16.0)).child(line)).child(buttons).into_element()
    }
}

/// Go to a date that is typed.
pub fn go_to(v: &mut Main, cx: &mut Cx<Main>) {
    let (to, today) = (cx.messenger(), v.today());
    open(&mut v.picker, w("Go to Date"), NARROW, move |cx| {
        let reads = move |t: &str| match words::read_day(t, today) {
            Some(d) => Ok((format!("goto:{d}"), said_day(d, today))),
            None => Err(w("That isn’t a date Datebook knows.").to_string()),
        };
        let said = Said { name: w("Date"), hint: w("14 jan, 2027-03-01 or tomorrow"), note: w("Type a day, with or without its month and year."), verb: w("Go") };
        Ask::new(cx, said, String::new(), Box::new(reads), move |c| _ = to.send(Msg::Command(c)))
    });
}

fn said_day(d: Date, today: Date) -> String {
    let long = words::capital(&format!("{} {}", words::weekday_long(d), words::date_year(d)));
    match words::away(d, today) {
        0 => say!("{}, today", long),
        1 => say!("{}, tomorrow", long),
        n if n > 1 => say!("{}, {}", long, words::count(n as usize, "in 1 day", "in {n} days")),
        n => say!("{}, {}", long, words::count(-n as usize, "1 day ago", "{n} days ago")),
    }
}

/// A new set of the calendars that show now.
pub fn new_set(v: &mut Main, cx: &mut Cx<Main>) {
    let to = cx.messenger();
    let n = v.book.calendars().filter(|c| v.shows(c)).count();
    let note = words::count(n, "The calendar that shows now goes in it.", "The {n} calendars that show now go in it.");
    let taken: Vec<String> = v.sets.all(&v.book).iter().map(|s| v.set_name(s).to_lowercase()).collect();
    open(&mut v.picker, w("New Set"), NARROW, move |cx| {
        let reads = move |t: &str| match t {
            "" => Err(String::new()),
            t if taken.contains(&t.to_lowercase()) => Err(w("There is one with this name.").to_string()),
            t => Ok((format!("new-set:{t}"), String::new())),
        };
        let said = Said { name: w("Name"), hint: w("Work, Family or Sport"), note: note.into(), verb: w("Make Set") };
        Ask::new(cx, said, String::new(), Box::new(reads), move |c| _ = to.send(Msg::Command(c)))
    });
}

/// A name for the chosen event as a template. False: none is chosen.
pub fn template(v: &mut Main, cx: &mut Cx<Main>) -> bool {
    let Some(i) = v.about().filter(|i| i.key != crate::acts::NEW) else { return false };
    let to = cx.messenger();
    let taken: Vec<String> = v.templates().names().map(str::to_lowercase).collect();
    let title = words::title(&i.h.event);
    open(&mut v.picker, w("Save as Template"), NARROW, move |cx| {
        let reads = move |t: &str| match t {
            "" => Err(String::new()),
            t if taken.contains(&t.to_lowercase()) => Ok((format!("template-keep:{t}"), w("This takes the place of the one with this name.").to_string())),
            t => Ok((format!("template-keep:{t}"), String::new())),
        };
        let said = Said { name: w("Name"), hint: w("Name"), note: w("Everything is kept but the day: the time, place, guests and notes. It is in Calendar ▸ New From Template."), verb: w("Save") };
        Ask::new(cx, said, title, Box::new(reads), move |c| _ = to.send(Msg::Command(c)))
    });
    true
}

/// A booking page's name and link, from what was typed or pasted.
pub fn booking_page(text: &str, there: &[(String, String)]) -> Option<(String, String)> {
    let link = text.split_whitespace().find(|t| t.starts_with("https://"))?;
    let host = link["https://".len()..].split(['/', '?', '#']).next()?;
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    let name = text.replace(link, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let taken = |n: &str| there.iter().any(|p| p.0 == n);
    let usual = || std::iter::once(w("Booking Page").to_string()).chain((2..).map(|n| format!("{} {n}", w("Booking Page")))).find(|n| !taken(n)).unwrap_or_default();
    Some((if name.is_empty() { usual() } else { name }, link.to_owned()))
}

/// The link of a page where others book a time, pasted once.
pub fn booking(v: &mut Main, cx: &mut Cx<Main>) {
    let (to, there) = (cx.messenger(), v.settings.booking.clone());
    open(&mut v.picker, w("Booking Page"), 380.0, move |cx| {
        let reads = move |t: &str| match booking_page(t, &there) {
            Some((name, _)) => Ok((format!("booking-add:{t}"), say!("It is called “{}” in the menu.", name))),
            None if t.is_empty() => Err(String::new()),
            None => Err(w("There is no link in this. It begins with https://.").to_string()),
        };
        let said = Said { name: w("Link"), hint: "https://calendar.app.google/…".into(), note: w("Paste the link of a booking page you made in Google Calendar. Words before it become its name."), verb: w("Keep and Copy") };
        Ask::new(cx, said, String::new(), Box::new(reads), move |c| _ = to.send(Msg::Command(c)))
    });
}

/// The person's own name for an account.
pub fn rename_account(v: &mut Main, address: &str, _: &mut Cx<Main>) {
    let (address, name) = (address.to_owned(), v.account_name(address));
    let note = say!("The name of {} in Datebook. Empty: its address.", address);
    open(&mut v.picker, w("Rename Account"), NARROW, move |cx| {
        let said = Said { name: w("Name"), hint: address.clone().into(), note: note.into(), verb: w("Rename") };
        let name = if name == address { String::new() } else { name };
        Ask::new(cx, said, name, Box::new(|t: &str| Ok((t.to_owned(), String::new()))), move |name| {
            let address = address.clone();
            hub().write(move |s| s.name_account(&address, &name));
        })
    });
}

/// Another name for a calendar, in this account.
pub fn rename_calendar(v: &mut Main, key: &str, cx: &mut Cx<Main>) {
    let Some((id, name)) = CalId::parse(key).and_then(|id| Some((id.clone(), v.book.calendar(&id)?.name.clone()))) else { return };
    let to = cx.messenger();
    open(&mut v.picker, w("Rename Calendar"), NARROW, move |cx| {
        let note = if datebook_core::change::is_google(&id) { w("Google shows this name to you alone. Others keep theirs.") } else { w("Datebook shows this name on this computer alone.") };
        let said = Said { name: w("Name"), hint: w("Name"), note, verb: w("Rename") };
        let reads = |t: &str| if t.is_empty() { Err(String::new()) } else { Ok((t.to_owned(), String::new())) };
        Ask::new(cx, said, name, Box::new(reads), move |name| _ = to.send(Msg::NameCalendar(id.clone(), name)))
    });
}

// A list with a search over it: time zones, and people.

const ROW: f32 = 22.0;
const ROWS: f32 = 11.0;

struct Choice {
    /// What it is called in the list: “New York”.
    name: String,
    /// The command it becomes.
    command: String,
    /// What stands beside the name: “America”.
    second: String,
    /// At the right: “9:52”, what time it is there.
    right: String,
    /// What the search looks at.
    sought: String,
}

type Makes = Box<dyn Fn(&str) -> Option<Choice> + Send>;

pub struct Choose {
    field: Child<TextField>,
    all: Vec<Choice>,
    /// One that isn't in the list, from what was typed.
    makes: Makes,
    made: bool,
    /// What an empty list says.
    none: SharedString,
    shown: Vec<usize>,
    at: usize,
    hover: Option<usize>,
    scroll: ScrollHandle,
    done: Box<dyn Fn(String)>,
}

fn every_zone() -> Vec<Choice> {
    let at = datebook_core::clock::now().timestamp();
    let mut all: Vec<Choice> = jiff::tz::db()
        .available()
        .map(|n| n.to_string())
        .filter(|n| n.contains('/') && !["Etc/", "SystemV/", "US/", "Brazil/", "Canada/", "Chile/", "Mexico/", "posix/", "right/"].iter().any(|p| n.starts_with(p)))
        // (Older names of a zone that has a city: Australia/ACT.)
        .filter(|n| !n.rsplit('/').next().unwrap_or_default().chars().all(|c| c.is_ascii_uppercase()))
        .filter_map(|id| {
            let there = at.to_zoned(TimeZone::get(&id).ok()?);
            let name = words::place_of(there.time_zone())?;
            let second = id.rsplit_once('/').map_or("", |x| x.0).replace(['_', '/'], " ");
            Some(Choice { sought: format!("{} {}", name, id.replace(['/', '_'], " ")).to_lowercase(), right: words::time(there.time()), name, second, command: format!("zone:{id}") })
        })
        .collect();
    all.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.command.cmp(&b.command)));
    all.insert(0, Choice { name: w("No Second Time Zone").into(), command: "zone:none".into(), second: String::new(), right: String::new(), sought: "none".into() });
    all
}

impl Choose {
    fn find(&mut self, cx: &mut Cx<Self>) {
        let typed = self.field.read(cx).text().trim().to_owned();
        let sought = typed.to_lowercase();
        if std::mem::take(&mut self.made) {
            self.all.pop();
        }
        if let Some(c) = (self.makes)(&typed) {
            self.all.push(c);
            self.made = true;
        }
        let mut found: Vec<(bool, usize)> = self.all.iter().enumerate().filter(|(_, z)| sought.split_whitespace().all(|w| z.sought.contains(w))).map(|(n, z)| (!z.sought.starts_with(&sought), n)).collect();
        found.sort();
        self.shown = found.into_iter().map(|f| f.1).collect();
        self.at = self.at.min(self.shown.len().saturating_sub(1));
        cx.invalidate();
    }

    fn take(&mut self, cx: &mut Cx<Self>) {
        if let Some(z) = self.shown.get(self.at).map(|n| &self.all[*n]) {
            (self.done)(z.command.clone());
            cx.close_window();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Cx<Self>) {
        if let Some(n) = self.at.checked_add_signed(by).filter(|n| *n < self.shown.len()) {
            self.at = n;
            self.scroll.reveal_span(px(n as f32 * ROW), px((n + 1) as f32 * ROW));
            cx.invalidate();
        }
    }

    fn paint(&self, g: &mut Painter, b: Bounds<Pixels>) {
        olo_kit::review::own_grid(g, b);
        let p = theme::palette();
        let seen = g.visible_bounds();
        for (n, z) in self.shown.iter().map(|n| &self.all[*n]).enumerate() {
            let r = Bounds { origin: point(b.left(), b.top() + px(ROW * n as f32)), size: size(b.size.width, px(ROW)) };
            if !r.intersects(&seen) {
                continue;
            }
            let on = n == self.at;
            let mut ground = p.document_background;
            if on {
                ground = style::selection_ground(&p, ground, true);
            } else if self.hover == Some(n) {
                ground = style::hovered_ground(&p, ground);
            }
            if ground != p.document_background {
                style::fill_rect(g, style::snap(g, r), style::c(ground));
            }
            let ink = style::c(if on { style::selection_text(&p, p.document_text, true) } else { p.document_text });
            let quiet = if on { ink } else { marks::quiet(&p, ground) };
            let cy = r.center().y;
            let time = style::label(g, r.right() - px(8.0), cy, style::Align::Right, z.right.clone(), style::PLAIN_SIZE, marks::plain(), quiet);
            let left = r.left() + px(8.0);
            let second = left + ((r.size.width - px(16.0)) * 0.5).round();
            style::label_fit(g, left, cy, style::Align::Left, z.name.clone(), style::PLAIN_SIZE, marks::plain(), ink, second - left - px(8.0));
            let line = style::baseline_at(g, cy, style::PLAIN_SIZE);
            style::label_on_baseline_fit(g, second, line, style::Align::Left, z.second.clone(), style::DETAIL_SIZE, marks::plain(), quiet, time.left() - second - px(12.0));
            g.agent(agent::Node { role: "ListItem", name: Some(z.name.clone().into()), value: Some(format!("{} {}", z.second, z.right).trim().to_owned().into()), bounds: r, enabled: true, clickable: true, selected: Some(on), ..Default::default() });
        }
    }

    fn row_at(&self, y: Pixels) -> Option<usize> {
        let y = f32::from(y - self.scroll.bounds().top() - self.scroll.offset().y);
        (y >= 0.0).then_some((y / ROW) as usize).filter(|n| *n < self.shown.len())
    }
}

impl View for Choose {
    type Message = ();

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if command == "close" {
            cx.close_window();
        }
        command == "close"
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        let p = theme::palette();
        let rows = olo_kit::view_canvas::<Choose>(|v, g, b| v.paint(g, b)).key_by::<Choose>(|v| style::key((&v.shown, v.at, v.hover))).absolute().inset_0();
        let rows = div().relative().w_full().h(px(self.shown.len() as f32 * ROW)).child(rows);
        let list: Element = if self.shown.is_empty() {
            div().size_full().flex().items_center().justify_center().child(StringView::new(self.none.clone()).dim(true).wrap(true)).into_element()
        } else {
            ScrollView::new(&self.scroll).auto_hide(true).background(p.document_background).child(rows).into_element()
        };
        div()
            .w_full()
            .p(px(m::SPACING))
            .flex()
            .flex_col()
            .gap(px(m::STACK))
            .capture_key_down(cx.listener(|v: &mut Choose, e: &KeyDownEvent, cx| {
                match e.keystroke.key.as_str() {
                    "up" => v.step(-1, cx),
                    "down" => v.step(1, cx),
                    "escape" => cx.close_window(),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(TextControl::new(cx, &self.field))
            .child(
                div()
                    .w_full()
                    .h(px(ROWS * ROW + 4.0))
                    .on_mouse_move(cx.listener(|v: &mut Choose, e: &MouseMoveEvent, cx| {
                        let over = v.row_at(e.position.y);
                        if v.hover != over {
                            v.hover = over;
                            cx.invalidate();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v: &mut Choose, e: &MouseDownEvent, cx| {
                            if let Some(n) = v.row_at(e.position.y) {
                                v.at = n;
                                v.take(cx);
                            }
                        }),
                    )
                    .child(list),
            )
            .into_element()
    }
}

/// Opens such a list. `at` is the one that is chosen first.
#[allow(clippy::too_many_arguments)]
fn choose(v: &mut Main, title: SharedString, name: SharedString, hint: SharedString, none: SharedString, list: impl FnOnce() -> Vec<Choice> + Send + 'static, at: Option<String>, makes: Makes, cx: &mut Cx<Main>) {
    let to = cx.messenger();
    open(&mut v.picker, title, 340.0, move |cx| {
        let field = text_field(cx, |f| f.name(name).hint(hint).no_controls().pass_empty_up_down());
        cx.subscribe(&field, |v: &mut Choose, e: &TextFieldEvent, cx| match e {
            TextFieldEvent::Entered => v.take(cx),
            TextFieldEvent::Changed => {
                v.at = 0;
                v.find(cx);
            }
            _ => {}
        });
        field.focus(cx);
        let mut z = Choose { field, all: list(), makes, made: false, none, shown: Vec::new(), at: 0, hover: None, scroll: ScrollHandle::new(), done: Box::new(move |c| _ = to.send(Msg::Command(c))) };
        z.find(cx);
        z.at = at.and_then(|c| z.shown.iter().position(|n| z.all[*n].command == c)).unwrap_or(0);
        z.scroll.set_offset_once_laid_out(cx, point(px(0.0), px(-((z.at as f32 - 4.0).max(0.0) * ROW))));
        z
    });
}

/// The time zone beside the hours.
pub fn zone(v: &mut Main, cx: &mut Cx<Main>) {
    let now = v.settings.zone.as_ref().map(|id| format!("zone:{id}"));
    choose(v, w("Second Time Zone"), w("Time zone"), w("Find a city"), w("No time zone with this name"), every_zone, now, Box::new(|_| None), cx);
}

/// A colleague whose time is to show beside the person's own: someone from
/// their meetings, or an address that is typed.
pub fn colleague(v: &mut Main, cx: &mut Cx<Main>) {
    let there = v.others.list.clone();
    let known: Vec<_> = typed::people(&v.book).into_iter().filter(|p| !there.has(&p.address)).collect();
    let of = |name: &str, address: &str| Choice {
        name: if name.is_empty() { address.to_owned() } else { name.to_owned() },
        command: format!("add-colleague:{address}"),
        second: if name.is_empty() { String::new() } else { address.to_owned() },
        right: String::new(),
        sought: format!("{name} {address}").to_lowercase(),
    };
    let list: Vec<Choice> = known.iter().map(|p| of(&p.name, &p.address)).collect();
    let makes = move |t: &str| (typed::is_address(t) && !there.has(t) && !known.iter().any(|p| p.address.eq_ignore_ascii_case(t))).then(|| of("", &t.to_lowercase()));
    choose(v, w("Add a Colleague"), w("Name or address"), w("Name or address"), w("Nobody with this name in your meetings. An address works too."), move || list, None, Box::new(makes), cx);
}

// The single keys.

/// Those that no menu shows.
const LETTERS: [(&str, &str); 17] = [
    ("T", "Today"),
    ("J", "Forward"),
    ("K", "Back"),
    ("D", "Day"),
    ("W", "Week"),
    ("M", "Month"),
    ("Y", "Year"),
    ("G", "Go to Date"),
    ("E", "Open the event"),
    ("F", "Find a time"),
    ("I", "Unanswered invitations"),
    ("/", "Find"),
    ("R", "Sync Now"),
    ("← ↑ → ↓", "From event to event"),
    ("⌘← ⌘→", "Back and forward"),
    ("⌥← ⌥→", "A day back or forward"),
    (SETS, "Show a set of calendars"),
];

/// Its keys have a word between them.
const SETS: &str = "⌥⌘1 to ⌥⌘9";

pub struct Letters;

impl View for Letters {
    type Message = ();

    fn command(&mut self, command: &str, cx: &mut Cx<Self>) -> bool {
        if command == "close" {
            cx.close_window();
        }
        command == "close"
    }

    fn body(&mut self, cx: &mut Cx<Self>) -> Element {
        // (Each key stands on the first line of what it does, which may be
        // a paragraph.)
        let line = style::PLAIN_SIZE * style::LINE_HEIGHT;
        let half = |some: &[(&'static str, &'static str)], keys: f32| {
            div().min_w_0().flex().flex_col().gap(px(m::CONTROL_HEIGHT + 4.0 - line)).children(some.iter().map(|(key, what)| {
                let key = if *key == SETS { say!("{} to {}", "⌥⌘1", "⌥⌘9") } else { (*key).to_owned() };
                div()
                    .flex()
                    .flex_row()
                    .child(div().w(px(keys)).flex_shrink_0().child(StringView::new(SharedString::from(key)).bold(true).line(line)))
                    .child(div().flex_1().min_w_0().child(StringView::new(w(what)).wrap(true)))
            }))
        };
        let (a, b) = LETTERS.split_at(LETTERS.len() / 2);
        form(cx)
            .child(StringView::new(w("These keys work while you aren’t typing.")).wrap(true))
            .child(div().mt(px(m::TIGHT)).flex().flex_row().gap(px(m::WINDOW_INSET)).child(half(a, 30.0).w(px(140.0)).flex_shrink_0()).child(half(b, 96.0).flex_1()))
            .child(div().mt(px(m::SPACING)).flex().justify_end().child(Button::new(w("Done")).id("done").default(true).on_click(cx.listener(|_: &mut Letters, _: &ClickEvent, cx| cx.close_window()))))
            .into_element()
    }
}

pub fn letters(kept: &mut Option<Closer>) {
    open(kept, w("Single Keys"), 440.0, |_| Letters);
}

/// About Datebook, over the window that asked.
pub fn about(cx: &mut olo_kit::WindowCx) {
    let said = format!("Datebook {}\n\n{}", crate::version(), w("A calendar for Google, Fastmail and other CalDAV accounts. None of them, nor the makers of Olo, made it."));
    open_alert(cx, &say!("About {}", "Datebook"), crate::APP_ID, &said, &[&w("OK")], |_, _| {});
}
