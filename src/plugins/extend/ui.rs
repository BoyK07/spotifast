//! Where plugin buttons, menu items, shortcuts and dialogs land in the app.
//! The app's UI code calls these functions and nothing else of this module.

use egui::{
    Align, Align2, Color32, CornerRadius, Event, Frame, Id, Layout, Margin, Sense, Stroke, Vec2,
};

use super::{Answer, ButtonView, Call, DialogKind, MenuTarget, Place};
use crate::app::App;
use crate::theme;
use crate::ui::widgets;

/// Side of a plugin button: the size of the app's own icon buttons.
pub const BUTTON_EDGE: f32 = 30.0;
/// The gap the bars keep between their controls.
const BUTTON_GAP: f32 = 8.0;
const GLYPH_CHARS: usize = 2;
const DIALOG_WIDTH: f32 = 380.0;

/// The room `count` plugin buttons take in a row.
pub fn buttons_width(count: usize) -> f32 {
    count as f32 * (BUTTON_EDGE + BUTTON_GAP)
}

/// The top-bar buttons that fit in `spare` points beyond what the bar keeps
/// for its own controls. Buttons that do not fit are left out, so a narrow
/// window never gets a wider bar for them.
pub fn topbar_buttons(app: &App, spare: f32) -> Vec<ButtonView> {
    let fits = (spare.max(0.0) / (BUTTON_EDGE + BUTTON_GAP)).floor() as usize;
    let mut views = app.plugins.buttons(Place::Topbar);
    views.truncate(fits);
    views
}

pub fn playbar_buttons(app: &App) -> Vec<ButtonView> {
    app.plugins.buttons(Place::Playbar)
}

/// Draws one plugin button and runs its callback when clicked. The button
/// shows its icon, or the first characters of its label without one, and the tooltip and the
/// accessible name name the plugin it belongs to.
pub fn button(ui: &mut egui::Ui, app: &mut App, view: &ButtonView) {
    let palette = app.palette;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(BUTTON_EDGE), Sense::click());
    let accessible = format!("{} ({})", view.label, view.plugin_name);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &accessible)
    });
    if ui.is_rect_visible(rect) {
        let hot = response.hovered() || response.has_focus();
        if hot {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same((BUTTON_EDGE / 2.0) as u8),
                palette.surface_hover,
            );
        }
        let colour = if hot { palette.text } else { palette.secondary };
        match view.icon {
            Some(icon) => theme::paint_icon(ui, icon, rect, 18.0, colour),
            None => {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    view.label.chars().take(GLYPH_CHARS).collect::<String>(),
                    theme::bold(13.0),
                    colour,
                );
            }
        }
    }
    theme::focus_ring(ui, &response);
    let tip = if view.tooltip.is_empty() {
        format!("{}\nPlugin: {}", view.label, view.plugin_name)
    } else {
        format!("{}\nPlugin: {}", view.tooltip, view.plugin_name)
    };
    if response.on_hover_text(tip).clicked() {
        press_button(app, ui.ctx(), view);
    }
}

/// Runs a plugin button's callback after the frame, as a click on it does.
pub fn press_button(app: &mut App, ctx: &egui::Context, view: &ButtonView) {
    queue(
        app,
        ctx,
        Call::Button {
            plugin: view.plugin.clone(),
            index: view.index,
        },
    );
}

/// Adds the plugins' items for `target` to the end of a context menu body,
/// under a separator. Each item names its plugin.
pub fn context_menu(
    ui: &mut fastframe_ui::MenuUi<'_>,
    app: &mut App,
    target: MenuTarget,
    uri: &str,
) {
    let items = app.plugins.menu_items(target);
    if items.is_empty() {
        return;
    }
    let palette = app.palette;
    widgets::menu_separator(ui, &palette);
    for item in items {
        let label = format!("{}  ·  {}", item.label, item.plugin);
        if widgets::menu_item(ui, &palette, None, &label) {
            let ctx = ui.ui().ctx().clone();
            queue(
                app,
                &ctx,
                Call::Menu {
                    plugin: item.plugin.clone(),
                    index: item.index,
                    uri: uri.to_owned(),
                },
            );
        }
    }
}

/// Queues plugin code to run once the frame is drawn, and asks for that
/// frame.
fn queue(app: &mut App, ctx: &egui::Context, call: Call) {
    app.plugins.queue(call);
    ctx.request_repaint();
}

/// Runs the plugin shortcuts. Called at the end of the app's own key
/// handling, so a key the app uses is already gone from the input; the
/// combos the app keeps are also refused when a plugin registers them. Does
/// nothing while a text field has focus, a menu or a dialog is open. The callback runs after the frame.
pub fn handle_keys(app: &mut App, ctx: &egui::Context) {
    if !app.plugins.has_shortcuts()
        || ctx.text_edit_focused()
        || egui::Popup::is_any_open(ctx)
        || app.dialog.is_some()
        || app.plugins.dialog_open()
    {
        return;
    }
    let presses: Vec<_> = ctx.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => Some((*key, modifiers.command, modifiers.alt, modifiers.shift)),
                _ => None,
            })
            .collect()
    });
    for (key, command, alt, shift) in presses {
        let Some((plugin, index)) = app.plugins.find_shortcut(key, command, alt, shift) else {
            continue;
        };
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                !matches!(event, Event::Key { key: k, modifiers, .. }
                    if *k == key
                        && modifiers.command == command
                        && modifiers.alt == alt
                        && modifiers.shift == shift)
            });
        });
        queue(app, ctx, Call::Shortcut { plugin, index });
    }
}

/// Shows the front plugin dialog as a modal. It looks different from the
/// app's own dialogs on purpose: an accent border, a header naming the
/// plugin and its id, a fixed notice, buttons the plugin cannot rename, and
/// no title or button text of the plugin's own. It waits while an app dialog
/// or the update window is open.
pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if app.dialog.is_some() || app.show_update {
        return;
    }
    let Some(view) = app.plugins.dialog() else {
        return;
    };
    let palette = app.palette;
    let frame = Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(2.0, palette.accent))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(20));
    let text_id = Id::unique(("plugin-dialog-text", &view.plugin));
    let mut answer = None;
    let mut turned_off = false;
    let modal = egui::Modal::new(Id::unique(("plugin-dialog", &view.plugin)))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(if palette.dark {
            170
        } else {
            100
        }))
        .show(ctx, |ui| {
            ui.set_width(DIALOG_WIDTH);
            theme::text(ui, "PLUGIN", theme::bold(11.0), palette.accent);
            theme::text(ui, &view.plugin_name, theme::semibold(15.0), palette.text);
            theme::text(
                ui,
                "This message is from the plugin, not from Spotifast.",
                theme::regular(12.0),
                palette.dim,
            );
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&view.text)
                        .font(theme::regular(14.0))
                        .color(palette.text),
                )
                .wrap(),
            );
            let mut text = String::new();
            if view.kind == DialogKind::Input {
                text = ctx
                    .data(|data| data.get_temp::<String>(text_id))
                    .unwrap_or_else(|| view.default.clone());
                ui.add_space(10.0);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .char_limit(super::MAX_INPUT_CHARS)
                        .font(theme::regular(14.0))
                        .desired_width(f32::INFINITY),
                );
                if ctx.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    answer = Some(Answer::Text(text.clone()));
                }
                ui.add_space(4.0);
                theme::text(
                    ui,
                    "Never type a password or other secret here.",
                    theme::regular(12.0),
                    palette.danger,
                );
                ctx.data_mut(|data| data.insert_temp(text_id, text.clone()));
            }
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center),
                |ui| match view.kind {
                    DialogKind::Message => {
                        if theme::pill_button(ui, &palette, "OK", true).clicked() {
                            answer = Some(Answer::Ok);
                        }
                    }
                    DialogKind::Confirm => {
                        if theme::pill_button(ui, &palette, "OK", true).clicked() {
                            answer = Some(Answer::Yes);
                        }
                        if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                            answer = Some(Answer::No);
                        }
                    }
                    DialogKind::Input => {
                        if theme::pill_button(ui, &palette, "OK", true).clicked() {
                            answer = Some(Answer::Text(text.clone()));
                        }
                        if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                            answer = Some(Answer::Cancel);
                        }
                    }
                },
            );
            ui.add_space(8.0);
            let turn_off = egui::Button::new(
                egui::RichText::new("Turn off this plugin")
                    .font(theme::regular(12.0))
                    .color(palette.secondary),
            )
            .frame(false);
            if ui.add(turn_off).clicked() {
                turned_off = true;
            }
        });
    if answer.is_none() && modal.should_close() {
        answer = Some(match view.kind {
            DialogKind::Message => Answer::Ok,
            DialogKind::Confirm => Answer::No,
            DialogKind::Input => Answer::Cancel,
        });
    }
    if turned_off {
        ctx.data_mut(|data| data.remove::<String>(text_id));
        queue(
            app,
            ctx,
            Call::TurnOff {
                plugin: view.plugin,
            },
        );
    } else if let Some(answer) = answer {
        ctx.data_mut(|data| data.remove::<String>(text_id));
        let plugin = view.plugin;
        queue(app, ctx, Call::Answer { plugin, answer });
    }
}
