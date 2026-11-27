//! Where plugin drawing lands in the app: the full-window overlay and the
//! right-hand plugin panel. The app calls these two functions and nothing
//! else of the drawing API.

use std::time::Duration;

use egui::{Frame, Id, Margin, Order};

use super::Target;
use crate::app::App;
use crate::plugins::PluginHost;
use crate::theme::{self, Icon};

use super::Surface;

const PANEL_ID: &str = "plugin-panel";
const PANEL_MAX_WIDTH: f32 = 560.0;
const PANEL_DEFAULT_WIDTH: f32 = 360.0;
/// A plugin that animates repaints at about this pace, never faster.
const REPAINT_EVERY: Duration = Duration::from_millis(33);

/// Asks for the next frame when a plugin is animating or requested one. A
/// plugin that draws something static costs no repaints, and a minimized
/// window gets none.
pub(super) fn schedule_repaint(ctx: &egui::Context, plugins: &PluginHost) {
    let wanted = plugins.take_repaint();
    let minimized = ctx.input(|input| input.viewport().minimized == Some(true));
    if wanted && !minimized {
        ctx.request_repaint_after(REPAINT_EVERY);
    }
}

/// Draws every plugin's overlay above the app's content and below dialogs,
/// the update window and toasts. It only paints: it takes no input, so the
/// app underneath stays clickable, and it is skipped while a dialog or the
/// update window is open.
pub fn overlay(app: &mut App, ctx: &egui::Context) {
    if !app.plugins.draws_overlay() || app.dialog.is_some() || app.show_update {
        return;
    }
    let screen = ctx.content_rect();
    let palette = app.palette;
    let art = app.backend.art();
    app.plugins.draw_overlay(|plugin, runtime, now_art| {
        egui::Area::new(Id::new(("plugin-overlay", plugin)))
            .order(Order::Middle)
            .interactable(false)
            .fixed_pos(screen.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                ui.set_max_size(screen.size());
                runtime.draw(
                    Surface::Overlay,
                    Target {
                        ui,
                        palette,
                        art,
                        now_art,
                    },
                )
            })
            .inner
    });
    schedule_repaint(ctx, &app.plugins);
}

/// Draws the plugin panel as the right-hand panel, in the slot Queue, Lyrics
/// and Activity share: opening it closes them and opening one of them
/// closes it.
pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    let others = app.show_queue_panel || app.show_lyrics_panel || app.show_friends_panel;
    if app.plugins.claim_right_slot(others) {
        app.show_queue_panel = false;
        app.show_lyrics_panel = false;
        app.show_friends_panel = false;
    }
    let Some(title) = app.plugins.panel_title() else {
        return;
    };
    let palette = app.palette;
    let ctx = ui.ctx().clone();
    let chosen = match app.plugins.panel_width() {
        width if width > 0.0 => width,
        _ => PANEL_DEFAULT_WIDTH,
    };
    let fit = crate::ui::yielding_panel(
        &ctx,
        PANEL_ID,
        theme::SIDE_PANEL_MIN_WIDTH..=PANEL_MAX_WIDTH,
        chosen,
        ui.available_width() - crate::ui::topbar::least_width(&ctx),
    );
    let panel = egui::Panel::right(PANEL_ID)
        .resizable(true)
        .default_size(chosen)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.panel)
                .inner_margin(Margin::symmetric(12, 12)),
        );
    let art = app.backend.art();
    let plugins = &mut app.plugins;
    let mut close = false;
    let response = panel.show(ui, |ui| {
        let window_controls =
            crate::ui::window_controls_reservation(ui.ctx(), true, false, ui.available_width());
        ui.add_space(window_controls.queue_top);
        egui::Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.add_space(4.0);
                theme::text(ui, title, theme::bold(16.0), palette.text);
            },
            |ui| {
                close =
                    theme::icon_button(ui, Icon::X, 18.0, palette.secondary, palette.text, "Close")
                        .clicked();
            },
        );
        ui.add_space(12.0);
        plugins.draw_panel(|runtime, now_art| {
            runtime.draw(
                Surface::Panel,
                Target {
                    ui,
                    palette,
                    art,
                    now_art,
                },
            )
        });
    });
    if close {
        app.plugins.close_panel();
    }
    let width = response.response.rect.width();
    if (width - chosen).abs() > 1.0 && crate::ui::panel_width_chosen(&ctx, PANEL_ID, &fit) {
        app.plugins.set_panel_width(width);
    }
    schedule_repaint(&ctx, &app.plugins);
}
