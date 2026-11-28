-- Animated lyrics in a strip under the Winamp-style mini player.
local motion = require("lib.motion")
local source = require("lib.source")
local stages = require("lib.stage")

local clamp = motion.clamp
local white = stages.white
local max = math.max

local HEIGHT = 80
-- Frames a second while only the dots of a gap move; while words fill or
-- rows scroll it is the owner's choice in the plugin's settings.
local CALM_PACE = 1 / 12
local fps = tonumber(spotifast.settings.get("frame_rate")) or 60
spotifast.on("settings_changed", function(change)
  if change.key == "frame_rate" then fps = tonumber(change.value) or 60 end
end)

local stage = stages.new()
local shown = nil

source.follow()

local function ellipsize(painter, value, size, weight, limit)
  local width = painter:text_size(value, size, weight)
  if width <= limit then return value end
  local length = utf8.len(value) or #value
  local keep = max(1, math.floor(length * limit / width) - 2)
  local cut = utf8.offset(value, keep + 1)
  if not cut then return value end
  return value:sub(1, cut - 1) .. "..."
end

-- The song instead of lyrics, when there are none to follow.
local function song(painter, info, track, u)
  local room = info.width - 20 * u
  local title_size, artist_size = 16 * u, 12 * u
  local artists = table.concat(track.artists or {}, ", ")
  local top = info.height / 2 - (artists ~= "" and title_size * 1.15 or title_size * 0.6)
  painter:text(info.width / 2, top, ellipsize(painter, track.title or "", title_size, "bold", room),
    { size = title_size, weight = "bold", align = "center", color = white(0.95) })
  if artists ~= "" then
    painter:text(info.width / 2, top + title_size * 1.3, ellipsize(painter, artists, artist_size, "regular", room),
      { size = artist_size, weight = "regular", align = "center", color = white(0.6) })
  end
end

spotifast.mini.set(HEIGHT, function(ui, painter, info)
  local u = info.width / 275
  local track = spotifast.now_playing()
  ui:allocate(info.width, info.height)
  if track and track.art_url then
    painter:wash(0, 0, info.width, info.height, { time = 0, brightness = 0.5, base = "#0d0d10" })
  else
    painter:rect(0, 0, info.width, info.height, "#0d0d10")
  end
  if not track then
    painter:text(info.width / 2, info.height / 2 - 8 * u, "Nothing playing",
      { size = 12 * u, weight = "medium", align = "center", color = white(0.5) })
    return
  end
  local model = source.model_for(track, info.time)
  if model and model.kind == "static" then model = nil end
  if model ~= shown then
    stage:set(model)
    shown = model
  end
  if not model then
    song(painter, info, track, u)
    return
  end
  -- The sung row a little above the middle, so the next one shows under it.
  local moving, calm, soon = stage:draw(ui, painter, info, {
    x = 0, y = 0, w = info.width, h = info.height, left = 10 * u, right = 6 * u,
    size = 18 * u, middle = info.height * 0.4, soft = { 0, info.height * 0.22 },
    track = track,
  })
  if soon and soon < 0.3 then spotifast.request_repaint(soon) end
  if moving then
    spotifast.request_repaint(1 / fps)
  elseif calm then
    spotifast.request_repaint(CALM_PACE)
  end
end)

spotifast.mini.open()
