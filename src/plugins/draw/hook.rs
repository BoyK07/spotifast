//! Where plugins wrap or replace the built-in slots. The interface calls
//! [`slot`] (or [`slot_begin`] and [`slot_end`] around code that cannot move
//! into a closure) at each slot's anchor; nothing else of the slot API
//! touches egui.

use egui::emath::TSTransform;
use egui::{LayerId, Rect, Shape, Ui, UiBuilder, epaint::ClippedShape, layers::ShapeIdx};

use super::surfaces::schedule_repaint;
use super::{Placement, Slot, Target};
use crate::app::App;

/// What [`slot_begin`] did, to be handed to [`slot_end`].
pub struct SlotOpen {
    replaced: bool,
    wrapped: Option<Wrapped>,
}

struct Wrapped {
    layer: LayerId,
    start: ShapeIdx,
    region: Rect,
    placement: Placement,
    opacity_before: f32,
}

impl SlotOpen {
    const UNTOUCHED: Self = Self {
        replaced: false,
        wrapped: None,
    };

    /// Whether a plugin drew the slot, so the built-in drawing must be
    /// skipped.
    pub fn replaced(&self) -> bool {
        self.replaced
    }
}

/// Draws `builtin` as the slot `slot` occupying `region`, unless a plugin
/// replaces it; plugins wrapping the slot move, scale and fade what
/// `builtin` draws. `part` names which part of the slot this is.
pub fn slot(
    app: &mut App,
    ui: &mut Ui,
    slot: Slot,
    region: Rect,
    part: &str,
    builtin: impl FnOnce(&mut App, &mut Ui),
) {
    let open = slot_begin(app, ui, slot, region, part);
    if !open.replaced() {
        builtin(app, ui);
    }
    slot_end(ui, open);
}

/// Runs the plugins of `slot`: the plugin replacing it draws now, the ones
/// wrapping it are asked how to place what the built-in code draws next.
pub fn slot_begin(app: &mut App, ui: &mut Ui, slot: Slot, region: Rect, part: &str) -> SlotOpen {
    if !app.plugins.slot_active(slot) {
        return SlotOpen::UNTOUCHED;
    }
    let ctx = ui.ctx().clone();
    let open = if replace(app, ui, slot, region, part) {
        SlotOpen {
            replaced: true,
            wrapped: None,
        }
    } else {
        let placement = app.plugins.place_slot(slot, part, &ctx, region);
        SlotOpen {
            replaced: false,
            wrapped: wrap(ui, region, placement),
        }
    };
    schedule_repaint(&ctx, &app.plugins);
    open
}

/// Applies the placement the wrapping plugins asked for to everything drawn
/// since [`slot_begin`]. Only the pixels move: click areas stay where the
/// app put them.
pub fn slot_end(ui: &mut Ui, open: SlotOpen) {
    let Some(wrapped) = open.wrapped else {
        return;
    };
    ui.set_opacity(wrapped.opacity_before);
    let Placement { offset, scale, .. } = wrapped.placement;
    let centre = wrapped.region.center().to_vec2();
    let transform = TSTransform::new(centre - centre * scale + offset, scale);
    ui.ctx().graphics_mut(|graphics| {
        let list = graphics.entry(wrapped.layer);
        let end = list.next_idx();
        list.transform_range(wrapped.start, end, transform);
    });
}

fn replace(app: &mut App, ui: &mut Ui, slot: Slot, region: Rect, part: &str) -> bool {
    let palette = app.palette;
    let art = app.backend.art();
    let layer = ui.layer_id();
    let start = next_idx(ui.ctx(), layer);
    let ctx = ui.ctx().clone();
    let drawn = app.plugins.replace_slot(slot, |runtime, now_art| {
        let mut child = ui.new_child(UiBuilder::new().max_rect(region));
        child.set_clip_rect(ui.clip_rect().intersect(region));
        runtime.draw_slot(
            slot,
            part,
            Target {
                ui: &mut child,
                palette,
                art,
                now_art,
            },
        )
    });
    if !drawn {
        discard_from(&ctx, layer, start);
    }
    drawn
}

fn wrap(ui: &mut Ui, region: Rect, placement: Placement) -> Option<Wrapped> {
    if placement.is_identity() {
        return None;
    }
    let layer = ui.layer_id();
    let wrapped = Wrapped {
        layer,
        start: next_idx(ui.ctx(), layer),
        region,
        placement,
        opacity_before: ui.opacity(),
    };
    ui.multiply_opacity(placement.opacity);
    Some(wrapped)
}

fn next_idx(ctx: &egui::Context, layer: LayerId) -> ShapeIdx {
    ctx.graphics_mut(|graphics| graphics.entry(layer).next_idx())
}

/// Blanks what a failed replacement drew before it failed, so the built-in
/// drawing does not end up beneath half a plugin.
fn discard_from(ctx: &egui::Context, layer: LayerId, start: ShapeIdx) {
    ctx.graphics_mut(|graphics| {
        let list = graphics.entry(layer);
        for index in start.0..list.next_idx().0 {
            list.mutate_shape(ShapeIdx(index), |ClippedShape { shape, .. }| {
                *shape = Shape::Noop;
            });
        }
    });
}

/// Begins a wrap without an app, for tests of the placement itself.
#[cfg(test)]
pub(super) fn wrapped_for_test(ui: &mut Ui, region: Rect, placement: Placement) -> SlotOpen {
    SlotOpen {
        replaced: false,
        wrapped: wrap(ui, region, placement),
    }
}
