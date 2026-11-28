-- Lyric timing, word layout and colour helpers shared by the lyric views.
local M = {}

local floor, max, min = math.floor, math.max, math.min

local function clamp(value, low, high)
  if value < low then return low end
  if value > high then return high end
  return value
end
M.clamp = clamp

function M.ease(t)
  t = clamp(t, 0, 1)
  return t * t * (3 - 2 * t)
end

function M.lerp(a, b, t) return a + (b - a) * t end

-- "#rrggbb[aa]" to r, g, b, a (0..255).
function M.rgba(hex)
  local r = tonumber(hex:sub(2, 3), 16) or 255
  local g = tonumber(hex:sub(4, 5), 16) or 255
  local b = tonumber(hex:sub(6, 7), 16) or 255
  local a = #hex >= 9 and tonumber(hex:sub(8, 9), 16) or 255
  return r, g, b, a
end

local function byte(value) return clamp(floor(value + 0.5), 0, 255) end

function M.color(r, g, b, a)
  return string.format("#%02x%02x%02x%02x", byte(r), byte(g), byte(b), byte((a or 1) * 255))
end

-- Colour of `hex` with its alpha multiplied by `alpha` (0..1).
function M.fade(hex, alpha)
  local r, g, b, a = M.rgba(hex)
  return M.color(r, g, b, a / 255 * alpha)
end

function M.mix(first, second, t)
  local r1, g1, b1 = M.rgba(first)
  local r2, g2, b2 = M.rgba(second)
  return M.color(M.lerp(r1, r2, t), M.lerp(g1, g2, t), M.lerp(b1, b2, t), 1)
end

-- `hex` darkened until its brightness is at most `limit` (0..255), so light
-- text stays readable on it.
function M.tame(hex, limit)
  local r, g, b = M.rgba(hex)
  local luma = 0.299 * r + 0.587 * g + 0.114 * b
  if luma <= limit then return hex end
  local k = limit / luma
  return M.color(r * k, g * k, b * k, 1)
end

local GAP_FOR_DOTS = 5000

local function words_of(text)
  local words = {}
  for _, piece in ipairs(spotifast.text.split(text, " ")) do
    if piece ~= "" then words[#words + 1] = { t = piece } end
  end
  return words
end

-- Spreads the sung time over the words by length, as fractions 0..1.
local function weigh(words)
  local total = 0
  for _, word in ipairs(words) do
    word.weight = (utf8.len(word.t) or #word.t) + 1.5
    total = total + word.weight
  end
  local from = 0
  for _, word in ipairs(words) do
    word.a = from / total
    from = from + word.weight
    word.b = from / total
  end
end

-- Turns the lyrics into items: { at, sung, words } for a lyric line and
-- { dots = true, at, to } for an instrumental gap of five seconds or more.
-- Returns the items and whether they are time-synced.
function M.build(lyrics)
  local items = {}
  if not lyrics or lyrics.instrumental or not lyrics.lines then return items, false end
  local lines = lyrics.lines
  if not lyrics.synced then
    for index = 1, min(#lines, 400) do
      items[#items + 1] = { words = words_of(lines[index].text or "") }
    end
    return items, false
  end
  local timed = {}
  for _, line in ipairs(lines) do
    if line.at_ms then timed[#timed + 1] = line end
  end
  if #timed == 0 then return items, false end
  if timed[1].at_ms >= GAP_FOR_DOTS then
    items[1] = { dots = true, at = 0, to = timed[1].at_ms }
  end
  for index = 1, min(#timed, 400) do
    local line = timed[index]
    local start = line.at_ms
    local text = (line.text or ""):gsub("^%s+", "")
    local following = timed[index + 1] and timed[index + 1].at_ms
    local gap = following and (following - start)
    if #text < 64 and text:match("^[%s%p]*$") then
      if gap and gap >= GAP_FOR_DOTS then
        items[#items + 1] = { dots = true, at = start, to = following }
      end
    else
      local words = words_of(text)
      weigh(words)
      local length = utf8.len(text) or #text
      local sung
      if not gap then
        sung = max(1500, length * 85)
      elseif gap <= 7000 then
        sung = gap - 200
      else
        sung = min(gap - 200, max(2500, length * 85))
      end
      sung = max(sung, 300)
      items[#items + 1] = { at = start, sung = sung, words = words }
      if gap and gap - sung >= GAP_FOR_DOTS then
        items[#items + 1] = { dots = true, at = start + sung + 300, to = following }
      end
    end
  end
  return items, true
end

-- Gives widths to at most `limit` words of items[first..last] and reports
-- whether all of them are measured. Called every frame it spreads the work
-- out, so one draw never measures a whole song; the very first call does
-- less, because the fonts are still cold then.
function M.measure(items, painter, limit, first, last)
  if M.space100 == nil then
    local pair = painter:text_size("a a", 100, true)
    local joined = painter:text_size("aa", 100, true)
    M.space100 = clamp(pair - joined, 12, 60)
  end
  local left = limit
  if not M.warm then
    left = min(left, 8)
    M.warm = true
  end
  for index = max(first or 1, 1), min(last or #items, #items) do
    local item = items[index]
    if not item.dots and not item.measured then
      for _, word in ipairs(item.words) do
        if not word.w then
          if left <= 0 then return false end
          word.w = painter:text_size(word.t, 100, true)
          left = left - 1
        end
      end
      item.measured = true
    end
  end
  return true
end

-- Wraps every item to `maxw` at font size `size`: item.rows (each with
-- words, x offsets and text), item.h and item.y (top, from 0).
function M.reflow(items, size, maxw, line_height, gap)
  local scale = size / 100
  local space = M.space100 * scale
  local y = 0
  for _, item in ipairs(items) do
    if item.dots then
      item.rows = nil
      item.h = line_height * 0.85
    else
      local rows, row, x = {}, nil, 0
      for _, word in ipairs(item.words) do
        local width = word.w * scale
        if row and x + space + width > maxw then row = nil end
        if not row then
          row = { words = {}, y = #rows * line_height }
          rows[#rows + 1] = row
          x = 0
        else
          x = x + space
        end
        word.x, word.width = x, width
        row.words[#row.words + 1] = word
        x = x + width
      end
      for _, each in ipairs(rows) do
        local parts = {}
        for index, word in ipairs(each.words) do parts[index] = word.t end
        each.text = table.concat(parts, " ")
      end
      item.rows = rows
      item.h = max(#rows, 1) * line_height
    end
    item.y = y
    y = y + item.h + gap
  end
  return y
end

-- Single-row layout at size 100: word.x100 and item.w100.
function M.flatten(item)
  if item.dots or item.w100 then return end
  local x = 0
  for _, word in ipairs(item.words) do
    word.x100 = x
    x = x + word.w + M.space100
  end
  item.w100 = max(x - M.space100, 1)
end

-- Index of the item that is current at `position_ms`, 0 before the first.
function M.current(items, position_ms, hint)
  local index = hint or 0
  if index > #items then index = #items end
  while index > 0 and items[index].at > position_ms do index = index - 1 end
  while items[index + 1] and items[index + 1].at <= position_ms do index = index + 1 end
  return index
end

-- Smooth playback position: extends the last reported one with the app clock.
function M.clock()
  local state = { est = nil, at = 0, raw = nil }
  return function(track, time)
    local raw = track.position_ms
    if not track.playing or state.est == nil then
      state.est, state.at, state.raw = raw, time, raw
      return raw
    end
    local value = state.est + (time - state.at) * 1000
    if math.abs(raw - value) > 500 then
      value = raw
    elseif raw ~= state.raw then
      value = value + (raw - value) * 0.15
    end
    state.est, state.at, state.raw = value, time, raw
    return value
  end
end

-- How strongly item `index` is the active line (0..1), stateless in position.
function M.weight(items, index, current, position_ms)
  if current == 0 then return 0 end
  local began = M.ease((position_ms - items[current].at) / 350)
  if index == current then return began end
  if index == current - 1 then return 1 - began end
  return 0
end

-- Resting opacity by distance from the current item.
function M.rest(distance)
  if distance == 0 then return 0.42 end
  if distance > 0 then return max(0.12, 0.36 - 0.07 * (distance - 1)) end
  return max(0.08, 0.26 - 0.05 * (-distance - 1))
end

-- Sung fraction of a word for line progress `p` (0..1).
function M.filled(word, p)
  local span = word.b - word.a
  if span <= 0 then return p >= word.a and 1 or 0 end
  return clamp((p - word.a) / span, 0, 1)
end

-- Cuts `text` with an ellipsis so that it fits `maxw` given its full `width`.
function M.ellipsize(text, width, maxw)
  if width <= maxw then return text end
  local length = utf8.len(text) or #text
  local keep = max(1, floor(length * maxw / width) - 2)
  local cut = utf8.offset(text, keep + 1)
  if not cut then return text end
  return text:sub(1, cut - 1) .. "..."
end

return M
