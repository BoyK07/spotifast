# Sandbox

Every plugin gets its own Lua 5.4 state. Nothing is shared between plugins.

## What is available

| Library | Available |
|---|---|
| Base functions (`print`, `pairs`, `ipairs`, `pcall`, `error`, `tostring`, `type`, `select`, `setmetatable`, ...) | yes, except the ones below |
| `string`, `table`, `math`, `utf8`, `coroutine` | yes, with the limits below |
| `io`, `os`, `package`, `debug` | no |
| `dofile`, `loadfile` | no |
| `load` | yes, text chunks only (no precompiled binary chunks) |
| `require` | replaced: loads Lua files from the plugin's own folder |
| `spotifast` | the plugin API, described in these docs |

There is no file access, no clock (`os.time`, `os.clock`) and no process
access. For time inside a draw callback use `info.time`; for the playback
position use the player's `position_ms`.

`print` is `spotifast.log`.

## `require`

`require("lib.history")` loads `lib/history.lua` from the plugin folder and
returns what the file returns (or `true` if it returns nothing). The result
is cached per plugin. Module names are dot-separated words of letters,
digits and `_`; the file must be inside the plugin folder (no `..`, no
symlink pointing out) and at most 1 MiB. Files are loaded as text.

```lua
-- lib/clamp.lua
return function(value, low, high)
  return math.max(low, math.min(high, value))
end
```

```lua
-- main.lua
local clamp = require("lib.clamp")
spotifast.log(clamp(150, 0, 100))
```

## Limits

Every call into Lua is limited, so a plugin cannot freeze the app. All of
these raise an error that stops the plugin; `pcall` and `xpcall` cannot
swallow a budget error.

| Limit | Value |
|---|---|
| Instructions per call (entry file, event handlers, button, menu, shortcut, dialog and HTTP callbacks) | 2 000 000 |
| Wall-clock time per such call | 100 ms |
| Instructions per draw or slot callback (per call, not per frame) | 250 000 |
| Wall-clock time per draw or slot callback | 50 ms |
| Memory per plugin | 16 MiB |
| Size of the entry file and of each required file | 1 MiB |

The budget restarts for every call. The entry file is one call: do the work
in handlers, not at load.

### Library limits

Some library functions run in C where the instruction budget cannot
interrupt them, so they are capped:

- `string.find`, `match`, `gmatch`, `gsub`: the subject can be at most 1 MiB
  for a plain `find`, and at most 4096 bytes for pattern matching (use plain
  `find`, `spotifast.text.split` or `spotifast.json` for big texts). Patterns
  are at most 256 bytes and limited in complexity: at most 3 of `* + - ?` on
  subjects up to 256 bytes and 1 on longer ones; `%b`, `%f` and back
  references (`%1`) are refused. A `gsub` replacement string is at most 256
  bytes.
- `string.rep`: the result can be at most 4 MiB.
- `table.move`: a range of at most 1 000 000 elements.
- `setmetatable` refuses a metatable with `__gc`.
- Coroutines work (`coroutine.create`, `wrap`, `resume`) and run under the
  same budget as the call that resumes them.

```lua
-- Splitting big text: use spotifast.text.split, not a pattern loop.
local lines = spotifast.text.split(big_text, "\n")
```

## What a plugin cannot do

- Read or write files, other than loading its own Lua files with `require`
  and keeping data with `spotifast.storage`.
- Open network connections other than `spotifast.http` to hosts the owner
  approved ([Network](network.md)).
- Change graphics driver settings, other than the one present method the
  owner allowed ([Graphics driver](gpu-driver.md)).
- Draw images from arbitrary URLs ([Drawing](drawing.md#images)).
- Press the app's own keyboard shortcuts, or listen to keys other than the
  ones it registers ([Interface](interface.md#shortcuts)).
- Run code when it is not being called: nothing runs between calls, and
  there are no timers. React to events (`position` about four times a second
  is the closest thing) or to draw frames.
- Change its own settings, or another plugin's data.
