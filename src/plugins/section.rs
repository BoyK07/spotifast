//! The Plugins section of the settings page.

use crate::app::App;
use crate::theme::{self, Icon};
use crate::ui::settings::{row_matches, section};
use crate::ui::widgets;

use super::{Approval, PluginInfo, Status, plugins_dir, save_state};

const TITLE: &str = "Plugins";
const KEYWORDS: &str = "plugin plugins extensions enable disable reload open folder";
const OPEN_FOLDER: &str = "Open plugins folder";
const RELOAD_ALL: &str = "Reload all";
const RELOAD: &str = "Reload";
const ALLOW: &str = "Allow";
const DENY: &str = "Deny";
const REVOKE: &str = "Revoke";
const NONE_INSTALLED: &str = "No plugins installed. Add a plugin folder to the plugins folder.";

/// What the owner asked for while the section was drawn, applied afterwards
/// so no plugin state changes inside the borrowed view.
#[derive(Default)]
struct Requests {
    toggle: Option<(String, bool)>,
    reload: Option<String>,
    network: Option<(String, bool)>,
    reload_all: bool,
    open_folder: bool,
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
    let all: Vec<(PluginInfo, bool)> = app
        .plugins
        .plugins()
        .map(|info| (info.clone(), app.plugins.is_enabled(&info.id)))
        .collect();
    // A word only the section knows shows it whole.
    let whole = row_matches(needle, TITLE, KEYWORDS);
    let shown: Vec<&(PluginInfo, bool)> = all
        .iter()
        .filter(|(info, _)| {
            whole
                || row_matches(
                    needle,
                    name_of(info),
                    &format!("{} {} {}", info.id, details(info), status_line(info)),
                )
        })
        .collect();
    if !whole && shown.is_empty() {
        return false;
    }

    let palette = app.palette;
    let mut requests = Requests::default();
    section(ui, &palette, TITLE, |ui| {
        if whole {
            widgets::setting_row(ui, &palette, TITLE, "", |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::Refresh), RELOAD_ALL, false)
                    .clicked()
                {
                    requests.reload_all = true;
                }
                if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), OPEN_FOLDER, false)
                    .clicked()
                {
                    requests.open_folder = true;
                }
            });
        }
        if all.is_empty() && whole {
            widgets::setting_note(ui, &palette, "", NONE_INSTALLED);
        }
        for (info, enabled) in shown {
            // A failed plugin shows as off so switching it on retries it.
            let mut on = *enabled && !matches!(info.status, Status::Failed(_));
            widgets::setting_row(ui, &palette, name_of(info), &details(info), |ui| {
                if widgets::switch(ui, &palette, name_of(info), &mut on).changed() {
                    requests.toggle = Some((info.id.clone(), on));
                }
                if theme::soft_button(ui, &palette, Some(Icon::Refresh), RELOAD, false).clicked() {
                    requests.reload = Some(info.id.clone());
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
                info,
                *enabled,
                app.plugins.network_approval(&info.id),
                &mut requests,
            );
        }
    });
    apply(app, requests);
    true
}

/// The network permission a plugin asks for: a prompt while undecided, then
/// the decision with a way to change it.
fn network_row(
    ui: &mut egui::Ui,
    palette: &crate::theme::Palette,
    info: &PluginInfo,
    enabled: bool,
    approval: Approval,
    requests: &mut Requests,
) {
    let hosts = info
        .manifest
        .as_ref()
        .map(|manifest| manifest.permissions.network.join(", "))
        .unwrap_or_default();
    let (title, buttons): (String, &[(&str, bool)]) = match approval {
        Approval::NotNeeded => return,
        Approval::Pending if !enabled => return,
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
                requests.network = Some((info.id.clone(), *grant));
            }
        }
    });
}

fn apply(app: &mut App, requests: Requests) {
    if let Some((id, enabled)) = requests.toggle {
        app.plugins.set_enabled(&id, enabled);
        save_state(app);
    }
    if let Some((id, granted)) = requests.network {
        app.plugins.set_network_approval(&id, granted);
        save_state(app);
    }
    if let Some(id) = requests.reload {
        app.plugins.reload(&id);
    }
    if requests.reload_all {
        app.plugins.reload_all();
    }
    if requests.open_folder {
        let folder = plugins_dir(&app.dirs);
        let opened = std::fs::create_dir_all(&folder).and_then(|()| crate::opener::open(&folder));
        if let Err(error) = opened {
            app.toast_error(format!("Couldn't open {}: {error}", folder.display()));
        }
    }
}
