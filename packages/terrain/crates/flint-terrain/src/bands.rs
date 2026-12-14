//! A bake's per-texel passes on every core (#2142): a buffer cut into bands
//! of whole rows, each band handed to whichever thread is free.
//!
//! A pass run here must compute each texel from what it computed before,
//! with nothing carried from one texel to the next, so a band's bytes are
//! the same whichever thread runs it and in whatever order: the bake is
//! the same bytes on one thread or on 24. A pass whose texels add into each
//! other in turn (hydraulic erosion's droplets) stays on one thread.
//!
//! On wasm, where threads aren't assumed, every pass runs on the caller.

use std::sync::Mutex;

/// The fewest texels a band holds (a 257² map is four bands). Each pass
/// spawns its threads, and on Windows a thread costs tens of microseconds
/// to start; a band this size is a millisecond or so of a cheap pass.
const LEAST_A_BAND: usize = 16 * 1024;

/// Bands a thread takes on average: more than one, so a thread that drew
/// cheap rows (the sea a falloff zeroes) takes more while others finish.
const BANDS_PER_THREAD: usize = 4;

/// How many threads a pass shares: every core but one, which is left to
/// the frame of a player baking a recipe saved in play (the caller works
/// too, so this counts it). One on wasm.
pub(crate) fn threads() -> usize {
    #[cfg(test)]
    if let Some(n) = FORCED.with(|f| f.get()) {
        return n;
    }
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1))
    }
}

/// `pass(first_row, band)` over `buffer` cut into bands of whole rows of
/// `width` items, on [`threads`] threads, each band once. Returns each
/// band's answer in the buffer's order.
pub(crate) fn in_bands<T: Send, R: Send>(
    buffer: &mut [T],
    width: usize,
    pass: impl Fn(usize, &mut [T]) -> R + Sync,
) -> Vec<R> {
    let rows = buffer.len() / width.max(1);
    let threads = threads();
    #[cfg(test)]
    let forced = forced();
    #[cfg(not(test))]
    let forced = false;
    let most = if forced {
        rows
    } else {
        buffer.len() / LEAST_A_BAND
    };
    let bands = (threads * BANDS_PER_THREAD).min(rows).min(most);
    if threads <= 1 || bands < 2 {
        return vec![pass(0, buffer)];
    }
    let rows_each = rows.div_ceil(bands);
    let work: Vec<(usize, &mut [T])> = buffer
        .chunks_mut(rows_each * width)
        .enumerate()
        .map(|(i, band)| (i * rows_each, band))
        .collect();
    let count = work.len();
    let queue = Mutex::new(work.into_iter().enumerate());
    let answers: Mutex<Vec<Option<R>>> = Mutex::new((0..count).map(|_| None).collect());
    let run = || loop {
        // The lock is held only to take the next band, never while it runs
        let next = queue.lock().unwrap().next();
        let Some((i, (row, band))) = next else { break };
        let answer = pass(row, band);
        answers.lock().unwrap()[i] = Some(answer);
    };
    std::thread::scope(|s| {
        for _ in 1..threads.min(count) {
            s.spawn(run);
        }
        run();
    });
    answers
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|a| a.expect("every band ran"))
        .collect()
}

#[cfg(test)]
thread_local! {
    /// A test's thread count, which also lifts [`LEAST_A_BAND`].
    static FORCED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn forced() -> bool {
    FORCED.with(|f| f.get()).is_some()
}

/// Run `f` with every pass it starts on this thread on `n` threads, however
/// small its buffers.
#[cfg(test)]
pub(crate) fn with_threads<T>(n: usize, f: impl FnOnce() -> T) -> T {
    let before = FORCED.with(|c| c.replace(Some(n)));
    let out = f();
    FORCED.with(|c| c.set(before));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_band_runs_once_and_answers_in_order() {
        for threads in [1, 2, 3, 7, 24] {
            for rows in [1, 2, 5, 31, 200] {
                let mut buffer = vec![0usize; rows * 3];
                let firsts = with_threads(threads, || {
                    in_bands(&mut buffer, 3, |row, band| {
                        for (k, v) in band.iter_mut().enumerate() {
                            *v += row * 3 + k + 1;
                        }
                        row
                    })
                });
                let want: Vec<usize> = (1..=rows * 3).collect();
                assert_eq!(buffer, want, "{threads} threads, {rows} rows");
                assert_eq!(firsts[0], 0);
                assert!(firsts.windows(2).all(|w| w[0] < w[1]), "{firsts:?}");
            }
        }
    }
}
