//! Where plugin drawing lands in the app: the full-window overlay, the
//! right-hand plugin panel, plugin pages and the mini-player window. The app
//! calls these functions and nothing else of the drawing API.

use std::time::Duration;

use egui::{Color32, Frame, Id, Margin, Order, Rect, UiBuilder};

use super::Target;
use crate::app::App;
use crate::plugins::PluginHost;
use crate::theme::{self, Icon};

use super::Surface;

const PANEL_ID: &str = "plugin-panel";
const PANEL_MAX_WIDTH: f32 = 560.0;
const PANEL_DEFAULT_WIDTH: f32 = 360.0;
/// A page follows the song at this pace while it plays; animations ask for
/// their own repaints.
const PLAYING_REPAINT: Duration = Duration::from_millis(250);

/// Asks for the next frame when a plugin is animating or requested one. A
/// plugin that draws something static costs no repaints, and a minimized
/// window gets none.
pub(super) fn schedule_repaint(ctx: &egui::Context, plugins: &PluginHost) {
    if let Some(seconds) = plugins.take_repaint()
        && !minimized(ctx)
    {
        let pacing = super::pacing::Pacing::of(ctx);
        ctx.request_repaint_after(pacing.delay(pacing.round(seconds)));
    }
}

fn minimized(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().minimized == Some(true))
}

/// Draws every plugin's backdrop behind the app's content: on the window's
/// own colour, in the window's root layer before any panel is added to it,
/// so the panels, which show it through their translucent fills, lie on top.
/// It only paints and takes no input.
pub fn backdrop(app: &mut App, ui: &mut egui::Ui) {
    if !app.plugins.draws_backdrop() {
        return;
    }
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let palette = app.palette;
    let art = app.backend.art();
    let [r, g, b, _] = palette.window.to_srgba_unmultiplied();
    ui.painter()
        .rect_filled(screen, 0.0, Color32::from_rgb(r, g, b));
    app.plugins.draw_backdrop(|_, runtime, now_art| {
        // A child draws on the root layer without taking room from the panels.
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(screen)
                .sense(egui::Sense::empty()),
        );
        child.set_clip_rect(screen);
        runtime.draw(
            Surface::Backdrop,
            Target {
                ui: &mut child,
                palette,
                art,
                now_art,
                skin: None,
            },
        )
    });
    schedule_repaint(&ctx, &app.plugins);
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
        egui::Area::new(Id::unique(("plugin-overlay", plugin)))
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
                        skin: None,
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
        // The app closes the others on its next tick; the panel shows then.
        ui.ctx().request_repaint();
        return;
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
        ui,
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
                    skin: None,
                },
            )
        });
    });
    if close {
        app.plugins.close_panel();
    }
    let width = response.response.rect.width();
    if (width - chosen).abs() > 1.0 && crate::ui::panel_width_chosen(ui, PANEL_ID, &fit) {
        app.plugins.set_panel_width(width);
    }
    schedule_repaint(&ctx, &app.plugins);
}

/// Draws a plugin's page into the central panel.
pub fn page(app: &mut App, ui: &mut egui::Ui, plugin: &str) {
    if !app.plugins.has_page(plugin) {
        // The tick drops the page from the history and moves on.
        ui.ctx().request_repaint();
        return;
    }
    let palette = app.palette;
    let art = app.backend.art();
    app.plugins.draw_surface(plugin, |runtime, now_art| {
        runtime.draw(
            Surface::Page,
            Target {
                ui,
                palette,
                art,
                now_art,
                skin: None,
            },
        )
    });
    let ctx = ui.ctx().clone();
    schedule_repaint(&ctx, &app.plugins);
    if app.now_playing().is_some_and(|now| now.playing) && !minimized(&ctx) {
        ctx.request_repaint_after(PLAYING_REPAINT);
    }
}

/// Draws one plugin's mini-player window into `rect`: on the panel colour,
/// or, when the caller framed it in the classic skin, on the skin's playlist
/// background with the skin's colours handed to the plugin.
pub fn mini_window(
    app: &mut App,
    ui: &mut egui::Ui,
    plugin: &str,
    rect: Rect,
    skin: Option<super::MiniSkin>,
) {
    let palette = app.palette;
    let art = app.backend.art();
    let ground = skin.map_or(palette.panel, |skin| skin.background);
    ui.painter().rect_filled(rect, 0.0, ground);
    app.plugins.draw_surface(plugin, |runtime, now_art| {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            runtime.draw(
                Surface::Mini,
                Target {
                    ui,
                    palette,
                    art,
                    now_art,
                    skin,
                },
            )
        })
        .inner
    });
}

/// After the mini-player windows are drawn: asks for the frames they want.
pub fn mini_windows_drawn(app: &App, ctx: &egui::Context) {
    schedule_repaint(ctx, &app.plugins);
}
