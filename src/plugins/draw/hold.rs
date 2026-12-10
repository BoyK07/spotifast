//! Reuses a plugin's last drawing between the frames it asked for.
//!
//! egui runs a frame for every pointer move. A plugin that animates at its
//! own pace would otherwise run its draw function in each of them and paint
//! something slightly different every time, so the window could never skip
//! a frame. Until the next frame such a plugin asked for is due, and while
//! nothing but the pointer moved, its shapes, layout and hit areas from the
//! last run are put back as they were.

use std::collections::HashMap;

use egui::epaint::ClippedShape;
use egui::{Event, Id, LayerId, Pos2, Rect, Sense, Ui, Vec2};

use super::pacing::Pacing;

/// The longest a drawing is reused, whatever the plugin asked for.
const MAX_HOLD: f64 = 0.5;
/// While the pointer moves over a drawing, it is redrawn at most this often,
/// so hover effects follow the pointer.
const POINTER_PACE: f64 = 1.0 / 30.0;

/// What the canvas did besides painting, in order, so a reused drawing
/// takes the same room and keeps the same hit areas.
#[derive(Default)]
pub struct Record {
    steps: Vec<Step>,
    /// False once something drawn must be drawn anew next frame.
    replayable: bool,
}

#[derive(Clone, Copy)]
enum Step {
    Allocate(Vec2),
    Hit(Rect, Id, Sense),
}

impl Record {
    pub fn start(&mut self) {
        self.steps.clear();
        self.replayable = true;
    }

    pub fn allocate(&mut self, size: Vec2) {
        self.steps.push(Step::Allocate(size));
    }

    pub fn hit(&mut self, rect: Rect, id: Id, sense: Sense) {
        self.steps.push(Step::Hit(rect, id, sense));
    }

    /// The drawing is not reused: it holds a widget egui keeps state for, or
    /// an image still loading.
    pub fn live(&mut self) {
        self.replayable = false;
    }
}

/// Where and how a drawing was made; a drawing is only reused in the same
/// place.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    layer: LayerId,
    origin: Pos2,
    available: Vec2,
    clip: Rect,
    pixels_per_point: f32,
    /// Text keeps the glyph atlas places it was laid out with; a smaller
    /// fill means the atlas was cleared and rebuilt since.
    atlas_fill: f32,
}

impl Place {
    fn of(ui: &Ui) -> Self {
        Self {
            layer: ui.layer_id(),
            origin: ui.cursor().min,
            available: ui.available_size(),
            clip: ui.clip_rect(),
            pixels_per_point: ui.ctx().pixels_per_point(),
            atlas_fill: ui.ctx().fonts(|fonts| fonts.font_atlas_fill_ratio()),
        }
    }

    /// Whether a drawing made at `self` can be shown at `now`.
    fn holds_at(&self, now: &Self) -> bool {
        self.layer == now.layer
            && self.origin == now.origin
            && self.available == now.available
            && self.clip == now.clip
            && self.pixels_per_point == now.pixels_per_point
            && now.atlas_fill >= self.atlas_fill
    }
}

/// Whether what is drawn in `ui` shows as drawn: not while egui only
/// measures it or fades it in.
fn shows_plainly(ui: &Ui) -> bool {
    ui.is_visible() && !ui.is_sizing_pass() && ui.opacity() >= 1.0
}

struct Drawing {
    place: Place,
    generation: u64,
    drawn_at: f64,
    /// When the plugin wants its next frame, if it asked for one.
    due: Option<f64>,
    pointer: Option<Pos2>,
    steps: Vec<Step>,
    shapes: Vec<ClippedShape>,
    answer: bool,
}

/// One plugin's reusable drawings, by surface or slot part.
#[derive(Default)]
pub struct Held {
    drawings: HashMap<String, Drawing>,
}

/// A draw in progress: where its shapes start.
pub struct Pending {
    place: Place,
    first_shape: usize,
}

impl Held {
    /// Puts the drawing kept for `key` back into `ui` and returns its answer,
    /// when it may stand in for running the plugin now.
    pub fn reuse(&self, key: &str, ui: &mut Ui, generation: u64) -> Option<bool> {
        let drawing = self.drawings.get(key)?;
        let (now, pointer, quiet) = ui.input(|input| {
            let quiet = input.pointer.any_down()
                || input.smooth_scroll_delta != Vec2::ZERO
                || !input
                    .events
                    .iter()
                    .all(|event| matches!(event, Event::PointerMoved(_) | Event::MouseMoved(_)));
            (input.time, input.pointer.latest_pos(), !quiet)
        });
        // A plugin that asked for no frame may read anything as it draws, so
        // only one animating at its own pace is held to that pace.
        let due = drawing.due? - drawing.drawn_at;
        let pacing = Pacing::of(ui.ctx());
        let pointer_over = |at: Option<Pos2>| at.is_some_and(|at| drawing.place.clip.contains(at));
        let pointer_moved =
            pointer != drawing.pointer && (pointer_over(pointer) || pointer_over(drawing.pointer));
        let reusable = quiet
            && drawing.generation == generation
            && shows_plainly(ui)
            && drawing.place.holds_at(&Place::of(ui))
            && !pacing.due(drawing.drawn_at, due, now)
            && now - drawing.drawn_at < MAX_HOLD
            && !(pointer_moved && now - drawing.drawn_at >= POINTER_PACE);
        if !reusable {
            return None;
        }
        for step in &drawing.steps {
            match *step {
                Step::Allocate(size) => {
                    ui.allocate_exact_size(size, Sense::hover());
                }
                Step::Hit(rect, id, sense) => {
                    ui.interact(rect, id, sense);
                }
            }
        }
        let layer = drawing.place.layer;
        ui.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for shape in &drawing.shapes {
                list.add(shape.clip_rect, shape.shape.clone());
            }
        });
        ui.ctx()
            .request_repaint_after(pacing.delay(drawing.drawn_at + pacing.round(due) - now));
        Some(drawing.answer)
    }

    /// Notes where a draw of the plugin starts.
    pub fn begin(ui: &Ui) -> Pending {
        let place = Place::of(ui);
        let first_shape = ui.ctx().graphics(|graphics| {
            graphics
                .get(place.layer)
                .map_or(0, |list| list.next_idx().0)
        });
        Pending { place, first_shape }
    }

    /// Keeps what the draw that `pending` started painted, for reuse. `wanted`
    /// is in how many seconds the plugin asked for its next frame.
    #[allow(clippy::too_many_arguments)]
    pub fn keep(
        &mut self,
        key: &str,
        pending: Pending,
        ui: &Ui,
        record: &Record,
        generation: u64,
        wanted: Option<f64>,
        answer: bool,
    ) {
        // Nor is a frame in which egui only measures or still fades it in.
        if !record.replayable || !shows_plainly(ui) {
            self.drawings.remove(key);
            return;
        }
        let (now, pointer) = ui.input(|input| (input.time, input.pointer.latest_pos()));
        let shapes = ui.ctx().graphics(|graphics| {
            graphics
                .get(pending.place.layer)
                .map_or_else(Vec::new, |list| {
                    list.all_entries()
                        .skip(pending.first_shape)
                        .cloned()
                        .collect()
                })
        });
        self.drawings.insert(
            key.to_owned(),
            Drawing {
                place: pending.place,
                generation,
                drawn_at: now,
                due: wanted.map(|seconds| now + seconds),
                pointer,
                steps: record.steps.clone(),
                shapes,
                answer,
            },
        );
    }

    /// Forgets every drawing: their shapes name textures of a context that
    /// may be gone.
    pub fn forget_all(&mut self) {
        self.drawings.clear();
    }

    /// Forgets the drawing for `key`, after a draw that failed.
    pub fn forget(&mut self, key: &str) {
        self.drawings.remove(key);
    }
}
