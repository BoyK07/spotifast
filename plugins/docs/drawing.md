# Drawing

A plugin draws by registering callbacks. The app calls a callback whenever it
paints the surface the callback belongs to (every frame that surface is
visible), and hands it two objects to draw with.

| Surface | Register with | Where it shows |
|---|---|---|
| Backdrop | `spotifast.backdrop(fn [, options])` | Behind the whole window, behind the panels. Paint only. |
| Overlay | `spotifast.overlay(fn)` | Over the whole window, below dialogs and toasts. Paint only. |
| Panel | `spotifast.panel.set(title, fn)` | Right-hand panel, shared with Queue, Lyrics and Activity |
| Page | `spotifast.page.set(title, fn)` | A page in the sidebar |
| Mini window | `spotifast.mini.set(height, fn)` | Extra window in the Winamp-style mini player |
| Picture-in-picture | `spotifast.pip.set(options, fn)` | A small always-on-top window that replaces the app window while it is open |

Replacing parts of the built-in interface is covered in
[Slots and animation](slots.md).

## The callback

```text
function(ui, painter, info)
```

- `ui` lays out and reads widgets: labels, buttons, sliders, text inputs.
- `painter` draws shapes and images at coordinates you choose.
- `info` is a table about this call.

Both objects exist only for the duration of the call. Keep nothing from them:
a stored `ui` or `painter` raises an error when used later. Keep your own
state in Lua variables instead.

Draw callbacks run on every frame, so keep them cheap. They run under a
smaller budget than event handlers (see [Sandbox](sandbox.md)), and an error
in one stops the plugin.

### `info`

| Field | Meaning |
|---|---|
| `width`, `height` | Free space at the start of the callback, in points |
| `time` | Seconds on the app clock, for animation |
| `dt` | Seconds since the previous frame |
| `scale` | Screen scale (pixels per point) |
| `pointer` | `{ x, y, down }` relative to the surface's top-left, or nil when the pointer is outside the window |
| `wheel` | How far the mouse wheel or touchpad scrolled this frame, in points; positive when the content should move down |
| `hovered` | `true` while the pointer is inside the surface's area (for showing controls only on hover) |

### Coordinates

`painter` coordinates are relative to where the callback's layout started
(the surface's top-left corner): `(0, 0)` is that corner, x grows right, y
grows down, units are points. `ui:allocate`, `ui:pointer` and `info.pointer`
use the same coordinates.

## Backdrop

```text
spotifast.backdrop(fn [, { opacity = 0.6 }])
```

`fn` paints behind the whole app, on top of the window's own colour. It only
paints: draw shapes and images, not widgets. It keeps painting while a dialog
is open. One backdrop per
plugin; registering again replaces the first (and its options), which is how
a plugin follows a setting.

Panels are opaque, so a backdrop would be hidden by them. While a backdrop
runs the window, panel and surface colours (`window`, `panel`, `surface`,
`surface_hover` and `surface_active` in [`theme()`](theme.md)) turn
translucent: they keep their colour and get `opacity` as alpha, from 0.1 to 1
(default 0.6). Text, outlines, menus and dialogs stay opaque, so text stays
readable as long as the backdrop is not too bright. `theme()` reports those
colours with their alpha. With several backdrops the lowest opacity wins and all of them draw.

A backdrop that does not change costs no repaints: the app skips frames
whose drawing is identical, so ask for repaints only while something moves.

```lua
-- Dim cover colours behind everything; held still, so the window stays idle.
spotifast.backdrop(function(ui, painter, info)
  painter:wash(0, 0, info.width, info.height, { time = 0, warp = 0, brightness = 0.5 })
end, { opacity = 0.55 })
```

## Overlay

```lua
spotifast.overlay(fn)
```

`fn` paints over the entire window. It takes no input: widgets cannot be
clicked, and the app underneath stays clickable. It is skipped while a dialog
or the update window is open. One overlay per plugin; registering again
replaces the first.

```lua
spotifast.overlay(function(ui, painter, info)
  local pointer = info.pointer
  if pointer then
    painter:circle(pointer.x, pointer.y, 14, "#ffffff22")
  end
end)
```

## Panel

```lua
spotifast.panel.set(title, fn)
spotifast.panel.open()
spotifast.panel.close()
spotifast.panel.toggle()
spotifast.panel.is_open()  --> boolean
```

`set` registers the panel (the title is cut at 60 characters). The panel does
not appear by itself: open it from a button, shortcut, menu item or event.
`open` and `toggle` raise an error when no panel is registered. One plugin
shows its panel at a time, and opening it closes Queue, Lyrics and Activity
(opening one of those closes the plugin panel). The panel has a title bar
with a close button and can be resized; its width is remembered.

```lua
spotifast.panel.set("Stats", function(ui, painter, info)
  local track = spotifast.now_playing()
  ui:label(track and track.title or "Nothing playing", { bold = true })
end)

spotifast.button.topbar("St", "Stats", function() spotifast.panel.toggle() end)
```

```lua
-- Open the panel for a new track, close it again from a shortcut.
spotifast.on("track_changed", function()
  if not spotifast.panel.is_open() then spotifast.panel.open() end
end)

spotifast.shortcut("ctrl+shift+c", function() spotifast.panel.close() end)
```

## Page

```lua
spotifast.page.set(title, fn)
spotifast.page.open()
```

`set` registers a page and adds an entry with the plugin's title to the
sidebar (a generic icon; the title is cut at 60 characters). `open` navigates
to it and raises an error when no page is registered. The page is redrawn
every 250 ms while music plays, and as animations require.

```lua
spotifast.page.set("Hello", function(ui, painter, info)
  ui:label("Hello from a page", { size = 24, bold = true })
  if ui:button("Pause") then spotifast.pause() end
end)

spotifast.button.topbar("He", "Open the Hello page", function()
  spotifast.page.open()
end)
```

## Mini-player window

```lua
spotifast.mini.set(height, fn, options)
spotifast.mini.open()
spotifast.mini.close()
spotifast.mini.toggle()
spotifast.mini.is_open()  --> boolean
```

An extra window stacked below the skin's windows in the Winamp-style mini
player. It is as wide as the player (275 skin pixels) and `height` skin
pixels tall (clamped to 24 to 480). The area is filled with the panel colour
before your callback draws.

- It is drawn only while the player is in its Winamp-style mini player mode (Ctrl+M, Cmd+Shift+M on
  macOS, or **Switch to it** in Settings) with a classic Winamp skin, not in the main
  window and not with WMP skins.
- Until the plugin calls `close()` (or `toggle()`), a registered window is open.
- There is no sidebar or menu entry for it: a plugin toggles its mini window
  only from its own code (a page, panel, shortcut or button).
- Open or closed is remembered across restarts.
- `open` raises an error when no mini window is registered.

### In the skin's frame

`options` is a table, or `nil`. `{ frame = true, title = "Lyrics" }` puts
the window in the skin's own frame, the generic window `gen.bmp` draws, as
Winamp framed the windows of its plugins:

- The title bar spells `title` (at most 24 characters) in the skin's
  letters; only A to Z show, anything else is a gap. Dragging the bar moves
  the player, and its close button closes the window as `close()` would.
- Your callback gets only the inside: 19 skin pixels narrower than the
  player (256 of 275) and 34 lower than `height`, which is at least 58 for
  a framed window. `info.width` and `info.height` are that inside.
- The inside is filled with the skin's playlist background, and
  `info.skin` describes the skin, from its `pledit.txt` (with Winamp's own
  colours where a skin has none):

| Field | Meaning |
|---|---|
| `text` | Colour of the playlist's rows, `#rrggbb` |
| `current` | Colour of the row playing |
| `background` | The playlist's background |
| `selected` | Behind a selected row |
| `font` | `"skin"` once the playlist's face is ready, else `"app"`; pass it as the `font` of `painter:text` and `painter:text_size` |

The playlist's face comes in one weight, so `weight` and `bold` do nothing
with `font = "skin"`. The first frame after the player opens draws with
`"app"` while the face is installed; measure again when `info.skin.font`
changes. Without the frame, `info.skin` is `nil`.

```lua
spotifast.mini.set(40, function(ui, painter, info)
  local track = spotifast.now_playing()
  painter:text(8, 12, track and track.title or "-", { size = 12 })
end)

spotifast.shortcut("ctrl+shift+m", function() spotifast.mini.toggle() end)
spotifast.shortcut("ctrl+shift+o", function() spotifast.mini.open() end)
spotifast.shortcut("ctrl+shift+x", function()
  if spotifast.mini.is_open() then spotifast.mini.close() end
end)
```

## Picture-in-picture window

```lua
spotifast.pip.set(options, fn)
spotifast.pip.open()
spotifast.pip.close()
spotifast.pip.toggle()
spotifast.pip.is_open()  --> boolean
```

A small window that shows only what your callback draws, for example the
cover and the current lyric. While it is open it replaces the app window
(the main window, or the mini player if that was showing), so only one
window is ever drawn. Closing it brings the previous window back. Playback,
events and shortcuts keep working.

`options` is a table, or `nil`; every key is optional and in points:

| Key | Default | Range |
|---|---|---|
| `width` | 380 | 160 to 1600 |
| `height` | 150 | 80 to 1200 |
| `min_width` | 200 | 120 up to `width` |
| `min_height` | 90 | 60 up to `height` |

- The callback fills the whole window. `info.width` and `info.height` are the
  window's current size, which the person can change; `info.hovered` is true
  while the pointer is over it.
- The window has no title bar, stays on top of other windows and has a taskbar
  button. Dragging an edge or corner resizes it. Dragging anywhere your
  callback did not claim with `ui:hit(...)` or a button moves it; a hit area
  made with `{ drag = false }` still takes clicks but lets drags move the
  window.
- The window opens where and how big the person left it, also after a
  restart. `width` and `height` are the first size.
- Only one picture-in-picture window exists in the app. Opening yours while
  another plugin's is open replaces it.
- It closes when the plugin calls `close()` or `toggle()`, when the plugin is
  disabled, reloaded without registering one again, or stops with an error,
  when the person presses Esc in it, or closes the window.
- It is never open at start: the app always starts in its normal window. Call
  `open()` from a shortcut, button or event.
- `open` raises an error when no picture-in-picture window is registered.
- Redraws happen on input and when you call `spotifast.request_repaint()` or
  animate; an idle window costs nothing. Space plays or pauses.

```lua
spotifast.pip.set({ width = 360, height = 140, min_width = 240 },
  function(ui, painter, info)
    local track = spotifast.now_playing()
    painter:text(12, 12, track and track.title or "-", { size = 16 })
    if info.hovered and ui:button("Pause") then spotifast.toggle_play() end
  end)

spotifast.shortcut("ctrl+shift+p", function() spotifast.pip.toggle() end)
spotifast.shortcut("ctrl+shift+o", function() spotifast.pip.open() end)
spotifast.shortcut("ctrl+shift+w", function()
  if spotifast.pip.is_open() then spotifast.pip.close() end
end)
```

## `ui`

Widgets are laid out top to bottom. All methods use `:` (colon) syntax.

| Method | Returns | Notes |
|---|---|---|
| `ui:label(text [, opts])` | nothing | `opts`: `size` (default 13), `bold`, `color` |
| `ui:button(text)` | `true` the frame it is clicked | |
| `ui:toggle(text, on)` | the new boolean | A checkbox. Pass the current state, keep the result. |
| `ui:slider(value, min, max [, opts])` | the new number | `min < max`, all finite; `opts.label`. The value is clamped. |
| `ui:text_input(text [, opts])` | the new string | Single line, at most 2000 characters. `opts.hint` is the placeholder; give `opts.id` when a callback has several inputs. |
| `ui:space(height)` | nothing | Vertical gap |
| `ui:separator()` | nothing | Horizontal rule |
| `ui:size()` | `width, height` | Free space now |
| `ui:pointer()` | `x, y` or `nil, nil` | Pointer position |
| `ui:allocate(width, height)` | `x, y, w, h` | Reserves a rectangle in the layout and returns it, in the coordinates `painter` uses. Draw into it. |
| `ui:hit(x, y, w, h [, opts])` | `hovered, clicked, down` | A click area at the given rectangle. It takes drags too, unless `opts.drag` is `false`: then a drag that starts on it goes to what lies under it, such as the picture-in-picture window, which moves. |
| `ui:horizontal(fn)` | nothing | Runs `fn(ui, painter)` with items laid out left to right |
| `ui:vertical(fn)` | nothing | Runs `fn(ui, painter)` top to bottom |
| `ui:scroll(fn)` | nothing | Runs `fn(ui, painter)` inside a vertical scroll area |

State lives in your Lua variables: widgets return the new value and you store
it.

```lua
local volume, loud, name = 50, false, ""

spotifast.panel.set("Widgets", function(ui, painter, info)
  volume = ui:slider(volume, 0, 100, { label = "Volume" })
  loud = ui:toggle("Loud mode", loud)
  name = ui:text_input(name, { hint = "Name", id = "name" })
  if ui:button("Apply") then spotifast.set_volume(loud and 100 or volume) end
  ui:separator()
  ui:horizontal(function(row)
    row:label("Skip:")
    if row:button("Back") then spotifast.previous() end
    if row:button("Next") then spotifast.next() end
  end)
  ui:scroll(function(list)
    for i, item in ipairs(spotifast.queue()) do
      list:label(i .. ". " .. item.title)
    end
  end)
end)
```

```lua
spotifast.page.set("Layout", function(ui, painter, info)
  local width, height = ui:size()
  local x, y = ui:pointer()
  ui:vertical(function(column)
    column:label(string.format("%.0fx%.0f free", width, height))
    if x then column:label(string.format("pointer at %.0f, %.0f", x, y)) end
  end)
end)
```

Inside a nested layout (`horizontal`, `vertical`, `scroll`) use the `ui`
(and `painter`) the inner function receives, not the outer one. Using the
outer one inside raises an error.

### Reserving space and hit areas

`painter` draws at absolute positions, but widgets flow with the layout.
`allocate` ties them together: reserve a block, then draw in it.

```lua
spotifast.page.set("Meter", function(ui, painter, info)
  local x, y, w, h = ui:allocate(info.width, 24)
  painter:rect(x, y, w, h, "#ffffff18", 6)

  local hovered, clicked = ui:hit(x, y, w, h)
  local track = spotifast.now_playing()
  if track and track.duration_ms > 0 then
    local fraction = track.position_ms / track.duration_ms
    painter:rect(x, y, w * fraction, h, hovered and "#1ed760" or "#1db954", 6)
    if clicked and info.pointer then
      spotifast.seek(track.duration_ms * (info.pointer.x - x) / w)
    end
  end
end)
```

## `painter`

All methods use `:` syntax. Colours are described below. `radius` rounds
corners (0 to 255).

| Method | Notes |
|---|---|
| `painter:rect(x, y, w, h, color [, radius])` | Filled rectangle |
| `painter:rect_stroke(x, y, w, h, color [, width, radius])` | Outline, drawn inside the rectangle |
| `painter:circle(x, y, radius, color)` | Filled circle around `x, y` |
| `painter:circle_stroke(x, y, radius, color [, width])` | Circle outline |
| `painter:line(x1, y1, x2, y2, color [, width])` | |
| `painter:gradient(x, y, w, h, top, bottom)` | Vertical gradient between two colours |
| `painter:text(x, y, text [, opts])` | Returns `width, height` of the drawn text. `opts`: `size` (default 14), `bold`, `weight`, `font` (`"app"`, the default, or `"skin"`; see [In the skin's frame](#in-the-skins-frame)), `align` (`"left"`, `"center"` or `"right"` of `x`), `color` (default: the theme's text colour), and the effects under [Shaped text](#shaped-text) |
| `painter:text_size(text [, size, weight, font])` | Returns `width, height` without drawing. `weight` is a weight name, or `true` for bold; `font` as for `painter:text` |
| `painter:fade(clear_above, solid_from, solid_to, clear_below, fn)` | Runs `fn()` with text fading out towards the top and bottom; see [Shaped text](#shaped-text) |
| `painter:shadow(x, y, w, h [, opts])` | A soft shadow of a rectangle, to draw before what casts it. `opts`: `radius`, `blur` (default 16), `spread`, `x`, `y` (offset), `color` |
| `painter:wash(x, y, w, h [, opts])` | The current cover as a soft, slowly flowing wash of its colours; see [Cover wash](#cover-wash) |
| `painter:image(url, x, y, w, h [, opts])` | `opts.radius` rounds the corners; see images below |
| `painter:clip(x, y, w, h, fn)` | Runs `fn()` with drawing clipped to the rectangle |
| `painter:opacity(alpha, fn)` | Runs `fn()` with everything drawn at `alpha` (0 to 1, multiplied with any outer opacity) |

```lua
spotifast.overlay(function(ui, painter, info)
  painter:gradient(0, info.height - 60, info.width, 60, "#00000000", "#000000aa")
  painter:clip(20, info.height - 50, 300, 30, function()
    painter:text(20, info.height - 50, "A very long title that will be cut", { size = 16 })
  end)
  painter:opacity(0.5, function()
    painter:circle(info.width - 40, info.height - 40, 12, "#1db954")
    painter:circle_stroke(info.width - 40, info.height - 40, 16, "#ffffff", 2)
  end)
  painter:line(0, 0, 40, 40, { 255, 0, 0 }, 2)
  painter:rect_stroke(8, 8, 120, 40, "#ffffff80", 1, 6)
  local w = painter:text_size("Hello", 14, true)
  painter:text(info.width - w - 8, 8, "Hello", { bold = true, align = "left" })
end)
```

### Shaped text

`painter:text` takes more options for text that moves and glows, such as
lyrics that fill while they are sung:

| Option | Meaning |
|---|---|
| `weight` | `"regular"`, `"medium"`, `"semibold"` or `"bold"`; wins over `bold` |
| `sweep` | `{ from, to, color [, vertical] }`: the text has `color` up to `from` points from its left edge and its own colour after `to`, changing evenly in between. With `vertical = true` the distances are from its top |
| `blur` | Blurs the text, as a CSS text shadow of that radius would look (0 to 64) |
| `glow` | `{ radius, color }`: a soft halo behind the text |
| `scale` | Size about a point of the text block (0 to 8, default 1) |
| `origin_x`, `origin_y` | That point, as fractions of the block; the default 0.5, 0.5 is its middle |

`painter:fade(clear_above, solid_from, solid_to, clear_below, fn)` fades all
text drawn inside `fn()` by height: invisible above `clear_above` and below
`clear_below`, untouched between `solid_from` and `solid_to`.

```lua
spotifast.overlay(function(ui, painter, info)
  local filled = (info.time % 2) / 2 * 260
  painter:fade(0, 40, info.height - 40, info.height, function()
    painter:text(40, 60, "Sing along", {
      size = 40, weight = "bold", color = "#ffffff80",
      sweep = { from = filled, to = filled + 30, color = "#ffffffd9" },
      glow = { radius = 6, color = "#ffffff59" },
      scale = 1.05,
    })
    painter:text(40, 120, "The next line", { size = 40, weight = "bold", color = "#ffffff42", blur = 2.5 })
  end)
  spotifast.request_repaint()
end)
```

### Cover wash

`painter:wash(x, y, w, h [, opts])` fills the rectangle with the colours of
the current cover, blurred beyond recognition and flowing slowly. It costs
about as much as one image of that size. Nothing is drawn until the cover
has loaded; `base` names a colour to fill the rectangle with until then.

| Option | Default | Meaning |
|---|---|---|
| `time` | `info.time` | Seconds on the clock the flow follows; keep your own and stop adding to it to hold the wash still (a constant with `warp = 0` makes a wash that never changes) |
| `warp` | 1 | How far the colours wander (0 to 4) |
| `brightness` | 0.65 | 0 to 1 |
| `vignette` | 0.3 | How much darker the corners are (0 to 2) |
| `base` | none | Colour drawn instead while there is no wash yet |

```lua
spotifast.panel.set("Colours", function(ui, painter, info)
  painter:wash(0, 0, info.width, info.height, { brightness = 0.6, base = "#101014" })
  painter:shadow(20, 20, 120, 120, { radius = 8, blur = 20, y = 9, color = "#00000045" })
  painter:rect(20, 20, 120, 120, "#ffffff", 8)
end)
```

### Colours

A colour is a string `"#rrggbb"` or `"#rrggbbaa"`, or a list `{ r, g, b }` /
`{ r, g, b, a }` with parts from 0 to 255 (positional, not named: this is
different from [`theme.set`](theme.md#spotifastthemesetcolors), which takes
named parts). Anything else raises an error.

### Images

`painter:image(url, x, y, w, h [, opts])` draws a picture. Only two kinds of
URL are accepted, and anything else raises an error:

- the current cover (`spotifast.now_playing().art_url`), always;
- an `https` URL on Spotify's artwork hosts: `scdn.co` and `spotifycdn.com`
  and their subdomains (such as `i.scdn.co`), without a port or credentials.
  A redirect from there to any other host is not followed.

Images load asynchronously through the app's own cache and show a
placeholder until they arrive. Plugins cannot draw arbitrary web images.

Limits: at most 32 different images per frame, and at most 4 per frame that
the plugin has not drawn among its last 256 images. Draws over a limit are
skipped silently (no error) and show up on later frames.

```lua
spotifast.panel.set("Cover", function(ui, painter, info)
  local track = spotifast.now_playing()
  if track and track.art_url then
    painter:image(track.art_url, 0, 0, info.width, info.width, { radius = 8 })
    ui:allocate(info.width, info.width)
  end
end)
```

## Frames and repaints

The app draws on demand. A plugin that draws something static costs no extra
frames. When it animates, it says so (see
[`spotifast.anim`](slots.md#animation) and `spotifast.request_repaint`);
a repaint then follows about 33 ms later, and never while the window is
minimized. `spotifast.request_repaint(seconds)` asks for the next frame
after that many seconds instead: no sooner than 1/60, so 60 frames a second
is the most a plugin can ask for, and a longer wait for something that
changes rarely. Plain `info.time` animation only moves while something else
repaints the window; ask for frames explicitly:

```lua
spotifast.overlay(function(ui, painter, info)
  local x = 50 + 40 * math.sin(info.time * 2)
  painter:circle(x, 80, 10, "#1db954")
  spotifast.request_repaint()
end)
```

Once a draw function asked for its next frame, the frames before it (egui
runs one for each pointer move) show its last drawing again instead of
calling it: the same shapes, `ui:allocate` room and `ui:hit` areas. It runs
anew when the frame it asked for is due, on a click, key or wheel turn, after
any of its event handlers ran, at most a thirtieth of a second after the
pointer moved over it, and at least twice a second. A draw that used another
`ui` widget, or drew an image or cover still loading, always runs.

## Limits

| Limit | Value |
|---|---|
| Calls into `ui` and `painter` per callback | 10 000 (then "too many draw calls in one frame") |
| Nested layouts (`horizontal`, `vertical`, `scroll`) | 32 deep |
| Coordinates and sizes | within +-100 000 (else an error) |
| Text per call | 2000 characters (longer is cut) |
| Font size | 1 to 512 |
| Stroke width | 0 to 64 |
| Instructions per draw callback | 250 000, or 50 ms, per call (not per frame) |
