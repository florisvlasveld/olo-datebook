//! What moves: an event on its way to another time, one that comes or
//! goes, an answer that fills one, the days that slide past, the hours that
//! grow, a card that opens, and the light that says "here it is". Each
//! movement says where something went or where the person is now, and
//! is over in a fifth of a second.
//!
//! Only what the person does in a window moves there. What the sync brings
//! is there at once. Nobody waits for a movement: everything is laid out as
//! it will stand before anything moves, and a click, a key and whoever reads
//! the window find it there.
//!
//! How far a movement is follows from when it began, so frames that don't
//! come (a busy computer, a window nobody sees) shorten nothing and delay
//! nothing.
//!
//! Every movement goes on from one frame of the window to the next
//! (`Main::animate`), and never by `Painter::paint_again_within`. A window
//! has one clock for that, and the line of the present time has it.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    mem::discriminant,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use datebook_core::days::Happening;
use olo_kit::{BorderStyle, Bounds, Painter, Pixels, point, px, quad, size, style, theme};

use crate::{draw, win::Item};

/// How long a movement takes.
const SLIDE: Duration = Duration::from_millis(200);
/// A change made here is in the window well within this. What changes
/// later is somebody else's.
const HERE: Duration = Duration::from_millis(600);
/// With more that moves at once, nothing can be followed.
const MOST: usize = 60;

static ON: AtomicBool = AtomicBool::new(true);

/// View ▸ Animations. Off, it takes the light away too.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// `DATEBOOK_MOTION` makes every movement so many times slower, for a test
/// or a picture. With 0 nothing moves.
fn slower() -> f32 {
    static BY: OnceLock<f32> = OnceLock::new();
    *BY.get_or_init(|| std::env::var("DATEBOOK_MOTION").ok().and_then(|n| n.parse().ok()).unwrap_or(1.0))
}

/// Whether anything moves. Reduce motion, in Olo's Preferences, stops it in
/// every program.
pub fn moves() -> bool {
    lights() && !olo_kit::reduce_motion()
}

/// Whether the light shows. It says where something is and stays in its
/// place, so Reduce motion leaves it, as Olo leaves its own.
pub fn lights() -> bool {
    ON.load(Ordering::Relaxed) && slower() > 0.0
}

/// How far what began at `since` is, from 0 to 1.
fn progress(since: Instant) -> f32 {
    if moves() { (since.elapsed().as_secs_f32() / (SLIDE.as_secs_f32() * slower())).min(1.0) } else { 1.0 }
}

/// Fast at first, and slowing down to where it ends, as Olo's windows do.
fn eased(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub fn mixed(from: f32, to: f32, far: f32) -> f32 {
    from + (to - from) * far
}

/// A change made in this window a moment ago.
#[derive(Default)]
pub struct Here(Option<Instant>);

impl Here {
    pub fn now(&mut self) {
        self.0 = Some(Instant::now());
    }

    pub fn is(&self) -> bool {
        moves() && self.0.is_some_and(|at| at.elapsed() < HERE)
    }
}

/// A number on its way to where it stays.
#[derive(Debug, Clone, Copy)]
pub struct Drift {
    since: Instant,
    from: f32,
    far: f32,
}

impl Drift {
    pub fn from(from: f32) -> Drift {
        Drift { since: Instant::now(), from, far: 0.0 }
    }

    pub fn at(&self, to: f32) -> f32 {
        mixed(self.from, to, self.far)
    }

    /// How far it is, from 0 to 1.
    pub fn far(&self) -> f32 {
        self.far
    }
}

/// A number that may be on its way.
pub fn at(d: Option<&Drift>, to: f32) -> f32 {
    d.map_or(to, |d| d.at(to))
}

/// Goes a step on. False: nothing of it moves any more.
pub fn step(d: &mut Option<Drift>) -> bool {
    if let Some(d) = d {
        d.far = eased(progress(d.since));
    }
    d.take_if(|d| d.far >= 1.0);
    d.is_some()
}

/// An event as it stands, or its part in one day or one week. `what` says
/// how it is drawn, and an event above the hours never turns into one in
/// them on its way.
#[derive(Debug, Clone, Copy)]
pub struct Piece<T> {
    pub item: usize,
    pub at: Bounds<Pixels>,
    pub what: T,
}

/// Where a piece was as the movement began.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Was {
    /// Where it stands.
    There,
    At(Bounds<Pixels>),
    /// This much of it was there. It comes, or is on its way back.
    Shown(f32),
}

/// A piece that goes: where it stood, and how much of it was there.
pub struct Gone<T> {
    pub item: Item,
    pub at: Bounds<Pixels>,
    pub what: T,
    /// The person said No to it. It fades where it stands.
    pub fades: bool,
    was: f32,
}

/// Events on their way from where they stood to where they will stand.
/// Those that come are uncovered from where they begin, and those that go
/// are covered the same way.
pub struct Flight<T> {
    since: Instant,
    /// How far it is, eased.
    far: f32,
    was: Vec<Was>,
    gone: Vec<Gone<T>>,
}

fn between(a: Bounds<Pixels>, b: Bounds<Pixels>, far: f32) -> Bounds<Pixels> {
    let m = |a: Pixels, b: Pixels| px(mixed(a.into(), b.into(), far));
    Bounds { origin: point(m(a.left(), b.left()), m(a.top(), b.top())), size: size(m(a.size.width, b.size.width), m(a.size.height, b.size.height)) }
}

/// A calendar, and an event, a series or a title in it.
type Named = (String, String);

/// Which old item each new one was: the same key, or the key it had before
/// (`same`), then another time of the same event or series, then the same
/// title in the same calendar, as when a series was cut in two.
fn items(old: &[Item], new: &[Item], same: &[(String, String)]) -> Vec<Option<usize>> {
    let before = |key: &str| same.iter().find(|s| s.1 == key).map(|s| s.0.clone());
    let mut out: Vec<Option<usize>> = vec![None; new.len()];
    let mut left: HashSet<usize> = (0..old.len()).collect();
    {
        let at: HashMap<&str, usize> = old.iter().enumerate().map(|(n, i)| (i.key.as_str(), n)).collect();
        for (to, i) in out.iter_mut().zip(new) {
            *to = at.get(i.key.as_str()).copied().or_else(|| at.get(before(&i.key)?.as_str()).copied()).filter(|n| left.remove(n));
        }
    }
    let event = |i: &Item| -> Named { (i.h.event.calendar.key(), i.h.event.series.as_ref().unwrap_or(&i.h.event.id).to_string()) };
    let title = |i: &Item| -> Named { (i.h.event.calendar.key(), i.h.event.title.clone()) };
    for of in [&event as &dyn Fn(&Item) -> Named, &title] {
        if left.is_empty() || out.iter().all(Option::is_some) {
            break;
        }
        let mut free: HashMap<Named, VecDeque<usize>> = HashMap::new();
        for (n, i) in old.iter().enumerate().filter(|(n, _)| left.contains(n)) {
            free.entry(of(i)).or_default().push_back(n);
        }
        for (to, i) in out.iter_mut().zip(new).filter(|(to, _)| to.is_none()) {
            *to = free.get_mut(&of(i)).and_then(VecDeque::pop_front);
            if let Some(n) = to {
                left.remove(n);
            }
        }
    }
    out
}

/// Which old piece each new one was, by the items that they were (`of`).
fn pairs<T>(of: &[Option<usize>], old: &[Piece<T>], new: &[Piece<T>]) -> Vec<Option<usize>> {
    let mut free: HashMap<usize, VecDeque<usize>> = HashMap::new();
    for (n, p) in old.iter().enumerate() {
        free.entry(p.item).or_default().push_back(n);
    }
    let one = |p: &Piece<T>| {
        let left = free.get_mut(&of[p.item]?)?;
        let n = left.iter().position(|n| discriminant(&old[*n].what) == discriminant(&p.what))?;
        left.remove(n)
    };
    new.iter().map(one).collect()
}

impl<T: Copy> Flight<T> {
    /// From the pieces that stood there, some of them on their way (`way`),
    /// to those that will. `here`: the person did it. `both` says whether a
    /// piece is where the old and the new were both worked out. What only
    /// finds a place now, or loses it, is there or gone at once: it was in
    /// "2 more". `no` has the keys of those that the person declined. None
    /// when nothing moves, or too much at once.
    pub fn on(way: Option<Flight<T>>, old: (&[Item], &[Piece<T>]), new: (&[Item], &[Piece<T>]), same: &[(String, String)], no: &HashSet<String>, here: bool, both: impl Fn(&T) -> bool) -> Option<Flight<T>> {
        if !here && way.is_none() {
            return None;
        }
        let of = items(old.0, new.0, same);
        let from = pairs(&of, old.1, new.1);
        let taken: HashSet<usize> = from.iter().flatten().copied().collect();
        let (had, has): (HashSet<usize>, HashSet<usize>) = (old.1.iter().map(|p| p.item).collect(), new.1.iter().map(|p| p.item).collect());
        let hides: HashSet<usize> = of.iter().enumerate().filter(|(n, _)| !has.contains(n)).filter_map(|(_, o)| *o).collect();
        let shows = |p: &Piece<T>| of[p.item].is_some_and(|o| !had.contains(&o)) || !both(&p.what);
        let went = || (0..old.1.len()).filter(|n| !taken.contains(n) && !hides.contains(&old.1[*n].item) && both(&old.1[*n].what));
        // (They go where they went already.)
        let still = went().next().is_none() && from.iter().zip(new.1).all(|(n, p)| n.map_or(shows(p), |n| old.1[n].at == p.at));
        if still {
            return way.map(|w| Flight { was: from.iter().map(|n| n.map_or(Was::There, |n| w.was[n])).collect(), ..w });
        }
        if !here {
            return None;
        }
        let shown = |n: usize| way.as_ref().map_or((old.1[n].at, 1.0), |w| w.at(n, old.1[n].at));
        let leaves = |n: usize| {
            let item = old.0[old.1[n].item].clone();
            Gone { fades: no.contains(&item.key), item, at: shown(n).0, what: old.1[n].what, was: shown(n).1 }
        };
        let mut gone: Vec<Gone<T>> = went().map(leaves).collect();
        // (What was on its way out goes on, or turns back.)
        let mut out: Vec<Gone<T>> = Vec::new();
        if let Some(w) = &way {
            out.extend(w.gone.iter().map(|g| Gone { item: g.item.clone(), was: w.shown(g), ..*g }));
        }
        let mut was = Vec::with_capacity(new.1.len());
        for (n, p) in from.iter().zip(new.1) {
            was.push(match n.map(shown) {
                Some((_, part)) if part < 1.0 => Was::Shown(part),
                Some((at, _)) if at == p.at => Was::There,
                Some((at, _)) => Was::At(at),
                None if shows(p) => Was::There,
                None => {
                    let back = out.iter().position(|g| g.item.key == new.0[p.item].key && discriminant(&g.what) == discriminant(&p.what));
                    Was::Shown(back.map_or(0.0, |n| out.remove(n).was))
                }
            });
        }
        gone.extend(out);
        let n = was.iter().filter(|w| **w != Was::There).count() + gone.len();
        (n > 0 && n <= MOST).then(|| Flight { since: Instant::now(), far: 0.0, was, gone })
    }

    /// Where the `n`th piece, which will stand at `to`, is now, and how much
    /// of it.
    pub fn at(&self, n: usize, to: Bounds<Pixels>) -> (Bounds<Pixels>, f32) {
        match self.was.get(n) {
            Some(Was::At(from)) => (between(*from, to, self.far), 1.0),
            Some(Was::Shown(part)) => (to, mixed(*part, 1.0, self.far)),
            _ => (to, 1.0),
        }
    }

    /// Whether it isn't where it will stand.
    pub fn moves(&self, n: usize) -> bool {
        matches!(self.was.get(n), Some(Was::At(_)))
    }

    /// Whether it goes to another place, over what is between. (One that
    /// makes room stays in its day.)
    pub fn travels(&self, n: usize, to: Bounds<Pixels>) -> bool {
        let Some(Was::At(from)) = self.was.get(n) else { return false };
        let away = |a: Pixels, b: Pixels| f32::from(a - b).abs();
        away(from.top(), to.top()) > 0.5 || away(from.left(), to.left()) > 0.98 * f32::from(from.size.width.max(to.size.width))
    }

    pub fn gone(&self) -> impl Iterator<Item = (&Gone<T>, f32)> {
        self.gone.iter().map(|g| (g, self.shown(g)))
    }

    fn shown(&self, g: &Gone<T>) -> f32 {
        mixed(g.was, 0.0, self.far)
    }

    /// For the key of a drawing.
    pub fn far(&self) -> f32 {
        self.far
    }

    /// Goes a step on. False: nothing of it moves any more.
    pub fn step(way: &mut Option<Flight<T>>) -> bool {
        if let Some(w) = way {
            w.far = eased(progress(w.since));
        }
        way.take_if(|w| w.far >= 1.0);
        way.is_some()
    }
}

/// Events that the person answered here a moment ago, as they looked before.
pub struct Answers {
    way: Drift,
    was: HashMap<String, Happening>,
}

impl Answers {
    /// Those of `new` that have another answer than they had in `old`. The
    /// copy that comes in later and says the same changes nothing.
    pub fn on(way: Option<Answers>, old: &[Item], new: &[Item], same: &[(String, String)], here: bool) -> Option<Answers> {
        if !here {
            return way;
        }
        let at: HashMap<&str, &Item> = old.iter().filter(|i| i.h.event.reply.is_some()).map(|i| (i.key.as_str(), i)).collect();
        let before = |i: &Item| {
            let key = same.iter().find(|s| s.1 == i.key).map_or(i.key.as_str(), |s| s.0.as_str());
            at.get(i.key.as_str()).or_else(|| at.get(key)).map(|o| o.h.clone())
        };
        let changed = |i: &Item| before(i).filter(|o| i.h.event.reply.is_some() && o.event.reply != i.h.event.reply).map(|o| (i.key.clone(), o));
        let was: HashMap<String, Happening> = new.iter().filter_map(changed).collect();
        if was.is_empty() {
            return way;
        }
        (was.len() <= MOST).then(|| Answers { way: Drift::from(0.0), was })
    }

    /// What an event looked like, and how far it is from that.
    pub fn of(&self, key: &str) -> Option<(&Happening, f32)> {
        self.was.get(key).map(|h| (h, self.way.far))
    }

    /// For the key of a drawing.
    pub fn far(&self) -> f32 {
        self.way.far
    }

    /// Goes a step on. False: nothing of it changes any more.
    pub fn step(answers: &mut Option<Answers>) -> bool {
        let mut way = answers.as_ref().map(|a| a.way);
        step(&mut way);
        *answers = answers.take().zip(way).map(|(a, way)| Answers { way, ..a });
        answers.is_some()
    }
}

/// The light round an event that says "here it is", as Olo lights a setting
/// that its palette found, and as long. It comes, stays and goes.
const COMING: f32 = 0.15;
const GOING: f32 = 0.45;

fn lit_for(since: Instant) -> (f32, f32) {
    (since.elapsed().as_secs_f32() / slower(), olo_kit::spotlight::LIT.as_secs_f32())
}

/// How strong it is, from 0 to 1.
pub fn lit(since: Instant) -> f32 {
    let (t, total) = lit_for(since);
    if lights() && t < total { (t / COMING).min((total - t) / GOING).min(1.0) } else { 0.0 }
}

/// Whether it comes or goes at the moment.
pub fn light_moves(since: Instant) -> bool {
    let (t, total) = lit_for(since);
    lights() && t < total && (t < COMING || t > total - GOING)
}

/// When it begins to go, from now. (A moment later, so that it goes when it
/// is looked at then.)
pub fn light_goes(since: Instant) -> Duration {
    let at = since + (olo_kit::spotlight::LIT - Duration::from_secs_f32(GOING)).mul_f32(slower());
    at.saturating_duration_since(Instant::now()) + Duration::from_millis(5)
}

/// Draws it round an event: a ring clear of its edge, and a wider paler one
/// round that.
pub fn light(g: &mut Painter, b: Bounds<Pixels>, strong: f32) {
    if strong <= 0.0 {
        return;
    }
    let ink = style::c(theme::palette().navigation_base);
    let r = style::snap(g, b);
    for (out, wide, part) in [(3.0, 2.0, 1.0), (7.0, 4.0, 0.3)] {
        let mut ink = ink;
        ink.a *= part * strong;
        let ring = Bounds { origin: point(r.left() - px(out), r.top() - px(out)), size: size(r.size.width + px(2.0 * out), r.size.height + px(2.0 * out)) };
        g.paint_quad(quad(ring, px(draw::ROUND + out), style::c([0, 0, 0, 0]), px(wide), ink, BorderStyle::Solid));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use datebook_core::model::{CalId, Event};
    use jiff::{civil::date, tz::TimeZone};
    use serde_json::json;

    use super::*;

    #[derive(Debug, Clone, Copy)]
    enum What {
        Bar,
        Slab,
    }

    /// An event of an hour on the 11th of January and so many days on, and
    /// the piece of it at that hour of its day.
    fn event(id: &str, series: Option<&str>, day: i8, hour: i8) -> Item {
        let cal = CalId::new("sam@example.com", "sam@example.com");
        let start = date(2027, 1, 11 + day).at(hour, 0, 0, 0).to_zoned(TimeZone::UTC).unwrap();
        let end = date(2027, 1, 11 + day).at(hour + 1, 0, 0, 0).to_zoned(TimeZone::UTC).unwrap();
        let v = json!({ "id": id, "summary": id, "recurringEventId": series, "start": { "dateTime": start.timestamp().to_string() }, "end": { "dateTime": end.timestamp().to_string() } });
        let h = Happening { event: Arc::new(Event::read(&cal, &v, None).unwrap()), also: Vec::new(), start, end, all_day: false, colours: vec![[0, 0, 0]] };
        Item { key: h.key(), h }
    }

    /// The same, answered by the person.
    fn answered(id: &str, answer: &str) -> Item {
        let mut i = event(id, None, 0, 9);
        let v = json!({ "id": id, "summary": id, "start": { "dateTime": i.h.start.timestamp().to_string() }, "end": { "dateTime": i.h.end.timestamp().to_string() },
            "attendees": [{ "email": "sam@example.com", "self": true, "responseStatus": answer }] });
        i.h.event = Arc::new(Event::read(&i.h.event.calendar, &v, None).unwrap());
        i
    }

    fn at(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(100.0), px(40.0)) }
    }

    fn pieces(all: &[Item]) -> Vec<Piece<What>> {
        let place = |i: &Item| at(100.0 * (i.h.first_day().day() - 11) as f32, 40.0 * i.h.start.hour() as f32);
        all.iter().enumerate().map(|(n, i)| Piece { item: n, at: place(i), what: What::Slab }).collect()
    }

    fn fly(way: Option<Flight<What>>, old: &[Item], new: &[Item], same: &[(String, String)]) -> Option<Flight<What>> {
        Flight::on(way, (old, &pieces(old)), (new, &pieces(new)), same, &HashSet::new(), true, |_| true)
    }

    /// The key of an event says when it begins. It goes to its new time as
    /// the same event all the same, and one that stays doesn't move.
    #[test]
    fn an_event_goes_from_its_old_time_to_its_new_one() {
        let old = [event("a", None, 0, 9), event("b", None, 1, 9)];
        let new = [event("b", None, 1, 9), event("a", None, 2, 14)];
        let f = fly(None, &old, &new, &[]).unwrap();
        assert_eq!(f.was, [Was::There, Was::At(at(0.0, 360.0))]);
        assert!(f.gone.is_empty() && f.travels(1, at(200.0, 560.0)) && !f.travels(0, at(100.0, 360.0)));
    }

    /// The days of a series that all moved, a day that became one by itself,
    /// and one that has a key of its own until it is in the copy.
    #[test]
    fn an_event_that_got_another_key_is_the_same() {
        let old = [event("s", None, 0, 9), event("s", None, 1, 9), event("s", None, 2, 9)];
        let new = [event("s", None, 0, 11), event("s", None, 1, 11), event("s", None, 2, 11)];
        assert_eq!(fly(None, &old, &new, &[]).unwrap().was, [0.0, 100.0, 200.0].map(|x| Was::At(at(x, 360.0))));
        let new = [event("s", None, 0, 9), event("s_20270112", Some("s"), 1, 12), event("s", None, 2, 9)];
        assert_eq!(fly(None, &old, &new, &[]).unwrap().was, [Was::There, Was::At(at(100.0, 360.0)), Was::There]);
        let mut fresh = event("x", None, 3, 9);
        fresh.key = "new".into();
        let there = event("made", None, 3, 9);
        assert!(fly(None, &[fresh], std::slice::from_ref(&there), &[("new".into(), there.key.clone())]).is_none());
    }

    #[test]
    fn what_comes_grows_and_what_goes_shrinks() {
        let (a, b) = (event("a", None, 0, 9), event("b", None, 1, 9));
        let (one, two) = ([a.clone()], [a, b.clone()]);
        let f = fly(None, &one, &two, &[]).unwrap();
        assert_eq!(f.at(1, at(100.0, 360.0)), (at(100.0, 360.0), 0.0));
        let mut f = fly(None, &two, &one, &[]).unwrap();
        assert_eq!(f.gone().map(|(g, shown)| (g.item.key.clone(), shown)).collect::<Vec<_>>(), [(b.key.clone(), 1.0)]);
        // (Brought back on its way out: it grows from what is left of it.)
        f.far = 0.75;
        let f = fly(Some(f), &one, &two, &[]).unwrap();
        assert_eq!((f.was[1], f.gone.len()), (Was::Shown(0.25), 0));
    }

    /// A second key while it moves: it goes on from where it is seen. The
    /// copy that comes meanwhile and says the same changes nothing.
    #[test]
    fn a_movement_goes_on_from_where_it_is() {
        let (a, b, c) = ([event("a", None, 0, 9)], [event("a", None, 2, 9)], [event("a", None, 2, 11)]);
        let mut f = fly(None, &a, &b, &[]).unwrap();
        f.far = 0.5;
        let f = Flight::on(Some(f), (&b, &pieces(&b)), (&b, &pieces(&b)), &[], &HashSet::new(), false, |_| true).unwrap();
        assert_eq!((f.far, f.was[0]), (0.5, Was::At(at(0.0, 360.0))));
        let f = fly(Some(f), &b, &c, &[]).unwrap();
        assert_eq!((f.far, f.was[0]), (0.0, Was::At(at(100.0, 360.0))));
    }

    /// What the sync brings is there at once, and so is a line that only
    /// comes out of "2 more".
    #[test]
    fn what_others_change_and_what_finds_a_place_stand_still() {
        let (old, new) = ([event("a", None, 0, 9), event("b", None, 0, 10)], [event("a", None, 0, 14), event("b", None, 0, 10)]);
        assert!(Flight::on(None, (&old, &pieces(&old)), (&new, &pieces(&new)), &[], &HashSet::new(), false, |_| true).is_none());
        let hidden = &pieces(&old)[..1];
        assert!(Flight::on(None, (&old, hidden), (&old, &pieces(&old)), &[], &HashSet::new(), true, |_| true).is_none());
        assert!(Flight::on(None, (&old, &pieces(&old)), (&old, hidden), &[], &HashSet::new(), true, |_| true).is_none());
    }

    /// An answer given here is seen to change an event. The copy that says
    /// the same later changes nothing, and nor does an answer from elsewhere.
    #[test]
    fn an_answer_is_seen_where_it_was_given() {
        let (old, new) = ([answered("a", "needsAction"), event("b", None, 1, 9)], [answered("a", "accepted"), event("b", None, 1, 9)]);
        assert!(Answers::on(None, &old, &new, &[], false).is_none());
        let a = Answers::on(None, &old, &new, &[], true).unwrap();
        assert_eq!(a.of(&new[0].key).map(|(h, far)| (h.event.reply, far)), Some((old[0].h.event.reply, 0.0)));
        assert!(a.of(&new[1].key).is_none());
        let a = Answers::on(Some(a), &new, &new, &[], true).unwrap();
        assert_eq!(a.of(&new[0].key).map(|(h, _)| h.event.reply), Some(old[0].h.event.reply));
        assert!(Answers::on(None, &new, &new, &[], true).is_none());
    }

    /// One that was declined fades, and one that was deleted is covered.
    #[test]
    fn what_was_declined_fades() {
        let old = [answered("a", "declined"), event("b", None, 1, 9)];
        let no = HashSet::from([old[0].key.clone()]);
        let f = Flight::on(None, (&old, &pieces(&old)), (&[], &[]), &[], &no, true, |_| true).unwrap();
        assert_eq!(f.gone().map(|(g, _)| g.fades).collect::<Vec<_>>(), [true, false]);
    }

    /// From above the hours into them it doesn't fly: it goes there and
    /// comes here.
    #[test]
    fn a_bar_never_becomes_a_block_on_its_way() {
        let all = [event("a", None, 0, 9)];
        let bar = [Piece { item: 0, at: at(0.0, 0.0), what: What::Bar }];
        let f = Flight::on(None, (&all, &bar), (&all, &pieces(&all)), &[], &HashSet::new(), true, |_| true).unwrap();
        assert_eq!((f.was[0], f.gone.len()), (Was::Shown(0.0), 1));
    }
}
