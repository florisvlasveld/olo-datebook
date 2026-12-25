//! How large everything is drawn: the person's three choices (View ▸ Text
//! Size, Spacing and Hour Height), and every measure that follows from
//! them. Menus, buttons and dialogs keep the kit's size.
//!
//! At the usual choices the measures are those of the pictures in
//! `docs/UX.md`.

use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use olo_kit::{clock, style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Spacing {
    Compact,
    Standard,
    Roomy,
}

impl Spacing {
    pub const ALL: [Spacing; 3] = [Spacing::Compact, Spacing::Standard, Spacing::Roomy];

    /// Its word in the settings and in commands.
    pub fn word(self) -> &'static str {
        match self {
            Spacing::Compact => "compact",
            Spacing::Standard => "standard",
            Spacing::Roomy => "roomy",
        }
    }

    pub fn of(word: &str) -> Option<Spacing> {
        Spacing::ALL.into_iter().find(|s| s.word() == word)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    /// The text's size in points.
    text: u8,
    pub spacing: Spacing,
    /// How many times the usual height an hour is.
    zoom: f32,
}

pub const USUAL_TEXT: u8 = style::PLAIN_SIZE as u8;
pub const LEAST_TEXT: u8 = 11;
pub const MOST_TEXT: u8 = 16;
const TALLEST: f32 = 160.0;

static NOW: AtomicU16 = AtomicU16::new(u16::from_be_bytes([USUAL_TEXT, Spacing::Standard as u8]));
static ZOOM: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

/// The sizes in force, for all of this program's windows.
pub fn sized() -> Sizes {
    let [text, spacing] = NOW.load(Ordering::Relaxed).to_be_bytes();
    Sizes { text, spacing: Spacing::ALL[spacing as usize], zoom: f32::from_bits(ZOOM.load(Ordering::Relaxed)) }
}

pub fn set(to: Sizes) {
    NOW.store(u16::from_be_bytes([to.text, to.spacing as u8]), Ordering::Relaxed);
    ZOOM.store(to.zoom.to_bits(), Ordering::Relaxed);
}

impl Sizes {
    pub fn new(text: u8, spacing: Spacing, zoom: f32) -> Sizes {
        let s = Sizes { text: text.clamp(LEAST_TEXT, MOST_TEXT), spacing, zoom: 1.0 };
        s.zoomed(if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 })
    }

    /// The same with another zoom, as far as an hour can go.
    pub fn zoomed(self, zoom: f32) -> Sizes {
        let usual = self.usual_hour();
        Sizes { zoom: zoom.clamp(self.least_hour() / usual, TALLEST / usual), ..self }
    }

    pub fn zoom(self) -> f32 {
        self.zoom
    }

    pub fn text(self) -> u8 {
        self.text
    }

    // Text.

    pub fn plain(self) -> f32 {
        self.text as f32
    }

    /// An event's title, and the time of a row.
    pub fn event(self) -> f32 {
        self.plain() - 0.5
    }

    pub fn small(self) -> f32 {
        self.plain() + style::SMALL_SIZE - style::PLAIN_SIZE
    }

    /// The title of a card.
    pub fn title(self) -> f32 {
        self.plain() + 5.0
    }

    /// The month's name in the header.
    pub fn heading(self) -> f32 {
        self.plain() + 7.0
    }

    fn more(self) -> f32 {
        self.plain() - style::PLAIN_SIZE
    }

    /// `points` for the usual text, and `by` more for each point of it.
    pub fn grown(self, points: f32, by: f32) -> f32 {
        (points + self.more() * by).round()
    }

    /// A width that holds as many letters as `points` does usually.
    pub fn wide(self, points: f32) -> f32 {
        (points * self.plain() / style::PLAIN_SIZE).round()
    }

    /// What the spacing adds to a row.
    fn air(self) -> f32 {
        match self.spacing {
            Spacing::Compact => -4.0,
            Spacing::Standard => 0.0,
            Spacing::Roomy => 8.0,
        }
    }

    /// One line of text in `points`, with `part` of the spacing: an even
    /// number, so that a sign stands in its middle at every scale.
    fn line(self, points: f32, part: f32) -> f32 {
        ((points + self.air() * part + self.more() * 1.5) / 2.0).round() * 2.0
    }

    // The week.

    fn usual_hour(self) -> f32 {
        self.grown(48.0 + self.air(), 2.0)
    }

    /// Half an hour shows its title.
    fn least_hour(self) -> f32 {
        2.0 * (self.block_line() + 2.0)
    }

    pub fn hour(self) -> f32 {
        (self.usual_hour() * self.zoom).clamp(self.least_hour(), TALLEST).round()
    }

    /// From one line of an event to the next.
    pub fn block_line(self) -> f32 {
        self.grown(14.0, 1.25)
    }

    /// From an event's top to the middle of its first line.
    pub fn block_first(self) -> f32 {
        self.grown(11.0, 0.75)
    }

    /// The minutes an event has to start after another for that one's
    /// title to stay in view.
    pub fn title_minutes(self) -> i32 {
        ((self.block_first() + self.block_line() * 0.58) / self.hour() * 60.0).round() as i32
    }

    /// The days' names, over the columns.
    pub fn names(self) -> f32 {
        self.line(32.0, 0.5)
    }

    /// An event of whole days, and a line in the month.
    pub fn bar(self) -> f32 {
        self.line(18.0, 0.25)
    }

    // The month.

    pub fn month_names(self) -> f32 {
        self.line(24.0, 0.0)
    }

    /// From the top of a day to its first event, under the number.
    pub fn number(self) -> f32 {
        self.grown(26.0, 1.5)
    }

    // The sidebar.

    pub fn day_row(self) -> f32 {
        self.grown(25.0 + self.air() * 0.5, 1.5)
    }

    pub fn letters(self) -> f32 {
        self.grown(18.0, 1.0)
    }

    pub fn side_row(self) -> f32 {
        self.line(24.0, 0.5)
    }

    pub fn side_heading(self) -> f32 {
        self.line(22.0, 0.0)
    }

    /// A row of the agenda.
    pub fn agenda_row(self) -> f32 {
        self.grown(23.0 + self.air() * 0.5, 1.5)
    }

    /// What its second line adds.
    pub fn agenda_second(self) -> f32 {
        self.grown(14.0, 1.25)
    }

    /// The column of times in it.
    pub fn agenda_time(self) -> f32 {
        self.wide(if clock::twenty_four_hour() { 44.0 } else { 56.0 })
    }

    // The card.

    pub fn card(self) -> f32 {
        self.wide(336.0)
    }

    pub fn card_gap(self) -> f32 {
        9.0 + self.air() / 2.0
    }

    pub fn guest(self) -> f32 {
        self.line(24.0, 0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Sizes> {
        (LEAST_TEXT..=MOST_TEXT).flat_map(|t| Spacing::ALL.map(|s| Sizes::new(t, s, 1.0)))
    }

    #[test]
    fn half_an_hour_shows_its_title_at_every_zoom() {
        for s in all() {
            for zoom in [0.01, 0.5, 1.0, 2.0, 50.0] {
                let s = s.zoomed(zoom);
                assert!(s.hour() / 2.0 - 1.0 >= s.event() * 1.2, "{s:?}: half an hour is too low for its title");
                assert!(s.hour() <= TALLEST);
            }
            let half = |size: f32| size * style::LINE_HEIGHT / 2.0;
            for (row, what) in [(s.bar(), "bar"), (s.side_row(), "calendar"), (s.guest(), "guest"), (s.agenda_row(), "agenda")] {
                assert!(row >= 2.0 * half(s.event()), "{s:?}: a line of the {what} is cut");
            }
        }
    }

    #[test]
    fn the_usual_sizes_are_those_of_the_pictures() {
        let s = Sizes::new(12, Spacing::Standard, 1.0);
        assert_eq!((s.hour(), s.title_minutes(), s.names(), s.bar(), s.side_row(), s.card()), (48.0, 24, 32.0, 18.0, 24.0, 336.0));
    }

    #[test]
    fn larger_text_puts_events_side_by_side_sooner_and_taller_hours_later() {
        let s = |text, zoom| Sizes::new(text, Spacing::Standard, zoom).title_minutes();
        assert!(s(16, 1.0) > s(12, 1.0));
        assert!(s(12, 2.0) < s(12, 1.0));
    }
}
