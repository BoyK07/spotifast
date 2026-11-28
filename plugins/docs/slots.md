# Slots and animation

A slot is a named part of the built-in interface that a plugin can change.
There are two ways:

- **wrap**: the app draws the slot as usual, then the plugin moves, scales or
  fades what was drawn;
- **replace**: the plugin draws the slot instead of the app.

## Slots

| Name | What it is | `info.part` values |
|---|---|---|
| `"cover"` | Every place the current cover is drawn | `"player_bar"`, `"sidebar"` (the docked cover), `"fullscreen"` (the big cover in full-screen lyrics), `"heading"` (the small cover in the lyrics heading) |
| `"now_playing"` | The title, artist and cover block on the left of the player bar | `""` |
| `"lyrics"` | The lyrics view | `"panel"` (side panel), `"fullscreen"` (full-screen lyrics) and `"backdrop"` (the full-screen background) |
| `"lyrics_page"` | Everything under the heading of full-screen lyrics in a wide window: the cover, the song and the lyrics. Replace only; while it is replaced the `"cover"` and `"lyrics"` slots are not asked for their `"fullscreen"` part. It is not offered while the queue is docked there or in a window too narrow for the cover beside the words | `"fullscreen"` |
| `"playbar"` | The whole player bar | `""` |

A slot that appears in several places (the cover) is asked once per place;
`info.part` says which one.

## `spotifast.slot.wrap(name, fn)`

```lua
spotifast.slot.wrap(name, function(info)
  return { x = 0, y = 0, scale = 1, opacity = 1 }   -- or nil
end)
```

`fn` is called every time the slot is drawn and returns nil (leave it alone)
or a table with any of:

| Field | Meaning | Range |
|---|---|---|
| `x`, `y` | Offset in points | -4000 to 4000 |
| `scale` | Scale about the slot's centre | 0 to 4 |
| `opacity` | Fade | 0 to 1 |

Values outside the range are clamped; a value that is not a finite number
raises an error. `info` holds `part`, `width` and `height` (of the slot's
region), and the clock `time` and `dt`.

Only pixels move: clickable areas stay where the app put them, so a lasting
offset or scale on the playbar or lyrics makes clicks miss. Use wrap for
short effects. Several plugins
can wrap the same slot: offsets add, scales and opacities multiply. One
wrapper per slot per plugin; registering again replaces it.

```lua
-- Make the cover bob up and down.
spotifast.slot.wrap("cover", function(info)
  spotifast.request_repaint()
  return { y = 4 * math.sin(info.time * 3) }
end)
```

## `spotifast.slot.replace(name, fn)`

```lua
spotifast.slot.replace(name, function(ui, painter, info)
  -- draw the slot
end)
```

`fn` draws the slot; it receives the same `ui`, `painter` and `info` as any
[draw callback](drawing.md#the-callback), plus `info.part`, and draws inside
the slot's region. Return `false` to decline a part: the app draws that part
itself. For a slot with several parts, return `false` for the parts you do
not handle:

```lua
spotifast.slot.replace("cover", function(ui, painter, info)
  if info.part ~= "player_bar" then return false end
  painter:rect(0, 0, info.width, info.height, "#1db954", info.width / 2)
  painter:text(info.width / 2, info.height / 2 - 8, "Cover",
    { size = 14, align = "center", color = "#000000" })
end)
```

Rules:

- Only one plugin replaces a slot: if several try, the one that started most
  recently wins.
- If the replacement raises an error, the plugin is disabled and the app
  draws the built-in slot.
- Slot callbacks run under the draw budget: 250 000 instructions and 50 ms
  per call, not per frame, so a plugin with several callbacks can use
  several budgets in one frame (see [Sandbox](sandbox.md)).
- While a plugin draws a slot, wrappers are not consulted for it.

## Animation

Animated values are tweens kept by the host, one set per plugin.

### `spotifast.anim.to(key, target [, opts])`

Returns the current value of the named tween, moving toward `target`.

```lua
local x = spotifast.anim.to("x", 100, { duration = 0.5, ease = "in_out" })
```

- The first call for a key starts at `target` (no animation).
- Calling with a new `target` starts a tween from wherever the value is now.
- `opts.duration` is in seconds (default 0.25, clamped to 0 to 10).
- `opts.ease` is `"linear"`, `"in"`, `"out"` (default) or `"in_out"`; any
  other value raises an error.
- `target` and `duration` must be finite numbers.
- A tween advances only when you ask for its value, and asks the app for
  another frame only while the value has not reached its target, so a
  finished animation costs no repaints.
- With the owner's reduced-motion preference on, every value is at its target
  at once.
- Keys are 1 to 64 characters; at most 64 values per plugin.

Call it from draw callbacks and wrappers (they run on every frame). A tween
started from an event handler starts with the next frame drawn.

### `spotifast.anim.set(key, value)`

Puts `key` at `value` immediately, without animating. The next `to` with
another target animates from `value`.

```lua
spotifast.on("track_changed", function()
  spotifast.anim.set("slide", 36)    -- jump down...
  spotifast.anim.set("fade", 0)
end)

spotifast.slot.wrap("cover", function()
  local options = { duration = 0.35, ease = "out" }
  return {                            -- ...and glide back
    y = spotifast.anim.to("slide", 0, options),
    opacity = spotifast.anim.to("fade", 1, options),
  }
end)
```

### `spotifast.request_repaint()`

Asks for one more frame after this one. Use it for motion that is a function
of `info.time` (as in the bobbing cover above); animation through
`spotifast.anim.to` asks for frames by itself. Repaints requested this way
come about every 33 ms at most and never while the window is minimized.
