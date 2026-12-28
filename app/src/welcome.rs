//! The page with the accounts: what Datebook sees of each, and what is
//! left to do. It shows at first, and from Calendar ▸ Accounts….

use datebook_core::{
    account::{Keeper, keeper, keeper_name, login},
    book::Shown,
    sync::Why,
};
use olo_kit::{
    Cx, Element, IntoElement as _, ParentElement as _, SharedString, Styled as _, agent, canvas, div, metrics as m, person, point, px, style, theme,
    widgets::{Button, EmptyState, ScrollView, StringView},
};
use olo_theme::Hue;

use crate::{
    marks::{self, Mark},
    say,
    view::{does, does_that, wrong},
    win::Main,
    words::{self, count, w},
};

const WIDE: f32 = 560.0;
const ROW: f32 = 57.0;
/// Where the words of a row begin.
const TEXT: f32 = 54.0;
/// From one line of a row to the next.
const LINE: f32 = 16.0;

/// What an account has, or what is wrong with it, and whether it is.
fn standing(v: &Main, a: &Shown) -> (String, bool) {
    match a.state.why.filter(|_| a.account.allowed) {
        None if a.account.allowed => {
            if a.state.synced.is_none() && !v.book.read(&a.account.address) {
                return (w("Getting its calendars…").into(), false);
            }
            let all = v.book.of(&a.account.address);
            // (Not before all of them are here.)
            if !v.whole() {
                return (count(all.len(), "1 calendar", "{n} calendars"), false);
            }
            let events: usize = all.iter().filter_map(|c| v.book.events(&c.id)).map(|e| e.len()).sum();
            (say!("{}, {}", count(all.len(), "1 calendar", "{n} calendars"), count(events, "1 event", "{n} events")), false)
        }
        Some(Why::ApiOff) => (w("The Google Calendar API is off for this account.").into(), true),
        _ => {
            let said = wrong(a).map(|f| f.0).unwrap_or_default();
            // (A server's name keeps its small letter.)
            if said.starts_with(keeper_name(&a.account.address)) {
                return (said, true);
            }
            let mut all = said.chars();
            (all.next().map(|c| c.to_uppercase().collect::<String>() + all.as_str()).unwrap_or_default(), true)
        }
    }
}

fn row(v: &Main, a: &Shown, first: bool, wide: f32, cx: &mut Cx<Main>) -> Element {
    let (said, bad) = standing(v, a);
    let act = wrong(a).and_then(|f| f.1.into_iter().next());
    let ready = !bad && a.state.synced.is_some();
    // (What to do is never cut: a server's name can be long, and so are
    // some languages. The button's own rims are about 24.)
    let button = act.as_ref().map_or(0.0, |(word, _)| style::text_width_app(word, style::PLAIN_SIZE, &marks::plain()) + 28.0 + 14.0);
    let lines = marks::wrapped(&said, style::PLAIN_SIZE, &marks::plain(), wide - TEXT - 14.0 - button, 3);
    let high = ROW + LINE * (lines.len() - 1) as f32;
    let (name, address) = (a.name.clone(), login(&a.account.address).to_owned());
    // (Who keeps it, where that isn't Google for all of them.)
    let known = [Some(address.clone()).filter(|x| *x != name), Some(keeper_name(&a.account.address).to_owned()).filter(|k| mixed(v) && !name.ends_with(k.as_str()))];
    let whose = known.into_iter().flatten().collect::<Vec<_>>().join(", ");
    let key = style::key((&name, &whose, &said, bad, ready, act.is_some()));
    let paint = canvas(move |g, b| {
        let p = theme::palette();
        olo_kit::review::own_grid(g, b);
        let ground = p.document_background;
        let who = person::Someone { handle: address.clone().into(), name: name.clone().into(), tip: address.clone().into() };
        person::mark(g, point(b.left() + px(28.0), b.center().y), 28.0, &who, ground);
        let (x, end) = (b.left() + px(TEXT), b.right() - px(if ready { 40.0 } else { 14.0 }));
        let one = b.center().y - px(LINE / 2.0 * lines.len() as f32);
        let at = style::label_fit(g, x, one, style::Align::Left, name.clone(), style::PLAIN_SIZE, marks::strong(), style::c(p.document_text), end - x);
        if !whose.is_empty() && end - at.right() > px(40.0) {
            style::label_fit(g, at.right() + px(5.0), one, style::Align::Left, whose.clone(), style::PLAIN_SIZE, marks::plain(), marks::quiet(&p, ground), end - at.right() - px(5.0));
        }
        let ink = if bad { style::c(p.hue_text(Hue::Yellow)) } else { marks::quiet(&p, ground) };
        for (n, line) in lines.iter().enumerate() {
            style::label_fit(g, x, one + px(LINE * (n + 1) as f32), style::Align::Left, line.clone(), style::PLAIN_SIZE, marks::plain(), ink, end - x);
        }
        if ready {
            marks::mark(g, Mark::Yes, point(b.right() - px(22.0), b.center().y), style::c(p.hue_text(Hue::Green)));
        }
        g.agent(agent::Node { role: "ListItem", name: Some(format!("{name} {whose}").trim_end().to_owned().into()), value: Some(said.clone().into()), bounds: b, enabled: true, ..Default::default() });
    })
    .paint_key(key)
    .flex_1()
    .min_w_0()
    .h_full();
    let mut row = div().relative().w_full().h(px(high)).flex_shrink_0().flex().flex_row().items_center().child(paint);
    if !first {
        let line = canvas(|g, b| style::hline(g, b.left(), b.right(), b.top(), marks::rule(&theme::palette())));
        row = row.child(line.paint_key(4).absolute().inset_0());
    }
    if let Some((word, command)) = act {
        // (Of this account: each has its own page at Google.)
        let command = if command == "turn-on" { format!("{command}:{}", a.account.address) } else { command.to_owned() };
        row = row.child(div().pr(px(14.0)).child(Button::new(word).id(format!("fix-{}", a.account.address)).on_click(does_that(cx, command))));
    }
    row.into_element()
}

/// How wide the page is in a window.
fn wide_of(window: f32) -> f32 {
    WIDE.min(window - 2.0 * m::WINDOW_INSET)
}

/// Whether an account isn't Google's.
fn mixed(v: &Main) -> bool {
    v.book.accounts.iter().any(|a| keeper(&a.account.address) != Keeper::Google)
}

fn heading(said: SharedString) -> Element {
    div().mt(px(26.0)).mb(px(4.0)).child(StringView::new(said).size(15.0).bold(true)).into_element()
}

pub fn view(v: &mut Main, wide: f32, high: f32, cx: &mut Cx<Main>) -> Element {
    if v.book.accounts.is_empty() {
        let none = EmptyState::new(w("Your calendars, side by side"))
            .icon("calendar")
            .detail(w("Olo has no accounts with calendars yet. Add one under Integrations: Google, Fastmail or another CalDAV server."))
            .action(w("Open Integrations"), does(cx, "integrations"));
        return div().size_full().child(none).into_element();
    }
    let p = theme::palette();
    let rim = canvas(|g, b| {
        let p = theme::palette();
        let line = style::hairline(g);
        g.paint_quad(olo_kit::fill(style::snap(g, b), style::c([0, 0, 0, 0])).corner_radii(px(m::CARD_RADIUS)).border_widths(line).border_color(marks::line(&p)));
    })
    .paint_key(2)
    .absolute()
    .inset_0();
    let all = v.book.accounts.clone();
    let mut list = div().relative().w_full().mt(px(18.0)).flex().flex_col();
    for (n, a) in all.iter().enumerate() {
        list = list.child(row(v, a, n == 0, wide_of(wide), cx));
    }
    let text = |said: SharedString, quiet: bool| StringView::new(said).wrap(true).dim(quiet);
    let mut col = div()
        .w(px(wide_of(wide)))
        .flex()
        .flex_col()
        .child(StringView::new(w("Your accounts")).size(23.0).bold(true))
        .child(div().mt(px(6.0)).child(text(w("Datebook uses the accounts you signed in to under Integrations. You don’t need to sign in again."), true)))
        .child(list.child(rim));
    if all.iter().any(|a| a.state.why == Some(Why::ApiOff)) {
        let said = w("Turn On… opens Google’s page for that account in your browser. Click Enable there. If Google asks for a project, choose “Olo Desktop”. Datebook checks again when you come back.");
        col = col.child(div().mt(px(12.0)).child(text(said, true)));
    }
    if all.iter().any(|a| a.state.why == Some(Why::NoHttps)) {
        let said = w("Without https others could read your password on its way there, so Datebook doesn’t use such an address. You can change it under Integrations.");
        col = col.child(div().mt(px(12.0)).child(text(said, true)));
    }
    let ticked = |k: Keeper| all.iter().filter(move |a| a.account.ticked && a.account.allowed && keeper(&a.account.address) == k);
    let mut said = Vec::new();
    if ticked(Keeper::Google).next().is_some() {
        said.push(w("Olo’s Calendar reminds you of what is in your Google accounts too, so every reminder would come twice. Untick Calendar for them under Integrations, and Datebook does it alone.").to_string());
    }
    if ticked(Keeper::Fastmail).next().is_some() {
        said.push(w("Olo’s Calendar reminds you of what is at Fastmail, and Datebook stays quiet then. To have Datebook do it, untick Calendar for Fastmail under Integrations.").into());
    }
    let ticks = !said.is_empty();
    let mut servers: Vec<String> = ticked(Keeper::Other).map(|a| keeper_name(&a.account.address).to_owned()).collect();
    servers.dedup();
    if !servers.is_empty() {
        said.push(say!("Olo’s Calendar reminds you of what is at {}, and Datebook stays quiet then. To have Datebook do it, hide those calendars in Olo’s Calendar.", words::list(servers)));
    }
    if !said.is_empty() {
        col = col.child(heading(w("Reminders")));
        for (n, said) in said.into_iter().enumerate() {
            let one = text(said.into(), false);
            col = col.child(if n > 0 { div().mt(px(m::STACK)).child(one).into_element() } else { one.into_element() });
        }
        if ticks {
            col = col.child(div().mt(px(m::STACK)).flex().flex_row().child(Button::new(w("Open Integrations")).id("integrations").on_click(does(cx, "integrations"))));
        }
    }
    if v.read_only() {
        col = col.child(heading(w("Read-only"))).child(text(w("Changes are off. Datebook shows your calendars and changes nothing in them. You can turn this off in the Calendar menu."), false));
    }
    col = col.child(div().mt(px(20.0)).flex().flex_row().justify_end().child(Button::new(w("Open Datebook")).id("welcomed").default(true).on_click(does(cx, "welcomed"))));
    let top = if high >= 480.0 { 36.0 } else { m::WINDOW_INSET };
    let page = div().w_full().min_h_full().pt(px(top)).pb(px(m::WINDOW_INSET + 4.0)).flex().flex_col().items_center().child(col);
    ScrollView::new(&v.page_scroll).border(false).auto_hide(true).background(p.document_background).child(page).into_element()
}

