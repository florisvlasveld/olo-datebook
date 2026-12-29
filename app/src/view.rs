//! What the main window is made of: the menu bar, the header, the sidebar
//! beside the days, a line at the foot when something is wrong, and an
//! event's card over it.

use datebook_core::{
    account::{self, Keeper},
    book::Shown,
    queue::{Held, Waiting},
    store::Trouble,
    sync::Why,
};
use olo_kit::{
    ClickEvent, Cx, Element, InteractiveElement as _, IntoElement as _, KeyDownEvent, MenuBar, MouseButton, MouseDownEvent, ParentElement as _, SharedString, Styled as _, WindowCx, agent,
    canvas, div, metrics as m, point, px, style, theme,
    widgets::{Button, Control, ControlState, EmptyState, Segment, SegmentedControl, StringView, button_width, control, segmented_width, side_divider_within, sidebar},
};

use crate::{
    card, drag, draw,
    hub::hub,
    marks::{self, Mark},
    month,
    opens::Where,
    plan, say, shows, side,
    sizes::sized,
    strip, update, week, welcome, year,
    win::{Kind, Main, Msg, SEVEN, Shape, WIDE},
    words::{self, count, w},
};

pub const HEADER: f32 = 46.0;
const FOOT: f32 = 30.0;
/// A window under this has no line at its foot: the header says it.
const LOW: f32 = 300.0;
/// The days keep at least this beside the sidebar.
const REST: f32 = 640.0;
/// The field of the search, where the header has room for it.
const FIELD: f32 = 168.0;
/// The least that is then left for the month and the meeting beside it.
const NAMED: f32 = 340.0;

/// A press that does a command of the window's.
pub fn does(cx: &Cx<Main>, command: &'static str) -> impl Fn(&ClickEvent, &mut WindowCx) + 'static {
    does_that(cx, command.to_owned())
}

pub fn does_that(cx: &Cx<Main>, command: String) -> impl Fn(&ClickEvent, &mut WindowCx) + 'static {
    cx.msg_with(move |_: &ClickEvent| Msg::Command(command.clone()))
}

pub fn copy(text: String) {
    olo_kit::clipboard::write(olo_kit::ClipboardItem::new_string(text));
}

/// A square button with a sign: quiet until the pointer is over it.
pub fn tool(id: impl Into<SharedString>, name: impl Into<SharedString>, k: Mark, on_click: impl Fn(&ClickEvent, &mut WindowCx) + 'static) -> Control {
    tool_of(24.0, id, name, k, on_click)
}

/// One that is less high, for a line with another close over it.
pub fn tool_of(high: f32, id: impl Into<SharedString>, name: impl Into<SharedString>, k: Mark, on_click: impl Fn(&ClickEvent, &mut WindowCx) + 'static) -> Control {
    let name: SharedString = name.into();
    control(id.into(), 24.0, high, move |g, b, s: ControlState| {
        let p = theme::palette();
        let b = style::snap(g, b);
        if s.pressed {
            style::fill_rect(g, b, style::shade(&p, p.panel_background, 0.9));
            style::sunken(g, b, &p, false);
        } else if s.hovered && s.enabled {
            style::raised(g, b, &p);
        }
        if s.focused {
            style::frame_rect(g, b, style::c(p.control_highlight));
        }
        let ink = match () {
            () if !s.enabled => style::disabled_text(&p),
            () if s.hovered => style::c(p.panel_text),
            () => style::secondary_text(&p),
        };
        marks::mark(g, k, b.center(), ink);
    })
    .look(k)
    .focusable()
    .agent("Button", name.clone(), None)
    .tip(name)
    .on_click(on_click)
}

/// What the foot says, and what its buttons say and do.
pub type Foot = (String, Vec<(SharedString, &'static str)>);

/// The least width of a window that offers to open calendar files.
const OFFER: f32 = 620.0;

/// What is wrong with an account, in a line without its name.
pub fn wrong(a: &Shown) -> Option<Foot> {
    let again = || {
        let left = hub().again(&a.account.address)?.saturating_duration_since(std::time::Instant::now()).as_secs();
        Some(left.div_ceil(60).max(1) as usize)
    };
    let integrations = || vec![(w("Open Integrations"), "integrations")];
    let (kind, who) = (account::keeper(&a.account.address), account::keeper_name(&a.account.address));
    if !a.account.allowed {
        return Some((w("sign in again and allow Calendar.").into(), integrations()));
    }
    Some(match a.state.why? {
        Why::Unreachable => match again() {
            Some(n) => (words::fill(count(n, "{} can’t be reached. Trying again in 1 minute.", "{} can’t be reached. Trying again in {n} minutes.").into(), &[&who]), vec![(w("Try Now"), "sync")]),
            None => (say!("{} can’t be reached.", who), vec![(w("Try Now"), "sync")]),
        },
        Why::Wait => (say!("{} asked Datebook to wait.", who), Vec::new()),
        Why::SignIn if kind != Keeper::Google => (say!("{} doesn’t accept this password.", who), integrations()),
        Why::SignIn => (w("sign in again.").into(), integrations()),
        Why::ApiOff => (w("the Google Calendar API is off.").into(), vec![(w("Turn On…"), "turn-on")]),
        Why::NotAllowed if kind == Keeper::Fastmail => (w("This app password gives no access to calendars.").into(), integrations()),
        Why::NotAllowed if kind == Keeper::Other => (say!("{} gives no access to calendars with this password.", who), integrations()),
        Why::NotAllowed => (w("sign in again and allow Calendar.").into(), integrations()),
        Why::NoCalendars => (say!("{} has no calendars for this account.", who), vec![(w("Try Now"), "sync")]),
        Why::NoHttps => (say!("The address of {} has no https.", who), integrations()),
        Why::Refused => (say!("{} refused: {}", who, a.state.words), vec![(w("Try Now"), "sync")]),
    })
}

/// The line at the foot, only while something is wrong or there is an
/// offer. `offers`: whether its buttons have room.
fn state_line(v: &Main, offers: bool) -> Option<Foot> {
    if let Some(f) = update::busy(v) {
        return Some(f);
    }
    if !v.loaded || v.trouble.is_some() || v.welcomes() {
        return update::foot(v, offers);
    }
    let all: Vec<&Shown> = v.book.accounts.iter().collect();
    let waits = v.book.waiting.iter().filter(|w| w.held == Held::Waits).count();
    let keeper = |a: &str| account::keeper_name(a).to_owned();
    // (No network: every account says the same.)
    if !olo_net::online() || !all.is_empty() && all.iter().all(|a| a.state.why == Some(Why::Unreachable)) && all.len() > 1 {
        let last = all.iter().filter_map(|a| a.state.synced).min();
        let first = all.first().map(|a| keeper(&a.account.address)).unwrap_or_default();
        let said = match olo_net::online() {
            false => w("Offline.").to_string(),
            true if all.iter().all(|a| keeper(&a.account.address) == first) => say!("{} can’t be reached.", first),
            true => w("None of your accounts can be reached.").into(),
        };
        let more = match last {
            _ if waits > 0 => count(waits, "1 change goes out when you’re back.", "{n} changes go out when you’re back."),
            Some(t) => say!("Last synced at {}.", words::moment(t, &v.now)),
            None => String::new(),
        };
        let said = format!("{said} {more}").trim_end().to_owned();
        return Some((said, olo_net::online().then(|| (w("Try Now"), "sync")).into_iter().collect()));
    }
    // What the person has to say something about.
    // (Of blocks that it made by itself it speaks once, further on.)
    let own = |w: &&Waiting| w.held != Held::Waits && !w.change.own;
    if let Some(x) = v.book.waiting.iter().find(own) {
        let title = v.about_change(&x.change);
        let more = v.book.waiting.iter().filter(own).filter(|w| w.held == x.held).count();
        let said = match x.held {
            Held::Clash if more > 1 => say!("{} events were changed elsewhere too.", more),
            Held::Clash => say!("“{}” was changed elsewhere too.", title),
            Held::Asks => say!("“{}” has guests now. May they hear of your change?", title),
            _ if more == 1 => say!("{} refused 1 change.", keeper(&x.change.calendar.account)),
            _ => count(more, "1 change was refused.", "{n} changes were refused."),
        };
        return Some((said, vec![(w("Show"), "held-show")]));
    }
    let gone = v.gone().len();
    if gone > 0 {
        return Some((count(gone, "1 change waits for an account that left Olo.", "{n} changes wait for an account that left Olo."), vec![(w("Discard…"), "gone-drop")]));
    }
    if let Some(f) = shows::foot(v) {
        return Some(f);
    }
    let bad = all.iter().find_map(|a| Some((a, wrong(a)?)));
    if let Some((a, (said, act))) = bad {
        return Some((format!("{}: {said}", a.name), act));
    }
    if v.service == Some(false) && v.settings.background && v.settings.reminders {
        return Some((w("Reminders aren’t running.").into(), vec![(w("Start"), "start-service")]));
    }
    // A calendar whose events are still on their way.
    let first = all.iter().any(|a| a.state.synced.is_none() && a.state.why.is_none());
    if first && v.running {
        return Some((w("Getting your events…").into(), Vec::new()));
    }
    if let Some(f) = update::foot(v, offers) {
        return Some(f);
    }
    if v.read_only() {
        return Some((w("Read-only. Changes are off.").into(), vec![(w("Turn Off…"), "read-only:no")]));
    }
    // (This offer comes last. Its buttons stand as those of an update.)
    let Where::Elsewhere(app) = &v.files else { return None };
    if !v.settings.ask_files || v.not_now || !offers {
        return None;
    }
    let said = app.as_ref().map_or_else(|| w("No app opens calendar files.").into(), |a| say!("Calendar files open in {}.", a));
    Some((said, vec![(w("Don’t Ask Again"), "ask-files:no"), (w("Not Now"), "calendar-files-later"), (w("Use Datebook"), "calendar-files")]))
}

fn foot_line(f: Foot, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let line = canvas(|g, b| {
        let p = theme::palette();
        style::fill_rect(g, style::snap(g, b), style::c(p.panel_background));
        style::hline(g, b.left(), b.right(), b.top(), marks::line(&p));
    })
    .paint_key(4)
    .absolute()
    .inset_0();
    let mut row = div().relative().w_full().h(px(FOOT)).flex_shrink_0().px(px(m::WINDOW_INSET)).flex().flex_row().items_center().gap(px(m::SPACING)).child(line);
    row = row.child(div().flex_1().min_w_0().child(StringView::new(f.0).color(style::secondary_text(&p)).cut(true)));
    // (Each has an ID of its own. By that Olo knows that Stop has just come in
    // the place of Install, and lets the rest of a double click go by.)
    for (word, command) in f.1 {
        row = row.child(Button::new(word).id(format!("state-{command}")).small().beside(style::PLAIN_SIZE).on_click(does(cx, command)));
    }
    row.into_element()
}

/// What the header says: the month or the day, and the week's number.
fn title(v: &Main) -> (String, String) {
    let today = v.today();
    let week = |d: jiff::civil::Date| say!("Week {}", d.iso_week_date().week());
    match (v.shape, v.settings.kind()) {
        (Shape::Month, _) => (words::month_year(v.month.named(today)), String::new()),
        (Shape::Strip, _) => (words::month_year(v.at()), String::new()),
        (Shape::Year, _) => (v.at().year().to_string(), String::new()),
        (_, Kind::Day) => (words::date_long(v.at(), today), week(v.at())),
        _ => {
            let days = v.columns();
            let middle = days.get(days.len() / 2).copied().unwrap_or(today);
            let (a, b) = (days.first().unwrap_or(&middle).iso_week_date().week(), days.last().unwrap_or(&middle).iso_week_date().week());
            let weeks = if days.len() > 7 && a != b { say!("Weeks {} to {}", a, b) } else { week(middle) };
            (words::month_year(middle), weeks)
        }
    }
}

fn kinds() -> [Segment; 4] {
    [w("Day"), w("Week"), w("Month"), w("Year")].map(Segment::new)
}

/// How wide the list of what was found is, at the right of the days. 0: the
/// sidebar has it, or there is no room for it beside seven days.
pub fn found_width(v: &Main, wide: f32) -> f32 {
    if v.settings.sidebar && wide >= WIDE || v.plan.is_some() {
        return 0.0;
    }
    // (It reaches from the field in the header to the edge of the window,
    // past New Event.)
    let new = button_width(&w("New Event"), true);
    let list = (m::WINDOW_INSET + sized().wide(FIELD) + m::STACK + new + m::WINDOW_INSET).ceil();
    if wide - list >= SEVEN { list } else { 0.0 }
}

/// Whether the header has the field of the search, over the list. If not
/// it has a button, and the field is with what was found.
pub fn has_field(v: &Main, wide: f32) -> bool {
    let list = found_width(v, wide);
    let others = 48.0 + button_width(&w("Today"), true) + 2.0 * m::TIGHT + segmented_width(&kinds()) + m::WINDOW_INSET + m::STACK + asked_width(v);
    // (The month and a meeting that begins now, with Join, go first.)
    list > 0.0 && wide - list - others - m::WINDOW_INSET >= sized().wide(NAMED)
}

/// How many invitations the header tells of. 0 as well when the agenda
/// beside it does.
fn asked(v: &Main) -> usize {
    let agenda = v.shape == Shape::Strip || v.beside(v.wide) && !v.settings.calendars;
    if agenda { 0 } else { v.side.asks.len() }
}

fn asked_wide(n: usize) -> f32 {
    (style::count_width(&n.to_string()) + 8.0).max(24.0)
}

/// What that count takes in the header, with the space before it.
fn asked_width(v: &Main) -> f32 {
    let n = asked(v);
    if n == 0 { 0.0 } else { asked_wide(n) + m::STACK }
}

/// The line that every word of the header stands on, whatever its size: that
/// of the words on its buttons.
pub fn line(g: &olo_kit::Painter, b: olo_kit::Bounds<olo_kit::Pixels>) -> olo_kit::Pixels {
    style::baseline_at(g, b.center().y, style::PLAIN_SIZE)
}

/// The set of calendars in use, for the header while the sidebar is hidden.
/// None: there is one set, so it says nothing.
fn set_shown(v: &Main) -> Option<(String, bool)> {
    let shows = !v.beside(v.wide) && v.shape != Shape::Strip && v.plan.is_none() && v.sets.all(&v.book).len() > 1;
    shows.then(|| (v.set_name(&v.sets.now), v.sets.now == datebook_core::sets::ALL))
}

/// Between the month's name, or the week's number, and the set.
const SET: f32 = 12.0;

/// What the set takes in the header, with the space before it: at most, and
/// with its name cut as short as it may be.
fn set_width(name: &str) -> (f32, f32) {
    let wide = style::text_width_app(name, sized().plain(), &marks::plain()).ceil();
    let around = 16.0 + SET;
    (wide.min(sized().wide(140.0)) + around, wide.min(sized().wide(48.0)) + around)
}

/// That set: a click opens the menu with all of them.
fn set_button(name: String, wide: f32, cx: &mut Cx<Main>) -> Element {
    let points = sized().plain();
    let said = name.clone();
    let button = control("set-shown", wide - SET, m::SMALL_BUTTON_HEIGHT, move |g, b, s: ControlState| {
        let p = theme::palette();
        let ink = if s.hovered || s.focused { style::c(p.panel_text) } else { style::secondary_text(&p) };
        let base = line(g, b);
        let at = style::label_on_baseline_fit(g, b.left(), base, style::Align::Left, said.clone(), points, marks::plain(), ink, b.size.width - px(15.0));
        marks::mark_of(g, Mark::Down, point(at.right() + px(9.0), base - px(points * style::CAP_HEIGHT / 2.0)), 9.0, ink);
    })
    .look((name.clone(), points.to_bits()))
    .focusable()
    .agent("PopUpButton", say!("{}, {}", w("Calendars shown"), name), None)
    .on_click(cx.listener(|v: &mut Main, e: &ClickEvent, cx| {
        let menu = v.sets_menu();
        v.menu_at(menu, e.position(), cx);
    }));
    div().ml(px(SET)).flex_shrink_0().child(button).into_element()
}

/// The count of invitations to answer. It opens their list, and closes it.
fn asked_button(v: &Main, cx: &mut Cx<Main>) -> Option<Element> {
    let n = Some(asked(v)).filter(|n| *n > 0)?;
    let open = v.found.as_ref().is_some_and(|f| f.asks);
    let said = crate::asks::said(n);
    let button = control("asked", asked_wide(n), 24.0, move |g, b, s: ControlState| {
        let p = theme::palette();
        let b = style::snap(g, b);
        if s.pressed || open {
            style::fill_rect(g, b, style::shade(&p, p.panel_background, 0.9));
            style::sunken(g, b, &p, false);
        } else if s.hovered {
            style::raised(g, b, &p);
        }
        if s.focused {
            style::frame_rect(g, b, style::c(p.control_highlight));
        }
        let (figures, fill) = (n.to_string(), p.control_highlight);
        let x = b.center().x - px(style::count_width(&figures) / 2.0);
        style::count(g, x, b.center().y, &figures, style::c(fill), style::ink_on(fill), (b.top(), b.bottom()));
    })
    .look((n, open))
    .focusable()
    .agent("Button", said.clone(), Some(open))
    .tip(said)
    .on_click(does(cx, if open { "stop-finding" } else { "asked" }));
    Some(div().ml(px(m::STACK)).flex_shrink_0().child(button).into_element())
}

/// The field of the header and of the list under it.
fn search(v: &Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    // (From a whole pixel on, or at 1.25× its words are one off those beside
    // it.)
    let (scale, top) = (olo_kit::scale_factor(), (HEADER - m::CONTROL_HEIGHT) / 2.0);
    let off = (top * scale).round() / scale - top;
    div().relative().top(px(off)).w(px(wide)).flex_shrink_0().capture_key_down(cx.listener(|v: &mut Main, e: &KeyDownEvent, cx| search_key(v, e, cx))).child(&v.search).into_element()
}

/// A key in the field, before the field has it.
pub fn search_key(v: &mut Main, e: &KeyDownEvent, cx: &mut Cx<Main>) {
    if !e.keystroke.modifiers.modified() && v.search_key(e.keystroke.key.as_str(), cx) {
        cx.stop_propagation();
    }
}

fn header(v: &mut Main, wide: f32, low: Option<&Foot>, cx: &mut Cx<Main>) -> Element {
    let (mut name, mut quiet) = title(v);
    if v.loaded && v.loading() && v.shape == Shape::Year {
        quiet = w("Loading…").into();
    }
    if let Some(f) = low {
        quiet = f.0.clone();
    }
    let strip = v.shape == Shape::Strip;
    let kinds = kinds();
    let seg = segmented_width(&kinds);
    let today = button_width(&w("Today"), true);
    // What the controls take, from right to left.
    let field = if has_field(v, v.wide) { sized().wide(FIELD) } else { 0.0 };
    let mut taken = field.max(24.0) + m::STACK + 48.0 + today + 2.0 * m::TIGHT + asked_width(v);
    let new = button_width(&w("New Event"), true);
    let has_new = wide >= 660.0;
    taken += m::STACK + if has_new { new } else { 24.0 };
    let has_seg = wide >= 620.0;
    if has_seg {
        taken += seg + m::WINDOW_INSET;
    }
    let points = sized().heading();
    // (A date that is too long for a narrow window is written shorter, before
    // it is cut.)
    let most = (wide - 2.0 * m::WINDOW_INSET - taken - m::STACK).max(60.0);
    if v.settings.kind() == Kind::Day && !strip && style::text_width_app(&name, points, &marks::bold()).ceil() > most {
        name = words::date_short(v.at());
    }
    let named = style::text_width_app(&name, points, &marks::bold()).ceil() + if strip { 22.0 } else { 0.0 };
    let quiet_w = if quiet.is_empty() { 0.0 } else { style::text_width_app(&quiet, sized().plain(), &marks::plain()).ceil() + 8.0 };
    let mut room = wide - 2.0 * m::WINDOW_INSET - taken - named - 2.0 * m::STACK;
    // (In a narrow window Join comes before the count of invitations.)
    let join = Next::of(v).filter(|_| v.next.as_ref().is_some_and(|i| i.h.event.video.is_some())).map_or(0.0, |n| n.around + 1.0);
    let counts = join <= room || join > room + asked_width(v);
    if !counts {
        room += asked_width(v);
    }
    // (The week's number gives way to the name of what begins now, as Join
    // without it doesn't say what one joins, and otherwise to Join alone.)
    let next = Next::of(v).map_or(0.0, |n| n.around + n.name.min(120.0));
    let next = if next > room { join } else { next };
    // (So does a set, and one with every calendar in it to all else.)
    let set = set_shown(v).filter(|_| low.is_none()).and_then(|(name, all)| {
        let (most, least) = set_width(&name);
        let left = room - if all { Next::of(v).map_or(0.0, |n| n.around + n.text) + quiet_w } else { next };
        (left >= if all { most } else { least }).then(|| (most.min(left).floor(), name))
    });
    room -= set.as_ref().map_or(0.0, |s| s.0);
    let gives_way = next <= room && next > room - quiet_w;
    let shows_quiet = quiet_w > 0.0 && (room >= quiet_w && !gives_way || low.is_some());
    if shows_quiet {
        room -= quiet_w;
    }

    let (said, extra) = (name.clone(), if shows_quiet { quiet.clone() } else { String::new() });
    let open = v.strip.month;
    let paint = move |g: &mut olo_kit::Painter, b: olo_kit::Bounds<olo_kit::Pixels>| {
        let p = theme::palette();
        olo_kit::review::own_grid(g, b);
        let base = line(g, b);
        let room = b.size.width - px(if strip { 22.0 } else { 0.0 });
        let at = style::label_on_baseline_fit(g, b.left(), base, style::Align::Left, said.clone(), points, marks::bold(), style::c(p.panel_text), room);
        if strip {
            marks::mark(g, if open { Mark::Left } else { Mark::Down }, point(at.right() + px(12.0), base - px(points * style::CAP_HEIGHT / 2.0)), style::secondary_text(&p));
        }
        if !extra.is_empty() {
            let x = at.right() + px(8.0);
            style::label_on_baseline_fit(g, x, base, style::Align::Left, extra.clone(), sized().plain(), marks::plain(), style::secondary_text(&p), b.right() - x);
        }
        if !strip {
            g.agent(agent::Node { role: "Heading", name: Some(said.clone().into()), value: (!extra.is_empty()).then(|| extra.clone().into()), bounds: at, enabled: true, ..Default::default() });
        }
    };
    let title: Element = if strip {
        // (The month's name opens the small month.)
        control("strip-month", named.min(most), 30.0, move |g, b, _| paint(g, b)).look((name.clone(), open, points.to_bits())).focusable().agent("Button", name, Some(open)).on_click(does(cx, "strip-month")).into_element()
    } else {
        canvas(paint).paint_key(style::key((&name, &quiet, shows_quiet, points.to_bits()))).w(px((named + if shows_quiet { quiet_w.min(room + quiet_w) } else { 0.0 }).min(most))).h_full().flex_shrink_0()
    };
    let mut row = div().relative().w_full().h(px(HEADER)).flex_shrink_0().px(px(m::WINDOW_INSET)).flex().flex_row().items_center().child(title);
    row = row.children(set.map(|(wide, name)| set_button(name, wide, cx)));
    row = row.child(div().flex_1().min_w_0().h_full().flex().flex_row().items_center().justify_end().children(meeting(v, room, cx)));
    row = row
        .child(tool("back", w("Back"), Mark::Left, does(cx, "back")))
        .child(div().px(px(m::TIGHT)).child(Button::new(w("Today")).id("today").small().beside(style::PLAIN_SIZE).on_click(does(cx, "today"))))
        .child(tool("next", w("Forward"), Mark::Right, does(cx, "next")));
    if has_seg {
        let kind = Kind::ALL.iter().position(|k| *k == v.settings.kind()).unwrap_or(1);
        let choose = cx.listener(|v: &mut Main, n: &usize, cx| v.command_later(format!("view:{}", Kind::ALL[(*n).min(3)].word()), cx));
        row = row.child(div().ml(px(m::WINDOW_INSET)).child(SegmentedControl::new("view", kinds, kind).width(seg).on_choose(choose)));
    }
    row = row.children(if counts { asked_button(v, cx) } else { None });
    let find = if field > 0.0 { search(v, field, cx) } else { tool("find", w("Find"), Mark::Find, does(cx, "find")).into_element() };
    row = row.child(div().ml(px(m::STACK)).flex_shrink_0().child(find));
    let may = v.new_calendar(None).is_some();
    let new: Element = if has_new {
        Button::new(w("New Event")).id("new-event").small().beside(style::PLAIN_SIZE).enabled(may).on_click(does(cx, "new-event")).into_element()
    } else {
        tool("new-event", w("New Event"), Mark::Plus, does(cx, "new-event")).into_element()
    };
    row = row.child(div().ml(px(m::STACK)).child(new));
    let line = canvas(|g, b| style::hline_above(g, b.left(), b.right(), b.bottom(), marks::line(&theme::palette()))).paint_key(6).absolute().inset_0();
    row.child(line).into_element()
}

/// How wide the meeting that begins now is in the header.
struct Next {
    name: f32,
    /// Its name and how soon it begins.
    text: f32,
    /// Join, and the space on both sides.
    around: f32,
}

impl Next {
    fn of(v: &Main) -> Option<Next> {
        let h = &v.next.as_ref()?.h;
        let wide = |t: &str| style::text_width_app(t, sized().plain(), &marks::plain()).ceil();
        let join = if h.event.video.is_some() { button_width(&w("Join"), true) + m::STACK } else { 0.0 };
        let soon = wide(&words::soon(&h.start, &v.now)).max(wide(&words::soon(&h.start, &datebook_core::clock::now()))) + 2.0;
        let (name, most) = (17.0 + wide(&words::title(&h.event)) + 2.0, sized().wide(260.0));
        Some(Next { name: name.min(most), text: (name + 3.0 + soon).min(most), around: join + m::WINDOW_INSET })
    }
}

/// The meeting that begins now, as far as there is room for it: its name
/// and how soon, and Join.
fn meeting(v: &Main, room: f32, cx: &mut Cx<Main>) -> Option<Element> {
    let next = v.next.as_ref()?;
    let (h, points) = (next.h.clone(), sized().plain());
    let video = h.event.video.is_some();
    let title = words::title(&h.event);
    let need = Next::of(v)?;
    let left = room - need.around;
    // (Without the room for both it says no time: the days show that too.)
    let timed = left >= need.text;
    let text = if timed { need.text } else { need.name.min(left) };
    let named = text >= need.name.min(80.0);
    if left < if video { 1.0 } else { 0.0 } || !video && !named {
        return None;
    }
    let mut row = div().mr(px(m::WINDOW_INSET)).flex().flex_row().items_center().gap(px(m::STACK));
    if named {
        let colour = h.colours.first().copied().unwrap_or([128; 3]);
        let key = style::key((&next.key, &title, text.to_bits(), colour, points.to_bits()));
        let start = h.start.clone();
        let painted = control("next-meeting", text, m::SMALL_BUTTON_HEIGHT, move |g, b, s| {
            let p = theme::palette();
            let cy = b.center().y;
            let now = datebook_core::clock::now();
            g.paint_again_within((60 - now.second() as i64).max(1) as f64);
            marks::disc(g, point(b.left() + px(4.5), marks::level(g, cy, points)), 9.0, style::c(draw::colour(colour, p.panel_background)));
            let said = words::soon(&start, &now);
            let tail = if timed { style::text_width_app(&said, points, &marks::plain()).ceil() + 5.0 } else { 0.0 };
            let x = b.left() + px(17.0);
            let on = line(g, b);
            let at = style::label_on_baseline_fit(g, x, on, style::Align::Left, title.clone(), points, marks::plain(), style::c(p.panel_text), b.right() - x - px(tail));
            if s.hovered || s.focused {
                style::hline(g, at.left(), at.right(), at.bottom(), style::c(p.panel_text));
            }
            let at = if timed { style::label_on_baseline(g, at.right() + px(5.0), on, style::Align::Left, said.clone(), points, marks::plain(), style::secondary_text(&p)) } else { at };
            g.agent(agent::Node::label(format!("{title} {said}"), at));
        })
        .look(key)
        .focusable()
        .agent("Button", say!("Open {}", words::title(&h.event)), None)
        .on_click(does_that(cx, format!("event:{}", next.key)));
        row = row.child(painted);
    }
    if video {
        row = row.child(Button::new(w("Join")).id("join").small().beside(style::PLAIN_SIZE).on_click(does(cx, "join-next")));
    }
    Some(row.into_element())
}

/// Why the copy can't be used.
fn trouble(t: &Trouble, cx: &mut Cx<Main>) -> Element {
    let e = match t {
        Trouble::Newer => EmptyState::new(w("A newer Datebook made this copy")).detail(w("Install the newest release to open it again. Your calendars are safe in your accounts.")),
        Trouble::DiskFull => EmptyState::new(w("The disk is full")).detail(w("Datebook needs some room for its copy of your calendars.")).action(w("Try Again"), does(cx, "sync")),
        Trouble::Other(why) => EmptyState::new(w("The copy on this computer can’t be used")).detail(why.clone()).action(w("Try Again"), does(cx, "sync")),
    };
    div().size_full().child(e.icon("calendar")).into_element()
}

/// The days, or paper before anything of them is known: hours that stood
/// there would move once their events come. In the middle it says that
/// they are still read, when that takes a while. (A year has dates there,
/// and says it beside its number.)
fn main_part(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let days = if v.loaded { days(v, wide, cx) } else { div().size_full().into_element() };
    if !v.loading() || v.covered() || v.loaded && v.shape == Shape::Year {
        return days;
    }
    let p = theme::palette();
    let said = div().px(px(m::STACK)).py(px(m::TIGHT)).bg(style::c(p.document_background)).child(StringView::new(w("Loading…")).size(sized().plain()).color(marks::quiet(&p, p.document_background)));
    let over = div().absolute().inset_0().flex().items_center().justify_center().child(said);
    div().relative().size_full().child(days).child(over).into_element()
}

/// The days, or what a search found when there is no room for it beside
/// them.
fn days(v: &mut Main, wide: f32, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    if v.covered() {
        return div().size_full().bg(style::c(p.document_background)).child(side::finding(v, p.document_background, cx)).into_element();
    }
    match v.shape {
        Shape::Month => month::view(v, cx),
        Shape::Strip => strip::view(v, cx),
        Shape::Year => year::view(v, cx),
        Shape::Hours => {
            let list = v.list_width(wide);
            let hours = div().flex_1().min_w_0().h_full().child(week::view(v, cx));
            if list == 0.0 {
                return hours.size_full().into_element();
            }
            let edge = canvas(|g, b| style::vline(g, b.left(), b.top(), b.bottom(), marks::line(&theme::palette()))).paint_key(11).absolute().inset_0();
            // (The card stands there itself, over the whole of it.)
            let day = (!v.docked()).then(|| side::day_list(v, list, p.document_background, cx));
            let beside = div().relative().w(px(list)).flex_shrink_0().h_full().bg(style::c(p.document_background)).children(day).child(edge);
            div().size_full().flex().flex_row().child(hours).child(beside).into_element()
        }
    }
}

pub fn body(v: &mut Main, cx: &mut Cx<Main>) -> Element {
    let p = theme::palette();
    let vs = cx.viewport_size();
    let (wide, high) = (f32::from(vs.width), f32::from(vs.height) - olo_kit::menu::BAR_HEIGHT);
    v.focused = v.focus.is_focused(cx) && cx.is_window_active();
    // (Before anything is known of a first start, that is a page of its own.)
    let main = if !v.loaded && !v.settings.welcomed {
        div().size_full().into_element()
    } else if v.trouble.is_some() || v.welcomes() {
        // (An update that was asked for says how it goes here too.)
        let foot = state_line(v, wide >= OFFER);
        let page = match v.trouble.clone() {
            Some(t) => trouble(&t, cx),
            None => welcome::view(v, wide, high - if foot.is_some() { FOOT } else { 0.0 }, cx).into_element(),
        };
        let page = div().w_full().flex_1().min_h_0().bg(style::c(p.document_background)).child(page);
        div().size_full().flex().flex_col().child(page).children(foot.map(|f| foot_line(f, cx))).into_element()
    } else {
        let low = high + olo_kit::menu::BAR_HEIGHT < LOW;
        // (In a low window it stands in the header, without its buttons. An
        // offer is nothing without them.)
        let foot = state_line(v, !low && wide >= OFFER);
        let foot_h = if foot.is_some() && !low { FOOT } else { 0.0 };
        v.pane.panes(wide, REST);
        v.fit(wide, high - foot_h, cx);
        if v.card.is_some() && v.plan.is_none() && card::fills(wide) {
            // (Nothing of the days shows.)
            div().relative().size_full().child(card::view(v, wide, high, cx)).into_element()
        } else {
            let beside = v.beside(wide) && v.plan.is_none();
            // (What was found has a place under the header, beside the days.)
            let at = v.main_width(wide);
            let list = if v.found.is_some() { found_width(v, wide) } else { 0.0 };
            let mut row = div().relative().flex_1().min_h_0().flex().flex_row();
            if v.plan.is_some() {
                row = row.child(div().w(px(wide - at)).flex_shrink_0().h_full().child(plan::panel(v, wide - at, cx)));
            }
            if beside {
                row = row.child(div().w(px(wide - at)).flex_shrink_0().h_full().child(side::view(v, wide - at, cx)));
            }
            if at > 0.0 {
                let mut days = div().w_full().flex_1().min_h_0().bg(style::c(p.document_background)).child(main_part(v, at, cx));
                if list > 0.0 {
                    days = div().w_full().flex_1().min_h_0().flex().flex_row().child(days.w(px(at)).flex_shrink_0().h_full()).child(side::found_list(v, list, cx));
                }
                let head = if v.plan.is_some() { plan::header(v, at, cx) } else { header(v, at + list, foot.as_ref().filter(|_| low), cx) };
                row = row.child(div().flex_1().min_w_0().h_full().flex().flex_col().child(head).child(days));
            }
            if beside {
                let moved = cx.listener(|v: &mut Main, _: &(), cx| {
                    if v.pane.collapsed() {
                        v.settings.sidebar = false;
                    }
                    v.settings.sidebar_width = Some(v.pane.width());
                    if !v.pane.dragging() {
                        v.save();
                    }
                    cx.invalidate();
                });
                row = row.child(side_divider_within(&v.pane, wide - at, "Sidebar", moved));
            }
            let mut all = div().relative().size_full().flex().flex_col().child(row);
            if let Some(f) = foot.filter(|_| !low) {
                all = all.child(foot_line(f, cx));
            }
            if v.over && !beside && v.plan.is_none() {
                let sw = v.pane.width().min(wide - 40.0).max(180.0);
                let shadow = canvas(|g, b| style::soft_shadow(g, style::snap(g, b), &theme::palette())).paint_key(8).absolute().inset_0();
                // (A press beside it puts it away, and does nothing else.)
                let away = cx.listener(|v: &mut Main, _: &MouseDownEvent, cx| {
                    v.over = false;
                    cx.stop_propagation();
                    cx.invalidate();
                });
                all = all.child(div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, away)).child(
                    div().absolute().left(px(0.0)).top(px(0.0)).bottom(px(0.0)).w(px(sw)).occlude().bg(sidebar::ground(&p)).child(shadow).child(side::view(v, sw, cx)),
                );
            }
            if v.card.is_some() && v.plan.is_none() {
                all = all.child(card::view(v, wide, high, cx)).children(drag::cover(v, cx));
            }
            all.into_element()
        }
    };
    // (The menus last: they are checked as things show now.)
    let bar = MenuBar::of(v, cx, |v, _| v.menus());
    let focus = v.focus.clone();
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(style::c(p.panel_background))
        .track_focus(&focus)
        .on_key_down(cx.listener(|v: &mut Main, e: &KeyDownEvent, cx| {
            if v.key(e, cx) {
                cx.stop_propagation();
            }
        }))
        .child(bar)
        .child(div().flex_1().min_h_0().w_full().child(main))
        .into_element()
}
