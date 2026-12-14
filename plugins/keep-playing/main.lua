-- Plays on again when a pause arrives from outside Spotifast.
-- A second outside pause shortly after resuming is respected, so playback
-- can still be stopped from elsewhere. There is no clock in the sandbox, so
-- "shortly" is measured in song time: the song plays between the two pauses.
local ESCAPE_MS = 10000
local END_MS = 2000

-- The song and position of the pause this plugin last answered.
local answered = nil

spotifast.on("playback_changed", function(e)
  if e.playing or e.source ~= "remote" or not e.this_device then
    return
  end
  local now = spotifast.now_playing()
  if not now then
    answered = nil
    return
  end
  -- Position 0 is a song being loaded again, not a pause.
  if e.position_ms == 0 then
    return
  end
  -- The song ran out: the player stopped by itself.
  if now.duration_ms > 0 and e.position_ms >= now.duration_ms - END_MS then
    return
  end
  if answered and answered.uri == now.uri then
    local played = e.position_ms - answered.position_ms
    if played >= 0 and played < ESCAPE_MS then
      answered = nil
      return
    end
  end
  answered = { uri = now.uri, position_ms = e.position_ms }
  spotifast.play()
end)
