//! Tweened values for plugins: `spotifast.anim.to(key, target, opts)` moves
//! a named value towards `target` over time.
//!
//! A tween only advances when a plugin asks for its value, and it asks the
//! app for another frame only while the value has not reached its target, so
//! an animation that finished (or never started) costs no repaints. With
//! reduced motion every value is at its target at once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Lua, Table};

const MAX_TWEENS: usize = 64;
const MAX_KEY_CHARS: usize = 64;
const MAX_DURATION: f64 = 10.0;
const DEFAULT_DURATION: f64 = 0.25;
/// Seconds between the frames of a plugin that animates, unless it asks for
/// another pace, and the quickest and slowest pace it can ask for.
const DEFAULT_PACE: f64 = 0.033;
const QUICKEST_PACE: f64 = 1.0 / 60.0;
const SLOWEST_PACE: f64 = 60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ease {
    Linear,
    In,
    #[default]
    Out,
    InOut,
}

impl Ease {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "linear" => Self::Linear,
            "in" => Self::In,
            "out" => Self::Out,
            "in_out" => Self::InOut,
            _ => return None,
        })
    }

    fn apply(self, t: f64) -> f64 {
        match self {
            Self::Linear => t,
            Self::In => t * t * t,
            Self::Out => 1.0 - (1.0 - t).powi(3),
            Self::InOut if t < 0.5 => 4.0 * t * t * t,
            Self::InOut => 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0,
        }
    }
}

struct Tween {
    from: f64,
    to: f64,
    /// Unset for a tween an event handler started: it begins with the next
    /// frame, whenever that comes.
    start: Option<f64>,
    duration: f64,
    ease: Ease,
    value: f64,
}

#[derive(Default)]
struct State {
    now: f64,
    reduced: bool,
    /// Whether `now` is the clock of the frame being drawn. Event handlers
    /// run between frames, when it may be long out of date.
    in_frame: bool,
    tweens: HashMap<String, Tween>,
    /// Seconds until the next frame that was asked for, if any was.
    wanted: Option<f64>,
    /// The same, for what the draw being run asked for.
    wanted_in_draw: Option<f64>,
}

impl State {
    fn want(&mut self, seconds: f64) {
        let seconds = seconds.clamp(QUICKEST_PACE, SLOWEST_PACE);
        self.wanted = Some(self.wanted.map_or(seconds, |soonest| soonest.min(seconds)));
        if self.in_frame {
            self.wanted_in_draw = Some(
                self.wanted_in_draw
                    .map_or(seconds, |soonest| soonest.min(seconds)),
            );
        }
    }
}

/// One plugin's tweens and its request for the next frame.
#[derive(Clone, Default)]
pub struct Anim(Rc<RefCell<State>>);

impl Anim {
    /// Sets the clock (seconds) and the reduced-motion preference the
    /// following calls read.
    pub fn begin_frame(&self, now: f64, reduced: bool) {
        let mut state = self.0.borrow_mut();
        state.now = now;
        state.reduced = reduced;
        state.in_frame = true;
        state.wanted_in_draw = None;
    }

    /// Marks that what follows runs outside a frame.
    pub fn leave_frame(&self) {
        self.0.borrow_mut().in_frame = false;
    }

    /// The value of `key` now, moving towards `target`. The first call for a
    /// key starts at `target`; a changed target starts a tween from the
    /// current value.
    pub fn to(
        &self,
        key: &str,
        target: f64,
        duration: Option<f64>,
        ease: Option<Ease>,
    ) -> Result<f64, String> {
        if !target.is_finite() {
            return Err("anim.to: target must be a finite number".to_owned());
        }
        let duration = duration.unwrap_or(DEFAULT_DURATION);
        if !duration.is_finite() {
            return Err("anim.to: duration must be a finite number".to_owned());
        }
        let duration = duration.clamp(0.0, MAX_DURATION);
        let ease = ease.unwrap_or_default();
        let mut state = self.0.borrow_mut();
        let (now, reduced, in_frame) = (state.now, state.reduced, state.in_frame);
        let clock = in_frame.then_some(now);
        check_key(key, &state)?;
        let tween = state.tweens.entry(key.to_owned()).or_insert_with(|| Tween {
            from: target,
            to: target,
            start: clock,
            duration,
            ease,
            value: target,
        });
        if tween.to != target {
            *tween = Tween {
                from: tween.value,
                to: target,
                start: clock,
                duration,
                ease,
                value: tween.value,
            };
        }
        if tween.start.is_none() {
            tween.start = clock;
        }
        let progress = match tween.start {
            _ if reduced || tween.duration <= 0.0 => 1.0,
            Some(start) => ((now - start) / tween.duration).clamp(0.0, 1.0),
            None => 0.0,
        };
        tween.value = if progress >= 1.0 {
            tween.to
        } else {
            tween.from + (tween.to - tween.from) * tween.ease.apply(progress)
        };
        let value = tween.value;
        if value != target {
            state.want(DEFAULT_PACE);
        }
        Ok(value)
    }

    /// Forgets when the running tweens started: a new window brings a clock
    /// that starts over, which the old start times would never catch up with.
    pub fn forget_clock(&self) {
        for tween in self.0.borrow_mut().tweens.values_mut() {
            tween.start = None;
        }
    }

    /// Puts `key` at `value` without animating.
    pub fn set(&self, key: &str, value: f64) -> Result<(), String> {
        if !value.is_finite() {
            return Err("anim.set: value must be a finite number".to_owned());
        }
        let mut state = self.0.borrow_mut();
        check_key(key, &state)?;
        state.tweens.insert(
            key.to_owned(),
            Tween {
                from: value,
                to: value,
                start: None,
                duration: 0.0,
                ease: Ease::default(),
                value,
            },
        );
        Ok(())
    }

    /// Asks for one more frame, `after` seconds from this one or at the
    /// usual pace of an animation.
    pub fn request_repaint(&self, after: Option<f64>) {
        self.0.borrow_mut().want(after.unwrap_or(DEFAULT_PACE));
    }

    /// In how many seconds the next frame is wanted, if one was asked for
    /// since the last call.
    pub fn take_wanted(&self) -> Option<f64> {
        self.0.borrow_mut().wanted.take()
    }

    /// In how many seconds the draw since [`Anim::begin_frame`] asked for
    /// its next frame, if it did.
    pub fn wanted_in_draw(&self) -> Option<f64> {
        self.0.borrow().wanted_in_draw
    }
}

fn check_key(key: &str, state: &State) -> Result<(), String> {
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
        return Err(format!("anim: key must be 1-{MAX_KEY_CHARS} characters"));
    }
    if !state.tweens.contains_key(key) && state.tweens.len() >= MAX_TWEENS {
        return Err(format!("anim: more than {MAX_TWEENS} animated values"));
    }
    Ok(())
}

/// Adds `spotifast.anim` (`to`, `set`) and `spotifast.request_repaint`.
pub fn install(lua: &Lua, anim: &Anim) -> mlua::Result<()> {
    let api: Table = lua.globals().get("spotifast")?;
    let table = lua.create_table()?;
    let tweens = anim.clone();
    table.set(
        "to",
        lua.create_function(
            move |_, (key, target, options): (String, f64, Option<Table>)| {
                let duration: Option<f64> = match &options {
                    Some(options) => options.get("duration")?,
                    None => None,
                };
                let ease: Option<String> = match &options {
                    Some(options) => options.get("ease")?,
                    None => None,
                };
                let ease = ease
                    .map(|name| {
                        Ease::parse(&name).ok_or_else(|| {
                            mlua::Error::runtime(format!(
                                "anim.to: ease must be \"linear\", \"in\", \"out\" or \"in_out\", got {name:?}"
                            ))
                        })
                    })
                    .transpose()?;
                tweens
                    .to(&key, target, duration, ease)
                    .map_err(mlua::Error::runtime)
            },
        )?,
    )?;
    let tweens = anim.clone();
    table.set(
        "set",
        lua.create_function(move |_, (key, value): (String, f64)| {
            tweens.set(&key, value).map_err(mlua::Error::runtime)
        })?,
    )?;
    api.set("anim", table)?;
    let frames = anim.clone();
    api.set(
        "request_repaint",
        lua.create_function(move |_, after: Option<f64>| {
            if after.is_some_and(|seconds| !seconds.is_finite() || seconds < 0.0) {
                return Err(mlua::Error::runtime(
                    "request_repaint: seconds must be a number, 0 or more",
                ));
            }
            frames.request_repaint(after);
            Ok(())
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(anim: &Anim, now: f64, key: &str, target: f64) -> f64 {
        anim.begin_frame(now, false);
        anim.to(key, target, Some(1.0), Some(Ease::Linear))
            .expect("tween")
    }

    #[test]
    fn tween_moves_to_a_new_target_over_its_duration_and_asks_for_frames_only_meanwhile() {
        let anim = Anim::default();
        assert_eq!(at(&anim, 0.0, "x", 10.0), 10.0);
        assert!(anim.take_wanted().is_none(), "an idle value needs no frame");
        assert_eq!(at(&anim, 1.0, "x", 0.0), 10.0);
        assert!(anim.take_wanted().is_some());
        assert_eq!(at(&anim, 1.5, "x", 0.0), 5.0);
        assert!(anim.take_wanted().is_some());
        assert_eq!(at(&anim, 2.0, "x", 0.0), 0.0);
        assert!(
            anim.take_wanted().is_none(),
            "a finished tween needs no more frames"
        );
        assert_eq!(at(&anim, 3.0, "x", 0.0), 0.0);
        assert!(anim.take_wanted().is_none());
    }

    #[test]
    fn tween_jumps_to_its_target_when_motion_is_reduced() {
        let anim = Anim::default();
        assert_eq!(at(&anim, 0.0, "x", 10.0), 10.0);
        anim.begin_frame(1.0, true);
        let value = anim.to("x", 0.0, Some(1.0), Some(Ease::Linear));
        assert_eq!(value, Ok(0.0));
        assert!(
            anim.take_wanted().is_none(),
            "reduced motion never animates"
        );
    }

    #[test]
    fn set_restarts_a_value_without_animating_and_the_next_target_tweens_from_it() {
        let anim = Anim::default();
        assert_eq!(at(&anim, 0.0, "x", 0.0), 0.0);
        anim.set("x", 40.0).expect("set");
        assert_eq!(at(&anim, 1.0, "x", 0.0), 40.0);
        assert_eq!(at(&anim, 1.5, "x", 0.0), 20.0);
    }

    #[test]
    fn tween_started_by_an_event_after_a_long_idle_begins_with_the_next_frame() {
        let anim = Anim::default();
        anim.begin_frame(1.0, false);
        anim.set("x", 0.0).expect("set");
        anim.leave_frame();
        let started = anim.to("x", 100.0, Some(1.0), Some(Ease::Linear));
        assert_eq!(started, Ok(0.0));
        assert_eq!(at(&anim, 500.0, "x", 100.0), 0.0, "no jump after the idle");
        assert_eq!(at(&anim, 500.5, "x", 100.0), 50.0);
        assert_eq!(at(&anim, 501.5, "x", 100.0), 100.0);
    }

    #[test]
    fn easing_curves_start_and_end_on_the_range() {
        for ease in [Ease::Linear, Ease::In, Ease::Out, Ease::InOut] {
            assert_eq!(ease.apply(0.0), 0.0);
            assert!((ease.apply(1.0) - 1.0).abs() < 1e-9);
        }
        assert!(Ease::Out.apply(0.5) > 0.5 && Ease::In.apply(0.5) < 0.5);
    }

    #[test]
    fn animated_values_are_bounded_and_refuse_non_finite_numbers() {
        let anim = Anim::default();
        assert!(anim.to("x", f64::NAN, None, None).is_err());
        assert!(anim.to("x", 1.0, Some(f64::INFINITY), None).is_err());
        assert!(anim.to("", 1.0, None, None).is_err());
        for index in 0..MAX_TWEENS {
            anim.to(&format!("k{index}"), 1.0, None, None)
                .expect("within the limit");
        }
        assert!(anim.to("one more", 1.0, None, None).is_err());
        assert!(
            anim.to("k0", 2.0, None, None).is_ok(),
            "known keys still work"
        );
    }
}
