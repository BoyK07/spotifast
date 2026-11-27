//! The Plugins page: every plugin, installed or in the catalog, as cards or
//! rows, and a detail view for one of them.

use egui::{
    Align, Color32, CornerRadius, Id, Layout, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, UiBuilder, pos2, vec2,
};
use serde_json::Value;

use crate::app::App;
use crate::i18n::Locale;
use crate::theme::{self, Icon, Palette};
use crate::ui::settings::{row_matches, section, setting_slider};
use crate::ui::widgets;

use super::host::{Chip, Listed, Origin};
use super::icons::Shown;
use super::{Approval, CatalogStatus, Request, Setting, SettingKind};

const TITLE: &str = "Plugins";
const OPEN_FOLDER: &str = "Open plugins folder";
const RELOAD_ALL: &str = "Reload all";
const RELOAD: &str = "Reload";
const REFRESH: &str = "Refresh";
const INSTALL: &str = "Install";
const INSTALLING: &str = "Installing...";
const UPDATE: &str = "Update";
const UNINSTALL: &str = "Uninstall";
const CONFIRM_UNINSTALL: &str = "Yes, uninstall";
const CANCEL: &str = "Cancel";
const ALLOW: &str = "Allow";
const DENY: &str = "Deny";
const REVOKE: &str = "Revoke";
const BACK: &str = "Back";
const SEARCH_HINT: &str = "Search plugins";

/// The narrowest a card may be before a column goes.
const MIN_CARD_WIDTH: f32 = 270.0;
const GAP: f32 = 12.0;
const CARD_PAD: f32 = 14.0;
const CARD_ICON: f32 = 52.0;
const CARD_ACTION_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 62.0;
const ROW_ICON: f32 = 40.0;
const ROUNDING: u8 = 10;
/// The page never gets wider than this, like the settings sections.
const MAX_WIDTH: f32 = 1100.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    All,
    Installed,
    Catalog,
    Updates,
}

/// What the page remembers between frames (not between runs).
#[derive(Clone, Default)]
struct PageState {
    query: String,
    tab: Tab,
    /// The plugin whose detail view is open.
    selected: Option<String>,
    /// The plugin whose uninstall waits for the owner's confirmation.
    confirm: Option<String>,
    /// The pass of the last frame that drew the page.
    last_pass: u64,
}

fn state_id() -> Id {
    Id::new("plugins-page-state")
}

/// Whether `item` shows under `tab` for the search text `needle`.
pub(super) fn visible(item: &Listed, tab: Tab, needle: &str) -> bool {
    let in_tab = match tab {
        Tab::All => true,
        Tab::Installed => item.installed,
        Tab::Catalog => item.in_catalog,
        Tab::Updates => item.update.is_some(),
    };
    in_tab
        && row_matches(
            needle,
            &item.name,
            &format!("{} {} {}", item.author, item.description, item.id),
        )
}

/// Up to two capital letters from the first words of `name`.
pub(super) fn initials(name: &str) -> String {
    let letters: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

/// The same colour for the same id on every machine and run.
pub(super) fn tile_color(id: &str) -> Color32 {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let hue = (hash % 360) as f32 / 360.0;
    Color32::from(egui::ecolor::Hsva::new(hue, 0.55, 0.56, 1.0))
}

fn version_line(item: &Listed) -> String {
    match (item.author.is_empty(), item.version.is_empty()) {
        (true, true) => String::new(),
        (false, true) => item.author.clone(),
        (true, false) => format!("v{}", item.version),
        (false, false) => format!("{} \u{b7} v{}", item.author, item.version),
    }
}

fn chip_label(chip: Chip) -> &'static str {
    match chip {
        Chip::On => "On",
        Chip::Off => "Off",
        Chip::Error => "Error",
        Chip::Update => "Update available",
        Chip::NotInstalled => "Not installed",
    }
}

fn origin_label(item: &Listed) -> &'static str {
    match item.origin {
        Some(Origin::Catalog) => "Plugin catalog",
        Some(Origin::Starter) => "Shipped with Spotifast",
        Some(Origin::Local) => "Your plugins folder",
        None => "Plugin catalog (not installed)",
    }
}

fn catalog_line(status: &CatalogStatus) -> Option<String> {
    match status {
        CatalogStatus::Idle | CatalogStatus::Loading => Some("Loading the catalog...".to_owned()),
        CatalogStatus::Failed(error) => Some(format!(
            "The catalog is not available: {error}. Installed plugins are still listed."
        )),
        CatalogStatus::Ready => None,
    }
}

/// Draws the Plugins page into the central panel.
pub fn plugins_page(app: &mut App, ui: &mut Ui) {
    app.plugins.want_catalog();
    let mut state: PageState = ui
        .data(|data| data.get_temp(state_id()))
        .unwrap_or_default();
    let items = app.plugins.listing();
    // The page was not drawn for a while (the person went elsewhere):
    // coming back shows the list again.
    let pass = ui.ctx().cumulative_pass_nr();
    if pass > state.last_pass + 3 {
        state.selected = None;
        state.confirm = None;
    }
    state.last_pass = pass;
    if state
        .selected
        .as_ref()
        .is_some_and(|id| !items.iter().any(|item| &item.id == id))
    {
        state.selected = None;
        state.confirm = None;
    }
    let mut requests = Vec::new();
    ui.scope(|ui| {
        ui.set_max_width(MAX_WIDTH);
        match state.selected.clone() {
            Some(id) => {
                if let Some(item) = items.iter().find(|item| item.id == id) {
                    detail(app, ui, item, &mut state, &mut requests);
                }
            }
            None => browse(app, ui, &items, &mut state, &mut requests),
        }
    });
    ui.data_mut(|data| data.insert_temp(state_id(), state));
    if !requests.is_empty() {
        ui.ctx().request_repaint();
    }
    for request in requests {
        app.plugins.request(request);
    }
}

#[cfg(test)]
pub(super) fn set_query(ctx: &egui::Context, query: &str) {
    let mut state: PageState = ctx
        .data(|data| data.get_temp(state_id()))
        .unwrap_or_default();
    query.clone_into(&mut state.query);
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

#[cfg(test)]
pub(super) fn set_tab(ctx: &egui::Context, tab: Tab) {
    let mut state: PageState = ctx
        .data(|data| data.get_temp(state_id()))
        .unwrap_or_default();
    state.tab = tab;
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

fn browse(
    app: &mut App,
    ui: &mut Ui,
    items: &[Listed],
    state: &mut PageState,
    requests: &mut Vec<Request>,
) {
    let palette = app.palette;
    let locale = app.locale;
    ui.add_space(8.0);
    header(app, ui, &palette, requests);
    ui.add_space(14.0);

    let grid = app.plugins.grid_view();
    let mut chosen_grid = grid;
    ui.horizontal(|ui| {
        let id = Id::new("plugins-search");
        widgets::search_field(
            ui,
            &palette,
            locale,
            id,
            &mut state.query,
            SEARCH_HINT,
            ui.available_width().min(320.0),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (icon, tip, is_grid) in [
                (Icon::LayoutList, "List view", false),
                (Icon::LayoutGrid, "Grid view", true),
            ] {
                let active = grid == is_grid;
                let color = if active { palette.text } else { palette.dim };
                if theme::icon_button(ui, icon, 18.0, color, palette.text, tip).clicked() {
                    chosen_grid = is_grid;
                }
            }
        });
    });
    if chosen_grid != grid {
        app.plugins.set_grid_view(chosen_grid);
    }
    ui.add_space(8.0);
    let updates = items.iter().filter(|item| item.update.is_some()).count();
    let updates_label = if updates == 0 {
        "Updates".to_owned()
    } else {
        format!("Updates ({updates})")
    };
    let tabs = [
        (Tab::All, "All"),
        (Tab::Installed, "Installed"),
        (Tab::Catalog, "Catalog"),
        (Tab::Updates, updates_label.as_str()),
    ];
    if let Some(tab) = widgets::chips(ui, &palette, &tabs, state.tab) {
        state.tab = tab;
    }
    if let Some(line) = catalog_line(app.plugins.catalog().status()) {
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(line)
                    .font(theme::regular(13.0))
                    .color(palette.secondary),
            )
            .wrap(),
        );
    }
    ui.add_space(14.0);

    let shown: Vec<&Listed> = items
        .iter()
        .filter(|item| visible(item, state.tab, &state.query))
        .collect();
    if shown.is_empty() {
        empty(app, ui, &palette, items.len(), state);
        return;
    }
    let opened = if grid {
        cards(app, ui, &palette, &shown, requests)
    } else {
        rows(app, ui, &palette, &shown, requests)
    };
    if let Some(id) = opened {
        state.selected = Some(id);
        state.confirm = None;
        ui.ctx().request_repaint();
    }
}

fn header(app: &App, ui: &mut Ui, palette: &Palette, requests: &mut Vec<Request>) {
    let loading = matches!(
        app.plugins.catalog().status(),
        CatalogStatus::Loading | CatalogStatus::Idle
    );
    let mut buttons = |ui: &mut Ui, labels: [(Icon, &str); 3]| {
        for (icon, label) in labels {
            ui.add_enabled_ui(label != REFRESH || !loading, |ui| {
                if theme::soft_button(ui, palette, Some(icon), label, false).clicked() {
                    requests.push(match label {
                        REFRESH => Request::RefreshCatalog,
                        RELOAD_ALL => Request::ReloadAll,
                        _ => Request::OpenFolder,
                    });
                }
            });
        }
    };
    let actions = [
        (Icon::Refresh, REFRESH),
        (Icon::Refresh, RELOAD_ALL),
        (Icon::ExternalLink, OPEN_FOLDER),
    ];
    if ui.available_width() >= 640.0 {
        ui.horizontal(|ui| {
            theme::text(ui, TITLE, theme::bold(28.0), palette.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let [refresh, reload, folder] = actions;
                buttons(ui, [folder, reload, refresh]);
            });
        });
    } else {
        theme::text(ui, TITLE, theme::bold(28.0), palette.text);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            buttons(ui, actions);
        });
    }
}

fn empty(app: &App, ui: &mut Ui, palette: &Palette, total: usize, state: &PageState) {
    let searching = !state.query.trim().is_empty();
    let catalog_down = matches!(app.plugins.catalog().status(), CatalogStatus::Failed(_));
    let (title, body) = if searching {
        (
            format!("No plugins match \u{201c}{}\u{201d}", state.query.trim()),
            "Try fewer words, or check the spelling.",
        )
    } else if total == 0 {
        (
            "No plugins yet".to_owned(),
            "Add a plugin folder to the plugins folder, or install one from the catalog.",
        )
    } else {
        match state.tab {
            Tab::Installed => (
                "No installed plugins".to_owned(),
                "Install one from the catalog, or add a folder to the plugins folder.",
            ),
            Tab::Catalog if catalog_down => (
                "The catalog is not available".to_owned(),
                "Check your connection and press Refresh.",
            ),
            Tab::Catalog => (
                "Nothing in the catalog".to_owned(),
                "The catalog lists no plugins right now.",
            ),
            Tab::Updates => (
                "Everything is up to date".to_owned(),
                "Updates for plugins from the catalog show up here.",
            ),
            Tab::All => (
                "No plugins".to_owned(),
                "Add a plugin folder to the plugins folder.",
            ),
        }
    };
    widgets::empty_state(ui, palette, Icon::LayoutGrid, &title, body);
}

/// A square icon in `rect`: the plugin's picture, or its initials on a
/// colour taken from its id.
fn paint_tile(app: &mut App, ui: &Ui, palette: &Palette, item: &Listed, rect: Rect) {
    let radius = CornerRadius::same((rect.width() * 0.22).round().clamp(4.0, 24.0) as u8);
    match app.plugins.icon(item) {
        Shown::Ready(icon, load) => {
            let texture = texture(ui.ctx(), &item.id, load, &icon);
            egui::Image::from_texture((texture.id(), rect.size()))
                .corner_radius(radius)
                .paint_at(ui, rect);
            return;
        }
        Shown::Pending => ui
            .ctx()
            .request_repaint_after(std::time::Duration::from_millis(60)),
        Shown::Missing => {}
    }
    let fill = tile_color(&item.id);
    ui.painter().rect_filled(rect, radius, fill);
    let galley = ui.painter().layout_no_wrap(
        initials(&item.name),
        theme::bold(rect.width() * 0.38),
        Color32::WHITE,
    );
    let at = rect.center() - galley.size() / 2.0;
    ui.painter().galley(at, galley, Color32::WHITE);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, palette.outline.gamma_multiply(0.5)),
        StrokeKind::Inside,
    );
}

/// The texture of an icon, uploaded once per load.
fn texture(ctx: &egui::Context, id: &str, load: u64, icon: &super::icons::Icon) -> TextureHandle {
    let key = Id::new(("plugin-icon-texture", id));
    if let Some((cached, handle)) = ctx.data(|data| data.get_temp::<(u64, TextureHandle)>(key))
        && cached == load
    {
        return handle;
    }
    let image = egui::ColorImage::from_rgba_unmultiplied(icon.size, &icon.rgba);
    let handle = ctx.load_texture(format!("plugin-icon-{id}"), image, TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(key, (load, handle.clone())));
    handle
}

/// The state chip; it can be read by screen readers.
fn chip(ui: &mut Ui, palette: &Palette, kind: Chip) -> egui::Response {
    let label = chip_label(kind);
    let color = match kind {
        Chip::On => palette.accent,
        Chip::Off | Chip::NotInstalled => palette.secondary,
        Chip::Error => palette.danger,
        Chip::Update => palette.warning,
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::medium(11.5), color);
    let size = galley.size() + vec2(16.0, 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label.to_owned()));
    if ui.is_rect_visible(rect) {
        let fill = match kind {
            Chip::Off | Chip::NotInstalled => palette.surface_hover,
            _ => color.gamma_multiply(0.16),
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

/// The one action of a card or row: the switch of an installed plugin, Update
/// when a newer one is offered, Install for one that is not installed.
fn action(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    if item.installed && item.update.is_none() {
        switch(ui, palette, item, requests);
    } else {
        pill(ui, palette, item, requests);
    }
}

fn switch(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    let mut on = item.enabled;
    if widgets::switch(ui, palette, &item.name, &mut on).changed() {
        requests.push(Request::Enable(item.id.clone(), on));
    }
}

/// Install, or Update when a newer version is offered.
fn pill(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    if !item.installed {
        let label = if item.installing { INSTALLING } else { INSTALL };
        ui.add_enabled_ui(!item.installing, |ui| {
            if theme::pill_button(ui, palette, label, true).clicked() {
                requests.push(Request::Install(item.id.clone()));
            }
        });
    } else if item.update.is_some() {
        let label = if item.installing { INSTALLING } else { UPDATE };
        ui.add_enabled_ui(!item.installing, |ui| {
            if theme::pill_button(ui, palette, label, true).clicked() {
                requests.push(Request::Install(item.id.clone()));
            }
        });
    }
}

/// How the cards fit a width: columns, and the width each gets.
fn fit(width: f32) -> (usize, f32) {
    let columns = (((width + GAP) / (MIN_CARD_WIDTH + GAP)).floor() as usize).max(1);
    let card = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).max(1.0);
    (columns, card)
}

fn card_height(ui: &Ui) -> f32 {
    let description = ui.fonts_mut(|fonts| fonts.row_height(&theme::regular(13.0)));
    CARD_PAD + CARD_ICON + 12.0 + 2.0 * description + 12.0 + CARD_ACTION_HEIGHT + CARD_PAD
}

fn card_surface(ui: &Ui, palette: &Palette, rect: Rect, hovered: bool) {
    let fill = if hovered {
        palette.surface_hover
    } else {
        palette
            .surface
            .gamma_multiply(if palette.dark { 0.7 } else { 1.0 })
    };
    let rounding = CornerRadius::same(ROUNDING);
    ui.painter().rect_filled(rect, rounding, fill);
    ui.painter().rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0, palette.outline),
        StrokeKind::Inside,
    );
}

/// Draws the cards; returns the plugin whose card was clicked.
fn cards(
    app: &mut App,
    ui: &mut Ui,
    palette: &Palette,
    shown: &[&Listed],
    requests: &mut Vec<Request>,
) -> Option<String> {
    let (columns, width) = fit(ui.available_width());
    let height = card_height(ui);
    let rows = shown.len().div_ceil(columns);
    let total = vec2(
        ui.available_width(),
        rows as f32 * height + rows.saturating_sub(1) as f32 * GAP,
    );
    let (area, _) = ui.allocate_exact_size(total, Sense::hover());
    let mut opened = None;
    for (index, item) in shown.iter().enumerate() {
        let (row, column) = (index / columns, index % columns);
        let origin = area.min + vec2(column as f32 * (width + GAP), row as f32 * (height + GAP));
        let rect = Rect::from_min_size(origin, vec2(width, height));
        let response = ui.interact(
            rect,
            ui.id().with(("plugin-card", &item.id)),
            Sense::click(),
        );
        let label = format!("{}, {}", item.name, version_line(item));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label.clone())
        });
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if response.clicked() {
            opened = Some(item.id.clone());
        }
        if !ui.is_rect_visible(rect) {
            continue;
        }
        card_surface(ui, palette, rect, response.hovered());
        let tile = Rect::from_min_size(
            rect.min + vec2(CARD_PAD, CARD_PAD),
            vec2(CARD_ICON, CARD_ICON),
        );
        paint_tile(app, ui, palette, item, tile);
        let text_left = tile.right() + 12.0;
        let text_width = (rect.right() - CARD_PAD - text_left).max(1.0);
        let name = widgets::ellipsized(
            ui,
            &item.name,
            theme::semibold(15.0),
            palette.text,
            text_width,
            1,
        );
        let meta = widgets::ellipsized(
            ui,
            &version_line(item),
            theme::regular(12.5),
            palette.secondary,
            text_width,
            1,
        );
        let block = name.size().y + 2.0 + meta.size().y;
        let top = tile.center().y - block / 2.0;
        let name_bottom = top + name.size().y;
        ui.painter()
            .galley(pos2(text_left, top), name, palette.text);
        ui.painter()
            .galley(pos2(text_left, name_bottom + 2.0), meta, palette.secondary);
        let description = widgets::ellipsized(
            ui,
            &item.description,
            theme::regular(13.0),
            palette.secondary,
            rect.width() - 2.0 * CARD_PAD,
            2,
        );
        ui.painter().galley(
            pos2(rect.left() + CARD_PAD, tile.bottom() + 12.0),
            description,
            palette.secondary,
        );
        let bottom = Rect::from_min_max(
            pos2(
                rect.left() + CARD_PAD,
                rect.bottom() - CARD_PAD - CARD_ACTION_HEIGHT,
            ),
            pos2(rect.right() - CARD_PAD, rect.bottom() - CARD_PAD),
        );
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(bottom)
                .layout(Layout::left_to_right(Align::Center)),
        );
        chip(&mut left, palette, item.chip());
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(bottom)
                .layout(Layout::right_to_left(Align::Center)),
        );
        action(&mut right, palette, item, requests);
        theme::focus_ring(ui, &response);
    }
    opened
}

/// Draws the list view; returns the plugin whose row was clicked.
fn rows(
    app: &mut App,
    ui: &mut Ui,
    palette: &Palette,
    shown: &[&Listed],
    requests: &mut Vec<Request>,
) -> Option<String> {
    const PAD: f32 = 10.0;
    const ACTION_WIDTH: f32 = 104.0;
    const CHIP_WIDTH: f32 = 116.0;
    let width = ui.available_width();
    let total = vec2(
        width,
        shown.len() as f32 * ROW_HEIGHT + shown.len().saturating_sub(1) as f32 * 6.0,
    );
    let (area, _) = ui.allocate_exact_size(total, Sense::hover());
    let text_start = PAD + ROW_ICON + 12.0;
    let rest = (width - text_start - PAD - ACTION_WIDTH - CHIP_WIDTH - 24.0).max(0.0);
    let name_width = (rest * 0.3).clamp(100.0, 220.0).min(rest);
    let meta_width = (rest * 0.22)
        .clamp(80.0, 170.0)
        .min((rest - name_width).max(0.0));
    let description_width = rest - name_width - meta_width - 16.0;
    let mut opened = None;
    for (index, item) in shown.iter().enumerate() {
        let top = area.top() + index as f32 * (ROW_HEIGHT + 6.0);
        let rect = Rect::from_min_size(pos2(area.left(), top), vec2(width, ROW_HEIGHT));
        let response = ui.interact(rect, ui.id().with(("plugin-row", &item.id)), Sense::click());
        let label = format!("{}, {}", item.name, version_line(item));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label.clone())
        });
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if response.clicked() {
            opened = Some(item.id.clone());
        }
        if !ui.is_rect_visible(rect) {
            continue;
        }
        card_surface(ui, palette, rect, response.hovered());
        let tile = Rect::from_center_size(
            pos2(rect.left() + PAD + ROW_ICON / 2.0, rect.center().y),
            vec2(ROW_ICON, ROW_ICON),
        );
        paint_tile(app, ui, palette, item, tile);
        let mut x = rect.left() + text_start;
        let mut cell = |ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32| {
            let galley = widgets::ellipsized(ui, text, font, color, width, 1);
            let at = pos2(x, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, color);
            x += width + 8.0;
        };
        cell(
            ui,
            &item.name,
            theme::semibold(14.0),
            palette.text,
            name_width,
        );
        cell(
            ui,
            &version_line(item),
            theme::regular(12.5),
            palette.secondary,
            meta_width,
        );
        if description_width >= 60.0 {
            cell(
                ui,
                &item.description,
                theme::regular(12.5),
                palette.secondary,
                description_width,
            );
        }
        let chip_area = Rect::from_min_size(
            pos2(
                rect.right() - PAD - ACTION_WIDTH - 12.0 - CHIP_WIDTH,
                rect.top(),
            ),
            vec2(CHIP_WIDTH, ROW_HEIGHT),
        );
        let mut chip_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(chip_area)
                .layout(Layout::right_to_left(Align::Center)),
        );
        chip(&mut chip_ui, palette, item.chip());
        let action_area = Rect::from_min_max(
            pos2(rect.right() - PAD - ACTION_WIDTH, rect.top()),
            pos2(rect.right() - PAD, rect.bottom()),
        );
        let mut action_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(action_area)
                .layout(Layout::right_to_left(Align::Center)),
        );
        action(&mut action_ui, palette, item, requests);
        theme::focus_ring(ui, &response);
    }
    opened
}

/// One label and value line of the About section.
fn fact(ui: &mut Ui, palette: &Palette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(96.0, 20.0),
            egui::Label::new(
                egui::RichText::new(label)
                    .font(theme::medium(13.5))
                    .color(palette.secondary),
            ),
        );
        ui.add(
            egui::Label::new(
                egui::RichText::new(value)
                    .font(theme::regular(13.5))
                    .color(palette.text),
            )
            .wrap(),
        );
    });
    ui.add_space(4.0);
}

fn detail(
    app: &mut App,
    ui: &mut Ui,
    item: &Listed,
    state: &mut PageState,
    requests: &mut Vec<Request>,
) {
    let palette = app.palette;
    let locale = app.locale;
    ui.add_space(8.0);
    if theme::soft_button(ui, &palette, Some(Icon::ArrowLeft), BACK, false).clicked() {
        state.selected = None;
        state.confirm = None;
        ui.ctx().request_repaint();
        return;
    }
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::hover());
        paint_tile(app, ui, &palette, item, tile);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            theme::text(ui, &item.name, theme::bold(26.0), palette.text);
            let meta = version_line(item);
            if !meta.is_empty() {
                theme::text(ui, &meta, theme::regular(14.0), palette.secondary);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                chip(ui, &palette, item.chip());
                ui.add_space(4.0);
                if item.installed {
                    switch(ui, &palette, item, requests);
                }
                if !item.installed || item.update.is_some() {
                    pill(ui, &palette, item, requests);
                }
            });
        });
    });
    ui.add_space(6.0);

    section(ui, &palette, "About", |ui| {
        if !item.description.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&item.description)
                        .font(theme::regular(14.0))
                        .color(palette.text),
                )
                .wrap(),
            );
            ui.add_space(10.0);
        }
        fact(ui, &palette, "Version", &item.version);
        if let Some(update) = &item.update {
            fact(
                ui,
                &palette,
                "Available",
                &format!("v{} from the catalog", update.version),
            );
        }
        if !item.author.is_empty() {
            fact(ui, &palette, "Author", &item.author);
        }
        fact(ui, &palette, "ID", &item.id);
        fact(ui, &palette, "Source", origin_label(item));
        ui.add_space(6.0);
    });

    if let Some(error) = &item.error {
        section(ui, &palette, "Problem", |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("Failed: {error}"))
                        .font(theme::regular(13.5))
                        .color(palette.danger),
                )
                .wrap(),
            );
            ui.add_space(10.0);
        });
    }
    if !item.installed {
        return;
    }

    let approval = app.plugins.network_approval(&item.id);
    let asks = match approval {
        Approval::NotNeeded => false,
        Approval::Pending => item.enabled,
        Approval::Granted | Approval::Denied => true,
    };
    if asks {
        let hosts = app.plugins.declared_hosts(&item.id).join(", ");
        section(ui, &palette, "Permissions", |ui| {
            network_row(ui, &palette, item, &hosts, approval, requests);
        });
    }

    let settings = app.plugins.setting_values(&item.id);
    if !settings.is_empty() {
        section(ui, &palette, "Settings", |ui| {
            for (setting, value) in &settings {
                let mut changed = None;
                widgets::setting_row(ui, &palette, &setting.label, &setting.description, |ui| {
                    changed = setting_control(ui, &palette, locale, &item.id, setting, value);
                });
                if let Some(value) = changed {
                    requests.push(Request::Setting {
                        id: item.id.clone(),
                        key: setting.key.clone(),
                        value,
                    });
                }
            }
        });
    }

    section(ui, &palette, "Manage", |ui| {
        widgets::setting_row(
            ui,
            &palette,
            RELOAD,
            "Read the plugin's files again and start it.",
            |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::Refresh), RELOAD, false).clicked() {
                    requests.push(Request::Reload(item.id.clone()));
                }
            },
        );
        if let Some(update) = &item.update {
            let label = format!("Update to {}", update.version);
            widgets::setting_row(
                ui,
                &palette,
                "Update",
                "Replace this plugin with the catalog's newer version.",
                |ui| {
                    ui.add_enabled_ui(!item.installing, |ui| {
                        if theme::soft_button(ui, &palette, Some(Icon::Refresh), &label, false)
                            .clicked()
                        {
                            requests.push(Request::Install(item.id.clone()));
                        }
                    });
                },
            );
        }
        let confirming = state.confirm.as_deref() == Some(item.id.as_str());
        if confirming {
            widgets::setting_row(
                ui,
                &palette,
                &format!("Delete {}?", item.name),
                "This deletes the plugin's folder from the plugins folder. It cannot be undone.",
                |ui| {
                    if theme::soft_button(ui, &palette, Some(Icon::Trash), CONFIRM_UNINSTALL, false)
                        .clicked()
                    {
                        requests.push(Request::Uninstall(item.id.clone()));
                        state.selected = None;
                        state.confirm = None;
                    }
                    if theme::soft_button(ui, &palette, None, CANCEL, false).clicked() {
                        state.confirm = None;
                    }
                },
            );
        } else {
            widgets::setting_row(
                ui,
                &palette,
                UNINSTALL,
                "Delete this plugin's folder.",
                |ui| {
                    ui.add_enabled_ui(!item.installing, |ui| {
                        if theme::soft_button(ui, &palette, Some(Icon::Trash), UNINSTALL, false)
                            .clicked()
                        {
                            state.confirm = Some(item.id.clone());
                        }
                    });
                },
            );
        }
    });
}

/// The network permission a plugin asks for: a prompt while undecided, then
/// the decision with a way to change it.
fn network_row(
    ui: &mut Ui,
    palette: &Palette,
    item: &Listed,
    hosts: &str,
    approval: Approval,
    requests: &mut Vec<Request>,
) {
    let (title, buttons): (String, &[(&str, bool)]) = match approval {
        Approval::NotNeeded => return,
        Approval::Pending => (
            format!("Network access requested: {hosts}"),
            &[(ALLOW, true), (DENY, false)],
        ),
        Approval::Granted => (
            format!("Network access allowed: {hosts}"),
            &[(REVOKE, false)],
        ),
        Approval::Denied => (format!("Network access denied: {hosts}"), &[(ALLOW, true)]),
    };
    widgets::setting_row(ui, palette, &title, "", |ui| {
        for (label, grant) in buttons {
            if theme::soft_button(ui, palette, None, label, false).clicked() {
                requests.push(Request::Network(item.id.clone(), *grant));
            }
        }
    });
}

/// The control for one setting; returns the value the owner just chose.
fn setting_control(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    plugin: &str,
    setting: &Setting,
    value: &Value,
) -> Option<Value> {
    let edit_id = Id::new(("plugin-setting", plugin, setting.key.as_str()));
    match &setting.kind {
        SettingKind::Bool => {
            let mut on = value.as_bool().unwrap_or(false);
            widgets::switch(ui, palette, &setting.label, &mut on)
                .changed()
                .then_some(Value::Bool(on))
        }
        SettingKind::Number { min, max, step } => {
            let mut number = value.as_f64().unwrap_or(*min);
            let response = setting_slider(
                ui,
                palette,
                &mut number,
                *min..=*max,
                |slider| match step {
                    Some(step) => slider.step_by(*step),
                    None => slider,
                },
                |drag| drag,
            );
            response.changed().then(|| Value::from(number))
        }
        SettingKind::Text => {
            edit_text(ui, locale, edit_id, value.as_str().unwrap_or("")).map(Value::String)
        }
        SettingKind::Choice(choices) => {
            let current = value.as_str().unwrap_or("");
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                for choice in choices {
                    let selected = choice == current;
                    if ui.selectable_label(selected, choice).clicked() && !selected {
                        chosen = Some(Value::String(choice.clone()));
                    }
                }
            });
            chosen
        }
        SettingKind::Color => {
            let current = value.as_str().unwrap_or("");
            let edited = edit_text(ui, locale, edit_id, current).map(Value::String);
            let shown = edited.as_ref().and_then(Value::as_str).unwrap_or(current);
            if let Some(color) = parse_color(shown) {
                let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                ui.painter().rect_filled(rect, 6.0, color);
            }
            edited
        }
    }
}

/// A single-line field that keeps what is being typed until it loses focus,
/// so half-typed text the plugin would refuse does not snap back.
fn edit_text(ui: &mut Ui, locale: Locale, id: Id, current: &str) -> Option<String> {
    let mut text = ui
        .data(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| current.to_owned());
    let response = widgets::text_edit(
        ui,
        locale,
        egui::TextEdit::singleline(&mut text)
            .id(id.with("field"))
            .font(theme::regular(14.0))
            .desired_width(200.0),
    );
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(id, text.clone()));
    } else {
        ui.data_mut(|data| data.remove_temp::<String>(id));
    }
    response.changed().then_some(text)
}

fn parse_color(text: &str) -> Option<Color32> {
    let digits = text.strip_prefix('#')?;
    let byte = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok();
    match digits.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            byte(6)?,
        )),
        _ => None,
    }
}
