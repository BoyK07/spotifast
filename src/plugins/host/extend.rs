//! The host's side of buttons, menu items, shortcuts and dialogs: collecting
//! what running plugins registered and calling their callbacks back.

use egui::Key;

use super::{Notice, Plugin, PluginHost, Runtime};
use crate::plugins::extend::{
    Answer, Builtin, ButtonView, Call, DialogKind, DialogView, Feature, MenuTarget, MenuView, Place,
};

const MAX_NAME_CHARS: usize = 40;

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

impl PluginHost {
    fn running(&self) -> impl Iterator<Item = (&Plugin, &Runtime)> {
        self.plugins
            .iter()
            .filter_map(|plugin| Some((plugin, plugin.runtime.as_ref()?)))
    }

    /// The name the person sees for a plugin, always followed by its id so a
    /// plugin cannot pass as the app or as another plugin.
    fn display_name(plugin: &Plugin) -> String {
        let name: String = plugin
            .info
            .manifest
            .as_ref()
            .map(|manifest| clean_name(&manifest.name))
            .unwrap_or_default();
        format!("{name} ({})", plugin.info.id)
    }

    pub fn buttons(&self, place: Place) -> Vec<ButtonView> {
        let mut views = Vec::new();
        for (plugin, runtime) in self.running() {
            let name = Self::display_name(plugin);
            for (index, look) in runtime.extensions().buttons(place) {
                views.push(ButtonView {
                    plugin: plugin.info.id.clone(),
                    plugin_name: name.clone(),
                    index,
                    label: look.label,
                    tooltip: look.tooltip,
                    icon: look.icon,
                    priority: look.priority,
                });
            }
        }
        views
    }

    pub fn menu_items(&self, target: MenuTarget) -> Vec<MenuView> {
        let mut views = Vec::new();
        for (plugin, runtime) in self.running() {
            let name = Self::display_name(plugin);
            for (index, label) in runtime.extensions().menu_items(target) {
                views.push(MenuView {
                    plugin: plugin.info.id.clone(),
                    plugin_name: name.clone(),
                    index,
                    label,
                });
            }
        }
        views
    }

    /// Whether a running plugin hides this part of the app.
    pub fn hides(&self, builtin: Builtin) -> bool {
        self.running()
            .any(|(_, runtime)| runtime.extensions().hides(builtin))
    }

    /// Whether a running plugin switched `feature` on.
    pub fn enabled(&self, feature: Feature) -> bool {
        self.running()
            .any(|(_, runtime)| runtime.extensions().enables(feature))
    }

    /// A running plugin switched Spotify DJ on.
    pub fn dj_enabled(&self) -> bool {
        self.running().any(|(_, runtime)| runtime.dj_enabled())
    }

    pub fn has_shortcuts(&self) -> bool {
        self.running()
            .any(|(_, runtime)| runtime.extensions().has_shortcuts())
    }

    /// The plugin shortcut for this key press. When two plugins registered
    /// the same combo, the one loaded first wins.
    pub fn find_shortcut(
        &self,
        key: Key,
        command: bool,
        alt: bool,
        shift: bool,
    ) -> Option<(String, usize)> {
        self.running().find_map(|(plugin, runtime)| {
            let index = runtime.extensions().shortcut(key, command, alt, shift)?;
            Some((plugin.info.id.clone(), index))
        })
    }

    /// The dialog to show now: the first one queued by a running plugin.
    pub fn dialog(&self) -> Option<DialogView> {
        self.running().find_map(|(plugin, runtime)| {
            let (kind, text, default) = runtime.extensions().front_dialog()?;
            Some(DialogView {
                plugin: plugin.info.id.clone(),
                plugin_name: Self::display_name(plugin),
                kind,
                text,
                default,
            })
        })
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog().is_some()
    }

    /// Queues a call to run after the frame.
    pub fn queue(&mut self, call: Call) {
        self.queued.push(call);
    }

    pub fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    /// Runs what the person asked for during the last frame.
    pub fn run_queued(&mut self) {
        for call in std::mem::take(&mut self.queued) {
            match call {
                Call::Button { plugin, index } => self.press_button(&plugin, index),
                Call::Menu { plugin, index, uri } => self.pick_menu_item(&plugin, index, &uri),
                Call::Shortcut { plugin, index } => self.press_shortcut(&plugin, index),
                Call::Answer { plugin, answer } => self.answer_dialog(&plugin, answer),
                Call::TurnOff { plugin } => self.set_enabled(&plugin, false),
            }
        }
    }

    pub fn press_button(&mut self, plugin: &str, index: usize) {
        self.call_in(plugin, |runtime| {
            let Some(function) = runtime.extensions().button_callback(index) else {
                return Ok(());
            };
            runtime.invoke(&function, ())
        });
    }

    pub fn pick_menu_item(&mut self, plugin: &str, index: usize, uri: &str) {
        self.call_in(plugin, |runtime| {
            let Some(function) = runtime.extensions().menu_callback(index) else {
                return Ok(());
            };
            runtime.invoke(&function, uri.to_owned())
        });
    }

    pub fn press_shortcut(&mut self, plugin: &str, index: usize) {
        self.call_in(plugin, |runtime| {
            let Some(function) = runtime.extensions().shortcut_callback(index) else {
                return Ok(());
            };
            runtime.invoke(&function, ())
        });
    }

    /// Closes the plugin's front dialog and tells its callback how.
    pub fn answer_dialog(&mut self, plugin: &str, answer: Answer) {
        self.call_in(plugin, |runtime| {
            let Some((kind, done)) = runtime.extensions().close_front_dialog() else {
                return Ok(());
            };
            let Some(function) = done else {
                return Ok(());
            };
            match (kind, answer) {
                (DialogKind::Message, _) => runtime.invoke(&function, ()),
                (DialogKind::Confirm, answer) => {
                    runtime.invoke(&function, matches!(answer, Answer::Yes))
                }
                (DialogKind::Input, Answer::Text(text)) => runtime.invoke(&function, text),
                (DialogKind::Input, _) => runtime.invoke(&function, mlua::Value::Nil),
            }
        });
    }

    /// What plugins asked for or failed with outside a tick.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Runs `call` against the plugin's runtime. A failure disables the
    /// plugin; its toasts are kept either way.
    fn call_in(&mut self, id: &str, call: impl FnOnce(&Runtime) -> Result<(), String>) {
        let Some(plugin) = self.plugins.iter_mut().find(|plugin| plugin.info.id == id) else {
            return;
        };
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        let result = call(runtime);
        Self::collect_toasts(&plugin.info.id, runtime, &mut self.notices);
        if let Err(error) = result {
            Self::disable(plugin, error, &mut self.notices);
        }
    }
}
