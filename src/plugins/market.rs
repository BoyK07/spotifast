//! The Plugins page: every plugin, installed or in the catalog, as cards or
//! rows, and a detail view for one of them.

use std::time::Duration;

use egui::{
    Align, Color32, CornerRadius, Direction, Id, Layout, Rect, Response, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, UiBuilder, Vec2, pos2, vec2,
};
use serde_json::Value;

use crate::app::App;
use crate::i18n::Locale;
use crate::model::Action;
use crate::theme::{self, Icon, Palette};
use crate::ui::settings::{row_matches, section, setting_slider};
use crate::ui::widgets::{self, CARD_GAP};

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
const GPU_DRIVER_NOTE: &str = "Change one NVIDIA driver setting for Spotifast only (OpenGL present \
     method: native). Stops GPU memory from growing each time the window is resized. Takes effect \
     at the next start; turning the plugin off puts the setting back.";
const BACK: &str = "Back";
const SEARCH_HINT: &str = "Search plugins";
const OPEN_MINI: &str = "Open mini player";

/// The narrowest a card may be before a column goes.
const MIN_CARD_WIDTH: f32 = 270.0;
const CARD_PAD: f32 = 14.0;
const CARD_ICON: f32 = 52.0;
const CARD_ACTION_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 62.0;
const ROW_GAP: f32 = 6.0;
const ROW_ICON: f32 = 40.0;
const ROUNDING: u8 = 10;
/// The page never gets wider than this, like the settings sections.
const MAX_WIDTH: f32 = 1100.0;
/// Below this a row keeps the name and the state on two lines.
const COMPACT_ROW: f32 = 520.0;
/// From this a row also shows the description.
const WIDE_ROW: f32 = 780.0;
/// From this the detail view puts its facts and actions beside the text.
const TWO_COLUMNS: f32 = 880.0;
const SIDE_WIDTH: f32 = 300.0;
const COLUMN_GAP: f32 = 24.0;
const BUTTON_PAD: Vec2 = vec2(12.0, 7.0);
const BUTTON_ICON: f32 = 15.0;
/// A reload is shown running at least this long, so it is seen to happen.
const MIN_BUSY: f64 = 0.7;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    All,
    Installed,
    Catalog,
    Updates,
}

/// A reload that was asked for and is being shown as running.
#[derive(Clone, PartialEq)]
enum Busy {
    All,
    One(String),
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
    /// Reloads in flight, with the time each was asked for.
    busy: Vec<(Busy, f64)>,
}

impl PageState {
    fn is_busy(&self, what: &Busy) -> bool {
        self.busy.iter().any(|(busy, _)| busy == what)
    }

    fn start(&mut self, ui: &Ui, what: Busy) {
        if !self.is_busy(&what) {
            let now = ui.input(|input| input.time);
            self.busy.push((what, now));
        }
    }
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

/// What a card or row says under the name: the description, or in its place
/// the error of a plugin that failed.
fn blurb(palette: &Palette, item: &Listed) -> (String, Color32) {
    match &item.error {
        Some(error) => (format!("Failed: {error}"), palette.danger),
        None => (item.description.clone(), palette.secondary),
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
        state.busy.clear();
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
    report_reloads(app, ui, &items, &mut state);
    let mut requests = Vec::new();
    ui.scope(|ui| {
        // Never wider than the panel: raising the limit past it would make
        // the layout think there is room the window does not have.
        let width = ui.available_width().min(MAX_WIDTH);
        ui.set_max_width(width);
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

/// Ends the reloads that were shown long enough and says how they went.
fn report_reloads(app: &mut App, ui: &Ui, items: &[Listed], state: &mut PageState) {
    if state.busy.is_empty() {
        return;
    }
    let now = ui.input(|input| input.time);
    let mut done = Vec::new();
    state.busy.retain(|(what, since)| {
        let finished = now - since >= MIN_BUSY;
        if finished {
            done.push(what.clone());
        }
        !finished
    });
    if !state.busy.is_empty() {
        // The spinner asks for its own frames; this covers reduced motion.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    for what in done {
        match what {
            Busy::All => {
                let installed = items.iter().filter(|item| item.installed).count();
                let failed = items.iter().filter(|item| item.error.is_some()).count();
                let noun = if installed == 1 { "plugin" } else { "plugins" };
                if installed == 0 {
                    app.toast("No plugins to reload");
                } else if failed == 0 {
                    app.toast(format!("Reloaded {installed} {noun}"));
                } else {
                    app.toast(format!(
                        "Reloaded {installed} {noun}, {failed} failed to start"
                    ));
                }
            }
            Busy::One(id) => {
                if let Some(item) = items.iter().find(|item| item.id == id) {
                    // A plugin that failed has been announced by the host.
                    if item.error.is_none() {
                        app.toast(format!("Reloaded {}", item.name));
                    }
                }
            }
        }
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

// ---------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------

/// What a button stands for, which sets its colours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Neutral,
    Primary,
    /// A destructive action that still asks for confirmation.
    Danger,
    /// The confirmation of a destructive action.
    DangerSolid,
}

/// Fill, hover fill and text colour of a button.
fn tone_colors(palette: &Palette, tone: Tone) -> (Color32, Color32, Color32) {
    match tone {
        Tone::Neutral => (palette.surface, palette.surface_hover, palette.text),
        Tone::Primary => (palette.accent, palette.accent_hover, palette.on_accent),
        Tone::Danger => (
            palette.danger.gamma_multiply(0.16),
            palette.danger.gamma_multiply(0.3),
            palette.danger,
        ),
        Tone::DangerSolid => (
            palette.danger,
            palette.danger.lerp_to_gamma(palette.text, 0.18),
            palette.on_accent,
        ),
    }
}

fn button_width(ui: &Ui, label: &str, icon: bool) -> f32 {
    let galley = crate::bidi::layout_line(ui.painter(), label, theme::medium(13.0), Color32::WHITE);
    let icon = if icon { BUTTON_ICON + 6.0 } else { 0.0 };
    galley.size().x + icon + 2.0 * BUTTON_PAD.x
}

/// A pill button in the colours of its `tone`. While `busy` it shows a
/// spinner (a still glyph with reduced motion) and does not react.
fn button(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    tone: Tone,
    busy: bool,
) -> Response {
    let enabled = ui.is_enabled();
    let (fill, hover, text) = tone_colors(palette, tone);
    let color = if enabled { text } else { palette.dim };
    let galley = crate::bidi::layout_line(ui.painter(), label, theme::medium(13.0), color);
    let icon_width = if icon.is_some() || busy {
        BUTTON_ICON + 6.0
    } else {
        0.0
    };
    let size = vec2(galley.size().x + icon_width, galley.size().y) + 2.0 * BUTTON_PAD;
    let sense = if busy { Sense::hover() } else { Sense::click() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let live = enabled && !busy;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, live, label));
    if ui.is_rect_visible(rect) {
        let mut background = if live && response.hovered() {
            hover
        } else {
            fill
        };
        if live && response.is_pointer_button_down_on() {
            background = background.lerp_to_gamma(palette.window, 0.2);
        }
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, background);
        if !enabled {
            ui.painter().rect_stroke(
                rect,
                radius,
                Stroke::new(1.0, palette.outline),
                StrokeKind::Inside,
            );
        }
        let icon_rect = Rect::from_center_size(
            pos2(
                rect.left() + BUTTON_PAD.x + BUTTON_ICON / 2.0,
                rect.center().y,
            ),
            Vec2::splat(BUTTON_ICON),
        );
        if busy && !crate::motion::reduced(ui.ctx()) {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(icon_rect)
                    .layout(Layout::centered_and_justified(Direction::LeftToRight)),
            );
            theme::spinner(&mut child, BUTTON_ICON, color);
        } else if let Some(icon) = icon.or(busy.then_some(Icon::Refresh)) {
            icon.image(color, BUTTON_ICON).paint_at(ui, icon_rect);
        }
        let at = pos2(
            rect.left() + BUTTON_PAD.x + icon_width,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(at, galley, color);
    }
    if live && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    theme::focus_ring(ui, &response);
    response
}

/// The one action of a card or row: the switch of an installed plugin, Update
/// when a newer one is offered, Install for one that is not installed.
fn action(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    if item.installed && item.update.is_none() {
        switch(ui, palette, item, requests);
    } else {
        install_button(ui, palette, item, requests);
    }
}

/// How wide [`action`] is.
fn action_width(ui: &Ui, item: &Listed) -> f32 {
    if item.installed && item.update.is_none() {
        return 40.0;
    }
    let spinner = if item.installing {
        BUTTON_ICON + 6.0
    } else {
        0.0
    };
    button_width(ui, install_label(item), false) + spinner
}

fn install_label(item: &Listed) -> &'static str {
    if item.installing {
        INSTALLING
    } else if item.installed {
        UPDATE
    } else {
        INSTALL
    }
}

fn switch(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    let mut on = item.enabled;
    if widgets::switch(ui, palette, &item.name, &mut on).changed() {
        requests.push(Request::Enable(item.id.clone(), on));
    }
}

/// Install, or Update when a newer version is offered.
fn install_button(ui: &mut Ui, palette: &Palette, item: &Listed, requests: &mut Vec<Request>) {
    if item.installed && item.update.is_none() {
        return;
    }
    let clicked = button(
        ui,
        palette,
        None,
        install_label(item),
        Tone::Primary,
        item.installing,
    )
    .clicked();
    if clicked {
        requests.push(Request::Install(item.id.clone()));
    }
}

// ---------------------------------------------------------------------
// Browsing
// ---------------------------------------------------------------------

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
    header(app, ui, &palette, state, requests);
    ui.add_space(14.0);

    let grid = app.plugins.grid_view();
    let mut chosen_grid = grid;
    let toggles = 2.0 * (18.0 + theme::ICON_BUTTON_PAD);
    ui.horizontal(|ui| {
        let id = Id::new("plugins-search");
        let room = ui.available_width() - toggles - ui.spacing().item_spacing.x;
        widgets::search_field(
            ui,
            &palette,
            locale,
            id,
            &mut state.query,
            SEARCH_HINT,
            room.clamp(120.0, 320.0),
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
        ui.add_space(10.0);
        let failed = matches!(app.plugins.catalog().status(), CatalogStatus::Failed(_));
        notice(ui, &palette, &line, failed);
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

/// A calm line about the catalog, with a spinner while it loads or a
/// warning mark when it cannot be reached.
fn notice(ui: &mut Ui, palette: &Palette, line: &str, failed: bool) {
    egui::Frame::new()
        .fill(
            palette
                .surface
                .gamma_multiply(if palette.dark { 0.7 } else { 1.0 }),
        )
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(ROUNDING))
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if failed {
                    theme::icon(ui, Icon::CircleAlert, 16.0, palette.warning);
                } else {
                    theme::spinner(ui, 16.0, palette.dim);
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(line)
                            .font(theme::regular(13.0))
                            .color(palette.secondary),
                    )
                    .wrap(),
                );
            });
        });
}

fn header(
    app: &App,
    ui: &mut Ui,
    palette: &Palette,
    state: &mut PageState,
    requests: &mut Vec<Request>,
) {
    let loading = matches!(
        app.plugins.catalog().status(),
        CatalogStatus::Loading | CatalogStatus::Idle
    );
    let actions = [
        (Icon::Refresh, REFRESH),
        (Icon::Refresh, RELOAD_ALL),
        (Icon::ExternalLink, OPEN_FOLDER),
    ];
    let mut buttons = |ui: &mut Ui, labels: [(Icon, &str); 3]| {
        for (icon, label) in labels {
            let busy = match label {
                REFRESH => loading,
                RELOAD_ALL => state.is_busy(&Busy::All),
                _ => false,
            };
            if button(ui, palette, Some(icon), label, Tone::Neutral, busy).clicked() {
                match label {
                    REFRESH => requests.push(Request::RefreshCatalog),
                    RELOAD_ALL => {
                        requests.push(Request::ReloadAll);
                        state.start(ui, Busy::All);
                    }
                    _ => requests.push(Request::OpenFolder),
                }
            }
        }
    };
    let title = ui
        .painter()
        .layout_no_wrap(TITLE.to_owned(), theme::bold(28.0), palette.text);
    let wanted = title.size().x
        + 24.0
        + actions
            .iter()
            .map(|(_, label)| button_width(ui, label, true) + 8.0)
            .sum::<f32>();
    if ui.available_width() >= wanted {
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
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        theme::icon(ui, Icon::LayoutGrid, 40.0, palette.dim);
        ui.add_space(8.0);
        wrapped_centered(ui, &title, theme::semibold(16.0), palette.text);
        ui.add_space(2.0);
        wrapped_centered(ui, body, theme::regular(13.5), palette.secondary);
    });
}

fn wrapped_centered(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) {
    ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .wrap()
            .halign(Align::Center),
    );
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

fn chip_color(palette: &Palette, kind: Chip) -> Color32 {
    match kind {
        Chip::On => palette.accent,
        Chip::Off | Chip::NotInstalled => palette.secondary,
        Chip::Error => palette.danger,
        Chip::Update => palette.warning,
    }
}

/// A chip's text colour: a little darker than its tint on a light theme,
/// where the plain accent would be hard to read on its own wash.
fn chip_text(palette: &Palette, kind: Chip) -> Color32 {
    let color = chip_color(palette, kind);
    if palette.dark {
        color
    } else {
        color.lerp_to_gamma(palette.text, 0.3)
    }
}

/// How wide a chip can be: the longest label it shows.
fn chip_width(ui: &Ui) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        chip_label(Chip::Update).to_owned(),
        theme::medium(11.5),
        Color32::WHITE,
    );
    galley.size().x + 16.0
}

/// The state chip, at most `max` wide (its text is cut short past that); it
/// can be read by screen readers.
fn chip(ui: &mut Ui, palette: &Palette, kind: Chip, max: f32) -> Response {
    let label = chip_label(kind);
    let color = chip_text(palette, kind);
    let galley = widgets::ellipsized(
        ui,
        label,
        theme::medium(11.5),
        color,
        (max - 16.0).max(8.0),
        1,
    );
    let size = galley.size() + vec2(16.0, 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label.to_owned()));
    if ui.is_rect_visible(rect) {
        let fill = match kind {
            Chip::Off | Chip::NotInstalled => palette.surface_active,
            _ => chip_color(palette, kind).gamma_multiply(0.16),
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

/// How the cards fit a width: columns, and the width each gets.
pub(super) fn fit(width: f32) -> (usize, f32) {
    let columns = (((width + CARD_GAP) / (MIN_CARD_WIDTH + CARD_GAP)).floor() as usize).max(1);
    let card = ((width - CARD_GAP * (columns as f32 - 1.0)) / columns as f32).max(1.0);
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

/// The clickable area of a card or row: the accessible name, scrolling into
/// view on keyboard focus, and the hand cursor.
fn open_area(ui: &Ui, rect: Rect, key: (&str, &str), item: &Listed) -> Response {
    let response = ui.interact(rect, ui.id().with(key), Sense::click());
    let label = format!("{}, {}", item.name, version_line(item));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label.clone())
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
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
        rows as f32 * height + rows.saturating_sub(1) as f32 * CARD_GAP,
    );
    let (area, _) = ui.allocate_exact_size(total, Sense::hover());
    let mut opened = None;
    for (index, item) in shown.iter().enumerate() {
        let (row, column) = (index / columns, index % columns);
        let origin = area.min
            + vec2(
                column as f32 * (width + CARD_GAP),
                row as f32 * (height + CARD_GAP),
            );
        let rect = Rect::from_min_size(origin, vec2(width, height));
        let response = open_area(ui, rect, ("plugin-card", &item.id), item);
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
        let (text, color) = blurb(palette, item);
        let description = widgets::ellipsized(
            ui,
            &text,
            theme::regular(13.0),
            color,
            rect.width() - 2.0 * CARD_PAD,
            2,
        );
        ui.painter().galley(
            pos2(rect.left() + CARD_PAD, tile.bottom() + 12.0),
            description,
            color,
        );
        let bottom = Rect::from_min_max(
            pos2(
                rect.left() + CARD_PAD,
                rect.bottom() - CARD_PAD - CARD_ACTION_HEIGHT,
            ),
            pos2(rect.right() - CARD_PAD, rect.bottom() - CARD_PAD),
        );
        let chip_room = bottom.width() - action_width(ui, item) - 8.0;
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(bottom)
                .layout(Layout::left_to_right(Align::Center)),
        );
        chip(&mut left, palette, item.chip(), chip_room);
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

/// Where the parts of a list row sit, for one width.
struct RowPlan {
    compact: bool,
    action: f32,
    chip: f32,
    name: f32,
    meta: f32,
    description: f32,
}

fn plan_rows(ui: &Ui, shown: &[&Listed], width: f32, pad: f32) -> RowPlan {
    let action = shown
        .iter()
        .map(|item| action_width(ui, item))
        .fold(40.0, f32::max);
    let compact = width < COMPACT_ROW;
    let chip = if compact { 0.0 } else { chip_width(ui) };
    let text_left = pad + ROW_ICON + 12.0;
    let taken = text_left + pad + action + if compact { 0.0 } else { 12.0 + chip + 12.0 };
    let rest = (width - taken).max(0.0);
    let (name, meta, description) = if compact {
        (rest, rest, 0.0)
    } else if width >= WIDE_ROW {
        let name = (rest * 0.3).clamp(120.0, 240.0).min(rest);
        let meta = (rest * 0.22)
            .clamp(110.0, 190.0)
            .min((rest - name).max(0.0));
        (name, meta, (rest - name - meta - 16.0).max(0.0))
    } else {
        let meta = (rest * 0.38).clamp(100.0, 190.0).min(rest);
        ((rest - meta - 8.0).max(0.0), meta, 0.0)
    };
    RowPlan {
        compact,
        action,
        chip,
        name,
        meta,
        description,
    }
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
    let width = ui.available_width();
    let total = vec2(
        width,
        shown.len() as f32 * ROW_HEIGHT + shown.len().saturating_sub(1) as f32 * ROW_GAP,
    );
    let (area, _) = ui.allocate_exact_size(total, Sense::hover());
    let plan = plan_rows(ui, shown, width, PAD);
    let mut opened = None;
    for (index, item) in shown.iter().enumerate() {
        let top = area.top() + index as f32 * (ROW_HEIGHT + ROW_GAP);
        let rect = Rect::from_min_size(pos2(area.left(), top), vec2(width, ROW_HEIGHT));
        let response = open_area(ui, rect, ("plugin-row", &item.id), item);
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
        let text_left = rect.left() + PAD + ROW_ICON + 12.0;
        if plan.compact {
            let name = widgets::ellipsized(
                ui,
                &item.name,
                theme::semibold(14.0),
                palette.text,
                plan.name,
                1,
            );
            let kind = item.chip();
            let status_color = chip_text(palette, kind);
            let status = ui.painter().layout_no_wrap(
                chip_label(kind).to_owned(),
                theme::medium(12.0),
                status_color,
            );
            let meta = widgets::ellipsized(
                ui,
                &format!(" \u{b7} {}", version_line(item)),
                theme::regular(12.0),
                palette.secondary,
                (plan.name - status.size().x).max(0.0),
                1,
            );
            let block = name.size().y + 2.0 + status.size().y;
            let first = rect.center().y - block / 2.0;
            let second = first + name.size().y + 2.0;
            let status_width = status.size().x;
            ui.painter()
                .galley(pos2(text_left, first), name, palette.text);
            ui.painter()
                .galley(pos2(text_left, second), status, status_color);
            ui.painter().galley(
                pos2(text_left + status_width, second),
                meta,
                palette.secondary,
            );
        } else {
            let mut x = text_left;
            let mut cell = |ui: &Ui, text: &str, font: egui::FontId, color: Color32, cell: f32| {
                let galley = widgets::ellipsized(ui, text, font, color, cell, 1);
                let at = pos2(x, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(at, galley, color);
                x += cell + 8.0;
            };
            cell(
                ui,
                &item.name,
                theme::semibold(14.0),
                palette.text,
                plan.name,
            );
            cell(
                ui,
                &version_line(item),
                theme::regular(12.5),
                palette.secondary,
                plan.meta,
            );
            if plan.description >= 60.0 {
                let (text, color) = blurb(palette, item);
                cell(ui, &text, theme::regular(12.5), color, plan.description);
            }
            let chip_area = Rect::from_min_size(
                pos2(
                    rect.right() - PAD - plan.action - 12.0 - plan.chip,
                    rect.top(),
                ),
                vec2(plan.chip, ROW_HEIGHT),
            );
            let mut chip_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(chip_area)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            chip(&mut chip_ui, palette, item.chip(), plan.chip + 2.0);
        }
        let action_area = Rect::from_min_max(
            pos2(rect.right() - PAD - plan.action, rect.top()),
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

// ---------------------------------------------------------------------
// Detail
// ---------------------------------------------------------------------

/// One label and value line of the Details section.
fn fact(ui: &mut Ui, palette: &Palette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(84.0, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(84.0);
                ui.add(egui::Label::new(
                    egui::RichText::new(label)
                        .font(theme::medium(13.5))
                        .color(palette.secondary),
                ));
            },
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
    ui.add_space(8.0);
    if button(
        ui,
        &palette,
        Some(Icon::ArrowLeft),
        BACK,
        Tone::Neutral,
        false,
    )
    .clicked()
    {
        state.selected = None;
        state.confirm = None;
        ui.ctx().request_repaint();
        return;
    }
    ui.add_space(14.0);
    let narrow = ui.available_width() < COMPACT_ROW;
    let icon = if narrow { 64.0 } else { 88.0 };
    ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(icon, icon), Sense::hover());
        paint_tile(app, ui, &palette, item, tile);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&item.name)
                        .font(theme::bold(if narrow { 22.0 } else { 26.0 }))
                        .color(palette.text),
                )
                .wrap(),
            );
            let meta = version_line(item);
            if !meta.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(meta)
                            .font(theme::regular(14.0))
                            .color(palette.secondary),
                    )
                    .wrap(),
                );
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                chip(ui, &palette, item.chip(), f32::INFINITY);
                ui.add_space(4.0);
                if item.installed {
                    switch(ui, &palette, item, requests);
                }
                install_button(ui, &palette, item, requests);
            });
        });
    });
    ui.add_space(6.0);

    let width = ui.available_width();
    if width >= TWO_COLUMNS {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width - SIDE_WIDTH - COLUMN_GAP);
                about(ui, &palette, item);
                problem(ui, &palette, item);
                if item.installed {
                    permissions(app, ui, item, requests);
                    mini_player(app, ui, item);
                    settings(app, ui, item, requests);
                }
            });
            ui.add_space(COLUMN_GAP - ui.spacing().item_spacing.x);
            ui.vertical(|ui| {
                ui.set_width(SIDE_WIDTH);
                facts(ui, &palette, item);
                if item.installed {
                    manage(app, ui, item, state, requests);
                }
            });
        });
    } else {
        about(ui, &palette, item);
        facts(ui, &palette, item);
        problem(ui, &palette, item);
        if item.installed {
            permissions(app, ui, item, requests);
            mini_player(app, ui, item);
            settings(app, ui, item, requests);
            manage(app, ui, item, state, requests);
        }
    }
}

fn about(ui: &mut Ui, palette: &Palette, item: &Listed) {
    if item.description.is_empty() {
        return;
    }
    section(ui, palette, "About", |ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(&item.description)
                    .font(theme::regular(14.0))
                    .color(palette.text),
            )
            .wrap(),
        );
        ui.add_space(10.0);
    });
}

fn facts(ui: &mut Ui, palette: &Palette, item: &Listed) {
    section(ui, palette, "Details", |ui| {
        fact(ui, palette, "Version", &item.version);
        if let Some(update) = &item.update {
            fact(
                ui,
                palette,
                "Available",
                &format!("v{} from the catalog", update.version),
            );
        }
        if !item.author.is_empty() {
            fact(ui, palette, "Author", &item.author);
        }
        fact(ui, palette, "ID", &item.id);
        fact(ui, palette, "Source", origin_label(item));
        ui.add_space(6.0);
    });
}

fn problem(ui: &mut Ui, palette: &Palette, item: &Listed) {
    let Some(error) = &item.error else {
        return;
    };
    section(ui, palette, "Problem", |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            theme::icon(ui, Icon::CircleAlert, 16.0, palette.danger);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("Failed: {error}"))
                        .font(theme::regular(13.5))
                        .color(palette.danger),
                )
                .wrap(),
            );
        });
        ui.add_space(10.0);
    });
}

fn permissions(app: &mut App, ui: &mut Ui, item: &Listed, requests: &mut Vec<Request>) {
    let palette = app.palette;
    let asks = |approval| match approval {
        Approval::NotNeeded => false,
        Approval::Pending => item.enabled,
        Approval::Granted | Approval::Denied => true,
    };
    let network = app.plugins.network_approval(&item.id);
    let gpu_driver = app.plugins.gpu_driver_approval(&item.id);
    if !asks(network) && !asks(gpu_driver) {
        return;
    }
    let hosts = app.plugins.declared_hosts(&item.id).join(", ");
    section(ui, &palette, "Permissions", |ui| {
        if asks(network) {
            network_row(ui, &palette, item, &hosts, network, requests);
        }
        if asks(gpu_driver) {
            gpu_driver_row(ui, &palette, item, gpu_driver, requests);
        }
    });
}

fn settings(app: &mut App, ui: &mut Ui, item: &Listed, requests: &mut Vec<Request>) {
    let palette = app.palette;
    let locale = app.locale;
    let settings = app.plugins.setting_values(&item.id);
    if settings.is_empty() {
        return;
    }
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

/// For a plugin that adds a strip to the mini player: how to see it.
fn mini_player(app: &mut App, ui: &mut Ui, item: &Listed) {
    let palette = app.palette;
    if !item.enabled || !app.plugins.has_mini_window(&item.id) {
        return;
    }
    let shown = app
        .plugins
        .mini_windows()
        .iter()
        .any(|(id, _)| id == &item.id);
    let back = if cfg!(target_os = "macos") {
        "Cmd+Shift+M"
    } else {
        "Ctrl+M"
    };
    let text = if shown {
        format!(
            "This plugin adds a strip under the mini player, with a Winamp skin. Open the mini player to see it; {back} brings the main window back."
        )
    } else {
        "This plugin has a mini player strip, but its strip is switched off.".to_owned()
    };
    section(ui, &palette, "Mini player", |ui| {
        widgets::setting_row(ui, &palette, "Mini player strip", &text, |ui| {
            if app.settings.winamp_window {
                return;
            }
            if button(
                ui,
                &palette,
                Some(Icon::Shrink),
                OPEN_MINI,
                Tone::Primary,
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ToggleWinampWindow);
            }
        });
    });
}

fn manage(
    app: &mut App,
    ui: &mut Ui,
    item: &Listed,
    state: &mut PageState,
    requests: &mut Vec<Request>,
) {
    let palette = app.palette;
    section(ui, &palette, "Manage", |ui| {
        widgets::setting_row(
            ui,
            &palette,
            RELOAD,
            "Read the plugin's files again and start it.",
            |ui| {
                let busy = state.is_busy(&Busy::One(item.id.clone()));
                if button(
                    ui,
                    &palette,
                    Some(Icon::Refresh),
                    RELOAD,
                    Tone::Neutral,
                    busy,
                )
                .clicked()
                {
                    requests.push(Request::Reload(item.id.clone()));
                    state.start(ui, Busy::One(item.id.clone()));
                }
            },
        );
        if let Some(update) = &item.update {
            let label = format!("Update to {}", update.version);
            widgets::setting_row(
                ui,
                &palette,
                UPDATE,
                "Replace this plugin with the catalog's newer version.",
                |ui| {
                    if button(
                        ui,
                        &palette,
                        Some(Icon::Refresh),
                        &label,
                        Tone::Primary,
                        item.installing,
                    )
                    .clicked()
                    {
                        requests.push(Request::Install(item.id.clone()));
                    }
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
                    if button(
                        ui,
                        &palette,
                        Some(Icon::Trash),
                        CONFIRM_UNINSTALL,
                        Tone::DangerSolid,
                        false,
                    )
                    .clicked()
                    {
                        requests.push(Request::Uninstall(item.id.clone()));
                        state.selected = None;
                        state.confirm = None;
                    }
                    if button(ui, &palette, None, CANCEL, Tone::Neutral, false).clicked() {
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
                        if button(
                            ui,
                            &palette,
                            Some(Icon::Trash),
                            UNINSTALL,
                            Tone::Danger,
                            false,
                        )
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
    let (title, buttons): (String, &[(&str, bool, Tone)]) = match approval {
        Approval::NotNeeded => return,
        Approval::Pending => (
            format!("Network access requested: {hosts}"),
            &[(ALLOW, true, Tone::Primary), (DENY, false, Tone::Neutral)],
        ),
        Approval::Granted => (
            format!("Network access allowed: {hosts}"),
            &[(REVOKE, false, Tone::Danger)],
        ),
        Approval::Denied => (
            format!("Network access denied: {hosts}"),
            &[(ALLOW, true, Tone::Primary)],
        ),
    };
    widgets::setting_row(ui, palette, &title, "", |ui| {
        for (label, grant, tone) in buttons {
            if button(ui, palette, None, label, *tone, false).clicked() {
                requests.push(Request::Network(item.id.clone(), *grant));
            }
        }
    });
}

/// The graphics driver setting a plugin asks to change, as
/// [`network_row`] shows network access.
fn gpu_driver_row(
    ui: &mut Ui,
    palette: &Palette,
    item: &Listed,
    approval: Approval,
    requests: &mut Vec<Request>,
) {
    let (title, buttons): (&str, &[(&str, bool, Tone)]) = match approval {
        Approval::NotNeeded => return,
        Approval::Pending => (
            "NVIDIA driver setting requested",
            &[(ALLOW, true, Tone::Primary), (DENY, false, Tone::Neutral)],
        ),
        Approval::Granted => (
            "NVIDIA driver setting allowed",
            &[(REVOKE, false, Tone::Danger)],
        ),
        Approval::Denied => (
            "NVIDIA driver setting denied",
            &[(ALLOW, true, Tone::Primary)],
        ),
    };
    widgets::setting_row(ui, palette, title, GPU_DRIVER_NOTE, |ui| {
        for (label, grant, tone) in buttons {
            if button(ui, palette, None, label, *tone, false).clicked() {
                requests.push(Request::GpuDriver(item.id.clone(), *grant));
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
