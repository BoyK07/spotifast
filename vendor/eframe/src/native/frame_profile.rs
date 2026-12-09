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
    /// The app's raw-input hook (the app may wait in it).
    Hook,
    /// `Context::run_ui` as a whole, the app's closure included.
    Run,
    /// The app's logic and ui inside the run.
    App,
    /// Handing the platform output (cursor, accesskit, ...) to the window.
    Output,
}

#[derive(Default)]
struct Tally {
    since: Option<Instant>,
    passes: u32,
    painted: u32,
    accesskit: u32,
    phases: [Duration; 9],
    last_paint: Option<Instant>,
    /// Seconds between consecutive painted frames this second.
    gaps: Vec<f32>,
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

/// The time to measure a phase from; `None` (no clock read) when profiling is off.
pub(crate) fn start() -> Option<Instant> {
    enabled().then(Instant::now)
}

/// Adds the time since `started` to `phase`, if it was started.
pub(crate) fn since(which: Phase, started: Option<Instant>) {
    if let Some(started) = started {
        phase(which, started.elapsed());
    }
}

/// Notes that a pass produced an accesskit tree update.
pub(crate) fn accesskit() {
    if !enabled() {
        return;
    }
    TALLY.with(|tally| tally.borrow_mut().accesskit += 1);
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
        if painted {
            let now = Instant::now();
            if let Some(last) = tally.last_paint.replace(now) {
                tally.gaps.push(now.duration_since(last).as_secs_f32());
            }
        }
        let since = *tally.since.get_or_insert_with(Instant::now);
        let over = since.elapsed().as_secs_f64();
        if over < 1.0 {
            return;
        }
        tally.gaps.sort_by(f32::total_cmp);
        let ms = |phase: Phase, count: u32| {
            tally.phases[phase as usize].as_secs_f64() * 1000.0 / f64::from(count.max(1))
        };
        let gap = |share: f32| {
            let at = ((tally.gaps.len() as f32 * share) as usize).min(tally.gaps.len().saturating_sub(1));
            tally.gaps.get(at).copied().unwrap_or(0.0) * 1000.0
        };
        log::info!(
            "eframe profile: {:.0} passes/s, {:.0} painted/s; per pass update {:.2} ms, compare {:.2} ms; per painted frame tessellate {:.2} ms, paint {:.2} ms, swap {:.2} ms; per pass inside update: hook {:.2} ms, egui run {:.2} ms (app logic+ui {:.2} ms), platform output {:.2} ms; {:.0} accesskit updates/s; gaps between painted frames p50 {:.1} p95 {:.1} max {:.1} ms",
            f64::from(tally.passes) / over,
            f64::from(tally.painted) / over,
            ms(Phase::Update, tally.passes),
            ms(Phase::Compare, tally.passes),
            ms(Phase::Tessellate, tally.painted),
            ms(Phase::Paint, tally.painted),
            ms(Phase::Swap, tally.painted),
            ms(Phase::Hook, tally.passes),
            ms(Phase::Run, tally.passes),
            ms(Phase::App, tally.passes),
            ms(Phase::Output, tally.passes),
            f64::from(tally.accesskit) / over,
            gap(0.5),
            gap(0.95),
            gap(1.0),
        );
        *tally = Tally {
            since: Some(Instant::now()),
            last_paint: tally.last_paint,
            ..Tally::default()
        };
    });
}
