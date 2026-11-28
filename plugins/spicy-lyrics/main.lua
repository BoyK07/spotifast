-- Animated, word-synced lyrics for the lyrics panel and full-screen lyrics.
local lyr = require("lib.lyr")

local clamp, lerp, ease = lyr.clamp, lyr.lerp, lyr.ease
local sin, pi = math.sin, math.pi

local items, synced = {}, false
local lyrics_uri = nil
local palette = nil
local last_size, last_width, total_height = nil, nil, 0
local current_hint = 0
local position_of = lyr.clock()
local scroll_for = nil

local function load_lyrics()
  local track = spotifast.now_playing()
  local loaded = spotifast.lyrics()
  if track and loaded and loaded.uri == track.uri then
    if lyrics_uri ~= loaded.uri or #items == 0 then
      items, synced = lyr.build(loaded)
      lyrics_uri = loaded.uri
      last_size, last_width, current_hint, scroll_for = nil, nil, 0, nil
    end
  else
    items, synced, lyrics_uri = {}, false, nil
  end
end

spotifast.on("track_changed", function()
  palette = nil
  items, synced, lyrics_uri = {}, false, nil
  load_lyrics()
end)
spotifast.on("lyrics_loaded", function()
  lyrics_uri = nil
  load_lyrics()
end)
load_lyrics()

local function cover_colors()
  if not palette then
    palette = spotifast.cover_palette()
    if palette then
      for index, colour in ipairs(palette) do palette[index] = lyr.tame(colour, 150) end
    end
  end
  local first = palette and palette[1] or "#4a4a6a"
  local second = palette and (palette[2] or palette[1]) or "#2a2a3a"
  local third = palette and (palette[3] or palette[1]) or "#3a2a4a"
  return first, second, third
end

local function text_color(fullscreen)
  if fullscreen then return "#ffffff" end
  return spotifast.theme().text:sub(1, 7)
end

local function paint_dots(painter, x, y, size, progress, alpha, time, color)
  local radius = size * 0.17
  local breathe = 1 + 0.1 * sin(time * 2.6)
  for k = 1, 3 do
    local lit = clamp(progress * 3 - (k - 1), 0, 1)
    local strength = alpha * (0.3 + 0.7 * lit)
    painter:circle(x + radius + (k - 1) * radius * 3.1, y, radius * breathe * (0.8 + 0.2 * lit), lyr.fade(color, strength))
  end
end

local function paint_word(painter, word, x, y, size, fill, dim, bright, color, glow)
  if fill >= 1 then
    painter:text(x, y, word.t, { size = size, bold = true, color = lyr.fade(color, bright) })
    return
  end
  painter:text(x, y, word.t, { size = size, bold = true, color = lyr.fade(color, dim) })
  if fill <= 0 then return end
  local height = size * 1.3
  local reach = word.width * fill
  if glow then
    for _, offset in ipairs({ { -1.4, 0 }, { 1.4, 0 }, { 0, -1.4 }, { 0, 1.4 } }) do
      painter:clip(x - 4, y - 4, reach + 4, height + 8, function()
        painter:text(x + offset[1], y + offset[2], word.t, { size = size, bold = true, color = lyr.fade(color, 0.16) })
      end)
    end
  end
  painter:clip(x, y - 2, reach, height + 4, function()
    painter:text(x, y, word.t, { size = size, bold = true, color = lyr.fade(color, bright) })
  end)
  local feather = math.min(word.width * 0.25, size * 0.5)
  if reach < word.width then
    painter:clip(x + reach, y - 2, feather, height + 4, function()
      painter:text(x, y, word.t, { size = size, bold = true, color = lyr.fade(color, (dim + bright) / 2) })
    end)
  end
end

local function draw_backdrop(painter, info)
  local width, height = info.width, info.height
  local first, second = cover_colors()
  local base = "#0c0c11"
  painter:gradient(0, 0, width, height, lyr.mix(base, first, 0.34), lyr.mix(base, second, 0.1))
  local drift = info.time * 0.1
  local reach = math.max(width, height) * 0.55
  local blobs = {
    { second, 0.82 + 0.05 * sin(drift * 0.9 + 1), 0.78 + 0.06 * sin(drift + 2) },
    { first, 0.2 + 0.06 * sin(drift), 0.18 + 0.05 * sin(drift * 1.3) },
  }
  for _, blob in ipairs(blobs) do
    -- Many faint rings, so the glow has no visible steps.
    for ring = 0, 39 do
      painter:circle(blob[2] * width, blob[3] * height, reach * (1 - ring / 40), lyr.fade(blob[1], 0.009))
    end
  end
  local track = spotifast.now_playing()
  if track and track.playing then spotifast.request_repaint() end
end

local function draw_message(painter, info, fullscreen, title, subtitle)
  local color = text_color(fullscreen)
  local size = clamp(info.width * 0.06, 16, 26)
  local middle = info.height * 0.42
  painter:text(info.width / 2, middle, title, { size = size, bold = true, align = "center", color = lyr.fade(color, 0.85) })
  if subtitle then
    painter:text(info.width / 2, middle + size * 1.5, subtitle, { size = size * 0.62, align = "center", color = lyr.fade(color, 0.5) })
  end
end

local function layout(painter, info)
  local width = info.width
  local size = math.floor(clamp(width * 0.07, 20, 42))
  local pad = clamp(width * 0.06, 14, 52)
  if size ~= last_size or width ~= last_width then
    -- A song is measured over a few frames; the lines show once it is done.
    if not lyr.measure(items, painter, 60) then
      spotifast.request_repaint()
      return nil
    end
    local line_height = size * 1.2
    total_height = lyr.reflow(items, size, width - 2 * pad - 10, line_height, size * 0.5)
    last_size, last_width = size, width
    scroll_for = nil
  end
  return size, pad, size * 1.2
end

local function draw_unsynced(ui, painter, info, fullscreen)
  local size, pad, line_height = layout(painter, info)
  if not size then return end
  local color = text_color(fullscreen)
  ui:scroll(function(list, inner)
    local x, y = list:allocate(info.width, total_height + pad)
    for _, item in ipairs(items) do
      for _, row in ipairs(item.rows or {}) do
        inner:text(x + pad, y + item.y + row.y, row.text, { size = size, bold = true, color = lyr.fade(color, 0.9) })
      end
    end
  end)
end

local function draw_synced(ui, painter, info, fullscreen, track)
  local size, pad, line_height = layout(painter, info)
  if not size then return end
  local time = info.time
  local position = position_of(track, time)
  local current = lyr.current(items, position, current_hint)
  current_hint = current
  local color = text_color(fullscreen)
  local height = info.height
  local anchor = height * (fullscreen and 0.34 or 0.3)

  local focus = items[math.max(current, 1)]
  local target = focus.y - anchor
  if scroll_for == nil then
    spotifast.anim.set("scroll", target)
    scroll_for = current
  end
  local scroll = spotifast.anim.to("scroll", target, { duration = 0.42, ease = "in_out" })

  ui:allocate(info.width, info.height)
  local hovered, clicked = ui:hit(0, 0, info.width, info.height)
  local pointer = info.pointer
  local hover_index

  for index, item in ipairs(items) do
    local top = item.y - scroll
    if top + item.h >= -8 and top <= height + 8 then
      local distance = index - current
      local rest = lyr.rest(distance)
      local active = lyr.weight(items, index, current, position)
      local bright = lerp(rest, 1, active)
      if hovered and pointer and pointer.y >= top - size * 0.25 and pointer.y <= top + item.h + size * 0.25 then
        hover_index = index
        bright = math.max(bright, math.min(1, rest + 0.28))
      end
      if item.dots then
        local span = math.max(item.to - item.at, 1)
        local progress = clamp((position - item.at) / span, 0, 1)
        local shown = (current == index) and 1 or 0.5
        paint_dots(painter, pad, top + item.h / 2, size, progress, bright * shown + 0.001, time, color)
      else
        local progress = 0
        if index < current then
          progress = 1
        elseif index == current then
          progress = clamp((position - item.at) / item.sung, 0, 1)
        end
        local dim = lerp(rest, 0.4, active)
        local shift = 7 * active
        local edge_zone = size * 1.8
        for _, row in ipairs(item.rows) do
          local middle = top + row.y + size * 0.6
          local edge = clamp(math.min(middle, height - middle) / edge_zone, 0, 1)
          for _, word in ipairs(row.words) do
            local fill = lyr.filled(word, progress)
            local glow = index == current and fill > 0 and fill < 1
            paint_word(painter, word, pad + shift + word.x, top + row.y, size, fill, dim * edge, bright * edge, color, glow)
          end
        end
      end
    end
  end

  if clicked and hover_index and items[hover_index].at then
    spotifast.seek(items[hover_index].at)
  end
  if track.playing then spotifast.request_repaint() end
end

local function draw_panel_tint(painter, info)
  local first = cover_colors()
  painter:gradient(0, 0, info.width, info.height, lyr.fade(first, 0), lyr.fade(first, 0.2))
end

spotifast.slot.replace("lyrics", function(ui, painter, info)
  local part = info.part
  if part == "backdrop" then
    draw_backdrop(painter, info)
    return
  end
  local fullscreen = part == "fullscreen"
  local track = spotifast.now_playing()
  if not fullscreen then draw_panel_tint(painter, info) end
  if not track then
    draw_message(painter, info, fullscreen, "Nothing playing")
    return
  end
  if #items == 0 then
    local loaded = spotifast.lyrics()
    if loaded and loaded.instrumental then
      draw_message(painter, info, fullscreen, "Instrumental", "Enjoy the music")
      local size = clamp(info.width * 0.06, 16, 26)
      local progress = (info.time * 0.4) % 1.3
      paint_dots(painter, info.width / 2 - size * 0.8, info.height * 0.42 - size * 1.1, size, progress, 0.9, info.time, text_color(fullscreen))
      if track.playing then spotifast.request_repaint() end
    else
      draw_message(painter, info, fullscreen, "No lyrics for this track")
    end
    return
  end
  if synced then
    draw_synced(ui, painter, info, fullscreen, track)
  else
    draw_unsynced(ui, painter, info, fullscreen)
  end
end)
