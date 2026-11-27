//! The Plugins section of the settings page.

use egui::Color32;
use serde_json::Value;

use crate::app::App;
use crate::i18n::Locale;
use crate::theme::{self, Icon, Palette};
use crate::ui::settings::{row_matches, section, setting_slider};
use crate::ui::widgets;

use super::{
    Approval, CatalogEntry, CatalogStatus, PluginInfo, Request, Setting, SettingKind, Status,
};

const TITLE: &str = "Plugins";
const KEYWORDS: &str =
    "plugin plugins extensions enable disable reload open folder catalog install update";
const OPEN_FOLDER: &str = "Open plugins folder";
const RELOAD_ALL: &str = "Reload all";
const RELOAD: &str = "Reload";
const ALLOW: &str = "Allow";
const DENY: &str = "Deny";
const REVOKE: &str = "Revoke";
const NONE_INSTALLED: &str = "No plugins installed. Add a plugin folder to the plugins folder.";
const CATALOG: &str = "Plugin catalog";
const REFRESH: &str = "Refresh";
const INSTALL: &str = "Install";
const INSTALLING: &str = "Installing...";
const LOADING_CATALOG: &str = "Loading the catalog...";
const CATALOG_READY: &str = "Plugins you can install from the catalog.";
const CATALOG_EMPTY: &str = "Every plugin in the catalog is installed.";

struct Entry {
    info: PluginInfo,
    enabled: bool,
    settings: Vec<(Setting, Value)>,
    update: Option<CatalogEntry>,
    installing: bool,
}

fn catalog_details(entry: &CatalogEntry) -> String {
    let mut lines = Vec::new();
    if entry.author.is_empty() {
        lines.push(format!("Version {}", entry.version));
    } else {
        lines.push(format!("Version {} by {}", entry.version, entry.author));
    }
    if !entry.description.is_empty() {
        lines.push(entry.description.clone());
    }
    lines.join("\n")
}

fn catalog_line(status: &CatalogStatus, offered: usize) -> String {
    match status {
        CatalogStatus::Idle | CatalogStatus::Loading => LOADING_CATALOG.to_owned(),
        CatalogStatus::Failed(error) => format!("The catalog is not available: {error}"),
        CatalogStatus::Ready if offered == 0 => CATALOG_EMPTY.to_owned(),
        CatalogStatus::Ready => CATALOG_READY.to_owned(),
    }
}

fn name_of(info: &PluginInfo) -> &str {
    info.manifest
        .as_ref()
        .map_or(info.id.as_str(), |manifest| manifest.name.as_str())
}

fn details(info: &PluginInfo) -> String {
    let Some(manifest) = &info.manifest else {
        return String::new();
    };
    let mut lines = Vec::new();
    if manifest.author.is_empty() {
        lines.push(format!("Version {}", manifest.version));
    } else {
        lines.push(format!(
            "Version {} by {}",
            manifest.version, manifest.author
        ));
    }
    if !manifest.description.is_empty() {
        lines.push(manifest.description.clone());
    }
    lines.join("\n")
}

fn status_line(info: &PluginInfo) -> String {
    match &info.status {
        Status::Running => "Running".to_owned(),
        Status::Disabled => "Disabled".to_owned(),
        Status::Failed(error) => format!("Failed: {error}"),
    }
}

/// Draws the section; returns whether it is visible for the settings search
/// `needle` (already trimmed and lowercased).
pub fn settings_section(app: &mut App, ui: &mut egui::Ui, needle: &str) -> bool {
    let all: Vec<Entry> = app
        .plugins
        .plugins()
        .map(|info| Entry {
            info: info.clone(),
            enabled: app.plugins.is_enabled(&info.id),
            settings: app.plugins.setting_values(&info.id),
            update: app.plugins.update_for(&info.id),
            installing: app.plugins.catalog().is_installing(&info.id),
        })
        .collect();
    // A word only the section knows shows it whole.
    let whole = row_matches(needle, TITLE, KEYWORDS);
    let shown: Vec<&Entry> = all
        .iter()
        .filter(|entry| {
            let info = &entry.info;
            let labels: String = entry
                .settings
                .iter()
                .map(|(setting, _)| format!(" {} {}", setting.label, setting.description))
                .collect();
            whole
                || row_matches(
                    needle,
                    name_of(info),
                    &format!(
                        "{} {} {}{labels}",
                        info.id,
                        details(info),
                        status_line(info)
                    ),
                )
        })
        .collect();
    let offered: Vec<CatalogEntry> = app
        .plugins
        .installable()
        .into_iter()
        .filter(|entry| {
            whole
                || row_matches(
                    needle,
                    &entry.name,
                    &format!("{} {}", entry.id, catalog_details(entry)),
                )
        })
        .collect();
    if !whole && shown.is_empty() && offered.is_empty() {
        return false;
    }

    let palette = app.palette;
    let locale = app.locale;
    let mut requests = Vec::new();
    app.plugins.want_catalog();
    section(ui, &palette, TITLE, |ui| {
        if whole {
            widgets::setting_row(ui, &palette, TITLE, "", |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::Refresh), RELOAD_ALL, false)
                    .clicked()
                {
                    requests.push(Request::ReloadAll);
                }
                if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), OPEN_FOLDER, false)
                    .clicked()
                {
                    requests.push(Request::OpenFolder);
                }
            });
        }
        if all.is_empty() && whole {
            widgets::setting_note(ui, &palette, "", NONE_INSTALLED);
        }
        for entry in shown {
            let info = &entry.info;
            // A failed plugin shows as off so switching it on retries it.
            let mut on = entry.enabled && !matches!(info.status, Status::Failed(_));
            widgets::setting_row(ui, &palette, name_of(info), &details(info), |ui| {
                if widgets::switch(ui, &palette, name_of(info), &mut on).changed() {
                    requests.push(Request::Enable(info.id.clone(), on));
                }
                if theme::soft_button(ui, &palette, Some(Icon::Refresh), RELOAD, false).clicked() {
                    requests.push(Request::Reload(info.id.clone()));
                }
                if let Some(update) = &entry.update {
                    let label = format!("Update to {}", update.version);
                    ui.add_enabled_ui(!entry.installing, |ui| {
                        if theme::soft_button(ui, &palette, Some(Icon::Refresh), &label, false)
                            .clicked()
                        {
                            requests.push(Request::Install(info.id.clone()));
                        }
                    });
                }
            });
            let color = match info.status {
                Status::Failed(_) => palette.danger,
                _ => palette.secondary,
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(status_line(info))
                        .font(theme::regular(12.5))
                        .color(color),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            network_row(
                ui,
                &palette,
                entry,
                app.plugins.network_approval(&info.id),
                &mut requests,
            );
            for (setting, value) in &entry.settings {
                let mut changed = None;
                widgets::setting_row(ui, &palette, &setting.label, &setting.description, |ui| {
                    changed = setting_control(ui, &palette, locale, &info.id, setting, value);
                });
                if let Some(value) = changed {
                    requests.push(Request::Setting {
                        id: info.id.clone(),
                        key: setting.key.clone(),
                        value,
                    });
                }
            }
        }
        if whole || !offered.is_empty() {
            catalog_rows(ui, app, &palette, &offered, whole, &mut requests);
        }
    });
    if !requests.is_empty() {
        ui.ctx().request_repaint();
    }
    for request in requests {
        app.plugins.request(request);
    }
    true
}

/// The catalog's plugins that are not installed yet, with a way to install
/// each, and the catalog's own state.
fn catalog_rows(
    ui: &mut egui::Ui,
    app: &App,
    palette: &Palette,
    offered: &[CatalogEntry],
    whole: bool,
    requests: &mut Vec<Request>,
) {
    let market = app.plugins.catalog();
    if whole {
        let line = catalog_line(market.status(), app.plugins.installable().len());
        widgets::setting_row(ui, palette, CATALOG, &line, |ui| {
            ui.add_enabled_ui(*market.status() != CatalogStatus::Loading, |ui| {
                if theme::soft_button(ui, palette, Some(Icon::Refresh), REFRESH, false).clicked() {
                    requests.push(Request::RefreshCatalog);
                }
            });
        });
    }
    for entry in offered {
        let installing = market.is_installing(&entry.id);
        let label = if installing { INSTALLING } else { INSTALL };
        let title = format!("{} ({})", entry.name, entry.id);
        widgets::setting_row(ui, palette, &title, &catalog_details(entry), |ui| {
            ui.add_enabled_ui(!installing, |ui| {
                if theme::soft_button(ui, palette, Some(Icon::Plus), label, false).clicked() {
                    requests.push(Request::Install(entry.id.clone()));
                }
            });
        });
    }
}

/// The network permission a plugin asks for: a prompt while undecided, then
/// the decision with a way to change it.
fn network_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    entry: &Entry,
    approval: Approval,
    requests: &mut Vec<Request>,
) {
    let info = &entry.info;
    let hosts = info
        .manifest
        .as_ref()
        .map(|manifest| manifest.permissions.network.join(", "))
        .unwrap_or_default();
    let (title, buttons): (String, &[(&str, bool)]) = match approval {
        Approval::NotNeeded => return,
        Approval::Pending if !entry.enabled => return,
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
                requests.push(Request::Network(info.id.clone(), *grant));
            }
        }
    });
}

/// The control for one setting; returns the value the owner just chose.
fn setting_control(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    plugin: &str,
    setting: &Setting,
    value: &Value,
) -> Option<Value> {
    let edit_id = egui::Id::new(("plugin-setting", plugin, setting.key.as_str()));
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
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 6.0, color);
            }
            edited
        }
    }
}

/// A single-line field that keeps what is being typed until it loses focus,
/// so half-typed text the plugin would refuse does not snap back.
fn edit_text(ui: &mut egui::Ui, locale: Locale, id: egui::Id, current: &str) -> Option<String> {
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
