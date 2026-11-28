local history = require("lib.history")

local settings = spotifast.settings.all()
local session = 0
local playing = false

spotifast.on("track_changed", function(track)
  if track.uri == history.last_uri() then
    return
  end
  session = session + 1
  history.add(track)
  history.count_play()
  if settings.announce and session == settings.goal then
    spotifast.toast("Goal reached: " .. session .. " tracks this session")
  end
  spotifast.anim.set("pulse", 1.1)
end)

spotifast.on("playback_changed", function(state)
  playing = state.playing
end)

spotifast.on("settings_changed", function(change)
  settings[change.key] = change.value
end)

local function progress_bar(ui, painter, info)
  local x, y, w, h = ui:allocate(info.width, 10)
  local done = math.min(session / settings.goal, 1)
  painter:rect(x, y, w, h, "#ffffff22", 5)
  if done > 0 then
    painter:rect(x, y, w * done, h, settings.bar, 5)
  end
end

spotifast.panel.set("Listening log", function(ui, painter, info)
  ui:label(playing and "Playing" or "Paused", { size = 12, color = "#999999" })
  ui:label("This session", { bold = true, size = 16 })
  progress_bar(ui, painter, info)
  ui:label(session .. " of " .. math.floor(settings.goal) .. " tracks")
  ui:space(8)

  if settings.layout == "detailed" then
    ui:label("Latest", { bold = true })
    for _, entry in ipairs(history.entries()) do
      ui:label(entry.title .. " - " .. entry.artist, { size = 12 })
    end
    ui:separator()
  end

  ui:label("All time: " .. history.total() .. " tracks")
  if ui:button("Reset session") then
    session = 0
  end
end)

spotifast.button.topbar("LL", "Listening log", function()
  spotifast.panel.toggle()
end)

if not spotifast.shortcut("ctrl+shift+j", function() spotifast.panel.toggle() end) then
  spotifast.log("ctrl+shift+j is taken")
end

spotifast.slot.wrap("cover", function()
  return { scale = spotifast.anim.to("pulse", 1, { duration = 0.4, ease = "out" }) }
end)
