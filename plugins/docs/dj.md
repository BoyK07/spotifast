# Spotify DJ (`spotifast.enable("dj")`, `spotifast.dj`)

Spotify's DJ is a generated session: its playlist has no songs of its own,
Spotify builds sets as you listen, and a voice speaks before each set.
Spotifast plays the songs of every set on the player in use, Soloist or the
built-in one, and the voice on this computer's output, but only while a
plugin has switched the DJ on. With no such plugin running, Spotifast is as
it was: no DJ card, and the DJ's playlist does not play.

A plugin never sees a Spotify token, a track list or the DJ's script. It only
switches the DJ on, asks for it to start or jump, and reads three flags.

| Function | Meaning |
|---|---|
| `spotifast.enable("dj")` | Switches the DJ on for as long as this plugin runs (`enable` takes the name of a built-in feature; the valid names are listed in [Built-in features](interface.md#built-in-features); any other name raises an error). The DJ card appears first in Home's *Made for you* shelf. Stopping or disabling the plugin switches it off, ends a DJ run and pauses its songs if they still play. |
| `spotifast.dj.play()` | Starts the DJ: its voice first, then the first set on the player in use. Raises an error unless `spotifast.enable("dj")` was called. |
| `spotifast.dj.next_set()` | Skips the rest of the current DJ set. Ordinary `spotifast.next()` still skips one song. Does nothing when `state().can_next_set` is false. Raises an error unless `spotifast.enable("dj")` was called. |
| `spotifast.dj.state()` | A table: `active` (a DJ run is going), `narrating` (the DJ speaks right now), `can_next_set` (a set is loaded or on its way). |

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

- The songs play on whichever player is in use, so the DJ works with Soloist
  and where the built-in player is refused audio keys. Only the DJ's voice
  comes from Spotifast itself, through the saved output device, at the level
  the same song would have at the current volume.
- A set is the songs Spotify chose to follow one introduction. The voice
  opens each set; Spotify's spoken parts between the songs of a set are not
  played. When a set's last song ends, the next set's voice and songs follow.
- Playing anything else, or switching the plugin off, ends the DJ run.
- The DJ keeps its own order: shuffle does not apply to it.
- Speech is downloaded one clip at a time, ahead of the set it opens, and
  nothing is kept afterwards.
- Spotify offers the DJ to Premium accounts in some regions only. Where it is
  not offered, the DJ card starts nothing.
