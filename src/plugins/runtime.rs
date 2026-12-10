//! One sandboxed Lua state per plugin.
//!
//! Lua runs on the calling thread under an instruction budget (a count hook)
//! and a memory limit. Every failure is an `Err`; nothing here panics.

use std::cell::Cell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, Variadic, VmState,
};

use super::api::{self, Toasts};
use super::dj;
use super::draw::{self, Mode, Placement, Slot, Surface, Target};
use super::events::Event;
use super::extend;
use super::gpu_driver;
use super::local::Local;
use super::net::{self, Calls, Outcome, Request};
use super::player::Link;
use super::theme::Overrides;

/// Instructions a single call into Lua may run.
pub const INSTRUCTION_BUDGET: u32 = 2_000_000;
/// What a draw or slot callback may run per call: far less than an event
/// handler, because it runs on every frame the window repaints.
pub const DRAW_BUDGET: u32 = 250_000;
const DRAW_DEADLINE: Duration = Duration::from_millis(50);

#[cfg(test)]
thread_local! {
    static DRAW_DEADLINE_LIFTED: Cell<bool> = const { Cell::new(false) };
}

/// Lets draws on this thread run past `DRAW_DEADLINE`. A draw cut off by the
/// wall clock leaves its plugin half a frame ahead, so tests that compare
/// what is drawn would otherwise depend on how fast the machine is.
#[cfg(test)]
pub(crate) fn lift_draw_deadline_for_tests() {
    DRAW_DEADLINE_LIFTED.set(true);
}

fn draw_deadline() -> Duration {
    #[cfg(test)]
    if DRAW_DEADLINE_LIFTED.get() {
        return Duration::from_secs(60);
    }
    DRAW_DEADLINE
}

/// Draws that may run out of time within `SLOW_DRAW_WINDOW` before it
/// counts against the plugin: a frame can stall outside its code, on a
/// font's first use, say.
const SLOW_DRAWS_FORGIVEN: u8 = 2;
const SLOW_DRAW_WINDOW: Duration = Duration::from_secs(60);
/// Hook granularity: the budget is checked every this many instructions.
const HOOK_STEP: u32 = 1_000;
/// Wall-clock limit for a single call into Lua, independent of the
/// instruction count (C library functions run without hook ticks).
const CALL_DEADLINE: Duration = Duration::from_millis(100);
/// Limits on the pattern-matching functions, which run in C where the hook
/// cannot interrupt them. Pattern mode is bounded to roughly 1e7 steps: the
/// worst case grows with the subject length to the power of the number of
/// quantifiers. Plain `find` is O(subject * pattern).
const MAX_PLAIN_SUBJECT: usize = 1024 * 1024;
const MAX_PATTERN_SUBJECT: usize = 4 * 1024;
const SMALL_SUBJECT: usize = 256;
const MAX_PATTERN: usize = 256;
const SMALL_SUBJECT_QUANTIFIERS: usize = 3;
const MEDIUM_SUBJECT_QUANTIFIERS: usize = 1;
const MAX_REP_BYTES: usize = 4 * 1024 * 1024;
const MAX_MOVE_ELEMENTS: u32 = 1_000_000;
/// Memory one plugin may hold.
pub const MEMORY_LIMIT: usize = 16 * 1024 * 1024;
const MAX_SOURCE_BYTES: u64 = 1024 * 1024;

/// The limits of the current call. Once exhausted, every hook tick fails and
/// `pcall` and friends re-raise, so a plugin cannot swallow the error and
/// keep running.
struct Guard {
    left: Cell<u32>,
    deadline: Cell<Instant>,
    exhausted: Cell<bool>,
    /// The call ran out of time with instructions to spare.
    timed_out: Cell<bool>,
}

impl Guard {
    fn new() -> Self {
        Self {
            left: Cell::new(INSTRUCTION_BUDGET),
            deadline: Cell::new(Instant::now() + CALL_DEADLINE),
            exhausted: Cell::new(false),
            timed_out: Cell::new(false),
        }
    }

    fn arm(&self) {
        self.arm_for(INSTRUCTION_BUDGET, CALL_DEADLINE);
    }

    fn arm_draw(&self) {
        self.arm_for(DRAW_BUDGET, draw_deadline());
    }

    fn arm_for(&self, budget: u32, deadline: Duration) {
        self.left.set(budget);
        self.deadline.set(Instant::now() + deadline);
        self.exhausted.set(false);
        self.timed_out.set(false);
    }

    fn tick(&self) -> mlua::Result<VmState> {
        let left = self.left.get();
        let late = Instant::now() >= self.deadline.get();
        if self.exhausted.get() || left < HOOK_STEP || late {
            if late && left >= HOOK_STEP && !self.exhausted.get() {
                self.timed_out.set(true);
            }
            self.exhausted.set(true);
            return Err(budget_error());
        }
        self.left.set(left - HOOK_STEP);
        Ok(VmState::Continue)
    }
}

fn hook_triggers() -> HookTriggers {
    HookTriggers::new().every_nth_instruction(HOOK_STEP)
}

fn budget_error() -> mlua::Error {
    mlua::Error::runtime("instruction budget exceeded")
}

/// Turns a panic inside a plugin call into an error, so one plugin's bug
/// disables that plugin instead of the app. Needs `panic = "unwind"`.
pub(super) fn contain_panics<T>(call: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _inside = Inside::enter();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(call))
        .unwrap_or_else(|_| Err("internal error while running the plugin".to_owned()))
}

thread_local! {
    static CONTAINED: Cell<u32> = const { Cell::new(0) };
}

/// Marks the thread as inside [`contain_panics`] until dropped, also while
/// unwinding.
struct Inside;

impl Inside {
    fn enter() -> Self {
        CONTAINED.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        CONTAINED.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Only a panic inside a plugin call is survivable; every other one ends the
/// process as `panic = "abort"` did.
pub(super) fn aborts_on_panic(contained_depth: u32) -> bool {
    contained_depth == 0
}

pub(super) fn contained_depth() -> u32 {
    CONTAINED.try_with(Cell::get).unwrap_or(0)
}

/// Chains after the panic hook already installed, so the panic log is still
/// written before the process aborts.
pub fn install_abort_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if aborts_on_panic(contained_depth()) {
            std::process::abort();
        }
    }));
}

pub struct Runtime {
    lua: Lua,
    handlers: Table,
    guard: Rc<Guard>,
    slow_draws: Cell<u8>,
    slow_since: Cell<Option<Instant>>,
    toasts: Toasts,
    overrides: Overrides,
    draw: Rc<draw::Registry>,
    ext: Rc<extend::Registry>,
    net: Calls,
    gpu: gpu_driver::Calls,
}

impl Runtime {
    /// Creates the sandbox and runs `entry` (a path inside `root`).
    pub fn start(
        plugin_id: &str,
        root: &Path,
        entry: &str,
        link: &Link,
        own: &Local,
    ) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let entry = resolve_inside(&root, Path::new(entry))?;
        let lua = Lua::new_with(
            StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            LuaOptions::new().catch_rust_panics(false),
        )
        .map_err(|error| error.to_string())?;
        let toasts = Toasts::default();
        let guard = Rc::new(Guard::new());
        let overrides = Overrides::default();

        type Parts = (
            Table,
            Rc<draw::Registry>,
            Rc<extend::Registry>,
            Calls,
            gpu_driver::Calls,
        );
        let setup = || -> mlua::Result<Parts> {
            restrict_base(&lua, &guard)?;
            lua.set_memory_limit(MEMORY_LIMIT)?;
            let ticking = Rc::clone(&guard);
            lua.set_hook(hook_triggers(), move |_, _| ticking.tick())?;
            let handlers = api::install(&lua, plugin_id, &toasts, link, &overrides, own)?;
            let draw = draw::install(&lua, plugin_id, link)?;
            let ext = extend::install(&lua, plugin_id)?;
            dj::install(&lua, &lua.globals().get::<Table>("spotifast")?, link, &ext)?;
            let calls = net::install(&lua)?;
            let gpu = gpu_driver::install(&lua)?;
            install_require(&lua, root.clone())?;
            Ok((handlers, draw, ext, calls, gpu))
        };
        let (handlers, draw, ext, net, gpu) = setup().map_err(|error| error.to_string())?;
        let runtime = Self {
            lua,
            handlers,
            guard,
            slow_draws: Cell::new(0),
            slow_since: Cell::new(None),
            toasts,
            overrides,
            draw,
            ext,
            net,
            gpu,
        };
        contain_panics(|| runtime.run_file(&entry))?;
        Ok(runtime)
    }

    /// Arms the budget for code that runs between frames, where animations
    /// must not read the last frame's clock.
    fn arm_event(&self) {
        self.draw.leave_frame();
        self.guard.arm();
    }

    fn run_file(&self, path: &Path) -> Result<(), String> {
        let source = read_source(path)?;
        self.arm_event();
        self.lua
            .load(source)
            .set_name(format!(
                "@{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ))
            .set_mode(ChunkMode::Text)
            .exec()
            .map_err(|error| error.to_string())
    }

    /// Calls every handler registered for the event, each under a fresh
    /// budget. The first failure stops the delivery and is returned.
    pub fn emit(&self, event: &Event) -> Result<(), String> {
        contain_panics(|| self.emit_inner(event).map_err(|error| error.to_string()))
    }

    fn emit_inner(&self, event: &Event) -> mlua::Result<()> {
        let Some(list) = self.handlers.get::<Option<Table>>(event.name())? else {
            return Ok(());
        };
        let handlers = list
            .sequence_values::<Function>()
            .collect::<mlua::Result<Vec<_>>>()?;
        for handler in handlers {
            let payload = api::payload(&self.lua, event)?;
            self.arm_event();
            handler.call::<()>(payload)?;
        }
        Ok(())
    }

    /// The palette colours this plugin currently overrides.
    pub fn theme_overrides(&self) -> Vec<(&'static str, [u8; 3])> {
        self.overrides
            .borrow()
            .iter()
            .map(|(name, color)| (*name, *color))
            .collect()
    }

    pub fn has(&self, surface: Surface) -> bool {
        self.draw.has(surface)
    }

    pub fn backdrop_opacity(&self) -> Option<f32> {
        self.draw.backdrop_opacity()
    }

    pub fn panel_title(&self) -> Option<String> {
        self.draw.panel_title()
    }

    /// See [`draw::Registry::forget_textures`].
    pub fn forget_textures(&self) {
        self.draw.forget_textures();
    }

    pub fn page_title(&self) -> Option<String> {
        self.draw.page_title()
    }

    pub fn mini_height(&self) -> Option<u32> {
        self.draw.mini_height()
    }

    pub fn mini_frame(&self) -> Option<String> {
        self.draw.mini_frame()
    }

    pub fn pip_options(&self) -> Option<draw::PipOptions> {
        self.draw.pip_options()
    }

    /// Runs the plugin's draw callback for `surface` under a fresh budget.
    pub fn draw(&self, surface: Surface, target: Target<'_>) -> Result<(), String> {
        let Some(function) = self.draw.function(surface) else {
            return Ok(());
        };
        let key = format!("{surface:?}");
        contain_panics(|| self.draw_with(&key, &function, target, None)).map(|_| ())
    }

    pub fn has_slot(&self, slot: Slot, mode: Mode) -> bool {
        self.draw.has_slot(slot, mode)
    }

    /// Runs the plugin's replacement of `slot`; `part` tells which part of
    /// the slot is drawn. Answers false when the plugin returned `false` to
    /// leave that part to the app.
    pub fn draw_slot(&self, slot: Slot, part: &str, target: Target<'_>) -> Result<bool, String> {
        let Some(function) = self.draw.slot_function(slot, Mode::Replace) else {
            return Ok(false);
        };
        let key = format!("{slot:?}:{part}");
        contain_panics(|| self.draw_with(&key, &function, target, Some(part)))
    }

    fn draw_with(
        &self,
        key: &str,
        function: &Function,
        target: Target<'_>,
        part: Option<&str>,
    ) -> Result<bool, String> {
        let Target {
            ui,
            palette,
            art,
            now_art,
            skin,
        } = target;
        self.draw.draw_or_reuse(key, ui, |ui| {
            self.draw.begin_frame(ui.ctx());
            let wall_start = Instant::now();
            let cpu_start = crate::profile::enabled().then(crate::profile::thread_cpu).flatten();
            self.guard.arm_draw();
            let target = Target {
                ui,
                palette,
                art,
                now_art,
                skin,
            };
            let outcome = draw::call(&self.lua, function, target, &self.draw, part);
            if outcome.is_err() && self.guard.timed_out.get() {
                let cpu = crate::profile::thread_cpu()
                    .zip(cpu_start)
                    .map(|(end, start)| end.saturating_sub(start));
                log::warn!(
                    "plugin draw {key} ran out of time: wall {:?}, cpu {cpu:?} (cpu counts in clock ticks of ~15.6 ms)",
                    wall_start.elapsed()
                );
                crate::profile::count("draw.deadline");
            }
            match outcome {
                Err(_) if self.guard.timed_out.get() && self.forgive_slow_draw(Instant::now()) => {
                    Ok(false)
                }
                outcome => outcome.map_err(|error| error.to_string()),
            }
        })
    }

    /// Whether a draw that ran out of time is let off: a few within a
    /// window, counted for the whole plugin, so slow draws cannot be kept up.
    fn forgive_slow_draw(&self, now: Instant) -> bool {
        let fresh = self
            .slow_since
            .get()
            .is_none_or(|since| now.duration_since(since) > SLOW_DRAW_WINDOW);
        if fresh {
            self.slow_since.set(Some(now));
            self.slow_draws.set(0);
        }
        if self.slow_draws.get() >= SLOW_DRAWS_FORGIVEN {
            return false;
        }
        self.slow_draws.set(self.slow_draws.get() + 1);
        true
    }

    /// Runs the plugin's wrapper of `slot` and reads what it asks for.
    pub fn place(
        &self,
        slot: Slot,
        part: &str,
        ctx: &egui::Context,
        region: egui::Rect,
    ) -> Result<Placement, String> {
        let Some(function) = self.draw.slot_function(slot, Mode::Wrap) else {
            return Ok(Placement::IDENTITY);
        };
        self.draw.begin_frame(ctx);
        self.guard.arm_draw();
        contain_panics(|| {
            self.place_with(&function, part, ctx, region)
                .map_err(|error| error.to_string())
        })
    }

    fn place_with(
        &self,
        function: &Function,
        part: &str,
        ctx: &egui::Context,
        region: egui::Rect,
    ) -> mlua::Result<Placement> {
        let info = self.lua.create_table()?;
        info.set("part", part)?;
        info.set("width", region.width())?;
        info.set("height", region.height())?;
        let (time, dt) = ctx.input(|input| (input.time, draw::frame_dt(input)));
        info.set("time", time)?;
        info.set("dt", dt)?;
        Placement::from_lua(function.call::<Option<Table>>(info)?)
    }

    /// In how many seconds the plugin wants its next frame, when it is
    /// animating or asked for one since the last call.
    pub fn take_repaint(&self) -> Option<f64> {
        self.draw.take_repaint()
    }

    pub fn extensions(&self) -> &extend::Registry {
        &self.ext
    }

    /// Whether the plugin switched Spotify DJ on.
    pub fn dj_enabled(&self) -> bool {
        self.ext.enables(extend::Feature::Dj)
    }

    /// Calls a callback the plugin registered, under a fresh budget.
    pub fn invoke<A: mlua::IntoLuaMulti>(
        &self,
        function: &Function,
        args: A,
    ) -> Result<(), String> {
        self.arm_event();
        contain_panics(|| function.call::<()>(args).map_err(|error| error.to_string()))
    }

    /// HTTP requests the plugin queued since the last call.
    pub fn take_requests(&self) -> Vec<Request> {
        self.net.take()
    }

    /// Hands a finished HTTP request to its callback, under a fresh budget.
    pub fn deliver_http(&self, id: i64, outcome: &Outcome) -> Result<(), String> {
        self.arm_event();
        contain_panics(|| {
            self.net
                .deliver(&self.lua, id, outcome)
                .map_err(|error| error.to_string())
        })
    }

    /// Graphics driver calls the plugin queued since the last call.
    pub fn take_gpu_requests(&self) -> Vec<i64> {
        self.gpu.take()
    }

    /// Hands the answer to a graphics driver call to its callback, under a
    /// fresh budget.
    pub fn deliver_gpu(&self, id: i64, answer: &gpu_driver::Answer) -> Result<(), String> {
        self.arm_event();
        contain_panics(|| {
            self.gpu
                .deliver(id, answer)
                .map_err(|error| error.to_string())
        })
    }

    pub fn take_toasts(&self) -> Vec<String> {
        std::mem::take(&mut self.toasts.borrow_mut())
    }

    /// Runs a chunk of Lua source in the sandbox. Test support.
    #[cfg(test)]
    pub fn eval<T: mlua::FromLuaMulti>(&self, source: &str) -> Result<T, String> {
        self.arm_event();
        self.lua
            .load(source)
            .eval()
            .map_err(|error| error.to_string())
    }
}

/// Drops the base functions that read files, pins `load` to text mode (no
/// binary chunks), makes the error-catching functions re-raise an exhausted
/// budget, and caps the library functions that run long inside C.
fn restrict_base(lua: &Lua, guard: &Rc<Guard>) -> mlua::Result<()> {
    let globals = lua.globals();
    for name in ["dofile", "loadfile", "require"] {
        globals.set(name, Value::Nil)?;
    }
    let state = Rc::clone(guard);
    let reraise = lua.create_function(move |_, results: Variadic<Value>| {
        if state.exhausted.get() {
            return Err(budget_error());
        }
        Ok(results)
    })?;
    let ticking = Rc::clone(guard);
    let new_thread = lua.create_function(move |lua, body: Function| {
        let thread = lua.create_thread(body)?;
        let ticking = Rc::clone(&ticking);
        thread.set_hook(hook_triggers(), move |_, _| ticking.tick())?;
        Ok(thread)
    })?;
    lua.load(
        r#"
        local reraise, new_thread, max_plain, max_subject, small_subject, max_pattern,
              small_quantifiers, medium_quantifiers, max_rep, max_move = ...
        local raw_load, raw_pcall, raw_xpcall = load, pcall, xpcall
        local raw_resume, pack, unpack = coroutine.resume, table.pack, table.unpack
        coroutine.create = new_thread
        coroutine.wrap = function(body)
          local thread = new_thread(body)
          return function(...)
            local results = pack(raw_resume(thread, ...))
            if not results[1] then error(results[2], 0) end
            return unpack(results, 2, results.n)
          end
        end
        load = function(chunk, name, _, ...) return raw_load(chunk, name, "t", ...) end
        pcall = function(...) return reraise(raw_pcall(...)) end
        xpcall = function(...) return reraise(raw_xpcall(...)) end
        coroutine.resume = function(...) return reraise(raw_resume(...)) end

        local raw_gsub, raw_find = string.gsub, string.find
        local function text(value)
          if type(value) == "number" then return tostring(value) end
          return value
        end
        local function refuse(name, why)
          error("string." .. name .. ": " .. why .. " for plugin sandbox", 3)
        end
        for _, name in ipairs({ "find", "match", "gmatch", "gsub" }) do
          local raw = string[name]
          string[name] = function(subject, pattern, init, extra, ...)
            local text_subject, text_pattern = text(subject), text(pattern)
            local plain = name == "find" and extra
            if type(text_subject) == "string" and #text_subject > max_plain then
              refuse(name, "subject too long")
            end
            if type(text_pattern) == "string" then
              if #text_pattern > max_pattern then
                refuse(name, "pattern too long")
              end
              if not plain then
                local length = type(text_subject) == "string" and #text_subject or 0
                if length > max_subject then
                  refuse(name, "subject too long for pattern matching (use plain find, spotifast.text.split or spotifast.json)")
                end
                local _, quantifiers = raw_gsub(text_pattern, "[%*%+%-%?]", "")
                local allowed = length <= small_subject and small_quantifiers or medium_quantifiers
                if quantifiers > allowed
                  or raw_find(text_pattern, "%b", 1, true)
                  or raw_find(text_pattern, "%f", 1, true)
                  or raw_find(text_pattern, "%%[1-9]") then
                  refuse(name, "pattern too complex")
                end
              end
            end
            if name == "gsub" and type(init) == "string" and #init > max_pattern then
              refuse(name, "replacement too long")
            end
            return raw(subject, pattern, init, extra, ...)
          end
        end

        local raw_setmetatable = setmetatable
        setmetatable = function(target, metatable)
          if type(metatable) == "table" and rawget(metatable, "__gc") ~= nil then
            error("__gc is not available in the plugin sandbox", 2)
          end
          return raw_setmetatable(target, metatable)
        end

        local raw_move = table.move
        table.move = function(source, first, last, ...)
          if type(first) == "number" and type(last) == "number" and last - first >= max_move then
            error("table.move: range too large for plugin sandbox", 2)
          end
          return raw_move(source, first, last, ...)
        end

        local raw_rep = string.rep
        string.rep = function(s, n, sep)
          local unit = #tostring(s) + (sep ~= nil and #tostring(sep) or 0)
          if unit * (tonumber(n) or 0) > max_rep then
            error("string.rep: result too large", 2)
          end
          return raw_rep(s, n, sep)
        end
        "#,
    )
    .set_mode(ChunkMode::Text)
    .call::<()>((
        reraise,
        new_thread,
        MAX_PLAIN_SUBJECT,
        MAX_PATTERN_SUBJECT,
        SMALL_SUBJECT,
        MAX_PATTERN,
        SMALL_SUBJECT_QUANTIFIERS,
        MEDIUM_SUBJECT_QUANTIFIERS,
        MAX_REP_BYTES,
        MAX_MOVE_ELEMENTS,
    ))
}

/// `require "a.b"` loads `<plugin>/a/b.lua` and nothing outside the plugin
/// folder.
fn install_require(lua: &Lua, root: PathBuf) -> mlua::Result<()> {
    let loaded = lua.create_table()?;
    let require = lua.create_function(move |lua, name: String| {
        let cached: Value = loaded.get(name.as_str())?;
        if !cached.is_nil() {
            return Ok(cached);
        }
        let relative = module_path(&name).map_err(mlua::Error::runtime)?;
        let path = resolve_inside(&root, &relative).map_err(mlua::Error::runtime)?;
        let source = read_source(&path).map_err(mlua::Error::runtime)?;
        let value: Value = lua
            .load(source)
            .set_name(format!("@{name}"))
            .set_mode(ChunkMode::Text)
            .call(())?;
        let value = if value.is_nil() {
            Value::Boolean(true)
        } else {
            value
        };
        loaded.set(name.as_str(), value.clone())?;
        Ok(value)
    })?;
    lua.globals().set("require", require)
}

fn module_path(name: &str) -> Result<PathBuf, String> {
    let valid = !name.is_empty()
        && name.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    if !valid {
        return Err(format!("invalid module name {name:?}"));
    }
    let mut path: PathBuf = name.split('.').collect();
    path.set_extension("lua");
    Ok(path)
}

/// Resolves a relative path inside `root`, refusing anything that climbs out
/// (`..`, absolute paths, symlinks pointing elsewhere). `root` must be
/// canonical.
pub(super) fn resolve_inside(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let plain = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    if !plain || relative.as_os_str().is_empty() {
        return Err(format!(
            "path {relative:?} must stay inside the plugin folder"
        ));
    }
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("{}: {error}", relative.display()))?;
    if !path.starts_with(root) {
        return Err(format!("path {relative:?} leaves the plugin folder"));
    }
    Ok(path)
}

fn read_source(path: &Path) -> Result<String, String> {
    let describe = |error: std::io::Error| format!("{}: {error}", path.display());
    let size = std::fs::metadata(path).map_err(describe)?.len();
    if size > MAX_SOURCE_BYTES {
        return Err(format!("{} is larger than 1 MiB", path.display()));
    }
    std::fs::read_to_string(path).map_err(describe)
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn running_out_of_time_with_instructions_to_spare_counts_as_a_timeout() {
        let guard = Guard::new();
        guard.arm_for(DRAW_BUDGET, Duration::ZERO);
        assert!(guard.tick().is_err());
        assert!(guard.timed_out.get());
    }

    #[test]
    fn running_out_of_instructions_is_not_a_timeout() {
        let guard = Guard::new();
        guard.arm_for(0, Duration::from_secs(60));
        assert!(guard.tick().is_err());
        assert!(!guard.timed_out.get());
    }
}
