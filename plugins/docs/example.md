# Worked example: `listening-log`

[`plugins/listening-log`](../listening-log) is a complete plugin that
counts the tracks you play, lists the latest ones and shows progress toward a
goal. It uses events, storage, manifest settings, a panel, a top-bar button, a
shortcut, `require` and a slot. The plugin is loaded by the host's tests
(`example_listening_log_*` in `src/plugins/tests.rs`), so it keeps working.

```
listening-log/
  plugin.toml
  main.lua
  lib/history.lua
```

## `plugin.toml`

```toml
id = "listening-log"
name = "Listening log"
version = "0.1.0"
author = "BoyK07"
description = "Counts the tracks you play and lists the latest ones in a side panel."
api_version = 1
entry = "main.lua"

[[settings]]
key = "goal"
type = "number"
label = "Session goal"
description = "Tracks to play in one session before the plugin congratulates you."
min = 1
max = 200
step = 1
default = 20

[[settings]]
key = "announce"
type = "bool"
label = "Announce the goal"
description = "Show a toast when the goal is reached."
default = true

[[settings]]
key = "layout"
type = "choice"
label = "Panel layout"
choices = ["detailed", "compact"]
default = "detailed"

[[settings]]
key = "bar"
type = "color"
label = "Progress bar colour"
default = "#1db954"
```

Four settings of four different types, which the owner changes in its detail view
on the Plugins page. There is no `[permissions]` table: the plugin needs no network.

## `lib/history.lua`: storage and `require`

```lua
local history = {}

local MAX_ENTRIES = 8
local entries = spotifast.storage.get("recent") or {}

function history.entries()
  return entries
end

function history.last_uri()
  return spotifast.storage.get("last_uri")
end

function history.add(track)
  spotifast.storage.set("last_uri", track.uri)
  table.insert(entries, 1, {
    title = track.title,
    artist = table.concat(track.artists, ", "),
  })
  while #entries > MAX_ENTRIES do
    table.remove(entries)
  end
  spotifast.storage.set("recent", entries)
end

function history.total()
  return spotifast.storage.get("total") or 0
end

function history.count_play()
  spotifast.storage.set("total", history.total() + 1)
end

return history
```

The module reads the stored list once, keeps it in a local, and writes it
back whenever it changes. `spotifast.storage` writes to disk a second after
the first change, so calling `set` on every track is cheap.

## `main.lua`

```lua
local history = require("lib.history")

local settings = spotifast.settings.all()
local session = 0
local playing = false
```

`spotifast.settings.all()` gives the current values of the four manifest
settings. `session` and `playing` are plain Lua state: they live as long as
the plugin runs.

### Events

```lua
spotifast.on("track_changed", function(track)
  if track.uri == history.last_uri() then
    return
  end
  session = session + 1
  history.add(track)
  history.count_play()
  if settings.announce and session == settings.goal then
    spotifast.toast("Goal reached: " .. session .. " tracks this session")
  end
  spotifast.anim.set("pulse", 1.1)
end)

spotifast.on("playback_changed", function(state)
  playing = state.playing
end)

spotifast.on("settings_changed", function(change)
  settings[change.key] = change.value
end)
```

`track_changed` runs once for the track that is playing when the plugin
starts, and then for every new track; the plugin ignores a track it has
already logged, so a restart or reload does not count it twice. `settings_changed` keeps the local copy
of the settings current.

### The panel

```lua
local function progress_bar(ui, painter, info)
  local x, y, w, h = ui:allocate(info.width, 10)
  local done = math.min(session / settings.goal, 1)
  painter:rect(x, y, w, h, "#ffffff22", 5)
  if done > 0 then
    painter:rect(x, y, w * done, h, settings.bar, 5)
  end
end

spotifast.panel.set("Listening log", function(ui, painter, info)
  ui:label(playing and "Playing" or "Paused", { size = 12, color = "#999999" })
  ui:label("This session", { bold = true, size = 16 })
  progress_bar(ui, painter, info)
  ui:label(session .. " of " .. math.floor(settings.goal) .. " tracks")
  ui:space(8)

  if settings.layout == "detailed" then
    ui:label("Latest", { bold = true })
    for _, entry in ipairs(history.entries()) do
      ui:label(entry.title .. " - " .. entry.artist, { size = 12 })
    end
    ui:separator()
  end

  ui:label("All time: " .. history.total() .. " tracks")
  if ui:button("Reset session") then
    session = 0
  end
end)
```

`ui:allocate` reserves a 10-point-tall strip in the layout and returns its
rectangle, which `painter` then fills: a grey track, and the colour from the
`bar` setting on top for the fraction done. Everything else is `ui` widgets
in layout order.

### Button and shortcut

```lua
spotifast.button.topbar("LL", "Listening log", function()
  spotifast.panel.toggle()
end)

if not spotifast.shortcut("ctrl+shift+j", function() spotifast.panel.toggle() end) then
  spotifast.log("ctrl+shift+j is taken")
end
```

A panel does not show up by itself; both open it. `spotifast.shortcut`
returns `false` when the combination belongs to the app, so the plugin logs
it rather than failing.

### The slot

```lua
spotifast.slot.wrap("cover", function()
  return { scale = spotifast.anim.to("pulse", 1, { duration = 0.4, ease = "out" }) }
end)
```

Wrapping the `cover` slot lets the plugin scale the cover every time it is
drawn. `track_changed` sets the `pulse` tween to 1.1 with `anim.set`; the
wrapper then eases it back to 1 over 0.4 seconds, and the app repaints only
while that runs.
