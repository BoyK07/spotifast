-- The cover and the animated lyrics in a small window that stays on top.
local motion = require("lib.motion")
local source = require("lib.source")
local stages = require("lib.stage")

local clamp, approach = motion.clamp, motion.approach
local white = stages.white
local min, max = math.min, math.max

-- Frames a second while only the dots of a gap move; while words fill or
-- rows scroll it is the owner's choice in the plugin's settings.
local CALM_PACE = 1 / 12
local fps = tonumber(spotifast.settings.get("frame_rate")) or 60
local mode = spotifast.settings.get("mode") or "word"
spotifast.on("settings_changed", function(change)
  if change.key == "frame_rate" then fps = tonumber(change.value) or 60 end
  if change.key == "mode" then mode = change.value end
end)

local stage = stages.new()
local shown = nil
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

-- `value` at `size`, made smaller (down to `least`) and then cut short so it
-- fits in `limit`.
local function fit(painter, value, size, weight, limit, least)
  local width = painter:text_size(value, size, weight)
  if width > limit then size = max(least, size * limit / width) end
  return ellipsize(painter, value, size, weight, limit), size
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

-- The seek bar and the volume along the bottom while the pointer is over the
-- window: what the pointer holds, and until when a value just set is shown
-- instead of what the player reports (which follows a moment later).
local BAR_HEIGHT = 30
local seeking = nil
local volume_held, volume_sent_at = nil, -1
local volume_shown, volume_shown_until = nil, 0
local last_time = 0
local unmuted = 50
local wheel_left = 0

local function clock(ms)
  local seconds = max(0, math.floor((ms or 0) / 1000))
  return string.format("%d:%02d", seconds // 60, seconds % 60)
end

-- A thin rounded bar that thickens, with a knob, while it is held or hovered.
local function bar(painter, x, y, w, fraction, strong, strength)
  fraction = clamp(fraction, 0, 1)
  local thick = strong and 5 or 3
  painter:rect(x, y - thick / 2, w, thick, white(0.28 * strength), thick / 2)
  if fraction > 0 then
    painter:rect(x, y - thick / 2, max(w * fraction, thick), thick, white(0.92 * strength), thick / 2)
  end
  if strong then painter:circle(x + w * fraction, y, 6, white(strength)) end
end

-- A speaker: a box, a cone and up to two waves, or a cross when muted.
local function speaker(painter, x, y, size, volume, colour)
  painter:rect(x, y - size * 0.18, size * 0.28, size * 0.36, colour, 1)
  arrow(painter, x + size * 0.28 + size * 0.22, y, size * 0.44, colour, true, false)
  local right = x + size * 0.78
  if volume <= 0 then
    local arm = size * 0.14
    painter:line(right, y - arm, right + arm * 2, y + arm, colour, 1.4)
    painter:line(right, y + arm, right + arm * 2, y - arm, colour, 1.4)
    return
  end
  painter:clip(right - 1, y - size, size, size * 2, function()
    painter:circle_stroke(x + size * 0.5, y, size * 0.42, colour, 1.4)
    if volume > 50 then painter:circle_stroke(x + size * 0.5, y, size * 0.66, colour, 1.4) end
  end)
end

local function set_volume(value, info)
  value = clamp(math.floor(value + 0.5), 0, 100)
  spotifast.set_volume(value)
  volume_shown, volume_shown_until = value, info.time + 1.5
  if value > 0 then unmuted = value end
end

-- Elapsed time, the seek bar, the total time and the volume across `x, w`
-- at the bottom of the window.
local function transport(ui, painter, info, track, x, w, strength)
  -- A new window starts its clock at zero again; stamps from the old clock would
  -- otherwise hold the volume readout up or block drag updates.
  if info.time < last_time then volume_sent_at, volume_shown_until = -1, 0 end
  last_time = info.time
  if strength < 0.02 then
    if volume_held then spotifast.set_volume(math.floor(volume_held + 0.5)) end
    seeking, volume_held = nil, nil
    return
  end
  local y = info.height - BAR_HEIGHT
  local middle = y + BAR_HEIGHT / 2
  painter:gradient(x - 8, y - 14, w + 16, BAR_HEIGHT + 14, "#00000000",
    string.format("#000000%02x", math.floor(150 * strength)))
  local pointer = info.pointer
  local size = clamp(info.height * 0.07, 10, 13)
  local duration = track.duration_ms or 0

  local icon = 16
  local volume_width = clamp(w * 0.16, 40, 90)
  local volume_x = x + w - volume_width
  local icon_x = volume_x - icon - 8
  local total = clock(duration)
  local text_width = painter:text_size(total, size, "medium")
  local seek_x = x + text_width + 10
  local seek_end = icon_x - 14 - text_width - 10
  local timed = seek_end - seek_x >= 30
  if not timed then seek_x, seek_end = x, icon_x - 12 end
  local seek_width = max(seek_end - seek_x, 1)

  -- The whole strip takes clicks, so one between the controls does not reach
  -- the lyrics under it; drags still move the window.
  ui:hit(x - 8, y, w + 16, BAR_HEIGHT, { drag = false })
  local seek_hovered, _, seek_down = ui:hit(seek_x - 4, y, seek_width + 8, BAR_HEIGHT)
  if seek_down then
    if pointer and duration > 0 then
      seeking = clamp((pointer.x - seek_x) / seek_width, 0, 1) * duration
    end
  elseif seeking then
    spotifast.seek(seeking)
    seeking = nil
  end
  local position = seeking or track.position_ms or 0
  if timed then
    local colour = white(0.75 * strength)
    painter:text(seek_x - 10, middle - size * 0.62, clock(position),
      { size = size, weight = "medium", align = "right", color = colour })
    painter:text(icon_x - 14, middle - size * 0.62, total,
      { size = size, weight = "medium", align = "right", color = colour })
  end
  bar(painter, seek_x, middle, seek_width, duration > 0 and position / duration or 0,
    seek_hovered or seeking ~= nil, strength)

  local volume = volume_held
    or (volume_shown and info.time < volume_shown_until and volume_shown)
    or track.volume or 0
  local mute_hovered, mute_clicked = ui:hit(icon_x - 4, y, icon + 8, BAR_HEIGHT)
  if mute_clicked then
    if volume > 0 then
      unmuted = volume
      set_volume(0, info)
    else
      set_volume(unmuted, info)
    end
  end
  speaker(painter, icon_x, middle, icon, volume, white((mute_hovered and 1 or 0.8) * strength))

  local volume_hovered, _, volume_down = ui:hit(volume_x - 4, y, volume_width + 8, BAR_HEIGHT)
  if volume_down then
    if pointer then volume_held = clamp((pointer.x - volume_x) / volume_width, 0, 1) * 100 end
    -- Each change goes to the player, so at most ten a second while dragging.
    if volume_held and info.time - volume_sent_at >= 0.1 then
      spotifast.set_volume(math.floor(volume_held + 0.5))
      volume_sent_at = info.time
    end
  elseif volume_held then
    set_volume(volume_held, info)
    volume_held = nil
  end
  if (volume_hovered or mute_hovered) and (info.wheel or 0) ~= 0 then
    wheel_left = wheel_left + info.wheel
    local steps = 0
    while wheel_left >= 20 do steps, wheel_left = steps + 1, wheel_left - 20 end
    while wheel_left <= -20 do steps, wheel_left = steps - 1, wheel_left + 20 end
    if steps ~= 0 then set_volume(volume + 5 * steps, info) end
  elseif not (volume_hovered or mute_hovered) then
    wheel_left = 0
  end
  bar(painter, volume_x, middle, volume_width, volume / 100, volume_hovered or volume_held ~= nil, strength)
end

local function close_button(ui, painter, info, strength)
  if strength < 0.02 then return end
  local size = 18
  local margin = info.height < 80 and 4 or 6
  local x, y = info.width - size - margin, margin
  local hovered, clicked = ui:hit(x, y, size, size)
  painter:circle(x + size / 2, y + size / 2, size / 2, string.format("#000000%02x", math.floor((hovered and 150 or 90) * strength)))
  local arm = size * 0.2
  local colour = white((hovered and 1 or 0.8) * strength)
  painter:line(x + size / 2 - arm, y + size / 2 - arm, x + size / 2 + arm, y + size / 2 + arm, colour, 1.6)
  painter:line(x + size / 2 - arm, y + size / 2 + arm, x + size / 2 + arm, y + size / 2 - arm, colour, 1.6)
  if clicked then spotifast.pip.close() end
end

-- Whether the pointer is over the seek and volume bar, so the wheel there
-- sets the volume instead of scrolling the lyrics.
local function over_bar(info, x, w)
  local pointer = info.pointer
  return reveal > 0.02 and pointer ~= nil and pointer.y >= info.height - BAR_HEIGHT
    and pointer.x >= x - 8 and pointer.x <= x + w + 8
end

-- `info` without the wheel.
local function quiet(info)
  return setmetatable({ wheel = 0 }, { __index = info })
end

-- A quiet note at the foot of the lyrics while LRCLIB may not be asked, so
-- the lyrics have no word times. It gives way to the bar that shows on hover.
local function offline_hint(painter, x, y, width)
  local strength = 1 - reveal
  if strength < 0.02 then return end
  local size = clamp(width * 0.032, 9, 13)
  local options = { size = size, weight = "medium", align = "center", color = white(0.4 * strength) }
  painter:text(x + width / 2, y - size * 2.4, "Allow lrclib.net on the Plugins page", options)
  painter:text(x + width / 2, y - size * 1.2, "for word-synced lyrics", options)
end

local function lyrics(ui, painter, info, track, o)
  local model, why = source.model_for(track, info.time, mode)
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
      local line, size = fit(painter,
        why == "instrumental" and "Instrumental" or "No lyrics for this song yet",
        clamp(o.w * 0.06, 11, 18), "bold", o.w - 16, 9)
      painter:text(middle_x, middle_y - size * 0.6, line,
        { size = size, weight = "bold", align = "center", color = white(0.8) })
    end
    return
  end
  o.track = track
  if model.kind == "static" then o.size = clamp(o.size * 0.8, 10, 30) end
  local moving, calm, soon = stage:draw(ui, painter, info, o)
  if mode == "word" and o.h >= 90 and source.blocked() then offline_hint(painter, o.x + o.left, o.y + o.h, o.w - o.left - o.right) end
  if soon and soon < 0.3 then spotifast.request_repaint(soon) end
  if moving then
    spotifast.request_repaint(1 / fps)
  elseif calm then
    spotifast.request_repaint(CALM_PACE)
  end
end

spotifast.pip.set({ width = 400, height = 160, min_width = 120, min_height = 60 }, function(ui, painter, info)
  local width, height = info.width, info.height
  local track = spotifast.now_playing()
  ui:allocate(width, height)
  if track and track.art_url then
    painter:wash(0, 0, width, height, { time = 0, brightness = 0.6, base = "#0d0d10" })
  else
    painter:rect(0, 0, width, height, "#0d0d10")
  end
  local goal = info.hovered and 1 or 0
  reveal = approach(reveal, goal, clamp(info.dt or 0, 0, 0.1), 0.2)
  if reveal ~= goal then spotifast.request_repaint(1 / fps) end
  if not track then
    local line, size = fit(painter, "Nothing playing", 14, "bold", width - 16, 9)
    painter:text(width / 2, height / 2 - size * 0.57, line,
      { size = size, weight = "bold", align = "center", color = white(0.8) })
    close_button(ui, painter, info, reveal)
    return
  end

  local wide = width >= height * 1.55
  local inset = wide and clamp(height * 0.09, 8, 26) or clamp(height * 0.06, 10, 28)
  local caption = clamp(height * 0.085, 10, 16)
  local side = height - 2 * inset - caption * 1.5
  local strip = clamp(min(height * 0.15, width * 0.22), 46, 96)
  local top = inset + strip + inset * 0.5

  -- The cover only stays while the lyrics keep a usable space beside or
  -- under it; below that the lyrics have the whole window.
  local layout
  if wide then
    layout = side >= 44 and width - (inset + side + inset * 0.9) - inset * 0.6 >= 96 and "wide" or "lyrics"
  else
    layout = width >= 200 and height - top >= 64 and "narrow" or "lyrics"
  end

  -- Sizes under the original minimum window scale the smallest text down.
  local floor = clamp(min(height / 96, width / 240) * 15, 11, 15)
  local share = layout == "lyrics" and 0.14 or 0.115
  local text_size = clamp(min(max(27.2, width * 0.055), height * share, width * 0.08), floor, 41.6)
  local soft = { min(10, height * 0.05), min(36, height * 0.2) }
  local with_bar = height >= 90

  if layout == "wide" then
    -- Wide: the cover on the left with the song under it, the lyrics beside.
    painter:shadow(inset, inset, side, side, { radius = side * 0.04, blur = 14, y = 5, color = "#00000050" })
    if track.art_url then painter:image(track.art_url, inset, inset, side, side, { radius = side * 0.04 }) end
    controls(ui, painter, track, inset, inset, side, reveal)
    local title = ellipsize(painter, track.title or "", caption, "semibold", side)
    painter:text(inset, inset + side + caption * 0.35, title, { size = caption, weight = "semibold", color = white(0.9) })
    local from = inset + side + inset * 0.9
    local bar_width = width - from - inset * 0.6
    lyrics(ui, painter, with_bar and bar_width >= 140 and over_bar(info, from, bar_width) and quiet(info) or info, track, {
      x = from, y = 0, w = width - from, h = height, left = 0, right = inset * 0.6,
      size = text_size, middle = height * 0.46, soft = soft,
    })
    if with_bar and bar_width >= 140 then transport(ui, painter, info, track, from, bar_width, reveal) end
  elseif layout == "narrow" then
    -- Narrow or tall: the cover and the song in a strip on top, the lyrics
    -- under it.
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
    local area = height - top
    lyrics(ui, painter, over_bar(info, inset, width - 2 * inset) and quiet(info) or info, track, {
      x = 0, y = top, w = width, h = area, left = inset, right = inset * 0.5,
      size = text_size, middle = min(area * 0.4, area / 2), soft = soft,
    })
    transport(ui, painter, info, track, inset, width - 2 * inset, reveal)
  else
    -- Small: only the lyrics, with the play bar when it fits.
    local edge = clamp(min(width, height) * 0.1, 6, 20)
    local bar_width = width - 2 * edge
    local with_transport = with_bar and bar_width >= 140
    lyrics(ui, painter, with_transport and over_bar(info, edge, bar_width) and quiet(info) or info, track, {
      x = 0, y = 0, w = width, h = height, left = edge, right = edge,
      size = text_size, middle = height * 0.46, soft = soft,
    })
    if with_transport then transport(ui, painter, info, track, edge, bar_width, reveal) end
  end
  close_button(ui, painter, info, reveal)
end)

local function toggle() spotifast.pip.toggle() end

spotifast.button.playbar("PiP", "Lyrics in a small window on top", toggle,
  { icon = "picture-in-picture", priority = 70 })
for _, combo in ipairs({ "ctrl+shift+p", "alt+p" }) do
  if spotifast.shortcut(combo, toggle) then break end
end
