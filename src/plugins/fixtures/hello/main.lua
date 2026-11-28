spotifast.on("track_changed", function(track)
  spotifast.toast("Now playing: " .. track.title)
end)
