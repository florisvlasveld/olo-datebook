//! The page with the accounts: what Datebook sees of each, and what is
//! left to do. It shows at first, and from Calendar ▸ Accounts….

use datebook_core::{book::Shown, sync::Why};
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
    words::{count, w},
};

const WIDE: f32 = 560.0;
const ROW: f32 = 57.0;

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
            let mut all = said.chars();
            (all.next().map(|c| c.to_uppercase().collect::<String>() + all.as_str()).unwrap_or_default(), true)
        }
    }
}

fn row(v: &Main, a: &Shown, first: bool, cx: &mut Cx<Main>) -> Element {
    let (said, bad) = standing(v, a);
    let act = wrong(a).and_then(|f| f.1.into_iter().next());
    let ready = !bad && a.state.synced.is_some();
    let (name, address) = (a.name.clone(), a.account.address.clone());
    let key = style::key((&name, &address, &said, bad, ready, act.is_some()));
    let paint = canvas(move |g, b| {
        let p = theme::palette();
        olo_kit::review::own_grid(g, b);
        let ground = p.document_background;
        let who = person::Someone { handle: address.clone().into(), name: name.clone().into(), tip: address.clone().into() };
        person::mark(g, point(b.left() + px(28.0), b.center().y), 28.0, &who, ground);
        let (x, end) = (b.left() + px(54.0), b.right() - px(if ready { 40.0 } else { 14.0 }));
        let (one, two) = (b.center().y - px(8.0), b.center().y + px(8.0));
        let at = style::label_fit(g, x, one, style::Align::Left, name.clone(), style::PLAIN_SIZE, marks::strong(), style::c(p.document_text), end - x);
        if name != address && end - at.right() > px(40.0) {
            style::label_fit(g, at.right() + px(5.0), one, style::Align::Left, address.clone(), style::PLAIN_SIZE, marks::plain(), marks::quiet(&p, ground), end - at.right() - px(5.0));
        }
        let ink = if bad { style::c(p.hue_text(Hue::Yellow)) } else { marks::quiet(&p, ground) };
        style::label_fit(g, x, two, style::Align::Left, said.clone(), style::PLAIN_SIZE, marks::plain(), ink, end - x);
        if ready {
            marks::mark(g, Mark::Yes, point(b.right() - px(22.0), b.center().y), style::c(p.hue_text(Hue::Green)));
        }
        g.agent(agent::Node { role: "ListItem", name: Some(format!("{name} {address}").into()), value: Some(said.clone().into()), bounds: b, enabled: true, ..Default::default() });
    })
    .paint_key(key)
    .flex_1()
    .min_w_0()
    .h_full();
    let mut row = div().relative().w_full().h(px(ROW)).flex_shrink_0().flex().flex_row().items_center().child(paint);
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

fn heading(said: SharedString) -> Element {
    div().mt(px(26.0)).mb(px(4.0)).child(StringView::new(said).size(15.0).bold(true)).into_element()
}

pub fn view(v: &mut Main, wide: f32, high: f32, cx: &mut Cx<Main>) -> Element {
    if v.book.accounts.is_empty() {
        let none = EmptyState::new(w("Your Google calendars, side by side"))
            .icon("calendar")
            .detail(w("Datebook uses the Google accounts you sign in to under Integrations. Sign in there and allow Calendar."))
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
        list = list.child(row(v, a, n == 0, cx));
    }
    let text = |said: SharedString, quiet: bool| StringView::new(said).wrap(true).dim(quiet);
    let mut col = div()
        .w(px(WIDE.min(wide - 2.0 * m::WINDOW_INSET)))
        .flex()
        .flex_col()
        .child(StringView::new(w("Your Google accounts")).size(23.0).bold(true))
        .child(div().mt(px(6.0)).child(text(w("Datebook uses the accounts you signed in to under Integrations. You don’t need to sign in again."), true)))
        .child(list.child(rim));
    if all.iter().any(|a| a.state.why == Some(Why::ApiOff)) {
        let said = w("Turn On… opens Google’s page for that account in your browser. Click Enable there. If Google asks for a project, choose “Olo Desktop”. Datebook checks again when you come back.");
        col = col.child(div().mt(px(12.0)).child(text(said, true)));
    }
    if all.iter().any(|a| a.account.ticked && a.account.allowed) {
        col = col
            .child(heading(w("Reminders")))
            .child(text(w("Olo’s Calendar reminds you of these accounts too, so every reminder would come twice. Untick Calendar for them under Integrations, and Datebook does it alone."), false))
            .child(div().mt(px(m::STACK)).flex().flex_row().child(Button::new(w("Open Integrations")).id("integrations").on_click(does(cx, "integrations"))));
    }
    if v.read_only() {
        col = col.child(heading(w("Read-only"))).child(text(w("Changes are off. Datebook shows your calendars and changes nothing in them. You can turn this off in the Calendar menu."), false));
    }
    col = col.child(div().mt(px(20.0)).flex().flex_row().justify_end().child(Button::new(w("Open Datebook")).id("welcomed").default(true).on_click(does(cx, "welcomed"))));
    let top = if high >= 480.0 { 36.0 } else { m::WINDOW_INSET };
    let page = div().w_full().min_h_full().pt(px(top)).pb(px(m::WINDOW_INSET + 4.0)).flex().flex_col().items_center().child(col);
    ScrollView::new(&v.page_scroll).border(false).auto_hide(true).background(p.document_background).child(page).into_element()
}

