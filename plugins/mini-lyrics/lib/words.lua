-- The lyrics of a song as rows to draw: sung rows with their words and
-- times, rows of dots for instrumental gaps, and where they come from.
--
-- A model is { kind = "syllable" | "line" | "static", rows = { ... } }.
-- A sung row is { at, to, words = { { t, at, to, glue } }, bg }: times in
-- milliseconds, `glue` when the next word follows without a space, `bg` for
-- a background vocal. A gap row is { dots = true, at, to }.
local M = {}

local GAP_FOR_DOTS = 3000
local LETTERS_FROM = 1000
local MAX_ROWS = 600
-- A line without word times is sung over at most this long, however far the
-- next line is: a gap of silence is not a held word.
local SPREAD_FLOOR = 1500
local SPREAD_PER_LETTER = 150
local API = "https://lrclib.net/api/"

local function starts(text, prefix) return text:sub(1, #prefix) == prefix end

local function trim(text)
  local first, last = 1, #text
  while first <= last and text:byte(first) <= 32 do first = first + 1 end
  while last >= first and text:byte(last) <= 32 do last = last - 1 end
  return text:sub(first, last)
end

-- A row of nothing but a note sign or punctuation marks a gap, not words.
local function is_marker(text)
  local bare = trim(text)
  if bare == "" then return true end
  if #bare > 16 then return false end
  for _, code in utf8.codes(bare) do
    local sign = code == 0x266A or code == 0x266B or code == 0x266C or code == 0x2669
    local mark = code < 128 and not (code >= 48 and code <= 57) and not (code >= 65 and code <= 90)
      and not (code >= 97 and code <= 122)
    if not (sign or mark) then return false end
  end
  return true
end

local function split_words(text)
  local words = {}
  for _, piece in ipairs(spotifast.text.split(text, " ")) do
    if piece ~= "" then words[#words + 1] = { t = piece } end
  end
  return words
end

-- Gives words without times of their own an even share of the row's time,
-- by length.
local function spread(words, at, to)
  local total = 0
  for _, word in ipairs(words) do
    word.weight = (utf8.len(word.t) or #word.t) + 1.5
    total = total + word.weight
  end
  local from = 0
  for _, word in ipairs(words) do
    word.at = at + (to - at) * from / total
    from = from + word.weight
    word.to = at + (to - at) * from / total
  end
end

-- Puts a trailing "(...)" of a row into a background row of its own, the way
-- a second voice is sung under the lead.
local function split_background(row)
  local words = row.words
  local last = words[#words]
  if not last or last.t:sub(-1) ~= ")" then return row, nil end
  local open
  for index = #words, 1, -1 do
    if words[index].t:sub(1, 1) == "(" then
      open = index
      break
    end
    if words[index].t:find(")", 1, true) and index ~= #words then return row, nil end
  end
  if not open then return row, nil end
  local behind = { at = words[open].at, to = row.to, words = {}, bg = true }
  for index = open, #words do
    local word = words[index]
    if index == open then word.t = word.t:sub(2) end
    if index == #words then word.t = word.t:sub(1, -2) end
    if word.t ~= "" then behind.words[#behind.words + 1] = word end
  end
  if #behind.words == 0 then return row, nil end
  if open == 1 then return nil, behind end
  for index = #words, open, -1 do words[index] = nil end
  words[#words].glue = nil
  row.to = math.min(row.to, math.max(behind.at, words[#words].at + 1))
  words[#words].to = row.to
  return row, behind
end

local function mark_long(row)
  for _, word in ipairs(row.words) do
    word.long = (word.to - word.at) >= LETTERS_FROM or nil
  end
end

-- Adds the rows of dots: before the first row and in every gap long enough.
local function with_gaps(sung)
  local rows = {}
  local previous_end = 0
  for index, row in ipairs(sung) do
    if not row.bg and row.at - previous_end >= GAP_FOR_DOTS then
      rows[#rows + 1] = { dots = true, at = previous_end, to = row.at }
    end
    rows[#rows + 1] = row
    if row.to > previous_end then previous_end = row.to end
    if index >= MAX_ROWS then break end
  end
  return rows
end

-- The lyrics the app has, as a model: timed rows without word times, or
-- plain rows.
function M.from_app(lyrics, duration_ms)
  if not lyrics or lyrics.instrumental or not lyrics.lines then return nil end
  local lines = lyrics.lines
  if not lyrics.synced then
    local rows = {}
    for index = 1, math.min(#lines, MAX_ROWS) do
      rows[#rows + 1] = { words = split_words(lines[index].text or "") }
    end
    if #rows == 0 then return nil end
    return { kind = "static", rows = rows }
  end
  local timed = {}
  for _, line in ipairs(lines) do
    if line.at_ms then timed[#timed + 1] = line end
  end
  local sung = {}
  for index, line in ipairs(timed) do
    local following = timed[index + 1] and timed[index + 1].at_ms
    local text = line.text or ""
    if not is_marker(text) then
      local words = split_words(text)
      local length = utf8.len(text) or #text
      local to = following or math.min(duration_ms or math.huge, line.at_ms + math.max(3000, length * 110))
      if to <= line.at_ms then to = line.at_ms + 1 end
      sung[#sung + 1] = { at = line.at_ms, to = to, words = words }
    end
  end
  if #sung == 0 then return nil end
  return { kind = "line", rows = with_gaps(sung) }
end

-- The same lyrics with every row a line to fill from top to bottom: words
-- that were sung joined are one again. Rows and words are new tables, so
-- measuring one model never touches the other.
function M.as_lines(model)
  local rows = {}
  for _, row in ipairs(model.rows) do
    if row.dots then
      rows[#rows + 1] = { dots = true, at = row.at, to = row.to }
    else
      local pieces = {}
      for _, word in ipairs(row.words) do
        local last = pieces[#pieces]
        if last and last.glue then
          last.t, last.glue = last.t .. word.t, word.glue
        else
          pieces[#pieces + 1] = { t = word.t, glue = word.glue }
        end
      end
      for _, piece in ipairs(pieces) do piece.glue = nil end
      rows[#rows + 1] = { at = row.at, to = row.to, bg = row.bg, words = pieces }
    end
  end
  return { kind = "line", rows = rows }
end

-- The same lyrics with every row filled word by word: each word of a line
-- that has no word times gets its share of the line by length. Those times
-- are a guess, so no word counts as a held note.
function M.as_words(model)
  local rows = {}
  for _, row in ipairs(model.rows) do
    if row.dots then
      rows[#rows + 1] = { dots = true, at = row.at, to = row.to }
    else
      local pieces, letters = {}, 0
      for _, word in ipairs(row.words) do
        pieces[#pieces + 1] = { t = word.t }
        letters = letters + (utf8.len(word.t) or #word.t) + 1
      end
      local sung = math.min(row.to - row.at, math.max(SPREAD_FLOOR, letters * SPREAD_PER_LETTER))
      spread(pieces, row.at, row.at + sung)
      rows[#rows + 1] = { at = row.at, to = row.to, bg = row.bg, words = pieces }
    end
  end
  return { kind = "syllable", rows = rows }
end

local function unquote(value)
  local first = value:sub(1, 1)
  if first == "'" and value:sub(-1) == "'" and #value >= 2 then
    local inner, out, from = value:sub(2, -2), {}, 1
    while true do
      local at = inner:find("''", from, true)
      if not at then break end
      out[#out + 1] = inner:sub(from, at)
      from = at + 2
    end
    out[#out + 1] = inner:sub(from)
    return table.concat(out)
  end
  if first == '"' and value:sub(-1) == '"' and #value >= 2 then
    local inner, out, from = value:sub(2, -2), {}, 1
    while true do
      local at = inner:find("\\", from, true)
      if not at then break end
      out[#out + 1] = inner:sub(from, at - 1)
      local code = inner:sub(at + 1, at + 1)
      if code == "u" then
        local point = tonumber(inner:sub(at + 2, at + 5), 16)
        out[#out + 1] = point and point < 0xD800 and utf8.char(point) or ""
        from = at + 6
      elseif code == "n" or code == "t" then
        out[#out + 1] = " "
        from = at + 2
      else
        out[#out + 1] = code
        from = at + 2
      end
    end
    out[#out + 1] = inner:sub(from)
    return table.concat(out)
  end
  return value
end

-- Reads the word-timed lyrics LRCLIB sends as a "lyricsfile" into a model,
-- or nil when it holds no timed words.
function M.from_lyricsfile(text)
  if type(text) ~= "string" or #text > 600000 then return nil end
  local raw, line, word
  local reading = false
  for _, entry in ipairs(spotifast.text.split(text, "\n")) do
    if entry:sub(-1) == "\r" then entry = entry:sub(1, -2) end
    if not reading then
      if entry == "lines:" then
        reading = true
        raw = {}
      end
    elseif starts(entry, "- text:") then
      line = { text = unquote(trim(entry:sub(8))), words = {} }
      word = nil
      raw[#raw + 1] = line
    elseif starts(entry, "  - text:") and line then
      word = { t = unquote(trim(entry:sub(10))) }
      line.words[#line.words + 1] = word
    elseif starts(entry, "    start_ms:") and word then
      word.at = tonumber(trim(entry:sub(14)))
    elseif starts(entry, "    end_ms:") and word then
      word.to = tonumber(trim(entry:sub(12)))
    elseif starts(entry, "  start_ms:") and line then
      line.at = tonumber(trim(entry:sub(12)))
    elseif starts(entry, "  end_ms:") and line then
      line.to = tonumber(trim(entry:sub(10)))
    elseif entry ~= "" and entry:byte(1) ~= 32 and entry:byte(1) ~= 45 then
      -- The next section of the file.
      break
    end
  end
  if not raw then return nil end

  local sung, timed_words = {}, 0
  for index, entry in ipairs(raw) do
    local following = raw[index + 1] and raw[index + 1].at
    if entry.at and not is_marker(entry.text or "") then
      local to = entry.to or following or (entry.at + 3000)
      if to <= entry.at then to = entry.at + 1 end
      local words = {}
      for _, piece in ipairs(entry.words) do
        if piece.at and piece.t and trim(piece.t) ~= "" then
          local spaced = piece.t:sub(-1) == " "
          words[#words + 1] = { t = trim(piece.t), at = piece.at, to = piece.to, glue = not spaced or nil }
        end
      end
      if #words > 0 then
        timed_words = timed_words + #words
        for position, each in ipairs(words) do
          local after = words[position + 1]
          if not each.to then each.to = after and after.at or to end
          if each.to <= each.at then each.to = each.at + 1 end
        end
        words[#words].glue = nil
      else
        words = split_words(entry.text or "")
        spread(words, entry.at, to)
      end
      if #words > 0 then
        local row, behind = split_background({ at = entry.at, to = to, words = words })
        if row then
          mark_long(row)
          sung[#sung + 1] = row
        end
        if behind then
          mark_long(behind)
          sung[#sung + 1] = behind
        end
      end
    end
  end
  if timed_words == 0 or #sung == 0 then return nil end
  return { kind = "syllable", rows = with_gaps(sung) }
end

local function encode(text)
  local out = {}
  for index = 1, #text do
    local byte = text:byte(index)
    local plain = (byte >= 48 and byte <= 57) or (byte >= 65 and byte <= 90) or (byte >= 97 and byte <= 122)
      or byte == 45 or byte == 46 or byte == 95 or byte == 126
    out[index] = plain and string.char(byte) or string.format("%%%02X", byte)
  end
  return table.concat(out)
end

-- Whether the last request was refused because the owner has not allowed
-- the lyrics host.
M.blocked = false

local function refused(message)
  return type(message) == "string" and message:find("not permitted", 1, true) ~= nil
end

local function get(url, done)
  local ok, failure = pcall(spotifast.http.get, url, function(response)
    M.blocked = refused(response.error)
    if response.ok and response.body then
      local decoded, data = pcall(spotifast.json.decode, response.body)
      done(decoded and data or nil, response.status)
    else
      done(nil, response.status)
    end
  end)
  if not ok then
    M.blocked = refused(failure)
    done(nil, nil)
  end
end

-- Looks up word-timed lyrics for `track` and calls `done(model)` with them,
-- `done(nil)` when there are none, or `done(nil, true)` when the lookup
-- failed for now and is worth another try later.
function M.fetch(track, done)
  local artist = track.artists and track.artists[1] or ""
  if track.is_episode or not track.title or track.title == "" or artist == "" then
    done(nil)
    return
  end
  local seconds = math.floor((track.duration_ms or 0) / 1000 + 0.5)
  local query = "track_name=" .. encode(track.title) .. "&artist_name=" .. encode(artist)
  local function for_now(status) return status == nil or status == 429 or status >= 500 end
  local function search()
    get(API .. "search?" .. query, function(found, status)
      if type(found) == "table" then
        for _, entry in ipairs(found) do
          if type(entry) == "table" and entry.hasWordSync == true and type(entry.lyricsfile) == "string"
            and type(entry.duration) == "number" and math.abs(entry.duration - seconds) <= 2 then
            done(M.from_lyricsfile(entry.lyricsfile))
            return
          end
        end
      end
      done(nil, for_now(status))
    end)
  end
  local exact = API .. "get?" .. query .. "&album_name=" .. encode(track.album or "") .. "&duration=" .. seconds
  get(exact, function(entry, status)
    if type(entry) == "table" and type(entry.lyricsfile) == "string" then
      local model = M.from_lyricsfile(entry.lyricsfile)
      if model then
        done(model)
        return
      end
    end
    if status == 404 then
      search()
    else
      done(nil, for_now(status))
    end
  end)
end

-- Index of the last row that has started at `position_ms`, 0 before the
-- first. Background rows never count: they follow their lead.
function M.current(rows, position_ms, hint)
  local index = hint or 0
  if index > #rows then index = #rows end
  while index > 0 and (rows[index].at > position_ms or rows[index].bg) do index = index - 1 end
  while true do
    local following = index + 1
    while rows[following] and rows[following].bg do following = following + 1 end
    if rows[following] and rows[following].at <= position_ms then
      index = following
    else
      break
    end
  end
  return index
end

-- Smooth playback position: extends the last reported one with the app clock.
function M.clock()
  local state = { est = nil, at = 0, raw = nil }
  return function(track, time)
    local raw = track.lyrics_position_ms or track.position_ms
    if not track.playing or state.est == nil or time < state.at then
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

return M
