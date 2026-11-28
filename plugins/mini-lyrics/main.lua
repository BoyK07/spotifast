-- Word-synced lyrics in a strip under the Winamp-style mini player.
local lyr = require("lib.lyr")

local clamp, lerp, ease = lyr.clamp, lyr.lerp, lyr.ease
local sin = math.sin

local HEIGHT = 50
local TEXT = "#ffffff"

local items, synced = {}, false
local lyrics_uri = nil
local palette = nil
local current_hint = 0
local position_of = lyr.clock()

local function load_lyrics()
  local track = spotifast.now_playing()
  local loaded = spotifast.lyrics()
  if track and loaded and loaded.uri == track.uri then
    if lyrics_uri ~= loaded.uri or #items == 0 then
      items, synced = lyr.build(loaded)
      lyrics_uri = loaded.uri
      current_hint = 0
    end
  else
    items, synced, lyrics_uri = {}, false, nil
    current_hint = 0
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

local function paint_background(painter, info)
  if not palette then
    palette = spotifast.cover_palette()
    if palette then
      for index, colour in ipairs(palette) do palette[index] = lyr.tame(colour, 150) end
    end
  end
  local first = palette and palette[1] or "#2b2b3c"
  local second = palette and (palette[2] or palette[1]) or "#1a1a24"
  painter:gradient(0, 0, info.width, info.height, lyr.mix("#08080c", first, 0.5), lyr.mix("#08080c", second, 0.3))
end

local function paint_dots(painter, x, y, radius, progress, alpha, time)
  local breathe = 1 + 0.12 * sin(time * 2.6)
  for k = 1, 3 do
    local lit = clamp(progress * 3 - (k - 1), 0, 1)
    painter:circle(x + (k - 2) * radius * 3.2, y, radius * breathe * (0.8 + 0.2 * lit), lyr.fade(TEXT, alpha * (0.3 + 0.7 * lit)))
  end
end

local function paint_plain(painter, info, track, u)
  if not track then
    painter:text(info.width / 2, info.height / 2 - 6 * u, "Nothing playing",
      { size = 9 * u, align = "center", color = lyr.fade(TEXT, 0.45) })
    return
  end
  local title = track and track.title or "Nothing playing"
  local artist = track and table.concat(track.artists or {}, ", ") or ""
  local maxw = info.width - 20 * u
  local width = painter:text_size(title, 100, true)
  local size = clamp(maxw / width * 100, 8 * u, 13 * u)
  local shown = lyr.ellipsize(title, width * size / 100, maxw)
  local top = info.height / 2 - (artist ~= "" and size * 1.15 or size * 0.6)
  painter:text(info.width / 2, top, shown, { size = size, bold = true, align = "center", color = lyr.fade(TEXT, 0.95) })
  if artist ~= "" then
    local small = 9 * u
    local artist_width = painter:text_size(artist, 100)
    painter:text(info.width / 2, top + size * 1.3, lyr.ellipsize(artist, artist_width * small / 100, maxw),
      { size = small, align = "center", color = lyr.fade(TEXT, 0.55) })
  end
end

local function paint_words(painter, item, x, y, size, progress, dim, bright, shift)
  local scale = size / 100
  local height = size * 1.3
  for _, word in ipairs(item.words) do
    local wx = x + word.x100 * scale - shift
    local ww = word.w * scale
    local fill = lyr.filled(word, progress)
    if fill >= 1 then
      painter:text(wx, y, word.t, { size = size, bold = true, color = lyr.fade(TEXT, bright) })
    else
      painter:text(wx, y, word.t, { size = size, bold = true, color = lyr.fade(TEXT, dim) })
      if fill > 0 then
        painter:clip(wx, y - 1, ww * fill, height + 2, function()
          painter:text(wx, y, word.t, { size = size, bold = true, color = lyr.fade(TEXT, bright) })
        end)
      end
    end
  end
end

local function draw_lines(ui, painter, info, track, u)
  local position = position_of(track, info.time)
  local current = lyr.current(items, position, current_hint)
  current_hint = current
  local focus = math.max(current, 1)
  -- Only the lines on screen get measured, a few words per frame.
  local waiting = not lyr.measure(items, painter, 16, focus - 2, focus + 1)
  local began = current > 0 and ease((position - items[current].at) / 320) or 1
  local step = info.height * 0.29
  local middle = info.height / 2
  local shift = (1 - began) * step
  local maxw = info.width - 22 * u
  local left = 11 * u
  local small, large = 8.4 * u, 12.6 * u

  ui:allocate(info.width, info.height)
  local previous, following = items[focus - 1], items[focus + 1]
  local _, back_clicked = ui:hit(0, 0, info.width, info.height * 0.3)
  local _, next_clicked = ui:hit(0, info.height * 0.7, info.width, info.height * 0.3)
  if back_clicked and previous and previous.at then spotifast.seek(previous.at) end
  if next_clicked and following and following.at then spotifast.seek(following.at) end

  painter:clip(0, 0, info.width, info.height, function()
    for index = focus - 2, focus + 1 do
      local item = items[index]
      if item and (item.dots or item.measured) then
        lyr.flatten(item)
        local center = middle + (index - focus) * step + shift
        local active = lyr.weight(items, index, current, position)
        local rest = lyr.rest(index - focus) + 0.12
        local bright = lerp(math.min(rest, 0.6), 1, active)
        local edge = clamp(1 - math.abs(center - middle) / (step * 1.7), 0, 1)
        if item.dots then
          local span = math.max(item.to - item.at, 1)
          paint_dots(painter, info.width / 2, center, 2.6 * u * lerp(0.8, 1.2, active), clamp((position - item.at) / span, 0, 1), bright * edge, info.time)
        else
          local size = lerp(small, large, active)
          local width = item.w100 * size / 100
          local progress = index < current and 1 or 0
          if index == current then progress = clamp((position - item.at) / item.sung, 0, 1) end
          local shift_x, x = 0, left
          if width > maxw then
            -- A long line grows only as far as it fits, so it does not
            -- change size at the moment it becomes the current line.
            size = clamp(maxw / item.w100 * 100, math.min(size, 8.8 * u), size)
            width = item.w100 * size / 100
          end
          if width > maxw then
            if index == current then
              local head = 0
              for _, word in ipairs(item.words) do
                head = word.x100 + word.w * lyr.filled(word, progress)
                if lyr.filled(word, progress) < 1 then break end
              end
              shift_x = clamp(head * size / 100 - maxw * 0.62, 0, width - maxw)
            else
              local text = {}
              for k, word in ipairs(item.words) do text[k] = word.t end
              local cut = lyr.ellipsize(table.concat(text, " "), width, maxw)
              painter:text(left, center - size * 0.62, cut,
                { size = size, bold = true, color = lyr.fade(TEXT, bright * edge) })
              goto continue
            end
          end
          local dim = lerp(rest, 0.42, active) * edge
          if width > maxw then
            -- A scrolling line stays inside the text margins.
            painter:clip(left, 0, maxw, info.height, function()
              paint_words(painter, item, x, center - size * 0.62, size, progress, dim, bright * edge, shift_x)
            end)
          else
            paint_words(painter, item, x, center - size * 0.62, size, progress, dim, bright * edge, shift_x)
          end
        end
      end
      ::continue::
    end
  end)
  if track.playing or waiting then spotifast.request_repaint() end
end

spotifast.mini.set(HEIGHT, function(ui, painter, info)
  local u = info.width / 275
  paint_background(painter, info)
  local track = spotifast.now_playing()
  if track and #items > 0 and synced then
    draw_lines(ui, painter, info, track, u)
  else
    paint_plain(painter, info, track, u)
  end
end)

spotifast.mini.open()
