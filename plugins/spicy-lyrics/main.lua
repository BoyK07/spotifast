-- Animated lyrics for the lyrics panel and full-screen lyrics, in the look
-- of the Spicetify extension Spicy Lyrics.
local motion = require("lib.motion")
local source = require("lib.source")
local stages = require("lib.stage")

local clamp = motion.clamp
local white = stages.white
local min, max = math.min, math.max

-- Frames a second. Every frame redraws the whole window, so the pace is what
-- the lyrics cost: film pace while words fill in full screen, a little less in
-- the side panel, and far less while only dots or the background move.
local FULL_PACE, PANEL_PACE, CALM_PACE, DRIFT_PACE = 1 / 24, 1 / 20, 1 / 15, 1 / 10

local stage = stages.new()
local shown = nil
local drift = 0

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

local function notice(painter, x, y, width, title, detail)
  local size = clamp(width * 0.05, 15, 26)
  painter:text(x + width / 2, y - size, title, { size = size, weight = "bold", align = "center", color = white(0.92) })
  if detail then
    painter:text(x + width / 2, y + size * 0.6, detail,
      { size = size * 0.6, weight = "medium", align = "center", color = white(0.6) })
  end
end

local function loader(painter, x, y, time)
  for k = 1, 3 do
    local wave = 0.5 + 0.5 * math.sin(time * 5 - k * 0.9)
    painter:circle(x + (k - 2) * 20, y, 6 + 1.5 * wave, white(0.18 + 0.74 * wave))
  end
end

local function backdrop(painter, info, track, brightness)
  if track and track.playing then
    drift = drift + clamp(info.dt or 0, 0, 0.25)
    spotifast.request_repaint(DRIFT_PACE)
  end
  if track and track.art_url then
    painter:wash(0, 0, info.width, info.height, { time = drift, brightness = brightness, base = "#0d0d10" })
  else
    painter:rect(0, 0, info.width, info.height, "#0d0d10")
  end
end

-- The lyrics of `track` in the area `o`, or what stands in for them.
local function lyrics(ui, painter, info, track, o)
  local model, why = source.model_for(track, info.time)
  if model ~= shown then
    stage:set(model)
    shown = model
  end
  local middle_x, middle_y = o.x + o.left + (o.w - o.left - o.right) / 2, o.y + o.h / 2 - 30
  if not model then
    local width = o.w - o.left - o.right
    if why == "loading" then
      loader(painter, middle_x, middle_y, info.time)
      spotifast.request_repaint(CALM_PACE)
    elseif why == "instrumental" then
      notice(painter, o.x + o.left, middle_y, width, "Instrumental", "Enjoy the music")
    else
      notice(painter, o.x + o.left, middle_y, width, "No lyrics for this song yet",
        "We couldn't find lyrics for this track.")
    end
    return
  end
  o.track = track
  if model.kind == "static" then
    o.size = clamp((o.w - o.left - o.right) * 0.05, 14, 40)
  end
  local moving, calm, soon = stage:draw(ui, painter, info, o)
  if soon and soon < 0.3 then spotifast.request_repaint(soon) end
  if moving then
    spotifast.request_repaint(o.pace or FULL_PACE)
  elseif calm then
    spotifast.request_repaint(CALM_PACE)
  end
end

local function cover_side(painter, track, x, y, side)
  painter:shadow(x, y, side, side, { radius = side * 0.02, blur = 20, y = 9, color = "#00000045" })
  if track.art_url then
    painter:opacity(0.95, function()
      painter:image(track.art_url, x, y, side, side, { radius = side * 0.02 })
    end)
  end
  local base = clamp(side * 0.03, 8, 38.4)
  local title_size, artist_size = base * 2.25, base * 1.5
  local top = y + side + side * 0.05
  local title = ellipsize(painter, track.title or "", title_size, "bold", side * 0.92)
  painter:text(x + side / 2, top, title, { size = title_size, weight = "bold", align = "center", color = white(0.95) })
  local artists = ellipsize(painter, table.concat(track.artists or {}, ", "), artist_size, "regular", side * 0.86)
  painter:text(x + side / 2, top + title_size * 1.28, artists,
    { size = artist_size, weight = "regular", align = "center", color = white(0.7) })
end

-- Full screen with room for it: the cover and the song on the left half,
-- the lyrics on the right.
local function page(ui, painter, info, track)
  local width, height = info.width, info.height
  local side = min(0.30 * width, 0.52 * height) * 1.1
  local right_space = side / 4
  local left_space = max(0.5 * width - side - right_space, 24)
  cover_side(painter, track, left_space, max(0.5 * height - side * 0.6, 8), side)
  local from = 0.5 * width - right_space * 0.3
  lyrics(ui, painter, info, track, {
    x = from - 28,
    y = 0,
    w = width - from + 28,
    h = height,
    left = 28,
    right = left_space * 0.35,
    size = clamp(width * 0.07, 29.6, 56),
  })
end

spotifast.slot.replace("lyrics", function(ui, painter, info)
  local part = info.part
  local track = spotifast.now_playing()
  if part == "backdrop" then
    backdrop(painter, info, track, 0.65)
    return
  end
  local panel = part == "panel"
  if panel then backdrop(painter, info, track, 0.6) end
  ui:allocate(info.width, info.height)
  if not track then
    notice(painter, 0, info.height * 0.42, info.width, "Nothing playing")
    return
  end
  local edge = panel and clamp(info.width * 0.06, 12, 28) or 0
  lyrics(ui, painter, info, track, {
    x = 0,
    y = 0,
    w = info.width,
    h = info.height,
    left = edge,
    right = edge,
    size = panel and clamp(info.width * 0.075, 22, 44.8) or clamp(info.width * 0.07, 29.6, 56),
    soft = panel and { 8, 28 } or nil,
    pace = panel and PANEL_PACE or FULL_PACE,
  })
end)

spotifast.slot.replace("lyrics_page", function(ui, painter, info)
  local track = spotifast.now_playing()
  if not track then return false end
  ui:allocate(info.width, info.height)
  page(ui, painter, info, track)
end)
