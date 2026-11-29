# Spotify DJ (`spotifast.enable("dj")`, `spotifast.dj`)

Spotify's DJ is a generated session: its playlist has no songs of its own,
Spotify builds sets as you listen, and between sets a voice speaks. Spotifast
plays it on this computer's own player, voice included, but only while a
plugin has switched it on. With no such plugin running, Spotifast is as it
was: no DJ card, and the DJ's playlist does not play.

A plugin never sees a Spotify token, a track list or the DJ's script. It only
switches the DJ on, asks for it to start or jump, and reads three flags.

| Function | Meaning |
|---|---|
| `spotifast.enable("dj")` | Switches the DJ on for as long as this plugin runs (`enable` takes the name of a built-in feature; the valid names are listed in [Built-in features](interface.md#built-in-features); any other name raises an error). The DJ card appears first in Home's *Made for you* shelf and the DJ's playlist becomes playable (also through `spotifast.play_uri`). Stopping or disabling the plugin switches it off, and pauses a DJ that is still playing. |
| `spotifast.dj.play()` | Starts the DJ on this computer's player, even when another device or Soloist was playing. Raises an error unless `spotifast.enable("dj")` was called. |
| `spotifast.dj.next_set()` | Skips the rest of the current DJ set. Ordinary `spotifast.next()` still skips one song. Does nothing when `state().can_next_set` is false. Raises an error unless `spotifast.enable("dj")` was called. |
| `spotifast.dj.state()` | A table: `active` (this computer plays the DJ), `narrating` (the DJ speaks right now; the song's position stands still meanwhile), `can_next_set` (Spotify named a next set). |

```lua
spotifast.enable("dj")
spotifast.button.playbar("DJ", "Start Spotify DJ, or jump to its next set", function()
  local dj = spotifast.dj.state()
  if not dj.active then spotifast.dj.play()
  elseif dj.can_next_set then spotifast.dj.next_set() end
end)
```

The shipped [`spotify-dj`](../spotify-dj) plugin is this, with a toast when
the DJ has no next set ready.

## Notes

- The DJ plays only on this computer's own player (not on Soloist, not on
  another device). If Soloist was playing, starting the DJ moves playback
  here.
- The DJ keeps its own order: shuffle does not apply to it.
- Speech is downloaded only while the DJ plays, in small bounded pieces, and
  nothing is kept afterwards.
- Spotify offers the DJ to Premium accounts in some regions only. Where it is
  not offered, the DJ card starts nothing.
