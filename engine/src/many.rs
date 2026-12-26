//! The same work on many things at once.

/// Below this, one thread is done before others have begun.
const FEW: usize = 1000;

/// What `f` makes of each, in the same order, on several threads when
/// there are many.
pub fn each<T: Send, R: Send>(all: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    from(FEW, all, f)
}

/// The same for work that takes long: for so few already.
pub fn each_slow<T: Send, R: Send>(all: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    from(FEW / 20, all, f)
}

fn from<T: Send, R: Send>(few: usize, all: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    if all.len() < few || threads == 1 {
        return all.into_iter().map(f).collect();
    }
    let (total, part) = (all.len(), all.len().div_ceil(threads));
    let mut all = all.into_iter();
    let parts: Vec<Vec<T>> = std::iter::from_fn(|| Some(all.by_ref().take(part).collect::<Vec<T>>()).filter(|p| !p.is_empty())).collect();
    let mut out = Vec::with_capacity(total);
    let work = &|p: Vec<T>| p.into_iter().map(&f).collect::<Vec<R>>();
    std::thread::scope(|s| {
        let runs: Vec<_> = parts.into_iter().map(|p| s.spawn(move || work(p))).collect();
        for r in runs {
            out.extend(r.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        }
    });
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_order_stays() {
        for n in [0, 1, 999, 1000, 1001, 12345] {
            assert_eq!(super::each((0..n).collect(), |x: usize| x + 1), (1..=n).collect::<Vec<_>>());
        }
    }
}
