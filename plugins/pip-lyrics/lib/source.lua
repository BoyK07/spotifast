-- Which lyrics to show for the playing song: word-timed ones looked up
-- online when there are any, otherwise the ones the app has.
local words = require("lib.words")

local M = {}

local WAIT_FOR_WORDS = 1.5
local WAIT_FOR_LYRICS = 4
local KEPT = 8

local fetched, order, asked = {}, {}, {}
local from_app, from_app_key = nil, nil
local waiting_uri, waiting_since = nil, nil

local function remember(uri, model)
  if fetched[uri] == nil then
    order[#order + 1] = uri
    if #order > KEPT then
      local oldest = table.remove(order, 1)
      fetched[oldest], asked[oldest] = nil, nil
    end
  end
  fetched[uri] = model or false
end

local function ask(track)
  local uri = track.uri
  if asked[uri] then return end
  asked[uri] = true
  words.fetch(track, function(model)
    remember(uri, model)
    spotifast.request_repaint()
  end)
end

-- Starts following the player. Call once when the plugin loads.
function M.follow()
  spotifast.on("track_changed", function(track)
    waiting_uri, waiting_since = nil, nil
    if track then ask(track) end
  end)
  spotifast.on("lyrics_loaded", function() from_app_key = nil end)
  local track = spotifast.now_playing()
  if track then ask(track) end
end

-- The model to show for `track` at app time `time`, or nil and why there
-- is none: "loading", "none" or "instrumental".
function M.model_for(track, time)
  local uri = track.uri
  if waiting_uri ~= uri then waiting_uri, waiting_since = uri, time end
  local waited = time - waiting_since
  local timed = fetched[uri]
  if timed then return timed end
  if timed == nil then
    ask(track)
    if waited < WAIT_FOR_WORDS then return nil, "loading" end
  end
  local loaded = spotifast.lyrics()
  if loaded and loaded.uri == uri then
    local key = uri .. "#" .. #(loaded.lines or {})
    if from_app_key ~= key then
      from_app, from_app_key = words.from_app(loaded, track.duration_ms), key
    end
    if from_app then return from_app end
    return nil, loaded.instrumental and "instrumental" or "none"
  end
  if waited < WAIT_FOR_LYRICS then return nil, "loading" end
  return nil, "none"
end

return M
