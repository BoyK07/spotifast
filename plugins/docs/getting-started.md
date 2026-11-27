# Getting started

## Where plugins live

Every plugin is a folder in the plugins folder. Open it from the Plugins
page (sidebar), "Open plugins folder". It is the `plugins` folder inside Spotifast's
config folder (a portable install keeps it inside `spotifast-data`).

The folder name must equal the plugin's `id`. Folders whose name starts with
a dot are ignored.

New plugin folders are picked up when you press "Reload all" in the Plugins
section (or "Reload" on a single plugin, which also re-reads its files).

A plugin that is not mentioned in `plugins.json` (Spotifast's own record of
which plugins are on) starts enabled, except the plugins copied from the starter set on the first run,
which wait for the owner to switch them on. The owner can switch any plugin off on
the Plugins page; a disabled plugin is not run at all.

## The smallest plugin

`plugin.toml`:

```toml
id = "hello"
name = "Hello"
version = "0.1.0"
api_version = 1
entry = "main.lua"
```

`main.lua`:

```lua
spotifast.on("track_changed", function(track)
  spotifast.toast("Now playing: " .. track.title)
end)
```

The entry file runs once when the plugin starts. It registers handlers and
draw callbacks, then returns; the host calls them later. Everything the
plugin does happens inside those calls.

## The loop

1. Edit your Lua file.
2. Plugins page, open your plugin, press "Reload". It restarts from a clean
   Lua state; a plugin that started catches up on the current track (see
   [Events](events.md#catching-up-on-start)).
3. Look at the status line under the plugin name: `Running`, `Disabled`, or
   `Failed: <reason>`.

## Errors

- A syntax error, a missing file or an error in the entry file marks the
  plugin `Failed` and shows the message in the Plugins section.
- An error raised inside an event handler, a button, shortcut, menu or dialog
  callback, an HTTP callback, or a draw callback stops the plugin: a toast
  says "Plugin <id> disabled: <message>", and the status becomes `Failed`.
  Press Reload to start it again.
- Running out of instructions or time inside one call is such an error (see
  [Sandbox](sandbox.md)). `pcall` cannot swallow it.

Use `pcall` for errors you expect and want to handle (for example a bad JSON
reply):

```lua
local ok, value = pcall(spotifast.json.decode, "not json")
if not ok then
  spotifast.log("could not parse:", value)
end
```

## Logging

`print` and `spotifast.log` do the same thing: they write their arguments,
separated by tabs, to Spotifast's log at info level, prefixed with
`[plugin <id>]`.

```lua
spotifast.log("loaded, api version", spotifast.api_version)
print("same as log")
```

## API version

`spotifast.api_version` is a number: `1` for this host. The manifest's
`api_version` must equal it; a plugin written for another version is refused
with a message saying which version this Spotifast provides.

## What a plugin can see of the player

Everything arrives as plain Lua tables. A plugin cannot reach the network
unless the manifest lists hosts and the owner approves them, cannot touch
files outside its own folder (and then only through `require`), and cannot
call into Spotifast except through the `spotifast` table. See
[Sandbox](sandbox.md).
