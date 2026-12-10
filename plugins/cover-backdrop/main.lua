-- The blurred cover of the current song behind the whole app. The wash is
-- held still (a fixed clock, no warp), so it is made once per song and the
-- window stays idle between songs.
local function install()
  local brightness = spotifast.settings.get("brightness")
  spotifast.backdrop(function(ui, painter, info)
    painter:wash(0, 0, info.width, info.height, {
      time = 0,
      warp = 0,
      brightness = brightness,
    })
  end, { opacity = spotifast.settings.get("panel_opacity") })
end

install()
spotifast.on("settings_changed", install)
