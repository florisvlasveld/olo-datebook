//! How an event looks, in the week, the month and the lists: its
//! calendar's colour, and one way each to say that it is over, that it
//! waits for an answer, that it may happen, and that it is chosen.

use datebook_core::{
    days::Happening,
    model::{Kind, Reply, Rgb, Status, Work},
};
use jiff::Zoned;
use olo_kit::{Bounds, ContentMask, Hsla, Painter, PathBuilder, Pixels, Point, SharedString, agent, point, px, size, style};
use olo_theme::{Palette, Rgba, ThemeMode, mix, readable};

use crate::{
    marks::{self, Mark},
    sizes::sized,
    words::{self, w},
};

/// An event's corners.
pub const ROUND: f32 = 4.0;
/// Its edge has its calendar's colour.
const EDGE: f32 = 3.0;
/// How well the words of an event that isn't searched for can be told from
/// its ground.
const FAINT: f32 = 3.0;
/// Under this an event has one small line.
const LOW: f32 = 20.0;
/// The most lines for the time and the place.
const PLACE: usize = 4;
/// What the signs in the corner take from below, and one of them from the
/// right.
const SIGNS: f32 = 17.0;
/// Each one more of them.
const SIGN: f32 = 16.0;
/// How large they are.
const ACROSS: f32 = 12.0;

/// A calendar's colour, moved until it can be told from its ground.
pub fn colour(c: Rgb, ground: Rgba) -> Rgba {
    readable([c[0], c[1], c[2], 255], ground, 2.0)
}

/// What an event is, as far as its look goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct State {
    pub over: bool,
    /// It isn't what is searched for.
    pub dim: bool,
    pub on: bool,
    pub hover: bool,
    /// The window's selection is the active one.
    pub active: bool,
    /// It isn't made yet.
    pub new: bool,
    /// It is being dragged, and says from when until when it is.
    pub moving: bool,
    /// It is a task, which has no ground of its own.
    pub task: bool,
}

/// Where an event is drawn, and where it stands: not the same while it is
/// on its way.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub at: Bounds<Pixels>,
    /// How much of it shows, for one that comes or goes.
    pub shown: f32,
    /// It fades as it goes, and isn't covered.
    pub fades: bool,
    /// How it looked before it was answered a moment ago, and how far it is
    /// from that.
    pub was: Option<(&'a Happening, f32)>,
    /// It goes over others, so it needs a ground of its own.
    pub over: bool,
    /// Where whoever reads the window finds it, and what cuts that. None: it
    /// is on its way out, and isn't there any more.
    pub stands: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

/// Whether it waits for the person's answer, may happen, or was declined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sure {
    Yes,
    Waiting,
    Maybe,
    No,
}

pub fn sure(h: &Happening) -> Sure {
    match h.event.reply {
        Some(Reply::Waiting) => Sure::Waiting,
        Some(Reply::Maybe) => Sure::Maybe,
        Some(Reply::No) => Sure::No,
        _ if h.event.status == Status::Tentative => Sure::Maybe,
        _ => Sure::Yes,
    }
}

/// The sign of an event of a kind of its own.
pub fn sign(h: &Happening) -> Option<Mark> {
    Some(match (h.event.kind, &h.event.work) {
        (Kind::Focus, _) => Mark::Focus,
        (Kind::OutOfOffice, _) => Mark::Away,
        (Kind::Place, Some(Work::Home)) => Mark::Home,
        (Kind::Place, Some(Work::Office(_))) => Mark::Office,
        (Kind::Place, _) => Mark::Pin,
        _ => return None,
    })
}

/// Whether those who were asked come: of a meeting of the person's own that
/// isn't over, and of any that nobody comes to. (Whether another's guests
/// have answered is for them to know.) `quiet`: it is over, or its guests
/// haven't been asked yet.
fn guests(h: &Happening, quiet: bool) -> Option<Mark> {
    let e = &h.event;
    if quiet || e.more_guests || matches!(e.reply, Some(Reply::Waiting | Reply::No)) || e.others().next().is_none() {
        return None;
    }
    let own = e.organiser.as_ref().is_none_or(|o| o.me);
    match () {
        () if e.others().all(|g| g.reply == Reply::No) => Some(Mark::Nobody),
        () if !own => None,
        () if e.others().any(|g| matches!(g.reply, Reply::Waiting | Reply::Maybe)) => Some(Mark::Unsure),
        () => Some(Mark::Come),
    }
}

/// What such a sign says.
fn guests_said(k: Mark) -> SharedString {
    match k {
        Mark::Come => w("Every guest has answered"),
        Mark::Nobody => w("No guest is coming"),
        _ => w("Not every guest has said yes or no"),
    }
}

/// Others see no more of it than that the person is busy. (Every birthday is
/// private at Google. That says nothing.)
fn private(h: &Happening) -> bool {
    h.event.private && !matches!(h.event.kind, Kind::Birthday | Kind::Place)
}

/// The signs in an event's corner, from the right.
fn signs(h: &Happening, quiet: bool) -> Vec<Mark> {
    let first = if h.event.video.is_some() { Some(Mark::Video) } else { sign(h) };
    first.into_iter().chain(guests(h, quiet)).chain(private(h).then_some(Mark::Lock)).collect()
}

/// What so many signs take, with the space before them.
fn signs_wide(n: usize) -> f32 {
    if n == 0 { 0.0 } else { SIGNS + SIGN * (n - 1) as f32 }
}

/// Those signs from `right` to the left. Each says in its tip what it is
/// for, where that isn't plain.
fn paint_signs(g: &mut Painter, right: Pixels, cy: Pixels, all: &[Mark], ink: Hsla) {
    for (n, k) in all.iter().enumerate() {
        let at = point(right - px(10.0 + SIGN * n as f32), cy);
        marks::mark_of(g, *k, at, ACROSS, ink);
        let said = match k {
            Mark::Lock => w("Private"),
            Mark::Come | Mark::Unsure | Mark::Nobody => guests_said(*k),
            _ => continue,
        };
        olo_kit::cut::note(g, said, Bounds { origin: point(at.x - px(SIGN / 2.0), at.y - px(SIGN / 2.0)), size: size(px(SIGN), px(SIGN)) });
    }
}

/// The colours one event is drawn in.
pub struct Look {
    pub edge: Rgba,
    pub fill: Rgba,
    pub ink: Hsla,
    pub quiet: Hsla,
}

impl Look {
    /// What its signs are drawn in: its colour, as far as that can be told
    /// from the ground. (A deep blue on a dark one can't.)
    fn sign(&self, s: State) -> Hsla {
        if s.on { self.ink } else { style::c(readable(self.edge, self.fill, if s.over { 2.0 } else { 3.0 })) }
    }
}

/// Colours for an event over `ground`.
pub fn look(c: Rgb, sure: Sure, s: State, ground: Rgba, p: &Palette) -> Look {
    let light = p.mode == ThemeMode::Light;
    let own = colour(c, ground);
    if s.on {
        let fill = if light { readable(mix(own, p.document_text, 0.2), [255, 255, 255, 255], 4.5) } else { own };
        let ink = if olo_theme::contrast([255, 255, 255, 255], fill) >= 4.5 { [255, 255, 255, 255] } else { readable([12, 20, 26, 255], fill, 4.5) };
        return Look { edge: mix(fill, ink, 0.75), fill, ink: style::c(ink), quiet: style::c(readable(mix(fill, ink, 0.9), fill, 4.5)) };
    }
    if s.new {
        let fill = mix(ground, own, if light { 0.3 } else { 0.38 });
        let quiet = style::c(readable(mix(fill, p.document_text, 0.66), fill, 4.5));
        return Look { edge: own, fill, ink: style::c(readable(p.document_text, fill, 4.5)), quiet };
    }
    if s.dim {
        // (No colour, so that what was found is all that has one.)
        let fill = if matches!(sure, Sure::Waiting | Sure::No) || s.task { ground } else { mix(ground, p.document_text, if light { 0.035 } else { 0.05 }) };
        let fill = if s.hover { mix(fill, p.document_text, 0.05) } else { fill };
        let ink = style::c(readable(mix(fill, p.document_text, 0.4), fill, FAINT));
        return Look { edge: mix(fill, p.document_text, 0.2), fill, ink, quiet: ink };
    }
    let strength = match (s.over, light) {
        (true, true) => 0.09,
        (true, false) => 0.14,
        (false, true) => 0.16,
        (false, false) => 0.26,
    };
    let fill = if sure == Sure::Waiting || sure == Sure::No || s.task { ground } else { mix(ground, own, strength) };
    let fill = if s.hover { mix(fill, own, 0.1) } else { fill };
    let quiet = style::c(readable(mix(fill, p.document_text, 0.66), fill, 4.5));
    let ink = if s.over || sure == Sure::No { quiet } else { style::c(readable(p.document_text, fill, 4.5)) };
    Look { edge: if s.over { mix(fill, own, 0.5) } else { own }, fill, ink, quiet }
}

/// The edge of an event, with a part for each calendar it is in.
fn edge(g: &mut Painter, r: Bounds<Pixels>, h: &Happening, s: State, l: &Look, ground: Rgba, p: &Palette) {
    let r = style::snap(g, r);
    if s.on || h.colours.len() < 2 {
        g.paint_quad(olo_kit::fill(r, style::c(l.edge)).corner_radii(r.size.width / 2.0));
        return;
    }
    let part = r.size.height / h.colours.len() as f32;
    for (n, c) in h.colours.iter().enumerate() {
        let own = look(*c, Sure::Yes, s, ground, p).edge;
        let b = style::snap(g, Bounds { origin: point(r.left(), r.top() + part * n as f32), size: size(r.size.width, part) });
        g.paint_quad(olo_kit::fill(b, style::c(own)));
    }
}

/// A shape with a dashed line round it.
fn dashed(g: &mut Painter, r: Bounds<Pixels>, c: Hsla) {
    let wide = marks::whole(g, 1.5);
    let (h, k) = (wide / 2.0, ROUND - wide / 2.0);
    let (l, t, rr, b) = (r.left() + px(h), r.top() + px(h), r.right() - px(h), r.bottom() - px(h));
    let k = px(k);
    let mut path = PathBuilder::stroke(px(wide)).dash_array(&[px(4.0), px(3.0)]);
    path.move_to(point(l + k, t));
    path.line_to(point(rr - k, t));
    path.curve_to(point(rr, t + k), point(rr, t));
    path.line_to(point(rr, b - k));
    path.curve_to(point(rr - k, b), point(rr, b));
    path.line_to(point(l + k, b));
    path.curve_to(point(l, b - k), point(l, b));
    path.line_to(point(l, t + k));
    path.curve_to(point(l + k, t), point(l, t));
    if let Ok(path) = path.build() {
        g.paint_path(path, c);
    }
}

/// Slanted stripes over an event that may happen.
fn stripes(g: &mut Painter, r: Bounds<Pixels>, c: Hsla) {
    let inner = Bounds { origin: point(r.left() + px(1.0), r.top()), size: size(r.size.width - px(2.0), r.size.height) };
    g.with_content_mask(Some(ContentMask { bounds: inner }), |g| {
        let (wide, step) = (4.0, 11.0);
        let high = f32::from(r.size.height);
        let mut path = PathBuilder::fill();
        let mut x = -high;
        while x < f32::from(r.size.width) {
            let at = |x: f32, y: f32| point(r.left() + px(x), r.top() + px(y));
            path.move_to(at(x, high));
            path.line_to(at(x + wide * 1.4, high));
            path.line_to(at(x + wide * 1.4 + high, 0.0));
            path.line_to(at(x + high, 0.0));
            path.close();
            x += step;
        }
        if let Ok(path) = path.build() {
            g.paint_path(path, c);
        }
    });
}

/// The ground of an event: its fill, its edge or its dashes. A task has a
/// box to tick instead, level with its first line at `cy`. Gives back where
/// its text can begin.
#[allow(clippy::too_many_arguments)]
fn ground(g: &mut Painter, r: Bounds<Pixels>, cy: Pixels, h: &Happening, s: State, l: &Look, behind: Rgba, p: &Palette) -> Pixels {
    let sure = sure(h);
    // (A line of the ground round it: it may lie over another.)
    let gap = px(marks::whole(g, 1.0));
    let round = Bounds { origin: point(r.left() - gap, r.top() - gap), size: size(r.size.width + gap * 2.0, r.size.height + gap * 2.0) };
    g.paint_quad(olo_kit::fill(round, style::c(behind)).corner_radii(px(ROUND) + gap));
    g.paint_quad(olo_kit::fill(r, style::c(l.fill)).corner_radii(px(ROUND)));
    let own = if s.dim { l.edge } else { colour(h.colours.first().copied().unwrap_or([128; 3]), behind) };
    if h.event.kind == Kind::Task {
        if !s.on {
            let line = style::hairline(g);
            g.paint_quad(olo_kit::fill(r, style::c([0, 0, 0, 0])).corner_radii(px(ROUND)).border_widths(line).border_color(style::c(mix(l.fill, p.document_text, 0.3))));
        }
        marks::task(g, point(r.left() + px(9.0), cy), style::c(l.edge));
        return r.left() + px(17.0);
    }
    if s.new {
        let line = px(marks::whole(g, 2.0));
        g.paint_quad(olo_kit::fill(r, style::c([0, 0, 0, 0])).corner_radii(px(ROUND)).border_widths(line).border_color(style::c(l.edge)));
    }
    if !s.on && sure == Sure::Maybe {
        stripes(g, r, style::c(mix(l.fill, own, if s.over { 0.08 } else { 0.13 })));
    }
    if !s.on && sure == Sure::Waiting {
        dashed(g, r, style::c(l.edge));
    } else {
        let inset = if r.size.height < px(LOW) { 2.0 } else { 3.0 };
        let b = Bounds { origin: point(r.left() + px(3.0), r.top() + px(inset)), size: size(px(EDGE), r.size.height - px(2.0 * inset)) };
        edge(g, b, h, s, l, behind, p);
    }
    r.left() + px(9.0)
}

/// What a person or another program hears of an event.
pub fn said(h: &Happening, s: State, now: &Zoned) -> String {
    let mut out = vec![words::when(h, now.date())];
    if !h.event.place.is_empty() {
        out.push(h.event.place.clone());
    }
    if let Some(kind) = words::kind(h.event.kind) {
        out.push(kind.into());
    }
    match sure(h) {
        Sure::Waiting => out.push(w("Not answered yet").into()),
        Sure::Maybe => out.push(w("maybe").into()),
        Sure::No => out.push(w("declined").into()),
        Sure::Yes => {}
    }
    out.extend(guests(h, s.over || s.new).map(|k| guests_said(k).into()));
    if private(h) {
        out.push(w("Private").into());
    }
    out.join(", ")
}

fn node(g: &mut Painter, h: &Happening, (r, clip): (Bounds<Pixels>, Bounds<Pixels>), s: State, now: &Zoned) {
    g.agent(agent::Node {
        role: "ListItem",
        name: Some(named(h, s).into()),
        value: Some(said(h, s, now).into()),
        bounds: r,
        clip: Some(clip),
        enabled: true,
        clickable: true,
        selected: Some(s.on),
        focused: s.on && s.active,
        ..Default::default()
    });
}

/// A line of text, cut to its room and struck through when declined.
#[allow(clippy::too_many_arguments)]
fn text(g: &mut Painter, x: Pixels, cy: Pixels, said: String, points: f32, font: olo_kit::Font, ink: Hsla, room: Pixels, struck: bool) -> Bounds<Pixels> {
    let at = style::label_fit(g, x, cy, style::Align::Left, said, points, font, ink, room);
    if struck {
        style::hline(g, at.left(), at.right(), at.center().y, ink);
    }
    at
}

/// An event in the hours, over a `behind` of this colour. Another lies over
/// it from `clear` points on: it writes only above that.
#[allow(clippy::too_many_arguments)]
pub fn block(g: &mut Painter, to: Place, h: &Happening, s: State, behind: Rgba, clear: Option<f32>, now: &Zoned, p: &Palette) {
    if let Some((r, clip)) = to.stands {
        // (Of one that another lies over, only the part that shows can be
        // clicked.)
        let r = style::snap(g, r);
        let high = clear.map_or(r.size.height, |c| px(c).min(r.size.height));
        node(g, h, (Bounds { size: size(r.size.width, high), ..r }, clip), s, now);
    }
    let r = style::snap(g, to.at);
    let all = |g: &mut Painter, seen| answered(g, r, (h, s), to.was, |g, h, s| written(g, r, seen, h, s, behind, clear, p));
    if to.shown >= 1.0 {
        return all(g, r);
    }
    if to.fades {
        return g.with_element_opacity(Some(to.shown), |g| all(g, r));
    }
    let seen = style::snap(g, Bounds { size: size(r.size.width, r.size.height * to.shown), ..r });
    if seen.size.height >= px(2.0) {
        g.with_content_mask(Some(ContentMask { bounds: seen }), |g| all(g, seen));
    }
}

/// An event on its way from how it looked to how it looks with its answer:
/// Yes and Maybe fill it from the left, and with No it fades to that.
fn answered(g: &mut Painter, r: Bounds<Pixels>, (h, s): (&Happening, State), was: Option<(&Happening, f32)>, f: impl Fn(&mut Painter, &Happening, State)) {
    let Some((old, far)) = was else { return f(g, h, s) };
    if matches!(sure(h), Sure::No | Sure::Waiting) {
        f(g, old, s);
        return g.with_element_opacity(Some(far), |g| f(g, h, s));
    }
    // (A chosen one looks the same with every answer. It is filled as the
    // others are, and so becomes the chosen one again.)
    f(g, old, State { on: false, ..s });
    let part = style::snap(g, Bounds { size: size(r.size.width * far, r.size.height), ..r });
    if part.size.width > px(0.0) {
        g.with_content_mask(Some(ContentMask { bounds: part }), |g| f(g, h, s));
    }
}

/// The ground of an event as far as it is `seen`, and its words where the
/// whole of it (`r`) has them.
#[allow(clippy::too_many_arguments)]
fn written(g: &mut Painter, r: Bounds<Pixels>, seen: Bounds<Pixels>, h: &Happening, s: State, behind: Rgba, clear: Option<f32>, p: &Palette) {
    let z = sized();
    let own = h.colours.first().copied().unwrap_or([128; 3]);
    let sure = sure(h);
    let l = look(own, sure, s, behind, p);
    let title = named(h, s);
    let all_high = f32::from(r.size.height);
    let high = clear.map_or(all_high, |c| c.min(all_high));
    let step = z.block_line();
    let lines = (((high - z.block_first()) / step + 0.45).floor() as usize).max(1);
    // (One line stands in its middle.)
    let one = lines == 1 || high < z.block_first() * 2.0 + 4.0;
    let first = if one && clear.is_none() { r.center().y } else { r.top() + px(z.block_first()) };
    let x = ground(g, seen, first, h, s, &l, behind, p);
    let room = r.right() - px(4.0) - x;
    let struck = sure == Sure::No;
    let when = if s.moving { words::times(h) } else { words::hour(h.start.time()) };
    if room > px(6.0) {
        let points = if high < LOW { z.small() } else { z.event() };
        if one {
            // One line, with the time after it if that fits.
            let cy = first;
            // (While it is dragged the time comes first, if there is no room
            // for both.)
            let wide = |s: &str, points, face| style::text_width_app(s, points, &face);
            let title = if s.moving && wide(&title, points, marks::strong()) + 6.0 + wide(&when, z.small(), marks::plain()) > f32::from(room) - 1.0 { String::new() } else { title };
            let at = text(g, x, cy, title.clone(), points, marks::strong(), l.ink, room, struck);
            let from = if title.is_empty() { x } else { at.right() + px(6.0) };
            let mut end = from;
            if style::text_width_app(&when, z.small(), &marks::plain()) <= f32::from(r.right() - px(5.0) - from) {
                end = marks::beside(g, from, cy, style::Align::Left, when, (z.small(), points), marks::plain(), l.quiet).right();
            }
            note(g, &title, points, room, r);
            // (As many signs as there is room for after that.)
            let mut all = if clear.is_none() && !s.moving && high >= SIGN { signs(h, s.over || s.new) } else { Vec::new() };
            while f32::from(r.right() - end) < signs_wide(all.len()) + 6.0 && all.pop().is_some() {}
            paint_signs(g, r.right(), cy, &all, l.sign(s));
        } else {
            // (A long title may take all lines but the one for the time.)
            let most = if lines > 2 { lines - 1 } else { lines };
            let all = marks::wrapped(&title, points, &marks::strong(), f32::from(room), most);
            let mut cy = first;
            let n = all.len();
            if all.iter().any(|l| style::text_width_app(l, points, &marks::strong()) > f32::from(room)) {
                olo_kit::cut::note(g, SharedString::from(title), r);
            }
            for line in all {
                text(g, x, cy, line, points, marks::strong(), l.ink, room, struck);
                cy += px(step);
            }
            // (The signs in the corner, clear of the title. They take half of
            // the width at most.)
            let clears = clear.is_none() && r.size.width >= px(64.0) && high >= z.block_first() + step * (n.max(1) as f32) + 7.0;
            let mut corner = if clears { signs(h, s.over || s.new) } else { Vec::new() };
            while signs_wide(corner.len()) > SIGNS.max(f32::from(r.size.width) / 2.0) {
                corner.pop();
            }
            let taken = px(signs_wide(corner.len()));
            if n < lines {
                // The time, who asks and the place. A long place goes on in
                // the lines under it, and beside the sign in the corner.
                let place = if s.moving { String::new() } else { place(h) };
                let by = if sure == Sure::Waiting && !s.moving { asked(h) } else { None };
                let free = r.bottom() - px(SIGNS + z.small() / 2.0);
                let mut left = (lines - n).min(PLACE);
                let wide = |t: &str| px(style::text_width_app(t, z.small(), &marks::plain()));
                let both = format!("{when} {place}");
                let said = match by {
                    Some(by) => vec![format!("{when} {by}"), place],
                    // (“Room 1” isn’t split when a line of its own holds it.)
                    None if left > 1 && wide(&both) > room && wide(&place) <= room - taken => vec![when, place],
                    None => vec![both],
                };
                for mut said in said {
                    // (An address on the web stays on its line.)
                    let whole = crate::card::is_address(said.rsplit(' ').next().unwrap_or_default());
                    while left > 0 && !said.trim().is_empty() {
                        let room = if cy > free { room - taken } else { room };
                        let mut two = marks::wrapped(&said, z.small(), &marks::plain(), f32::from(room), if whole { 1 } else { left.min(2) });
                        style::label_fit(g, x, cy, style::Align::Left, two.remove(0), z.small(), marks::plain(), l.quiet, room);
                        said = two.pop().unwrap_or_default();
                        cy += px(step);
                        left -= 1;
                    }
                }
            }
            paint_signs(g, r.right(), r.bottom() - px(9.0), &corner, l.sign(s));
        }
    }
}

/// What it is called. One that isn't made yet needn't have a title.
pub fn named(h: &Happening, s: State) -> String {
    if s.new && h.event.title.is_empty() { w("New Event").into() } else { words::title(&h.event) }
}

/// Where it is, as one text.
fn place(h: &Happening) -> String {
    h.event.place.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(", ")
}

/// Who asks, for a meeting that waits for an answer.
fn asked(h: &Happening) -> Option<String> {
    let o = h.event.organiser.as_ref().filter(|o| !o.me)?;
    Some(crate::say!("Asked by {}", o.called().split(' ').next().unwrap_or_default()))
}

/// A tip with all of a text that was cut.
fn note(g: &mut Painter, last: &str, points: f32, room: Pixels, r: Bounds<Pixels>) {
    if style::text_width_app(last, points, &marks::strong()) > f32::from(room) {
        olo_kit::cut::note(g, SharedString::from(last.to_owned()), r);
    }
}

/// An event of whole days, in a line. `before` and `after` say that it
/// goes on past the days that show.
#[allow(clippy::too_many_arguments)]
pub fn bar(g: &mut Painter, to: Place, h: &Happening, s: State, ends: (bool, bool), behind: Rgba, now: &Zoned, p: &Palette) {
    row(g, to, h, s, behind, now, |g, r, h, s| bar_in(g, r, h, s, ends, behind, p));
}

/// A row that `f` draws: all of it, or as much as shows of one that comes
/// or goes.
fn row(g: &mut Painter, to: Place, h: &Happening, s: State, behind: Rgba, now: &Zoned, f: impl Fn(&mut Painter, Bounds<Pixels>, &Happening, State)) {
    if let Some((r, clip)) = to.stands {
        let r = style::snap(g, r);
        node(g, h, (r, clip), s, now);
    }
    let r = style::snap(g, to.at);
    if to.over {
        g.paint_quad(olo_kit::fill(r, style::c(behind)).corner_radii(px(ROUND)));
    }
    let all = |g: &mut Painter| answered(g, r, (h, s), to.was, |g, h, s| f(g, r, h, s));
    if to.shown >= 1.0 {
        return all(g);
    }
    if to.fades {
        return g.with_element_opacity(Some(to.shown), all);
    }
    let seen = Bounds { size: size(r.size.width * to.shown, r.size.height), ..r };
    g.with_content_mask(Some(ContentMask { bounds: seen }), all);
}

fn bar_in(g: &mut Painter, r: Bounds<Pixels>, h: &Happening, s: State, (before, after): (bool, bool), behind: Rgba, p: &Palette) {
    let z = sized();
    let own = h.colours.first().copied().unwrap_or([128; 3]);
    let sure = sure(h);
    let mut l = look(own, sure, s, behind, p);
    let cy = r.center().y;
    // (Where someone works takes no time. It has its sign and no ground.)
    let place = h.event.kind == Kind::Place && !s.on && !s.new;
    let mut x = if place {
        if s.hover {
            g.paint_quad(olo_kit::fill(r, style::c(mix(behind, p.document_text, 0.07))).corner_radii(px(ROUND)));
        }
        if !s.dim {
            l.quiet = marks::quiet(p, behind);
            l.ink = if s.over { l.quiet } else { style::c(p.document_text) };
        }
        r.left() + px(4.0)
    } else {
        ground(g, r, cy, h, s, &l, behind, p)
    };
    if let Some(k) = sign(h).filter(|_| r.size.width >= px(40.0)) {
        let ink = l.sign(s);
        marks::mark_of(g, k, point(x + px(6.0), marks::level(g, cy, z.event())), 12.0, ink);
        x += px(16.0);
    }
    if before {
        marks::mark_of(g, Mark::Left, point(x + px(4.0), cy), 10.0, l.quiet);
        x += px(11.0);
    }
    let mut end = r.right() - px(5.0);
    if after {
        marks::mark_of(g, Mark::Right, point(end - px(3.0), cy), 10.0, l.quiet);
        end -= px(10.0);
    }
    let title = named(h, s);
    // (The title goes before the signs at its end.)
    let wide = style::text_width_app(&title, z.event(), &marks::plain());
    let mut all = bar_signs(h, s.over || s.new);
    while f32::from(end - x) < wide + signs_wide(all.len()) && all.pop().is_some() {}
    paint_signs(g, end + px(5.0), cy, &all, l.sign(s));
    end -= px(signs_wide(all.len()));
    // (An event with hours that runs over several days says when.)
    let first = if h.all_day || before { None } else { Some(words::hour(h.start.time())) };
    let at = text(g, x, cy, title.clone(), z.event(), marks::plain(), l.ink, end - x, sure == Sure::No);
    if let Some(t) = first
        && style::text_width_app(&t, z.small(), &marks::plain()) <= f32::from(end - at.right()) - 6.0
    {
        marks::beside(g, at.right() + px(6.0), cy, style::Align::Left, t, (z.small(), z.event()), marks::plain(), l.quiet);
    }
    if wide > f32::from(end - x) {
        olo_kit::cut::note(g, title.into(), r);
    }
}

/// The signs at the end of a bar. (Its kind has a sign before the title.)
fn bar_signs(h: &Happening, quiet: bool) -> Vec<Mark> {
    guests(h, quiet).into_iter().chain(private(h).then_some(Mark::Lock)).collect()
}

/// How wide a bar is that shows all of its title. `before`: it began on an
/// earlier day.
pub fn bar_wide(h: &Happening, before: bool) -> f32 {
    let z = sized();
    let left = if h.event.kind == Kind::Place { 4.0 } else { 9.0 } + if sign(h).is_some() { 16.0 } else { 0.0 } + if before { 11.0 } else { 0.0 };
    left + style::text_width_app(&words::title(&h.event), z.event(), &marks::plain()).ceil() + signs_wide(bar_signs(h, false).len()) + 6.0
}

/// An event in a line of the month: a dot, its name, and its time at the
/// right.
pub fn line(g: &mut Painter, to: Place, h: &Happening, s: State, behind: Rgba, now: &Zoned, p: &Palette) {
    row(g, to, h, s, behind, now, |g, r, h, s| line_in(g, r, h, s, behind, p));
}

fn line_in(g: &mut Painter, r: Bounds<Pixels>, h: &Happening, s: State, behind: Rgba, p: &Palette) {
    let z = sized();
    let own = h.colours.first().copied().unwrap_or([128; 3]);
    let sure = sure(h);
    let mut l = look(own, sure, s, behind, p);
    if s.on {
        g.paint_quad(olo_kit::fill(r, style::c(l.fill)).corner_radii(px(ROUND)));
    } else {
        let fill = if s.hover { mix(behind, p.document_text, 0.07) } else { behind };
        if s.hover {
            g.paint_quad(olo_kit::fill(r, style::c(fill)).corner_radii(px(ROUND)));
        }
        if !s.dim {
            l.quiet = marks::quiet(p, fill);
            l.ink = if s.over || sure == Sure::No { l.quiet } else { style::c(p.document_text) };
        }
    }
    let cy = r.center().y;
    let dot = point(r.left() + px(8.5), marks::level(g, cy, z.event()));
    match sure {
        _ if h.event.kind == Kind::Task => marks::task(g, dot, style::c(l.edge)),
        Sure::Waiting => marks::ring(g, dot, 7.0, style::c(l.edge)),
        _ => marks::disc(g, dot, 7.0, style::c(l.edge)),
    }
    let x = r.left() + px(17.0);
    let mut end = r.right() - px(4.0);
    let when = words::hour(h.start.time());
    let title = named(h, s);
    let (wide, time) = (style::text_width_app(&title, z.event(), &marks::plain()), style::text_width_app(&when, z.small(), &marks::plain()));
    // (In a narrow cell the name comes before the time.)
    if f32::from(end - x) - time - 5.0 >= wide.min(z.wide(46.0)) {
        marks::beside(g, end, cy, style::Align::Right, when, (z.small(), z.event()), marks::plain(), l.quiet);
        end -= px(time + 5.0);
    }
    text(g, x, cy, title.clone(), z.event(), marks::plain(), l.ink, end - x, sure == Sure::No);
    if wide > f32::from(end - x) {
        olo_kit::cut::note(g, title.into(), r);
    }
}

/// The dots of a day, for the small month: up to three calendars that
/// have something.
pub fn dots(g: &mut Painter, middle: Point<Pixels>, colours: &[Rgb], ground: Rgba) {
    let n = colours.len().min(3);
    let mut x = middle.x - px((n as f32 * 4.0 + (n.saturating_sub(1)) as f32 * 2.0) / 2.0) + px(2.0);
    for c in &colours[..n] {
        marks::disc(g, point(x, middle.y), 4.0, style::c(colour(*c, ground)));
        x += px(6.0);
    }
}
