//! What frames cost, for finding where the time goes: with the environment
//! variable `SPOTIFAST_PROFILE=1` the log gets, once a second, how many ui
//! passes ran, what asked for them and how long each plugin drawing took.
//! The painting side is logged by eframe under the same variable. Without
//! it every call returns at once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(1);

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("SPOTIFAST_PROFILE").is_some_and(|value| !value.is_empty() && value != "0")
    })
}

#[derive(Default)]
struct Tally {
    since: Option<Instant>,
    passes: u32,
    /// Where the repaints that started the passes were asked for.
    causes: HashMap<String, u32>,
    /// Plugin drawings run, by surface or slot part: how many and how long.
    drawn: HashMap<String, (u32, Duration)>,
    /// Time spent in each [`span`] since the last report.
    spans: HashMap<&'static str, Duration>,
    /// Plugin drawings put back instead of run.
    reused: HashMap<String, u32>,
}

thread_local! {
    static TALLY: RefCell<Tally> = RefCell::default();
}

/// Times the part of a pass from [`span`] to the end of its scope.
pub struct Span(Option<(&'static str, Instant)>);

/// Starts timing `name`: nested spans count in the outer one too. Without
/// `SPOTIFAST_PROFILE` it does nothing.
pub fn span(name: &'static str) -> Span {
    Span(enabled().then(|| (name, Instant::now())))
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((name, started)) = self.0.take() {
            TALLY.with(|tally| {
                *tally.borrow_mut().spans.entry(name).or_default() += started.elapsed();
            });
        }
    }
}

/// Notes a ui pass and why it ran, and logs the last second once one passed.
pub fn pass(ctx: &egui::Context) {
    if !enabled() {
        return;
    }
    let causes = ctx.repaint_causes();
    TALLY.with(|tally| {
        let mut tally = tally.borrow_mut();
        tally.passes += 1;
        for cause in causes {
            let file = cause.file.rsplit(['/', '\\']).next().unwrap_or(cause.file);
            *tally
                .causes
                .entry(format!("{file}:{}", cause.line))
                .or_default() += 1;
        }
        let since = *tally.since.get_or_insert_with(Instant::now);
        if since.elapsed() >= EVERY {
            log::info!("profile: {}", report(&tally, since.elapsed()));
            *tally = Tally {
                since: Some(Instant::now()),
                ..Tally::default()
            };
        }
    });
}

/// Notes that a plugin drawing for `key` ran and took `took`.
pub fn drawn(key: &str, took: Duration) {
    if !enabled() {
        return;
    }
    TALLY.with(|tally| {
        let mut tally = tally.borrow_mut();
        let entry = tally.drawn.entry(key.to_owned()).or_default();
        entry.0 += 1;
        entry.1 += took;
    });
}

/// Notes that a plugin drawing for `key` was put back instead of run.
pub fn reused(key: &str) {
    if !enabled() {
        return;
    }
    TALLY.with(|tally| *tally.borrow_mut().reused.entry(key.to_owned()).or_default() += 1);
}

/// The plugin drawings run since the last call, for benchmarks.
#[cfg(test)]
pub(crate) fn take_drawn() -> Vec<(String, u32, Duration)> {
    TALLY.with(|tally| {
        let mut drawn: Vec<_> = std::mem::take(&mut tally.borrow_mut().drawn)
            .into_iter()
            .map(|(key, (count, took))| (key, count, took))
            .collect();
        drawn.sort();
        drawn
    })
}

/// The span times since the last call, for benchmarks.
#[cfg(test)]
pub(crate) fn take_spans() -> Vec<(&'static str, Duration)> {
    TALLY.with(|tally| {
        let mut spans: Vec<_> = std::mem::take(&mut tally.borrow_mut().spans)
            .into_iter()
            .collect();
        spans.sort();
        spans
    })
}

fn report(tally: &Tally, over: Duration) -> String {
    let seconds = over.as_secs_f64().max(f64::EPSILON);
    let mut line = format!("{:.0} passes/s", f64::from(tally.passes) / seconds);
    let mut causes: Vec<_> = tally.causes.iter().collect();
    causes.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    line.push_str("; woken by");
    for (cause, count) in causes.iter().take(5) {
        let _ = write!(line, " {cause} x{count}");
    }
    let mut spans: Vec<_> = tally.spans.iter().collect();
    spans.sort_by(|a, b| a.0.cmp(b.0));
    if !spans.is_empty() {
        line.push_str("; ms/pass");
    }
    for (name, took) in spans {
        let _ = write!(
            line,
            " {name} {:.2}",
            took.as_secs_f64() * 1000.0 / f64::from(tally.passes.max(1))
        );
    }
    let mut drawn: Vec<_> = tally.drawn.iter().collect();
    drawn.sort_by(|a, b| a.0.cmp(b.0));
    for (key, (count, took)) in drawn {
        let average = took.as_secs_f64() * 1000.0 / f64::from((*count).max(1));
        let _ = write!(line, "; {key} {count} drawn {average:.2} ms");
        if let Some(reused) = tally.reused.get(key) {
            let _ = write!(line, ", {reused} reused");
        }
    }
    for (key, reused) in &tally.reused {
        if !tally.drawn.contains_key(key) {
            let _ = write!(line, "; {key} {reused} reused");
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_names_rates_causes_and_drawings() {
        let mut tally = Tally {
            passes: 120,
            ..Tally::default()
        };
        tally.causes.insert("hold.rs:171".to_owned(), 60);
        tally.causes.insert("surfaces.rs:30".to_owned(), 90);
        tally
            .drawn
            .insert("Lyrics:panel".to_owned(), (4, Duration::from_millis(10)));
        tally.reused.insert("Lyrics:panel".to_owned(), 7);
        tally.reused.insert("Pip".to_owned(), 3);
        let line = report(&tally, Duration::from_secs(2));
        assert_eq!(
            line,
            "60 passes/s; woken by surfaces.rs:30 x90 hold.rs:171 x60; \
             Lyrics:panel 4 drawn 2.50 ms, 7 reused; Pip 3 reused"
        );
    }

    #[test]
    fn the_report_averages_spans_per_pass() {
        let mut tally = Tally {
            passes: 4,
            ..Tally::default()
        };
        tally.spans.insert("logic", Duration::from_millis(10));
        tally.spans.insert("ui.show", Duration::from_millis(6));
        let line = report(&tally, Duration::from_secs(1));
        assert!(line.contains("; ms/pass logic 2.50 ui.show 1.50"), "{line}");
    }
}
