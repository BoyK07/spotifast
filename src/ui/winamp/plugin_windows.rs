//! Plugins' windows in the mini player, stacked under the skin's own. A
//! window that asks for the skin's frame gets Winamp's generic window from
//! `gen.bmp` around it, titled in the skin's letters as Winamp titled the
//! windows of its plugins, and is drawn on the skin's playlist colours.

use egui::{Color32, Sense};

use crate::app::App;
use crate::skin::layout::{self, Area};
use crate::skin::{Sheet, generic};

use super::View;

/// Every open plugin window, top to bottom from the view's origin.
pub(super) fn show(app: &mut App, view: &mut View, focused: bool) {
    let width = layout::WINDOW_WIDTH;
    let mut top = 0;
    for (plugin, height) in app.plugins.mini_windows() {
        let at = Area::new(0, top, width, height);
        top += height;
        match app.plugins.mini_frame(&plugin) {
            Some(title) => framed(app, view, &plugin, at, &title, focused),
            None => {
                let rect = view.rect(at);
                crate::plugins::mini_window(app, view.ui, &plugin, rect, None);
            }
        }
    }
    let ctx = view.ui.ctx().clone();
    crate::plugins::mini_windows_drawn(app, &ctx);
}

/// One window in the skin's frame. The title bar moves the player and its
/// close button closes the window, as the plugin's own `close()` would.
fn framed(app: &mut App, view: &mut View, plugin: &str, at: Area, title: &str, focused: bool) {
    let skin = view.skin;
    let style = &skin.playlist;
    let colour = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    let shift = |area: Area| Area::new(area.x, at.y + area.y, area.width, area.height);

    let letters = generic::letters(skin.sheet(Sheet::Gen), focused);
    let title_width = generic::title_width(&letters, title);
    for (sprite, x, y) in generic::strip_frame(at.width, at.height, title_width, focused) {
        view.sprite_at(sprite, x, at.y + y);
    }
    for (sprite, x, y) in generic::title(&letters, title, at.width) {
        view.sprite_at(sprite, x, at.y + y);
    }

    let bar = shift(Area::new(0, 0, at.width, generic::TOP_HEIGHT));
    // Click and drag, as the skin's other title bars: a drag-only bar would
    // start moving the player on a press of the close button above it.
    let drag = view.interact(
        bar,
        &format!("plugin-window-title-{plugin}"),
        Sense::click_and_drag(),
    );
    if drag.drag_started_by(egui::PointerButton::Primary) {
        view.ui
            .ctx()
            .send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    let close_area = shift(generic::close_button(at.width));
    let close = view.interact(
        close_area,
        &format!("plugin-window-close-{plugin}"),
        Sense::click(),
    );
    if close.is_pointer_button_down_on() {
        view.sprite(generic::CLOSE_PRESSED, close_area);
    }
    if close.clicked() {
        app.plugins.close_mini(plugin);
    }

    let ctx = view.ui.ctx().clone();
    let look = crate::plugins::MiniSkin {
        text: colour(style.normal),
        current: colour(style.current),
        background: colour(style.normal_background),
        selected: colour(style.selected_background),
        font: crate::theme::skin_font(&ctx),
    };
    let inside = generic::strip_inside(at.width, at.height);
    let rect = view.rect(shift(inside));
    crate::plugins::mini_window(app, view.ui, plugin, rect, Some(look));
}
