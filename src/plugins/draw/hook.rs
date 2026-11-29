//! Where plugins wrap or replace the built-in slots. The interface calls
//! [`slot_begin`] before the code that draws a slot and [`slot_end`] after
//! it; the code between them stays as upstream wrote it. A slot drawn by a
//! function with its own interactions also asks [`slot_replaced`] first
//! thing, so a replaced slot's built-in widgets do not linger invisibly.

use egui::emath::TSTransform;
use egui::epaint::{ClippedShape, shape_transform};
use egui::{LayerId, Rect, Shape, Ui, UiBuilder, layers::ShapeIdx};

use super::surfaces::schedule_repaint;
use super::{Placement, Slot, Target};
use crate::app::App;

/// What [`slot_begin`] did, to be handed to [`slot_end`].
pub struct SlotOpen {
    replaced: bool,
    /// Where the built-in drawing starts, when there is something to do
    /// to it afterwards.
    start: Option<(LayerId, ShapeIdx)>,
    region: Rect,
    placement: Placement,
}

impl SlotOpen {
    fn untouched(region: Rect) -> Self {
        Self {
            replaced: false,
            start: None,
            region,
            placement: Placement::IDENTITY,
        }
    }

    /// Whether a plugin drew the slot. Code that draws the slot and has
    /// nothing after it can stop here.
    pub fn replaced(&self) -> bool {
        self.replaced
    }
}

/// Whether the plugin replacing `slot` drew it in the last [`slot_begin`]
/// for it.
pub fn slot_replaced(app: &App, slot: Slot) -> bool {
    app.plugins.slot_was_replaced(slot)
}

/// Runs the plugins of `slot` for the region `region`: the plugin replacing
/// it draws now, the ones wrapping it are asked how to place what the
/// built-in code draws next. `part` names which part of the slot this is.
pub fn slot_begin(app: &mut App, ui: &mut Ui, slot: Slot, region: Rect, part: &str) -> SlotOpen {
    if !app.plugins.slot_active(slot) {
        app.plugins.note_slot_replaced(slot, false);
        return SlotOpen::untouched(region);
    }
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    let mut open = SlotOpen::untouched(region);
    if replace(app, ui, slot, region, part) {
        open.replaced = true;
        open.start = Some((layer, next_idx(&ctx, layer)));
    } else {
        let placement = app.plugins.place_slot(slot, part, &ctx, region);
        if !placement.is_identity() {
            open.placement = placement;
            open.start = Some((layer, next_idx(&ctx, layer)));
        }
    }
    app.plugins.note_slot_replaced(slot, open.replaced);
    schedule_repaint(&ctx, &app.plugins);
    open
}

/// Finishes a slot: what the built-in code drew since [`slot_begin`] is
/// blanked when a plugin replaced the slot, and otherwise moved, scaled and
/// faded as the wrapping plugins asked. Only the pixels move: click areas
/// stay where the app put them.
pub fn slot_end(ui: &mut Ui, open: SlotOpen) {
    let Some((layer, start)) = open.start else {
        return;
    };
    let placement = open.placement;
    let centre = open.region.center().to_vec2();
    let transform = TSTransform::new(
        centre - centre * placement.scale + placement.offset,
        placement.scale,
    );
    let replaced = open.replaced;
    let opacity = placement.opacity;
    ui.ctx().graphics_mut(|graphics| {
        let list = graphics.entry(layer);
        let end = list.next_idx();
        if replaced {
            for index in start.0..end.0 {
                list.mutate_shape(ShapeIdx(index), |ClippedShape { shape, .. }| {
                    *shape = Shape::Noop;
                });
            }
            return;
        }
        for index in start.0..end.0 {
            list.mutate_shape(ShapeIdx(index), |ClippedShape { shape, .. }| {
                shape_transform::adjust_colors(shape, move |color| {
                    if *color != egui::Color32::PLACEHOLDER {
                        *color = color.gamma_multiply(opacity);
                    }
                });
            });
        }
        list.transform_range(start, end, transform);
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
                skin: None,
            },
        )
    });
    if !drawn {
        discard_from(&ctx, layer, start);
    }
    drawn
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
    let layer = ui.layer_id();
    SlotOpen {
        replaced: false,
        start: Some((layer, next_idx(ui.ctx(), layer))),
        region,
        placement,
    }
}
