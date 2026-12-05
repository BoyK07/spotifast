-- Which lyrics to show for the playing song: word-timed ones looked up
-- online when there are any, otherwise the ones the app has.
local words = require("lib.words")

local M = {}

local WAIT_FOR_WORDS = 2.5
local WAIT_FOR_LYRICS = 4
local TRY_AGAIN_AFTER = 30
local KEPT = 8

local fetched, order, asked, try_again = {}, {}, {}, {}
local from_app, from_app_uri, from_app_why = nil, nil, nil
local waiting_uri, waiting_since = nil, nil
local clock = 0

local function remember(uri, model)
  if fetched[uri] == nil then
    order[#order + 1] = uri
    if #order > KEPT then
      local oldest = table.remove(order, 1)
      fetched[oldest], asked[oldest], try_again[oldest] = nil, nil, nil
    end
  end
  fetched[uri] = model or false
end

local function ask(track)
  local uri = track.uri
  if asked[uri] then return end
  if try_again[uri] and clock < try_again[uri] then return end
  asked[uri] = true
  words.fetch(track, function(model, for_now)
    if for_now then
      -- No answer this time: the app's own lyrics show meanwhile.
      asked[uri], try_again[uri] = nil, clock + TRY_AGAIN_AFTER
    else
      remember(uri, model)
    end
    spotifast.request_repaint()
  end)
end

-- Starts following the player. Call once when the plugin loads.
function M.follow()
  spotifast.on("track_changed", function(track)
    waiting_uri, waiting_since = nil, nil
    from_app_uri = nil
    if track then ask(track) end
  end)
  spotifast.on("lyrics_loaded", function() from_app_uri = nil end)
  local track = spotifast.now_playing()
  if track then ask(track) end
end

-- The model to show for `track` at app time `time`, or nil and why there
-- is none: "loading", "none" or "instrumental".
function M.model_for(track, time)
  local uri = track.uri
  clock = time
  if waiting_uri ~= uri then waiting_uri, waiting_since = uri, time end
  local waited = time - waiting_since
  local timed = fetched[uri]
  if timed then return timed end
  if timed == nil then
    ask(track)
    if waited < WAIT_FOR_WORDS and not try_again[uri] then return nil, "loading" end
  end
  -- The app's lyrics are read once per song, not on every frame.
  if from_app_uri ~= uri then
    local loaded = spotifast.lyrics()
    if loaded and loaded.uri == uri then
      from_app = words.from_app(loaded, track.duration_ms)
      from_app_why = loaded.instrumental and "instrumental" or "none"
      from_app_uri = uri
    end
  end
  if from_app_uri == uri then
    if from_app then return from_app end
    return nil, from_app_why
  end
  if waited < WAIT_FOR_LYRICS then return nil, "loading" end
  return nil, "none"
end

return M
