-- The cover and the animated lyrics in a small window that stays on top.
local motion = require("lib.motion")
local source = require("lib.source")
local stages = require("lib.stage")

local clamp, approach = motion.clamp, motion.approach
local white = stages.white
local min, max = math.min, math.max

-- Frames a second: while words fill, while only dots move, while only the
-- background moves. Every frame redraws the window and makes the desktop
-- compose it again, so a small window on top keeps these low.
local PACE, CALM_PACE, DRIFT_PACE = 1 / 20, 1 / 12, 1 / 8

local stage = stages.new()
local shown = nil
local drift = 0
local reveal = 0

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

local function pause_sign(painter, x, y, size, colour)
  local bar = size * 0.3
  painter:rect(x - size / 2, y - size / 2, bar, size, colour, 2)
  painter:rect(x + size / 2 - bar, y - size / 2, bar, size, colour, 2)
end

-- A triangle pointing right (or left) made of thin bars, with an end bar
-- when it stands for skipping a song.
local function arrow(painter, x, y, size, colour, back, skip)
  local steps = math.max(6, math.floor(size))
  local direction = back and -1 or 1
  local body = skip and size * 0.78 or size
  local from = x - direction * size / 2
  for step = 0, steps - 1 do
    local along = (step + 0.5) / steps
    local half = size / 2 * (1 - along)
    local width = body / steps + 0.6
    local at = from + direction * along * body
    painter:rect(at - width / 2, y - half, width, half * 2, colour)
  end
  if skip then
    local bar = size * 0.16
    painter:rect(x + direction * (size / 2 - bar / 2) - bar / 2, y - size / 2, bar, size, colour, 1)
  end
end

-- Previous, play or pause and next over the cover, shown while the pointer
-- is over the window.
local function controls(ui, painter, track, x, y, side, strength)
  if strength < 0.02 then return end
  painter:rect(x, y, side, side, string.format("#000000%02x", math.floor(120 * strength)), side * 0.04)
  local third = side / 3
  local names = { "previous", "toggle", "next" }
  for index, name in ipairs(names) do
    local left = x + (index - 1) * third
    local hovered, clicked = ui:hit(left, y, third, side)
    local colour = white((hovered and 1 or 0.72) * strength)
    local middle_x, middle_y = left + third / 2, y + side / 2
    local size = clamp(side * 0.16, 9, 22)
    if name == "toggle" then
      size = size * 1.25
      if track.playing then
        pause_sign(painter, middle_x, middle_y, size, colour)
      else
        arrow(painter, middle_x + size * 0.08, middle_y, size, colour, false, false)
      end
      if clicked then spotifast.toggle_play() end
    else
      arrow(painter, middle_x, middle_y, size, colour, name == "previous", true)
      if clicked then
        if name == "previous" then spotifast.previous() else spotifast.next() end
      end
    end
  end
end

local function close_button(ui, painter, info, strength)
  if strength < 0.02 then return end
  local size = 18
  local x, y = info.width - size - 6, 6
  local hovered, clicked = ui:hit(x, y, size, size)
  painter:circle(x + size / 2, y + size / 2, size / 2, string.format("#000000%02x", math.floor((hovered and 150 or 90) * strength)))
  local arm = size * 0.2
  local colour = white((hovered and 1 or 0.8) * strength)
  painter:line(x + size / 2 - arm, y + size / 2 - arm, x + size / 2 + arm, y + size / 2 + arm, colour, 1.6)
  painter:line(x + size / 2 - arm, y + size / 2 + arm, x + size / 2 + arm, y + size / 2 - arm, colour, 1.6)
  if clicked then spotifast.pip.close() end
end

local function lyrics(ui, painter, info, track, o)
  local model, why = source.model_for(track, info.time)
  if model ~= shown then
    stage:set(model)
    shown = model
  end
  if not model then
    local middle_x, middle_y = o.x + o.w / 2, o.y + o.h / 2
    if why == "loading" then
      for k = 1, 3 do
        local wave = 0.5 + 0.5 * math.sin(info.time * 5 - k * 0.9)
        painter:circle(middle_x + (k - 2) * 14, middle_y, 4 + wave, white(0.18 + 0.74 * wave))
      end
      spotifast.request_repaint(CALM_PACE)
    else
      local size = clamp(o.w * 0.06, 11, 18)
      local line = why == "instrumental" and "Instrumental" or "No lyrics for this song yet"
      painter:text(middle_x, middle_y - size * 0.6, line,
        { size = size, weight = "bold", align = "center", color = white(0.8) })
    end
    return
  end
  o.track = track
  o.passive = true
  if model.kind == "static" then o.size = clamp(o.size * 0.8, 12, 30) end
  local moving, calm, soon = stage:draw(ui, painter, info, o)
  if soon and soon < 0.3 then spotifast.request_repaint(soon) end
  if moving then
    spotifast.request_repaint(PACE)
  elseif calm then
    spotifast.request_repaint(CALM_PACE)
  end
end

spotifast.pip.set({ width = 400, height = 160, min_width = 240, min_height = 96 }, function(ui, painter, info)
  local width, height = info.width, info.height
  local track = spotifast.now_playing()
  ui:allocate(width, height)
  if track and track.playing then
    drift = drift + clamp(info.dt or 0, 0, 0.25)
    spotifast.request_repaint(DRIFT_PACE)
  end
  if track and track.art_url then
    painter:wash(0, 0, width, height, { time = drift, brightness = 0.6, base = "#0d0d10" })
  else
    painter:rect(0, 0, width, height, "#0d0d10")
  end
  local goal = info.hovered and 1 or 0
  reveal = approach(reveal, goal, clamp(info.dt or 0, 0, 0.1), 0.2)
  if reveal ~= goal then spotifast.request_repaint(PACE) end
  if not track then
    painter:text(width / 2, height / 2 - 8, "Nothing playing",
      { size = 14, weight = "bold", align = "center", color = white(0.8) })
    close_button(ui, painter, info, reveal)
    return
  end

  local text_size = clamp(min(max(27.2, width * 0.055), height * 0.115, width * 0.08), 15, 41.6)
  local soft = { min(10, height * 0.05), min(36, height * 0.2) }
  if width >= height * 1.55 then
    -- Wide: the cover on the left with the song under it, the lyrics beside.
    local inset = clamp(height * 0.09, 8, 26)
    local caption = clamp(height * 0.085, 10, 16)
    local side = height - 2 * inset - caption * 1.5
    painter:shadow(inset, inset, side, side, { radius = side * 0.04, blur = 14, y = 5, color = "#00000050" })
    if track.art_url then painter:image(track.art_url, inset, inset, side, side, { radius = side * 0.04 }) end
    controls(ui, painter, track, inset, inset, side, reveal)
    local title = ellipsize(painter, track.title or "", caption, "semibold", side)
    painter:text(inset, inset + side + caption * 0.35, title, { size = caption, weight = "semibold", color = white(0.9) })
    local from = inset + side + inset * 0.9
    lyrics(ui, painter, info, track, {
      x = from, y = 0, w = width - from, h = height, left = 0, right = inset * 0.6,
      size = text_size, middle = height * 0.46, soft = soft,
    })
  else
    -- Narrow or tall: the cover and the song in a strip on top, the lyrics
    -- under it.
    local inset = clamp(height * 0.06, 10, 28)
    local strip = clamp(min(height * 0.15, width * 0.22), 46, 96)
    painter:shadow(inset, inset, strip, strip, { radius = strip * 0.06, blur = 12, y = 4, color = "#00000050" })
    if track.art_url then painter:image(track.art_url, inset, inset, strip, strip, { radius = strip * 0.06 }) end
    controls(ui, painter, track, inset, inset, strip, reveal)
    local beside = inset + strip + strip * 0.22
    local room = width - beside - inset - 20
    local title_size, artist_size = clamp(strip * 0.3, 12, 26), clamp(strip * 0.22, 10, 18)
    painter:text(beside, inset + strip * 0.16, ellipsize(painter, track.title or "", title_size, "bold", room),
      { size = title_size, weight = "bold", color = white(0.95) })
    painter:text(beside, inset + strip * 0.16 + title_size * 1.3,
      ellipsize(painter, table.concat(track.artists or {}, ", "), artist_size, "regular", room),
      { size = artist_size, weight = "regular", color = white(0.7) })
    local top = inset + strip + inset * 0.5
    local area = height - top
    lyrics(ui, painter, info, track, {
      x = 0, y = top, w = width, h = area, left = inset, right = inset * 0.5,
      size = text_size, middle = min(area * 0.4, area / 2), soft = soft,
    })
  end
  close_button(ui, painter, info, reveal)
end)

local function toggle() spotifast.pip.toggle() end

spotifast.button.playbar("PiP", "Lyrics in a small window on top", toggle)
for _, combo in ipairs({ "ctrl+shift+p", "alt+p" }) do
  if spotifast.shortcut(combo, toggle) then break end
end
