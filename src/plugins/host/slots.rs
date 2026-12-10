//! The host's side of drawing: which plugins draw, who owns the plugin panel,
//! and what happens to a plugin whose draw callback fails.

use super::{Plugin, PluginHost, Runtime};
use crate::plugins::draw::{Mode, PipOptions, Placement, Slot, Surface};

impl PluginHost {
    /// Whether any running plugin registered an overlay.
    pub fn draws_overlay(&self) -> bool {
        self.plugins.iter().any(|plugin| {
            plugin
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.has(Surface::Overlay))
        })
    }

    /// Whether any running plugin registered a backdrop.
    pub fn draws_backdrop(&self) -> bool {
        self.backdrop_opacity().is_some()
    }

    /// How opaque the window, panels and surfaces stay: the lowest opacity
    /// any running plugin's backdrop asks for, none without a backdrop.
    pub fn backdrop_opacity(&self) -> Option<f32> {
        self.plugins
            .iter()
            .filter_map(|plugin| plugin.runtime.as_ref()?.backdrop_opacity())
            .reduce(f32::min)
    }

    /// The plugin owning the open panel. An owner that no longer runs or no
    /// longer registers a panel loses it, so a reload never reopens it.
    fn panel_plugin(&self) -> Option<&Plugin> {
        let owner = self.link.panel().owner()?;
        let found = self.plugins.iter().find(|plugin| {
            plugin.info.id == owner
                && plugin
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.has(Surface::Panel))
        });
        if found.is_none() {
            self.link.panel().close();
        }
        found
    }

    /// Whether a plugin's panel is open and its plugin still runs.
    pub fn panel_open(&self) -> bool {
        self.panel_plugin().is_some()
    }

    pub fn panel_title(&self) -> Option<String> {
        self.panel_plugin()?.runtime.as_ref()?.panel_title()
    }

    pub fn close_panel(&self) {
        self.link.panel().close();
    }

    /// The width the person gave the panel, or 0 while they have not.
    pub fn panel_width(&self) -> f32 {
        self.link.panel().width()
    }

    /// Remembers the width the person gave the panel, also across restarts.
    pub fn set_panel_width(&mut self, width: f32) {
        self.link.panel().set_width(width);
        if self.state.set_panel_width(width) {
            self.state_changed_at = Some(std::time::Instant::now());
        }
    }

    /// Settles who holds the right-hand slot, given whether Queue, Lyrics or
    /// Activity is open. Returns true while the plugin panel must wait: it
    /// was opened after them, and the app closes them on its next tick (see
    /// [`PluginHost::take_close_others`]). Otherwise an open one of them
    /// closes the plugin panel.
    pub fn claim_right_slot(&mut self, others_open: bool) -> bool {
        if !self.panel_open() {
            self.close_others = false;
            return false;
        }
        if self.close_others {
            return true;
        }
        if self.link.panel().take_opened() {
            self.close_others = others_open;
            return others_open;
        }
        if others_open {
            self.link.panel().close();
        }
        false
    }

    /// Whether the app must close Queue, Lyrics and Activity for the plugin
    /// panel; asking clears it.
    pub fn take_close_others(&mut self) -> bool {
        std::mem::take(&mut self.close_others)
    }

    /// Running plugins that registered a page: id and title, in load order.
    pub fn page_entries(&self) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .filter_map(|plugin| {
                let title = plugin.runtime.as_ref()?.page_title()?;
                Some((plugin.info.id.clone(), title))
            })
            .collect()
    }

    pub fn has_page(&self, id: &str) -> bool {
        self.plugins.iter().any(|plugin| {
            plugin.info.id == id
                && plugin
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.has(Surface::Page))
        })
    }

    /// The plugins that asked to have their page shown since the last call.
    pub fn take_page_requests(&self) -> Vec<String> {
        self.link.nav().take_page_requests()
    }

    /// Whether plugin `id` runs and registered a mini-player window, open
    /// or not.
    pub fn has_mini_window(&self, id: &str) -> bool {
        self.plugins.iter().any(|plugin| {
            plugin.info.id == id
                && plugin
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.mini_height().is_some())
        })
    }

    /// The title of the skin frame `id`'s mini-player window asked for, or
    /// `None` for a window without one.
    pub fn mini_frame(&self, id: &str) -> Option<String> {
        self.plugins
            .iter()
            .find(|plugin| plugin.info.id == id)?
            .runtime
            .as_ref()?
            .mini_frame()
    }

    /// Closes `id`'s mini-player window, as its own `close()` would.
    pub fn close_mini(&self, id: &str) {
        self.link.nav().close_mini(id);
    }

    /// The open mini-player windows: plugin id and height in skin pixels,
    /// in load order, for plugins that run and registered one.
    pub fn mini_windows(&self) -> Vec<(String, u32)> {
        self.plugins
            .iter()
            .filter(|plugin| self.link.nav().mini_is_open(&plugin.info.id))
            .filter_map(|plugin| {
                let height = plugin.runtime.as_ref()?.mini_height()?;
                Some((plugin.info.id.clone(), height))
            })
            .collect()
    }

    /// The plugin whose picture-in-picture window is open, with its
    /// options. An owner that no longer runs or no longer registers one
    /// loses it, so a disabled or reloaded plugin closes its window.
    pub fn pip_open(&self) -> Option<(String, PipOptions)> {
        let owner = self.link.nav().pip_owner()?;
        let options = self
            .plugins
            .iter()
            .find(|plugin| plugin.info.id == owner)
            .and_then(|plugin| plugin.runtime.as_ref()?.pip_options());
        match options {
            Some(options) => Some((owner, options)),
            None => {
                self.link.nav().close_pip();
                None
            }
        }
    }

    /// The options plugin `id` registered for its picture-in-picture window.
    pub fn pip_options_of(&self, id: &str) -> Option<PipOptions> {
        self.plugins
            .iter()
            .find(|plugin| plugin.info.id == id)?
            .runtime
            .as_ref()?
            .pip_options()
    }

    pub fn close_pip(&self) {
        self.link.nav().close_pip();
    }

    /// Calls `draw` for one plugin's page, mini-player or picture-in-picture
    /// window.
    pub(in crate::plugins) fn draw_surface(
        &mut self,
        id: &str,
        draw: impl FnOnce(&Runtime, Option<&str>) -> Result<(), String>,
    ) {
        let now_art = self.current_art();
        let Some(plugin) = self.plugins.iter_mut().find(|plugin| plugin.info.id == id) else {
            return;
        };
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        if let Err(error) = draw(runtime, now_art.as_deref()) {
            Self::disable(plugin, error, &mut self.notices);
        }
    }

    /// Calls `draw` for every running plugin with an overlay. A plugin whose
    /// callback fails is disabled.
    pub(in crate::plugins) fn draw_overlay(
        &mut self,
        draw: impl FnMut(&str, &Runtime, Option<&str>) -> Result<(), String>,
    ) {
        self.draw_all(Surface::Overlay, draw);
    }

    /// [`Self::draw_overlay`] for the backdrops.
    pub(in crate::plugins) fn draw_backdrop(
        &mut self,
        draw: impl FnMut(&str, &Runtime, Option<&str>) -> Result<(), String>,
    ) {
        self.draw_all(Surface::Backdrop, draw);
    }

    fn draw_all(
        &mut self,
        surface: Surface,
        mut draw: impl FnMut(&str, &Runtime, Option<&str>) -> Result<(), String>,
    ) {
        let now_art = self.current_art();
        for plugin in &mut self.plugins {
            let Some(runtime) = &plugin.runtime else {
                continue;
            };
            if !runtime.has(surface) {
                continue;
            }
            if let Err(error) = draw(&plugin.info.id, runtime, now_art.as_deref()) {
                Self::disable(plugin, error, &mut self.notices);
            }
        }
    }

    /// Calls `draw` for the plugin that owns the open panel.
    pub(in crate::plugins) fn draw_panel(
        &mut self,
        draw: impl FnOnce(&Runtime, Option<&str>) -> Result<(), String>,
    ) {
        let Some(owner) = self.link.panel().owner() else {
            return;
        };
        let now_art = self.current_art();
        let Some(plugin) = self
            .plugins
            .iter_mut()
            .find(|plugin| plugin.info.id == owner)
        else {
            return;
        };
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        if let Err(error) = draw(runtime, now_art.as_deref()) {
            Self::disable(plugin, error, &mut self.notices);
        }
    }

    /// Whether any running plugin wraps or replaces `slot`.
    pub fn slot_active(&self, slot: Slot) -> bool {
        self.plugins.iter().any(|plugin| {
            plugin.runtime.as_ref().is_some_and(|runtime| {
                runtime.has_slot(slot, Mode::Wrap) || runtime.has_slot(slot, Mode::Replace)
            })
        })
    }

    /// Records whether the last drawing of `slot` was replaced by a plugin.
    pub(in crate::plugins) fn note_slot_replaced(&self, slot: Slot, replaced: bool) {
        let bit = slot.bit();
        let now = self.replaced_slots.get();
        self.replaced_slots
            .set(if replaced { now | bit } else { now & !bit });
    }

    pub(in crate::plugins) fn slot_was_replaced(&self, slot: Slot) -> bool {
        self.replaced_slots.get() & slot.bit() != 0
    }

    /// In how many seconds the next frame is wanted, when a plugin is
    /// animating or asked for one since the last call: the soonest any of
    /// them asked for. The caller then schedules the repaint.
    pub fn take_repaint(&self) -> Option<f64> {
        self.plugins
            .iter()
            .filter_map(|plugin| plugin.runtime.as_ref())
            .filter_map(|runtime| runtime.take_repaint())
            .reduce(f64::min)
    }

    /// What the plugins wrapping `slot` ask for, combined. A plugin whose
    /// wrapper fails is disabled and leaves the slot alone.
    pub(in crate::plugins) fn place_slot(
        &mut self,
        slot: Slot,
        part: &str,
        ctx: &egui::Context,
        region: egui::Rect,
    ) -> Placement {
        let mut combined = Placement::IDENTITY;
        for plugin in &mut self.plugins {
            let Some(runtime) = &plugin.runtime else {
                continue;
            };
            if !runtime.has_slot(slot, Mode::Wrap) {
                continue;
            }
            match runtime.place(slot, part, ctx, region) {
                Ok(placement) => combined = combined.then(placement),
                Err(error) => Self::disable(plugin, error, &mut self.notices),
            }
        }
        combined
    }

    /// Lets the plugin that replaces `slot` (the one started last) draw it.
    /// Answers whether it did: a replacement returning `false` leaves that
    /// part to the app. A failing plugin is disabled and the caller
    /// draws the built-in slot.
    pub(in crate::plugins) fn replace_slot(
        &mut self,
        slot: Slot,
        draw: impl FnOnce(&Runtime, Option<&str>) -> Result<bool, String>,
    ) -> bool {
        let owner = self.started.iter().rev().find_map(|id| {
            self.plugins.iter().position(|plugin| {
                plugin.info.id == *id
                    && plugin
                        .runtime
                        .as_ref()
                        .is_some_and(|runtime| runtime.has_slot(slot, Mode::Replace))
            })
        });
        let Some(at) = owner else {
            return false;
        };
        let now_art = self.current_art();
        let Some(plugin) = self.plugins.get_mut(at) else {
            return false;
        };
        let Some(runtime) = &plugin.runtime else {
            return false;
        };
        match draw(runtime, now_art.as_deref()) {
            Ok(drawn) => drawn,
            Err(error) => {
                Self::disable(plugin, error, &mut self.notices);
                false
            }
        }
    }

    /// The cover of what plays now, copied so plugins calling back into the
    /// player while drawing never meet a held borrow.
    fn current_art(&self) -> Option<String> {
        self.link
            .observed()
            .now
            .as_ref()
            .and_then(|now| now.art_url.clone())
    }
}
