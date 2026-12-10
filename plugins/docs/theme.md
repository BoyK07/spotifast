# Theme

`spotifast.theme` is both a function (read the palette) and a table with
`set`, `reset` and `get` (override colours).

## `spotifast.theme()`

Returns the current palette as a table:

| Field | Meaning |
|---|---|
| `dark` | `true` for the dark palette |
| `window`, `panel`, `surface`, `outline` | Backgrounds and borders |
| `text`, `secondary`, `dim` | Text colours, strongest first |
| `accent`, `on_accent` | Accent colour and the text colour that sits on it |
| `danger`, `warning` | Status colours |

Colour values are strings of the form `"#rrggbbaa"` (alpha last).

The palette you read already includes colour overrides from plugins,
including your own.

```lua
local theme = spotifast.theme()
spotifast.log("dark:", theme.dark, "accent:", theme.accent)
```

## `spotifast.theme.set(colors)`

Replaces opaque palette colours for as long as the plugin runs. `colors` is a
table of slot name to colour. An unknown slot name or an invalid colour
raises an error and changes nothing.

Slots you may override (14):

`window`, `panel`, `surface`, `surface_hover`, `surface_active`, `outline`,
`text`, `secondary`, `dim`, `accent`, `accent_hover`, `on_accent`, `danger`,
`warning`.

A colour is `"#rgb"`, `"#rrggbb"`, `"#rrggbbaa"` (the alpha part is ignored:
overrides are always opaque), or a table with named parts `{ r = 255, g = 120,
b = 0 }` (0 to 255, rounded and clamped).

Colours you do not mention stay as they were. Calls add up: a second `set`
changes only the slots it names.

```lua
spotifast.theme.set({
  accent = "#ff6a00",
  accent_hover = { r = 255, g = 140, b = 60 },
  on_accent = "#000",
})
```

Notes:

- The overlay, shadow and header tint are not slots, so panels stay opaque,
  unless a plugin draws a [backdrop](drawing.md#backdrop): then the window,
  panel and surface colours are translucent, whatever the overrides say.
- If several plugins override the same slot, the one that started most
  recently wins (enabling or reloading a plugin counts as starting it).
- Overrides disappear when the plugin stops, is disabled, reloaded or fails.
- Overrides do not follow light and dark by themselves. Set them again on
  `theme_changed` and check `dark`:

```lua
local function paint(dark)
  spotifast.theme.set({
    accent = dark and "#ff6a00" or "#b34700",
  })
end

paint(spotifast.theme().dark)
spotifast.on("theme_changed", function(change) paint(change.dark) end)
```

- `theme()` and the `theme_changed` event include overrides. A plugin that
  derives a colour from `theme()` inside `theme_changed` and sets it as a new
  override can retrigger itself. Derive colours from the cover
  (`spotifast.cover_palette()`) or the track instead, or only call `set` when
  the result differs from what `theme.get()` reports.

```lua
-- Accent follows the cover, set only when it changed.
local function follow_cover()
  local palette = spotifast.cover_palette()
  local wanted = palette and palette[1]
  if wanted and spotifast.theme.get().accent ~= wanted then
    spotifast.theme.set({ accent = wanted })
  end
end

spotifast.on("track_changed", follow_cover)
spotifast.on("theme_changed", follow_cover)
```

## `spotifast.theme.get()`

Returns the overrides this plugin currently has, as slot name to
`"#rrggbb"`. An empty table when there are none.

```lua
for slot, color in pairs(spotifast.theme.get()) do
  spotifast.log(slot, color)
end
```

## `spotifast.theme.reset()`

Drops all of this plugin's overrides.

```lua
spotifast.shortcut("ctrl+shift+r", function()
  spotifast.theme.reset()
end)
```
