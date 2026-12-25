//! Where events go that share a time. In one day: over each other when
//! the lower one's title still shows, and otherwise side by side. Over
//! several days: in rows of bars.

/// An event's place among those it shares its time with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// From the left, and how many there are.
    pub column: usize,
    pub columns: usize,
    /// How many columns it is wide: those at its right may be empty.
    pub span: usize,
    /// How many events it lies over, each a step further in.
    pub depth: usize,
}

/// `events` are starts and ends in minutes, in order of their starts.
/// `title` is how many minutes high an event's title is: one that starts
/// at least that much later lies over it.
pub fn columns(events: &[(i32, i32)], title: i32) -> Vec<Place> {
    let mut out = vec![Place { column: 0, columns: 1, span: 1, depth: 0 }; events.len()];
    let mut from = 0;
    while from < events.len() {
        // The events that hang together, each sharing a time with one
        // before it.
        let (mut to, mut end) = (from + 1, events[from].1);
        while to < events.len() && events[to].0 < end {
            end = end.max(events[to].1);
            to += 1;
        }
        let mut columns: Vec<Vec<usize>> = Vec::new();
        for i in from..to {
            let start = events[i].0;
            let on = |c: &Vec<usize>| c.iter().copied().filter(|j| events[*j].1 > start).collect::<Vec<_>>();
            // An empty column, else over the fewest events that all have
            // their title above this one, else a new column.
            let empty = columns.iter().position(|c| on(c).is_empty());
            let over = || {
                let fits = |c: &Vec<usize>| on(c).iter().all(|j| start - events[*j].0 >= title);
                (0..columns.len()).filter(|c| fits(&columns[*c])).min_by_key(|c| on(&columns[*c]).len())
            };
            let column = empty.or_else(over).unwrap_or_else(|| {
                columns.push(Vec::new());
                columns.len() - 1
            });
            out[i].column = column;
            out[i].depth = on(&columns[column]).iter().map(|j| out[*j].depth + 1).max().unwrap_or(0);
            columns[column].push(i);
        }
        for i in from..to {
            let free = |c: usize| columns[c].iter().all(|j| events[*j].0 >= events[i].1 || events[*j].1 <= events[i].0);
            out[i].columns = columns.len();
            out[i].span = 1 + (out[i].column + 1..columns.len()).take_while(|c| free(*c)).count();
        }
        // (What lies over another is no wider than that one.)
        for i in from..to {
            if out[i].depth > 0 {
                let under = (from..i).filter(|j| out[*j].column == out[i].column && events[*j].1 > events[i].0).map(|j| out[j].span).min().unwrap_or(1);
                out[i].span = out[i].span.min(under);
            }
        }
        from = to;
    }
    out
}

/// The row for each bar, so that none covers another. `bars` are first
/// and last days, in order.
pub fn rows(bars: &[(i32, i32)]) -> Vec<usize> {
    let mut ends: Vec<i32> = Vec::new();
    bars.iter()
        .map(|(first, last)| {
            let row = ends.iter().position(|e| e < first).unwrap_or_else(|| {
                ends.push(i32::MIN);
                ends.len() - 1
            });
            ends[row] = *last;
            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: i32, m: i32) -> i32 {
        h * 60 + m
    }

    #[test]
    fn over_each_other_or_side_by_side() {
        let place = |column, columns, span, depth| Place { column, columns, span, depth };
        // Four at once, as they came from a real week.
        let four = [(at(14, 0), at(15, 30)), (at(14, 45), at(16, 15)), (at(17, 0), at(18, 0)), (at(17, 15), at(18, 30))];
        assert_eq!(columns(&four, 24), [place(0, 1, 1, 0), place(0, 1, 1, 1), place(0, 2, 1, 0), place(1, 2, 1, 0)]);
        // With larger text the first two stand side by side as well.
        assert_eq!(columns(&four, 50)[1], place(1, 2, 1, 0));
        // What starts together never lies over each other.
        assert!(columns(&[(600, 660), (600, 630)], 0).iter().all(|p| p.depth == 0 || p.columns == 1));
        assert_eq!(columns(&[(600, 660), (600, 630)], 24)[1].column, 1);
    }

    #[test]
    fn an_event_takes_the_room_beside_it() {
        // Two together, and a third after the second has ended.
        let p = columns(&[(540, 720), (540, 600), (610, 700)], 24);
        assert_eq!((p[2].column, p[2].depth), (1, 0));
        // Three together, and a later one beside the only one still on.
        let p = columns(&[(540, 720), (540, 600), (540, 600), (610, 700)], 24);
        assert_eq!((p[3].column, p[3].columns, p[3].span), (1, 3, 2));
    }

    /// Whatever a day looks like: no title is covered, and no two events
    /// of one depth share a place.
    #[test]
    fn no_title_is_ever_covered() {
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((seed >> 16) % n) as i32
        };
        for _ in 0..400 {
            let mut day: Vec<(i32, i32)> = Vec::new();
            for _ in 0..12 {
                let from = next(80) * 15;
                day.push((from, from + 15 + next(12) * 15));
            }
            day.sort_by_key(|e| (e.0, -e.1));
            let places = columns(&day, 24);
            for (i, a) in day.iter().enumerate() {
                for (j, b) in day.iter().enumerate().skip(i + 1) {
                    let (p, q) = (places[i], places[j]);
                    let share = p.column < q.column + q.span && q.column < p.column + p.span;
                    if a.1 > b.0 && a.0 < b.1 && share {
                        assert!(b.0 - a.0 >= 24 && q.depth > p.depth, "{a:?} {p:?} is covered by {b:?} {q:?} in {day:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn bars_in_rows() {
        assert_eq!(rows(&[(0, 1), (1, 1), (2, 6), (3, 3)]), [0, 1, 0, 1]);
    }
}
