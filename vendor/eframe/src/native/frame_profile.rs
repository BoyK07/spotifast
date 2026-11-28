//! What painting costs, logged once a second when the environment variable
//! `SPOTIFAST_PROFILE` is set (the app that vendors this eframe logs its own
//! side under the same name). Without it every call returns at once.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("SPOTIFAST_PROFILE").is_some_and(|value| !value.is_empty() && value != "0")
    })
}

/// The phases of one pass, in order.
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    /// Running the app's ui (and logic).
    Update,
    /// Comparing the shapes with the frame on screen.
    Compare,
    Tessellate,
    /// Clearing and drawing the triangles.
    Paint,
    Swap,
}

#[derive(Default)]
struct Tally {
    since: Option<Instant>,
    passes: u32,
    painted: u32,
    phases: [Duration; 5],
}

thread_local! {
    static TALLY: RefCell<Tally> = RefCell::default();
}

/// Adds `took` to `phase` of the current second.
pub(crate) fn phase(phase: Phase, took: Duration) {
    if !enabled() {
        return;
    }
    TALLY.with(|tally| tally.borrow_mut().phases[phase as usize] += took);
}

/// Ends a pass; `painted` when it drew and presented a frame.
pub(crate) fn pass(painted: bool) {
    if !enabled() {
        return;
    }
    TALLY.with(|tally| {
        let mut tally = tally.borrow_mut();
        tally.passes += 1;
        tally.painted += u32::from(painted);
        let since = *tally.since.get_or_insert_with(Instant::now);
        let over = since.elapsed().as_secs_f64();
        if over < 1.0 {
            return;
        }
        let ms = |phase: Phase, count: u32| {
            tally.phases[phase as usize].as_secs_f64() * 1000.0 / f64::from(count.max(1))
        };
        log::info!(
            "eframe profile: {:.0} passes/s, {:.0} painted/s; per pass update {:.2} ms, compare {:.2} ms; per painted frame tessellate {:.2} ms, paint {:.2} ms, swap {:.2} ms",
            f64::from(tally.passes) / over,
            f64::from(tally.painted) / over,
            ms(Phase::Update, tally.passes),
            ms(Phase::Compare, tally.passes),
            ms(Phase::Tessellate, tally.painted),
            ms(Phase::Paint, tally.painted),
            ms(Phase::Swap, tally.painted),
        );
        *tally = Tally {
            since: Some(Instant::now()),
            ..Tally::default()
        };
    });
}
