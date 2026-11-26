//! One sandboxed Lua state per plugin.
//!
//! Lua runs on the calling thread under an instruction budget (a count hook)
//! and a memory limit. Every failure is an `Err`; nothing here panics.

use std::cell::Cell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use mlua::{ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

use super::api::{self, Toasts};
use super::events::Event;

/// Instructions a single call into Lua may run.
pub const INSTRUCTION_BUDGET: u32 = 2_000_000;
/// Hook granularity: the budget is checked every this many instructions.
const HOOK_STEP: u32 = 1_000;
/// Memory one plugin may hold.
pub const MEMORY_LIMIT: usize = 16 * 1024 * 1024;
const MAX_SOURCE_BYTES: u64 = 1024 * 1024;

pub struct Runtime {
    lua: Lua,
    handlers: Table,
    budget: Rc<Cell<u32>>,
    toasts: Toasts,
}

impl Runtime {
    /// Creates the sandbox and runs `entry` (a path inside `root`).
    pub fn start(plugin_id: &str, root: &Path, entry: &str) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let entry = resolve_inside(&root, Path::new(entry))?;
        let lua = Lua::new_with(
            StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            LuaOptions::default(),
        )
        .map_err(|error| error.to_string())?;
        let toasts = Toasts::default();
        let budget = Rc::new(Cell::new(INSTRUCTION_BUDGET));

        let setup = || -> mlua::Result<Table> {
            restrict_base(&lua)?;
            lua.set_memory_limit(MEMORY_LIMIT)?;
            let counter = Rc::clone(&budget);
            lua.set_hook(
                HookTriggers::new().every_nth_instruction(HOOK_STEP),
                move |_, _| {
                    let left = counter.get();
                    if left < HOOK_STEP {
                        return Err(mlua::Error::runtime("instruction budget exceeded"));
                    }
                    counter.set(left - HOOK_STEP);
                    Ok(VmState::Continue)
                },
            )?;
            let handlers = api::install(&lua, plugin_id, &toasts)?;
            install_require(&lua, root.clone())?;
            Ok(handlers)
        };
        let handlers = setup().map_err(|error| error.to_string())?;
        let runtime = Self {
            lua,
            handlers,
            budget,
            toasts,
        };
        runtime.run_file(&entry)?;
        Ok(runtime)
    }

    fn run_file(&self, path: &Path) -> Result<(), String> {
        let source = read_source(path)?;
        self.budget.set(INSTRUCTION_BUDGET);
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
        self.emit_inner(event).map_err(|error| error.to_string())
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
            self.budget.set(INSTRUCTION_BUDGET);
            handler.call::<()>(payload)?;
        }
        Ok(())
    }

    pub fn take_toasts(&self) -> Vec<String> {
        std::mem::take(&mut self.toasts.borrow_mut())
    }

    /// Runs a chunk of Lua source in the sandbox. Test support.
    #[cfg(test)]
    pub fn eval<T: mlua::FromLuaMulti>(&self, source: &str) -> Result<T, String> {
        self.budget.set(INSTRUCTION_BUDGET);
        self.lua
            .load(source)
            .eval()
            .map_err(|error| error.to_string())
    }
}

/// Drops the base functions that read files and pins `load` to text mode, so
/// no binary chunk can be loaded.
fn restrict_base(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    for name in ["dofile", "loadfile", "require"] {
        globals.set(name, Value::Nil)?;
    }
    lua.load(
        r#"
        local raw_load = load
        load = function(chunk, name, _, ...) return raw_load(chunk, name, "t", ...) end
        "#,
    )
    .set_mode(ChunkMode::Text)
    .exec()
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
