# Player: getters and controls

Getters return plain Lua tables describing the state as of the host's last
look at the player (at most 100 ms old). Controls never act at once: they
queue a request that the app carries out as if the person had pressed the
button, right after the plugin's call returns.

Getters can be called from anywhere: the entry file, handlers and draw
callbacks.

## Getters

### `spotifast.now_playing()`

Returns the track table (see [`track_changed`](events.md#track_changed)), or
`nil` when nothing is playing or loaded.
While the track plays, `position_ms` is where it is at the moment of the call,
so a draw callback can follow the song without its own clock.

`lyrics_position_ms` is the position to follow when showing lyrics. It is
`position_ms` held back by the time the sound needs to reach the speaker
(playing on this computer) and by the owner's **Lyrics offset** setting
(positive shows lyrics later), and never below `0`. `position_ms` is where the
player has decoded to, which is a little ahead of what is heard, so lyrics
that use `lyrics_position_ms` stay in step with the music. Only the lyrics
move: nothing delays the audio, and `position_ms` is unchanged for seek bars.

```lua
local track = spotifast.now_playing()
if track then
  spotifast.toast(track.title .. " (" .. track.volume .. "%)")
end
```

### `spotifast.queue()`

Returns a list of queue items, possibly empty. Each item:

| Field | Type |
|---|---|
| `uri` | string |
| `title` | string |
| `subtitle` | string |
| `duration_ms` | number |
| `is_episode` | boolean |

```lua
for i, item in ipairs(spotifast.queue()) do
  spotifast.log(i, item.title, item.subtitle)
end
```

### `spotifast.lyrics()`

Returns the lyrics of the current track, or `nil` when none are loaded for it.

| Field | Type | Meaning |
|---|---|---|
| `uri` | string | The track the lyrics belong to |
| `synced` | boolean | Lines carry timestamps |
| `instrumental` | boolean | |
| `lines` | list | Each line is `{ at_ms = number or nil, text = string }` |

```lua
local lyrics = spotifast.lyrics()
if lyrics and lyrics.synced then
  local position = spotifast.now_playing().position_ms
  local current
  for _, line in ipairs(lyrics.lines) do
    if line.at_ms and line.at_ms <= position then current = line.text end
  end
  spotifast.log("singing:", current)
end
```

### `spotifast.cover_palette()`

Returns a list of `"#rrggbb"` colours taken from the current cover, the
dominant colour first, or `nil` when no palette is available (nothing
playing, or the cover has not been analysed yet).

```lua
local palette = spotifast.cover_palette()
if palette then
  spotifast.theme.set({ accent = palette[1] })
end
```

### `spotifast.theme()`

Returns the current palette; see [Theme](theme.md).

### `spotifast.window()`

Returns `"main"` or `"mini"`.

```lua
if spotifast.window() == "mini" then
  spotifast.log("mini player is showing")
end
```

## Controls

All controls return nothing. At most 32 requests are kept per pass; extra
ones are dropped. After a control call, the getters in the same call chain
already show its effect (`play()` then `now_playing().playing` is `true`), so
two calls in one handler do not act on stale state.

| Function | Effect |
|---|---|
| `spotifast.play()` | Resume. Does nothing if already playing or nothing is loaded. |
| `spotifast.pause()` | Pause. Does nothing if not playing. |
| `spotifast.toggle_play()` | Flip between playing and paused. |
| `spotifast.next()` | Next track. |
| `spotifast.previous()` | Previous track. |
| `spotifast.seek(position_ms)` | Jump to a position; clamped to `0` and up. |
| `spotifast.set_volume(percent)` | Volume 0 to 100, rounded and clamped. |
| `spotifast.set_shuffle(on)` | `true` or `false`. |
| `spotifast.set_repeat(mode)` | `"off"`, `"context"` or `"track"`; anything else raises an error. |
| `spotifast.add_to_queue(uri [, label])` | Queue a track or episode. `label` (at most 200 characters) is the name shown in the confirmation; it defaults to the URI. |
| `spotifast.play_uri(uri)` | Play a track or episode URI by itself, or an album, playlist, artist or show URI as a context. |

`uri` must start with `spotify:` and be at most 256 bytes, otherwise the call
raises `not a Spotify URI`.

```lua
-- Skip anything by a given artist.
spotifast.on("track_changed", function(track)
  for _, artist in ipairs(track.artists) do
    if artist == "Nickelback" then
      spotifast.next()
      return
    end
  end
end)
```

```lua
-- Volume ducking from a shortcut.
spotifast.shortcut("ctrl+shift+d", function()
  local now = spotifast.now_playing()
  if now then
    spotifast.set_volume(now.volume > 30 and 30 or 80)
  end
end)
```

```lua
-- A play/pause button and a resume shortcut.
spotifast.button.playbar("PP", "Play or pause", function()
  spotifast.toggle_play()
end)

spotifast.shortcut("ctrl+shift+p", function()
  spotifast.play()
end)
```

```lua
spotifast.add_to_queue("spotify:track:4uLU6hMCjMI75M1A2tKUQC", "Never Gonna Give You Up")
spotifast.set_repeat("context")
spotifast.set_shuffle(true)
spotifast.seek(60 * 1000)
spotifast.play_uri("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M")
```
