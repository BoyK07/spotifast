# Buttons, menus, shortcuts, dialogs, features and toasts

These functions add controls to the app. A plugin only registers a Lua
callback; the app draws the control, and calls the callback after the frame
in which the person used it. The callback runs under the normal call budget
and, if it raises an error, the plugin is disabled.

Anything the person sees from a plugin names the plugin (in tooltips, menu
entries and dialogs), so a plugin cannot pass itself off as the app.

## `spotifast.toast(message)`

Shows a short message at the bottom of the window. `message` is cut at 200
characters. At most 16 toasts per pass are kept.

```lua
spotifast.toast("Hello from my plugin")
```

## Buttons

```lua
spotifast.button.playbar(label, tooltip, on_click, options)
spotifast.button.topbar(label, tooltip, on_click, options)
```

Adds a round button to the player bar (before the transport controls) or the
top bar.

- `label` (required, at most 40 characters): the button shows its first two
  characters, so pick something short such as `"LL"`. The full label is the
  button's accessible name.
- `tooltip` (optional, at most 80 characters, may be `nil`): shown on hover,
  followed by the plugin name.
- `on_click`: called with no arguments when the button is clicked.
- `options` (optional table):
  - `icon`: a name from the host's list, drawn instead of the label's first
    characters: `"picture-in-picture"`, `"headphones"` or `"sparkles"`. Any
    other name raises an error.
  - `priority` (player bar only): a number from 0 to 100, default 40. When the
    window is too narrow for the whole bar, the buttons with the lowest
    priority move first into the bar's "..." menu, where they show as the icon
    (or label) followed by the plugin's name; clicking one there does what the button does. The
    app's own controls sit on the same scale, so a priority sorts a button among
    them: format badge 10, full screen 20, Spotify DJ 30, listening activity 50,
    queue 60, PiP 70, lyrics 80, volume slider 90, devices 100. Equal
    priorities go in the order they were registered, last first. The volume icon
    stays always.
- At most 3 buttons per place and plugin; more raises an error.
- The top bar never grows for buttons that do not fit: it shows only as many
  as it has room for. The player bar keeps every button reachable through its
  "..." menu.

```lua
spotifast.button.playbar("Sk", "Skip to the next track", function()
  spotifast.next()
end)

spotifast.button.playbar("PiP", "Lyrics in a small window", function()
  spotifast.pip.toggle()
end, { icon = "picture-in-picture", priority = 70 })

spotifast.button.topbar("LL", nil, function()
  spotifast.panel.toggle()
end)
```

## Context-menu items

```lua
spotifast.menu.track(label, on_click)
spotifast.menu.context(label, on_click)
```

Adds an item at the end of the right-click menu, under a separator.
`menu.track` is for tracks and episodes; `menu.context` for albums, artists,
playlists and shows. The item shows as `label  ·  plugin`.

`on_click(uri)` receives the Spotify URI of the item the menu was opened on.
`label` is required (at most 40 characters). At most 4 items per target and
plugin.

```lua
spotifast.menu.track("Add twice", function(uri)
  spotifast.add_to_queue(uri)
  spotifast.add_to_queue(uri)
end)

spotifast.menu.context("Play now", function(uri)
  spotifast.play_uri(uri)
end)
```

## Shortcuts

```lua
local ok = spotifast.shortcut(combo, on_press)
```

Registers a global keyboard shortcut. `combo` is modifiers and one key joined
by `+`, in any case: `"ctrl+shift+j"`, `"alt+1"`, `"shift+f5"`.

- Modifiers: `ctrl` (also `cmd`, `control`, `command`; it is Cmd on macOS),
  `alt` (`option`) and `shift`. `ctrl` together with `alt` is refused, because
  that pair is how AltGr types text.
- Keys: a letter, a digit, an F key, or a name such as `space`, `enter`,
  `esc`, `tab`, `up`, `down`, `left`, `right`, `home`, `end`, `delete`, `comma`, `period`, `slash`, `minus`, `equals`
  (`PageUp` and `PageDown` work too).
- A bad combo raises an error.
- Returns `true` when registered, `false` when the combo is one of the app's
  own shortcuts (or the app's keys for lists, text fields and navigation) or
  you already registered it; the reason is logged. Because the app also
  reacts to some combos when Shift or Alt is added, `ctrl+shift+<key>` can
  clash with an app shortcut that is `ctrl+<key>`: check the return value.
- At most 16 shortcuts per plugin; more raises an error.
- Shortcuts do nothing while a text field has focus, a menu is open, or a
  dialog is showing. A key press that triggers a plugin shortcut does not
  reach the app. If two plugins register the same combo, the one loaded first
  wins.

```lua
if not spotifast.shortcut("ctrl+shift+j", function()
  spotifast.toast("Pressed")
end) then
  spotifast.log("ctrl+shift+j is taken")
end
```

## Dialogs

```lua
spotifast.dialog.message(text, done)         -- done is optional
spotifast.dialog.confirm(text, done)
spotifast.dialog.input(text, done, default)  -- default is optional
```

Shows a modal dialog that says it comes from the plugin and has a "Turn off
this plugin" link. Dialogs are queued
(at most 4 open at a time per plugin; more raises an error) and shown one
after another. `text` is cut at 400 characters; `default` at 200. Dialogs
wait while one of the app's own dialogs or the update window is open.

| Function | Buttons | `done` is called with |
|---|---|---|
| `message` | OK | nothing |
| `confirm` | OK, Cancel | `true` for OK, `false` for Cancel (or when dismissed) |
| `input` | OK, Cancel | the entered text, or `nil` when cancelled or dismissed |

`done` is optional.

```lua
spotifast.dialog.message("The backup is finished.")

spotifast.dialog.confirm("Clear the history?", function(yes)
  if yes then spotifast.storage.delete("recent") end
end)

spotifast.dialog.input("Name this playlist", function(name)
  if name and name ~= "" then
    spotifast.toast("Saved as " .. name)
  end
end, "My playlist")
```

## Hiding built-in buttons

```lua
spotifast.hide(name)
```

Takes one of the app's own buttons away while the plugin runs. When the
plugin is switched off, reloaded without calling `hide` again, or stops with
an error, the button comes back. What the button opens keeps working through
its shortcut and Settings; only the button goes.

| `name` | What goes |
|---|---|
| `"milkdrop"` | The MilkDrop button in the top bar |

Any other name raises an error that lists the names above. Calling it twice
for the same name does nothing more.

```lua
-- The whole of the shipped hide-milkdrop plugin.
spotifast.hide("milkdrop")
```

## Built-in features

```lua
spotifast.enable(name)
```

Some parts of the app stay off until a plugin switches them on. `enable`
turns one on for as long as the plugin runs; when the plugin is turned off,
fails or is removed, the feature is off again at once. Several plugins may
enable the same feature. Calling it twice with the same name does nothing. An
unknown name raises an error that lists the valid ones.

| Name | What it switches on |
|---|---|
| `"profiles"` | Profile pages: the Profile entry in the top-bar menu, owner and friend names that open a profile, and `spotify:user:` links. Without it, those names are plain text and a `spotify:user:` link is not a link. |
| `"dj"` | Spotify's DJ: its card, its playlist and its spoken parts. See [Spotify DJ](dj.md). |

```lua
spotifast.enable("profiles")
```
