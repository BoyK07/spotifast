-- Animated lyrics in a window under the Winamp-style mini player, framed
-- and coloured by the skin.
local source = require("lib.source")
local stages = require("lib.stage")

local max = math.max

-- Skin pixels, frame included: 66 of them are left for the lyrics.
local HEIGHT = 100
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

source.follow()

local function ellipsize(painter, value, size, weight, face, limit)
  local width = painter:text_size(value, size, weight, face)
  if width <= limit then return value end
  local length = utf8.len(value) or #value
  local keep = max(1, math.floor(length * limit / width) - 2)
  local cut = utf8.offset(value, keep + 1)
  if not cut then return value end
  return value:sub(1, cut - 1) .. "..."
end

-- How the window looks: the skin's playlist colours and face when the
-- player frames it in the skin, white on dark otherwise.
local function look_of(info)
  local skin = info.skin
  if not skin then
    return { text = "#ffffff", current = "#ffffff", hover = "#ffffff", hover_alpha = 0.1, background = "#0d0d10" }
  end
  return {
    text = skin.text, current = skin.current, hover = skin.selected, hover_alpha = 0.7,
    background = skin.background, font = skin.font,
  }
end

local function faded(colour, alpha)
  return string.format("%s%02x", colour:sub(1, 7), math.floor(alpha * 255 + 0.5))
end

-- The song instead of lyrics, when there are none to follow.
local function song(painter, info, track, u, look)
  local room = info.width - 20 * u
  local title_size, artist_size = 15 * u, 11 * u
  local artists = table.concat(track.artists or {}, ", ")
  local top = info.height / 2 - (artists ~= "" and title_size * 1.15 or title_size * 0.6)
  painter:text(info.width / 2, top, ellipsize(painter, track.title or "", title_size, "bold", look.font, room),
    { size = title_size, weight = "bold", align = "center", color = look.current, font = look.font })
  if artists ~= "" then
    painter:text(info.width / 2, top + title_size * 1.3,
      ellipsize(painter, artists, artist_size, "regular", look.font, room),
      { size = artist_size, weight = "regular", align = "center", color = look.text, font = look.font })
  end
end

local function draw(ui, painter, info)
  local u = info.width / 256
  local look = look_of(info)
  local track = spotifast.now_playing()
  ui:allocate(info.width, info.height)
  if not info.skin then painter:rect(0, 0, info.width, info.height, look.background) end
  if not track then
    painter:text(info.width / 2, info.height / 2 - 7 * u, "Nothing playing",
      { size = 11 * u, weight = "medium", align = "center", color = faded(look.text, 0.7), font = look.font })
    return
  end
  local model = source.model_for(track, info.time, mode)
  if model and model.kind == "static" then model = nil end
  if model ~= shown then
    stage:set(model)
    shown = model
  end
  if not model then
    song(painter, info, track, u, look)
    return
  end
  -- The sung row a little above the middle, so the next one shows under it.
  -- In the skin the rows stay sharp, as the playlist's do.
  local moving, calm, soon = stage:draw(ui, painter, info, {
    x = 0, y = 0, w = info.width, h = info.height, left = 6 * u, right = 4 * u,
    size = 15 * u, middle = info.height * 0.4, soft = { 0, info.height * 0.2 },
    track = track, ink = look.text, lit = look.current, hover = look.hover,
    hover_alpha = look.hover_alpha, font = look.font, blur = info.skin == nil,
  })
  if soon and soon < 0.3 then spotifast.request_repaint(soon) end
  if moving then
    spotifast.request_repaint(1 / fps)
  elseif calm then
    spotifast.request_repaint(CALM_PACE)
  end
end

spotifast.mini.set(HEIGHT, draw, { frame = true, title = "Lyrics" })

-- The window's close button hides it until it is toggled again.
local function toggle() spotifast.mini.toggle() end
for _, combo in ipairs({ "ctrl+shift+o", "alt+o" }) do
  if spotifast.shortcut(combo, toggle) then break end
end
