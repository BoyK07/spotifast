local SLIDE = 36

spotifast.on("track_changed", function()
  spotifast.anim.set("slide", SLIDE)
  spotifast.anim.set("fade", 0)
end)

spotifast.slot.wrap("cover", function()
  local options = { duration = 0.35, ease = "out" }
  return {
    y = spotifast.anim.to("slide", 0, options),
    opacity = spotifast.anim.to("fade", 1, options),
  }
end)
