-- Switching the DJ on is all the host needs from this plugin: it shows the
-- DJ card and plays the DJ's playlist for as long as the plugin runs.
spotifast.enable("dj")

spotifast.button.playbar("DJ", "Start Spotify DJ, or jump to its next set", function()
  local dj = spotifast.dj.state()
  if not dj.active then
    spotifast.dj.play()
  elseif dj.can_next_set then
    spotifast.dj.next_set()
  else
    spotifast.toast("The DJ has no next set ready yet")
  end
end, { priority = 30 })
