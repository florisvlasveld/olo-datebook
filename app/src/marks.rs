//! The small signs Datebook draws, and the text and lines they stand with.

use olo_kit::{Bounds, Font, FontWeight, Hsla, Painter, PathBuilder, Pixels, Point, SharedString, point, px, size, style};
use olo_theme::{Palette, Rgba, ThemeMode, mix};

/// `points` as a whole number of device pixels, one at the least.
pub fn whole(g: &Painter, points: f32) -> f32 {
    (points * g.scale_factor()).round().max(1.0) / g.scale_factor()
}

pub fn plain() -> Font {
    style::ui_font(FontWeight::NORMAL)
}

pub fn strong() -> Font {
    style::ui_font(FontWeight::SEMIBOLD)
}

pub fn bold() -> Font {
    style::ui_font(FontWeight::BOLD)
}

/// A line between days and hours, on the document's ground.
pub fn rule(p: &Palette) -> Hsla {
    style::c(mix(p.document_background, p.panel_text, if p.mode == ThemeMode::Light { 0.13 } else { 0.2 }))
}

/// A line between the window's parts, on the panel's ground.
pub fn line(p: &Palette) -> Hsla {
    style::c(mix(p.panel_background, p.panel_text, 0.22))
}

/// Quiet text on `ground`.
pub fn quiet(p: &Palette, ground: Rgba) -> Hsla {
    style::c(olo_theme::readable(mix(ground, p.document_text, 0.66), ground, 4.5))
}

/// A line that hasn't enough room for quiet text's contrast: a day of
/// another month.
pub fn faint(p: &Palette, ground: Rgba) -> Hsla {
    style::c(olo_theme::readable(mix(ground, p.document_text, 0.5), ground, 3.0))
}

pub fn disc(g: &mut Painter, middle: Point<Pixels>, across: f32, c: Hsla) {
    let b = style::snap_centred(g, middle, across, across);
    g.paint_quad(olo_kit::fill(b, c).corner_radii(b.size.width / 2.0));
}

/// A hollow dot: a meeting that waits for an answer.
pub fn ring(g: &mut Painter, middle: Point<Pixels>, across: f32, c: Hsla) {
    let b = style::snap_centred(g, middle, across, across);
    let line = px(whole(g, 1.5));
    g.paint_quad(olo_kit::fill(b, style::c([0, 0, 0, 0])).corner_radii(b.size.width / 2.0).border_widths(line).border_color(c));
}

/// A box to tick: a task.
pub fn task(g: &mut Painter, middle: Point<Pixels>, c: Hsla) {
    let b = style::snap_centred(g, middle, 9.0, 9.0);
    let line = px(whole(g, 1.5));
    g.paint_quad(olo_kit::fill(b, style::c([0, 0, 0, 0])).corner_radii(px(2.5)).border_widths(line).border_color(c));
}

/// The middle of the capitals of text of `points` that is drawn at `cy`:
/// a sign that is put there stands level with its words.
pub fn level(g: &Painter, cy: Pixels, points: f32) -> Pixels {
    style::baseline_at(g, cy, points) - px(points * style::CAP_HEIGHT / 2.0)
}

/// Words of another size than those beside them, which are `larger` points
/// and drawn at `cy`: on one baseline with them. (With both in the middle of
/// the row they are a pixel off.)
#[allow(clippy::too_many_arguments)]
pub fn beside(g: &mut Painter, x: Pixels, cy: Pixels, align: style::Align, said: impl Into<SharedString>, (points, larger): (f32, f32), font: Font, ink: Hsla) -> Bounds<Pixels> {
    let on = style::baseline_at(g, cy, larger);
    style::label_on_baseline(g, x, on, align, said, points, font, ink)
}

/// A number in a pill of ink: today's.
pub fn pill(g: &mut Painter, middle: Point<Pixels>, said: &str, (wide, high): (f32, f32), points: f32, font: Font, p: &Palette) -> Bounds<Pixels> {
    let r = style::snap_centred(g, middle, wide, high);
    g.paint_quad(olo_kit::fill(r, style::c(p.document_text)).corner_radii(r.size.height / 2.0));
    style::label(g, r.center().x, middle.y, style::Align::Center, said.to_owned(), points, font, style::c(p.document_background));
    r
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    Left,
    Right,
    Down,
    Cross,
    More,
    Find,
    Video,
    Pin,
    People,
    Bell,
    Notes,
    Warning,
    Clock,
    Copy,
    Yes,
    Maybe,
    Waiting,
    No,
    File,
    Lock,
    Also,
    Day,
    Plus,
    Repeat,
    Map,
    /// Focus time: headphones.
    Focus,
    /// Out of office.
    Away,
    Home,
    Office,
    /// A meeting room.
    Door,
    /// A person, with whether the guests come: all said so, some haven't,
    /// and nobody does.
    Come,
    Unsure,
    Nobody,
    /// No sign: a line that belongs to the one above it.
    Blank,
}

/// A piece of a drawing.
pub enum P {
    Line(f32, &'static str),
    Disc(f32, f32, f32),
}

/// On a grid of 13: a line through a whole number covers whole points.
const DRAWN: &[(Mark, &[P])] = &[
    (Mark::Left, &[P::Line(1.4, "M8 2 L3.5 6.5 L8 11")]),
    (Mark::Right, &[P::Line(1.4, "M5 2 L9.5 6.5 L5 11")]),
    (Mark::Down, &[P::Line(1.4, "M3 5 L6.5 8.5 L10 5")]),
    (Mark::Cross, &[P::Line(1.3, "M2.5 2.5 L10.5 10.5 M10.5 2.5 L2.5 10.5")]),
    (Mark::More, &[P::Disc(2.5, 6.5, 1.25), P::Disc(6.5, 6.5, 1.25), P::Disc(10.5, 6.5, 1.25)]),
    (Mark::Find, &[P::Line(1.4, "M5.5 1 C8 1 10 3 10 5.5 C10 8 8 10 5.5 10 C3 10 1 8 1 5.5 C1 3 3 1 5.5 1 Z M8.7 8.7 L12 12")]),
    (Mark::Video, &[P::Line(1.2, "M2 3 L8 3 C8.6 3 9 3.4 9 4 L9 9 C9 9.6 8.6 10 8 10 L2 10 C1.4 10 1 9.6 1 9 L1 4 C1 3.4 1.4 3 2 3 Z M9 5.75 L12 3.75 L12 9.25 L9 7.25")]),
    (Mark::Pin, &[P::Line(1.2, "M6.5 12.5 C3.5 9.3 2 7.2 2 5.2 C2 2.8 4 1 6.5 1 C9 1 11 2.8 11 5.2 C11 7.2 9.5 9.3 6.5 12.5 Z M6.5 3.75 C7.4 3.75 8 4.4 8 5.25 C8 6.1 7.4 6.75 6.5 6.75 C5.6 6.75 5 6.1 5 5.25 C5 4.4 5.6 3.75 6.5 3.75 Z")]),
    (
        Mark::People,
        &[P::Line(1.2, "M5 2 C6.3 2 7.25 3 7.25 4.25 C7.25 5.5 6.3 6.5 5 6.5 C3.7 6.5 2.75 5.5 2.75 4.25 C2.75 3 3.7 2 5 2 Z M1 11.5 C1 9.3 2.75 8.25 5 8.25 C7.25 8.25 9 9.3 9 11.5 M9 2.25 C10 2.6 10.6 3.4 10.6 4.3 C10.6 5.2 10 6 9 6.35 M10.4 8.5 C11.5 9 12.1 10 12.1 11.5")],
    ),
    (Mark::Come, &[P::Line(1.2, "M4.75 2 C6 2 7 3 7 4.25 C7 5.5 6 6.5 4.75 6.5 C3.5 6.5 2.5 5.5 2.5 4.25 C2.5 3 3.5 2 4.75 2 Z M1 11.5 C1 9.3 2.5 8.25 4.75 8.25 C7 8.25 8.5 9.3 8.5 11.5 M8.5 6.5 L10 8 L12.5 4.5")]),
    (Mark::Unsure, &[P::Line(1.2, "M4.75 2 C6 2 7 3 7 4.25 C7 5.5 6 6.5 4.75 6.5 C3.5 6.5 2.5 5.5 2.5 4.25 C2.5 3 3.5 2 4.75 2 Z M1 11.5 C1 9.3 2.5 8.25 4.75 8.25 C7 8.25 8.5 9.3 8.5 11.5 M9 3.5 C9 1.5 12.25 1.5 12.25 3.6 C12.25 5 10.6 5 10.6 6.5"), P::Disc(10.6, 8.75, 0.75)]),
    (Mark::Nobody, &[P::Line(1.2, "M4.75 2 C6 2 7 3 7 4.25 C7 5.5 6 6.5 4.75 6.5 C3.5 6.5 2.5 5.5 2.5 4.25 C2.5 3 3.5 2 4.75 2 Z M1 11.5 C1 9.3 2.5 8.25 4.75 8.25 C7 8.25 8.5 9.3 8.5 11.5 M9 4 L12.25 7.25 M12.25 4 L9 7.25")]),
    (Mark::Bell, &[P::Line(1.2, "M2 10 C3 8.8 3 7.5 3 5.5 C3 3 4.5 1.5 6.5 1.5 C8.5 1.5 10 3 10 5.5 C10 7.5 10 8.8 11 10 Z M5 12 C5.8 12.8 7.2 12.8 8 12")]),
    (Mark::Notes, &[P::Line(1.2, "M1 3 L11 3 M1 6 L11 6 M1 9 L8 9")]),
    (Mark::Warning, &[P::Line(1.2, "M6.5 1.5 L12.25 11.5 L0.75 11.5 Z M6.5 5 L6.5 8"), P::Disc(6.5, 9.8, 0.75)]),
    (Mark::Clock, &[P::Line(1.2, "M6.5 1 C9.54 1 12 3.46 12 6.5 C12 9.54 9.54 12 6.5 12 C3.46 12 1 9.54 1 6.5 C1 3.46 3.46 1 6.5 1 Z M6.5 3.5 L6.5 6.5 L8.75 8")]),
    (Mark::Copy, &[P::Line(1.2, "M5.5 4 L10.5 4 C11.4 4 12 4.6 12 5.5 L12 10.5 C12 11.4 11.4 12 10.5 12 L5.5 12 C4.6 12 4 11.4 4 10.5 L4 5.5 C4 4.6 4.6 4 5.5 4 Z M2 9 C1.4 8.8 1 8.2 1 7.5 L1 2.5 C1 1.6 1.6 1 2.5 1 L7.5 1 C8.2 1 8.8 1.4 9 2")]),
    (Mark::Yes, &[P::Line(1.8, "M2 7 L5 10 L11 3.5")]),
    (Mark::Maybe, &[P::Line(1.6, "M4.25 4.4 C4.25 3 5.2 2 6.5 2 C7.9 2 8.9 2.9 8.9 4.2 C8.9 6 6.5 6.1 6.5 8.2"), P::Disc(6.5, 10.75, 0.95)]),
    (Mark::No, &[P::Line(1.5, "M3 3 L10 10 M10 3 L3 10")]),
    (Mark::File, &[P::Line(1.2, "M3.5 1 L8 1 L11 4 L11 11 C11 11.6 10.6 12 10 12 L3.5 12 C2.9 12 2.5 11.6 2.5 11 L2.5 2 C2.5 1.4 2.9 1 3.5 1 Z M8 1 L8 4 L11 4")]),
    (Mark::Lock, &[P::Line(1.2, "M3 6 L10 6 C10.6 6 11 6.4 11 7 L11 11 C11 11.6 10.6 12 10 12 L3 12 C2.4 12 2 11.6 2 11 L2 7 C2 6.4 2.4 6 3 6 Z M4 6 L4 3.75 C4 2.2 5 1 6.5 1 C8 1 9 2.2 9 3.75 L9 6")]),
    (Mark::Also, &[P::Line(1.2, "M5 4 L11 4 C11.6 4 12 4.4 12 5 L12 11 C12 11.6 11.6 12 11 12 L5 12 C4.4 12 4 11.6 4 11 L4 5 C4 4.4 4.4 4 5 4 Z M1 9 L1 2 C1 1.4 1.4 1 2 1 L9 1")]),
    (Mark::Plus, &[P::Line(1.4, "M6.5 2 L6.5 11 M2 6.5 L11 6.5")]),
    (Mark::Repeat, &[P::Line(1.2, "M2 6 C2 4.3 3 3.5 4.5 3.5 L11 3.5 M9 1.5 L11 3.5 L9 5.5 M11 7 C11 8.7 10 9.5 8.5 9.5 L2 9.5 M4 7.5 L2 9.5 L4 11.5")]),
    (Mark::Map, &[P::Line(1.2, "M7.5 2 L11 2 L11 5.5 M11 2 L6 7 M5.5 3 L3 3 C2.4 3 2 3.4 2 4 L2 10 C2 10.6 2.4 11 3 11 L9 11 C9.6 11 10 10.6 10 10 L10 7.5")]),
    (Mark::Blank, &[]),
    (Mark::Focus, &[P::Line(1.2, "M1.75 9 L1.75 6.75 C1.75 4 3.9 1.75 6.5 1.75 C9.1 1.75 11.25 4 11.25 6.75 L11.25 9 M1.75 7.5 L3.5 7.5 C3.9 7.5 4.25 7.8 4.25 8.25 L4.25 10.75 C4.25 11.2 3.9 11.5 3.5 11.5 L3 11.5 C2.3 11.5 1.75 10.95 1.75 10.25 Z M11.25 7.5 L9.5 7.5 C9.1 7.5 8.75 7.8 8.75 8.25 L8.75 10.75 C8.75 11.2 9.1 11.5 9.5 11.5 L10 11.5 C10.7 11.5 11.25 10.95 11.25 10.25 Z")]),
    (Mark::Away, &[P::Line(1.2, "M6.5 1 C9.54 1 12 3.46 12 6.5 C12 9.54 9.54 12 6.5 12 C3.46 12 1 9.54 1 6.5 C1 3.46 3.46 1 6.5 1 Z"), P::Line(1.6, "M3.75 6.5 L9.25 6.5")]),
    (Mark::Home, &[P::Line(1.2, "M1 6.5 L6.5 1.5 L12 6.5 M2.5 5.25 L2.5 11.5 L10.5 11.5 L10.5 5.25 M5 11.5 L5 8 L8 8 L8 11.5")]),
    (Mark::Office, &[P::Line(1.2, "M2.5 11.5 L2.5 1.5 L10.5 1.5 L10.5 11.5 M1 11.5 L12 11.5 M5 4 L5 5 M8 4 L8 5 M5 6.75 L5 7.75 M8 6.75 L8 7.75 M6.5 11.5 L6.5 9.75")]),
    (Mark::Door, &[P::Line(1.2, "M1 12 L12 12 M3 12 L3 1 L10 1 L10 12 M8 6 L8 7.5")]),
    (Mark::Day, &[P::Line(1.2, "M2.5 2 L10.5 2 C11.4 2 12 2.6 12 3.5 L12 10.5 C12 11.4 11.4 12 10.5 12 L2.5 12 C1.6 12 1 11.4 1 10.5 L1 3.5 C1 2.6 1.6 2 2.5 2 Z M1 5 L12 5 M4 0.5 L4 2 M9 0.5 L9 2")]),
];

/// How wide a sign is.
pub const SIGN: f32 = 14.0;

fn path(data: &str, o: Point<Pixels>, k: f32, mut path: PathBuilder) -> Option<olo_kit::Path<Pixels>> {
    let mut words = data.split_whitespace();
    let at = |x: f32, y: f32| point(o.x + px(x * k), o.y + px(y * k));
    let mut next: Option<char> = None;
    while let Some(mut word) = words.next() {
        if let Some(c) = word.chars().next().filter(char::is_ascii_alphabetic) {
            word = &word[1..];
            next = Some(c);
            if c == 'Z' {
                path.close();
                continue;
            }
        }
        let mut n = [word.parse::<f32>().ok()?, 0.0, 0.0, 0.0, 0.0, 0.0];
        let all = if next == Some('C') { 6 } else { 2 };
        for slot in &mut n[1..all] {
            *slot = words.next()?.parse().ok()?;
        }
        match next {
            Some('M') => path.move_to(at(n[0], n[1])),
            Some('C') => path.cubic_bezier_to(at(n[4], n[5]), at(n[0], n[1]), at(n[2], n[3])),
            _ => path.line_to(at(n[0], n[1])),
        }
    }
    path.build().ok()
}

/// A sign of [`SIGN`] points round `middle`.
pub fn mark(g: &mut Painter, k: Mark, middle: Point<Pixels>, ink: Hsla) {
    mark_of(g, k, middle, SIGN, ink);
}

pub fn mark_of(g: &mut Painter, k: Mark, middle: Point<Pixels>, across: f32, ink: Hsla) {
    let scale = across / SIGN;
    // (Half a line in, so that a straight one covers whole pixels.)
    let half = px(whole(g, scale) / 2.0);
    let o = point(style::snap_coord(g, middle.x - px(across / 2.0)) + half, style::snap_coord(g, middle.y - px(across / 2.0)) + half);
    if k == Mark::Waiting {
        let circle = "M6.5 2 C9 2 11 4 11 6.5 C11 9 9 11 6.5 11 C4 11 2 9 2 6.5 C2 4 4 2 6.5 2 Z";
        let builder = PathBuilder::stroke(px(whole(g, 1.2 * scale))).dash_array(&[px(1.9 * scale), px(1.63 * scale)]);
        if let Some(path) = path(circle, o, scale, builder) {
            g.paint_path(path, ink);
        }
        return;
    }
    let Some((_, pieces)) = DRAWN.iter().find(|d| d.0 == k) else { return };
    for p in *pieces {
        match p {
            P::Line(wide, d) => {
                let wide = whole(g, wide * scale);
                if let Some(path) = path(d, o, scale, PathBuilder::stroke(px(wide))) {
                    g.paint_path(path, ink);
                }
            }
            P::Disc(x, y, r) => {
                let b = Bounds { origin: point(o.x + px((x - r) * scale), o.y + px((y - r) * scale)), size: size(px(2.0 * r * scale), px(2.0 * r * scale)) };
                g.paint_quad(olo_kit::fill(b, ink).corner_radii(px(r * scale)));
            }
        }
    }
}

/// A calendar's square, with a tick in it when it is shown.
pub fn square(g: &mut Painter, middle: Point<Pixels>, c: Rgba, on: bool) {
    let b = style::snap_centred(g, middle, 12.0, 12.0);
    if !on {
        let line = px(whole(g, 1.5));
        g.paint_quad(olo_kit::fill(b, style::c([0, 0, 0, 0])).corner_radii(px(3.0)).border_widths(line).border_color(style::c(c)));
        return;
    }
    g.paint_quad(olo_kit::fill(b, style::c(c)).corner_radii(px(3.0)));
    let ink = if olo_theme::contrast([255, 255, 255, 255], c) >= 2.2 { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
    mark_of(g, Mark::Yes, b.center(), 10.0, style::c(ink));
}

/// `text` on lines no wider than `room`, `most` of them. What is left goes
/// on the last, which is cut where it is drawn. A word wider than a line
/// is broken.
pub fn wrapped(text: &str, points: f32, font: &Font, room: f32, most: usize) -> Vec<String> {
    let wide = |t: &str| style::text_width_app(t, points, font);
    let mut lines: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let mut word = word.to_owned();
        loop {
            let n = lines.len();
            let last = &mut lines[n - 1];
            let tried = if last.is_empty() { word.clone() } else { format!("{last} {word}") };
            if n == most || wide(&tried) <= room {
                *last = tried;
                break;
            }
            if !last.is_empty() {
                lines.push(String::new());
                continue;
            }
            // (One long word.)
            let mut fits = String::new();
            for c in word.chars() {
                fits.push(c);
                if wide(&fits) > room {
                    fits.pop();
                    break;
                }
            }
            // (A letter or two on a line of their own read as another word.
            // Whoever draws the line cuts it, except in Chinese, Japanese
            // or Korean, whose lines break anywhere.)
            let left = word.chars().count() - fits.chars().count();
            let anywhere = word.chars().any(|c| c >= '\u{2e80}');
            if fits.is_empty() || !anywhere && (left < 4 || fits.chars().count() < 4) {
                *last = word;
                break;
            }
            word = word[fits.len()..].to_owned();
            *last = fits;
            if word.is_empty() {
                break;
            }
            lines.push(String::new());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drawing with a slip in its path would show as nothing.
    #[test]
    fn every_drawing_can_be_read() {
        for (k, pieces) in DRAWN {
            for p in *pieces {
                let P::Line(_, d) = p else { continue };
                assert!(path(d, point(px(0.0), px(0.0)), 1.0, PathBuilder::stroke(px(1.0))).is_some(), "{k:?}: {d}");
                assert!(d.split_whitespace().all(|w| w == "Z" || w.trim_start_matches(['M', 'L', 'C']).parse::<f32>().is_ok_and(|n| (0.0..=13.0).contains(&n))), "{k:?}: {d}");
            }
        }
    }
}
