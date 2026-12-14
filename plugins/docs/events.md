# Events

```lua
spotifast.on(event, handler)
```

Registers `handler` for `event`. A plugin may register any number of handlers
for the same event; they run in registration order. `event` must be one of
the names below, otherwise `spotifast.on` raises `unknown event "..."` and the
plugin fails to start. `handler` receives one table.

The host looks at the player at most every 100 ms and delivers the events it
derives from the change. Each handler call runs under its own instruction
budget (see [Sandbox](sandbox.md)). If a handler raises an error, delivery
stops and the plugin is disabled.

| Event | Fires when | Payload |
|---|---|---|
| `track_changed` | the current track or episode changes | the track table below |
| `playback_changed` | playback starts, pauses, or stops | `playing`, `position_ms`, `source`, `this_device` |
| `position` | about every 250 ms while playing | `position_ms`, `duration_ms` |
| `queue_changed` | the queue's contents change | `count` |
| `lyrics_loaded` | lyrics for the current track are available | `uri`, `synced`, `instrumental`, `lines` |
| `theme_changed` | the palette changes (light/dark, or a colour override) | `dark` |
| `window_changed` | the app switches between the main window and the mini player | `window` |
| `settings_changed` | the owner changed one of the plugin's settings | `key`, `value` |

## `track_changed`

The payload is the same table `spotifast.now_playing()` returns:

| Field | Type | Meaning |
|---|---|---|
| `uri` | string | Spotify URI, for example `spotify:track:...` |
| `title` | string | |
| `artists` | list of strings | |
| `album` | string | |
| `art_url` | string or nil | Cover image URL |
| `duration_ms` | number | |
| `position_ms` | number | At the time of the event |
| `lyrics_position_ms` | number | `position_ms` as heard, for following lyrics; see [Player](player.md) |
| `playing` | boolean | |
| `is_episode` | boolean | A podcast episode |
| `shuffle` | boolean | |
| `repeat_mode` | string | `"off"`, `"context"` or `"track"` |
| `volume` | number | 0 to 100 |
| `device` | string or nil | Name of the playing device |

```lua
spotifast.on("track_changed", function(track)
  spotifast.log(track.title, "by", table.concat(track.artists, ", "))
end)
```

## `playback_changed`

`playing` is the new state; `position_ms` the position then (0 when nothing
plays any more). `source` is `"local"` when Spotifast itself asked for the
change (a button, shortcut, media key, plugin or the DJ) and `"remote"` for
any other cause, such as another Spotify client or an app that controls
Spotify through its Web API. `this_device` is true when playback is on this
computer, through the built-in player or Soloist, and false when another
device plays. The events a starting plugin gets for the current state always
say `"local"`.

```lua
spotifast.on("playback_changed", function(state)
  if not state.playing then
    spotifast.toast("Paused")
  end
end)
```

## `position`

Fires while playing, about four times a second, with the playback position
and the track length.

```lua
spotifast.on("position", function(p)
  if p.duration_ms > 0 and p.position_ms > p.duration_ms - 10000 then
    spotifast.log("last ten seconds")
  end
end)
```

## `queue_changed`

`count` is the number of items in the queue.

```lua
spotifast.on("queue_changed", function(queue)
  spotifast.log("queue has", queue.count, "items")
end)
```

Read the items with [`spotifast.queue()`](player.md#spotifastqueue).

## `lyrics_loaded`

`uri` is the track the lyrics belong to, `synced` whether lines carry
timestamps, `instrumental` whether the track has none, and `lines` the number
of lines. Read the text with [`spotifast.lyrics()`](player.md#spotifastlyrics).

```lua
spotifast.on("lyrics_loaded", function(info)
  if info.synced then
    spotifast.log(info.lines, "synced lines")
  end
end)
```

## `theme_changed`

`dark` is true for the dark palette. The first observation after the plugin
starts only sets the baseline, so the event fires on a change, not at start.
`spotifast.theme()` and this event see the palette including plugin colour
overrides.

```lua
spotifast.on("theme_changed", function(theme)
  spotifast.theme.set({ accent = theme.dark and "#ff6a00" or "#c04a00" })
end)
```

Two things to know when you override colours (see [Theme](theme.md)):

- Overrides do not follow light and dark by themselves. Set them again on
  `theme_changed` and check `dark`.
- Do not derive a colour from `spotifast.theme()` inside `theme_changed` and
  then set it as an override without a check: your own override is part of
  what `theme()` reports and changes the palette again, so the handler can
  retrigger itself. Derive colours from the cover (`cover_palette()`) or the
  track, or only call `theme.set` when the result differs from the current
  override.

## `window_changed`

`window` is `"main"` or `"mini"` (the Winamp-style mini player). Like
`theme_changed`, it fires on a change.

```lua
spotifast.on("window_changed", function(change)
  spotifast.log("now in the", change.window, "window")
end)
```

## `settings_changed`

Fires after the owner changes a setting declared in the manifest. `key` is
the setting key, `value` the new value (already checked against the schema).
`spotifast.settings.get(key)` returns the same value.

```lua
spotifast.on("settings_changed", function(change)
  if change.key == "speed" then
    spotifast.log("speed is now", change.value)
  end
end)
```

## Catching up on start

A plugin that starts while music is playing (at launch, when enabled, or on
reload) did not see the earlier events. After the entry file has run, it
receives the ones that describe the current state on the next pass:

1. `track_changed` for the current track, if there is one;
2. `playback_changed` with `playing = true`, if it is playing;
3. `lyrics_loaded`, if lyrics for the current track are loaded.

So a handler for `track_changed` also runs once at start. Make handlers
idempotent when that matters.

## Order within a tick

Within one pass, the order is: `track_changed`, `playback_changed`,
`position`, `queue_changed`, `lyrics_loaded`, `theme_changed`,
`window_changed`; events for a setting the owner changed come after those.
