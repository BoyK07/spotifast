-- Draws a lyrics model as a scrolling column: the row being sung sharp and
-- bright with its words filling as they are sung, the rows around it dimmed
-- and blurred the further away they are.
local motion = require("lib.motion")
local words = require("lib.words")

local M = {}

local clamp, lerp, approach = motion.clamp, motion.lerp, motion.approach
local floor, min, max, abs = math.floor, math.min, math.max, math.abs

local LINE_HEIGHT = 1.1818
local WORD_GAP = 0.32
local BACKGROUND_SIZE = 0.75
local DOT_SIZE = 1.3
local DOT_GAP = 2.9
local BLUR_STEP = 1.25
local BLUR_MOST = 6.83
local AHEAD, SUNG = 0.51, 0.497
local LIT, UNLIT = 0.85, 0.5
local LIT_BEHIND, UNLIT_BEHIND = 0.6, 0.3
local UNLIT_LINE = 0.35
local EDGE = 0.2
local FOLLOW_AGAIN = 0.75

local SCALE = motion.curve({ 0, 0.7, 1 }, { 0.95, 1.0505, 1 })
local LIFT = motion.curve({ 0, 0.9, 1 }, { 1 / 100, -1 / 60, 0 })
local GLOW = motion.curve({ 0, 0.15, 0.6, 1 }, { 0, 1, 1, 0 })
local LETTER_SCALE = motion.curve({ 0, 0.7, 1 }, { 0.95, 1.175, 1 })
local LETTER_LIFT = motion.curve({ 0, 0.9, 1 }, { 1 / 100, -1 / 56, 0 })
local DOT_SCALE = motion.curve({ 0, 0.7, 1 }, { 0.75, 1.05, 1 })
local DOT_LIFT = motion.curve({ 0, 0.9, 1 }, { 0, -0.12, 0 })
local DOT_GLOW = motion.curve({ 0, 0.6, 1 }, { 0, 1, 1 })
local DOT_OPACITY = motion.curve({ 0, 0.6, 1 }, { 0.35, 1, 1 })
local LINE_GLOW = motion.curve({ 0, 0.5, 1 }, { 0, 1, 0 })

-- Colours as "#rrggbbaa" strings, made once per colour and level.
local tint_cache = {}
local function tint(rgb, alpha)
  local level = floor(clamp(alpha, 0, 1) * 255 + 0.5)
  local by_level = tint_cache[rgb]
  if not by_level then
    by_level = {}
    tint_cache[rgb] = by_level
  end
  local colour = by_level[level]
  if not colour then
    colour = string.format("#%s%02x", rgb, level)
    by_level[level] = colour
  end
  return colour
end
local function white(alpha) return tint("ffffff", alpha) end
M.white = white

-- The colours and face of the drawing under way, from the area's options:
-- `ink` for words not sung yet, `lit` for sung ones, `hover` behind a row
-- under the pointer, `font` for `painter:text`.
local ink_rgb, lit_rgb, hover_rgb, hover_alpha, face = "ffffff", "ffffff", "ffffff", 0.1, nil
local function ink(alpha) return tint(ink_rgb, alpha) end
local function lit_ink(alpha) return tint(lit_rgb, alpha) end
local function rgb_of(colour, fallback)
  if type(colour) == "string" and colour:match("^#%x%x%x%x%x%x") then return colour:sub(2, 7):lower() end
  return fallback
end

local Stage = {}
Stage.__index = Stage

function M.new()
  return setmetatable({ position_of = words.clock(), hint = 0 }, Stage)
end

function Stage:set(model)
  self.model = model
  self.measured, self.size, self.width = false, nil, nil
  self.hint, self.scroll, self.user, self.last_position = 0, nil, nil, nil
  self.hover = nil
end

-- Measures of the face in use, kept per face.
local metrics
local metrics_by_face = {}

local function measure_base(painter)
  local key = face or "app"
  metrics = metrics_by_face[key]
  if metrics then return end
  local zero = painter:text_size("0", 100, true, face)
  local dot, height = painter:text_size("\u{2022}", 100, true, face)
  local apart = painter:text_size("a a", 100, true, face) - painter:text_size("aa", 100, true, face)
  metrics = { zero = zero, dot = dot, height = height / 100, space = clamp(apart, 12, 60) }
  metrics_by_face[key] = metrics
end

-- Forgets the widths measured in another face.
local function unmeasure(model)
  for _, row in ipairs(model.rows) do
    row.measured = nil
    for _, word in ipairs(row.words or {}) do
      word.w, word.letters = nil, nil
    end
  end
end

local function weight_of(model, row)
  if model.kind == "static" then return "medium" end
  return row.bg and "semibold" or "bold"
end

-- Gives widths to at most `limit` words and letters and reports whether the
-- whole model is measured, so a long song is spread over a few frames.
local function measure(model, painter, limit)
  measure_base(painter)
  local left = limit
  for _, row in ipairs(model.rows) do
    if not row.dots and not row.measured then
      local weight = weight_of(model, row)
      for _, word in ipairs(row.words) do
        if not word.w then
          if left <= 0 then return false end
          word.w = painter:text_size(word.t, 100, weight, face)
          left = left - 1
        end
        if word.long and not word.letters then
          local count = utf8.len(word.t) or 0
          if count < 2 or count > 24 then
            word.long = nil
          else
            if left < count then return false end
            local letters, total = {}, 0
            for _, code in utf8.codes(word.t) do
              local text = utf8.char(code)
              local width = painter:text_size(text, 100, weight, face)
              letters[#letters + 1] = { t = text, w = width, x = total }
              total = total + width
            end
            left = left - count
            local fit = total > 0 and word.w / total or 1
            for _, letter in ipairs(letters) do
              letter.x, letter.w = letter.x * fit, letter.w * fit
            end
            word.letters = letters
          end
        end
      end
      row.measured = true
    end
  end
  return true
end

-- Wraps every row to `width` at text size `size` and sets its height.
local function layout(model, size, width)
  for index, row in ipairs(model.rows) do
    local following = model.rows[index + 1]
    row.gap = (following and following.bg) and width * 0.002 or width * 0.01
    if row.dots then
      row.full = size * DOT_SIZE * 0.65
    else
      local text = size * (row.bg and BACKGROUND_SIZE or 1)
      local scale = text / 100
      local gap = (model.kind == "syllable" and WORD_GAP * metrics.zero or metrics.space) * scale
      local line = text * LINE_HEIGHT
      local x, visual, widest = 0, 0, 0
      local index_in_row, count = 1, #row.words
      while index_in_row <= count do
        local last = index_in_row
        local group = row.words[last].w * scale
        while row.words[last].glue and last < count do
          last = last + 1
          group = group + row.words[last].w * scale
        end
        if x > 0 and x + gap + group > width then
          visual, x = visual + 1, 0
        elseif x > 0 then
          x = x + gap
        end
        for position = index_in_row, last do
          local word = row.words[position]
          word.x, word.row, word.width = x, visual, word.w * scale
          x = x + word.width
        end
        if x > widest then widest = x end
        index_in_row = last + 1
      end
      row.text, row.line, row.full, row.widest = text, line, (visual + 1) * line, widest
      if model.kind ~= "syllable" then
        local texts = {}
        for _, word in ipairs(row.words) do
          local at = word.row + 1
          texts[at] = texts[at] and (texts[at] .. " " .. word.t) or word.t
        end
        row.texts = texts
      end
    end
  end
end

local opt, sweep_opt, glow_opt = {}, {}, {}

local function text(painter, x, y, value, size, weight, colour, scale, blur)
  opt.size, opt.weight, opt.color, opt.font = size, weight, colour, face
  opt.scale = (scale and abs(scale - 1) > 0.0005) and scale or nil
  opt.blur = (blur and blur >= 0.3) and blur or nil
  painter:text(x, y, value, opt)
  opt.sweep, opt.glow, opt.origin_x, opt.origin_y = nil, nil, nil, nil
end

local function with_sweep(from, to, colour, vertical)
  sweep_opt.from, sweep_opt.to, sweep_opt.color, sweep_opt.vertical = from, to, colour, vertical
  opt.sweep = sweep_opt
end

local function with_glow(radius, alpha)
  if alpha < 0.02 then return end
  glow_opt.radius, glow_opt.color = radius, lit_ink(alpha)
  opt.glow = glow_opt
end

local function state_of(position, at, to)
  if position < at then return 0 end
  if position < to then return 1 end
  return 2
end

local function springs(scale, lift)
  return {
    scale = motion.spring(0.88, 0.64, scale),
    lift = motion.spring(1.45, 0.4, lift),
    glow = motion.spring(1.18, 0.56, 0),
  }
end

local function settled(set)
  return set.scale:asleep() and set.lift:asleep() and set.glow:asleep()
end

-- One piece of a sung row (a word or one letter of a held word) with its
-- fill at `fill` percent: below -20 nothing is lit, at 100 everything.
local function piece(painter, value, x, y, width, size, weight, fill, lit, unlit, scale, blur, glow_radius, glow_alpha)
  if glow_alpha then with_glow(glow_radius, glow_alpha) end
  if fill >= 100 then
    text(painter, x, y, value, size, weight, lit, scale, blur)
  elseif fill <= -20 then
    text(painter, x, y, value, size, weight, unlit, scale, blur)
  else
    local from = fill / 100 * width
    with_sweep(from, from + EDGE * width, lit, false)
    text(painter, x, y, value, size, weight, unlit, scale, blur)
  end
end

local function draw_letters(painter, row, word, x, y, live, position, dt, word_state, word_scale, size, weight, lit, unlit, blur, opacity)
  local letters = word.letters
  local count = #letters
  local slice = max(word.to - 250 - word.at, 1) / count
  local active, progress = nil, 0
  if word_state == 1 then
    local at = floor((position - word.at) / slice) + 1
    if at >= 1 and at <= count then
      active, progress = at, clamp((position - word.at) / slice - (at - 1), 0, 1)
    end
  end
  local centre = x + word.width / 2
  local scale100 = size / 100
  for k, letter in ipairs(letters) do
    local state = word_state
    if word_state == 1 then
      state = state_of(position, word.at + (k - 1) * slice, word.at + k * slice)
    end
    local scale, lift, glow = LETTER_SCALE:at(0), LETTER_LIFT:at(0), 0
    if word_state == 2 then scale, lift = 1, 0 end
    local fill = state == 2 and 100 or -20
    if word_state == 1 then
      if active and state ~= 0 then
        local distance = abs(k - active)
        local near = 1 / (1 + distance ^ 2.8)
        local rest_scale, rest_lift = scale, lift
        scale = rest_scale + (LETTER_SCALE:at(progress) - rest_scale) * near
        lift = rest_lift + (LETTER_LIFT:at(progress) - rest_lift) * near
        glow = GLOW:at(progress) / (1 + distance * 0.9)
      elseif state == 2 and not active then
        glow = GLOW:at(0.2)
      end
      if k == active then fill = -20 + 120 * motion.ease_sin_out(progress) end
    end
    if live then
      local set = letter.s
      if not set then
        set = springs(LETTER_SCALE:at(0), LETTER_LIFT:at(0))
        letter.s = set
      end
      scale, lift, glow = set.scale:step(scale, dt), set.lift:step(lift, dt), set.glow:step(glow, dt)
      if not settled(set) then row.moving = true end
    else
      letter.s = nil
    end
    local width = letter.w * scale100
    local middle = centre + (x + letter.x * scale100 + width / 2 - centre) * word_scale
    -- The halo of a held letter is drawn from a few copies, so it is kept softer
    -- than its full strength or the copies would show.
    local glow_alpha = glow > 0.01 and min(glow * 1.85, 1) * 0.6 * opacity or nil
    piece(painter, letter.t, middle - width / 2, y + lift * 2 * size, width, size, weight, fill, lit, unlit,
      word_scale * scale, blur, 4 + 12 * glow, glow_alpha)
  end
end

local function draw_sung(painter, row, x, top, state, live, position, dt, opacity, blur)
  local size, behind = row.text, row.bg
  local weight = behind and "semibold" or "bold"
  local lit = lit_ink((behind and LIT_BEHIND or LIT) * opacity)
  local unlit = ink((behind and UNLIT_BEHIND or UNLIT) * opacity)
  local inset = (row.line - size * metrics.height) / 2
  row.moving = false
  for _, word in ipairs(row.words) do
    local word_state = state
    if state == 1 then word_state = state_of(position, word.at, word.to) end
    local scale, lift, glow, fill
    if word_state == 1 then
      local progress = clamp((position - word.at) / (word.to - word.at), 0, 1)
      scale, lift, glow, fill = SCALE:at(progress), LIFT:at(progress), GLOW:at(progress), -20 + 120 * progress
    elseif word_state == 0 then
      scale, lift, glow, fill = SCALE:at(0), LIFT:at(0), 0, -20
    else
      scale, lift, glow, fill = 1, 0, 0, 100
    end
    if live then
      local set = word.s
      if not set then
        set = springs(SCALE:at(0), LIFT:at(0))
        word.s = set
      end
      scale, lift, glow = set.scale:step(scale, dt), set.lift:step(lift, dt), set.glow:step(glow, dt)
      if not settled(set) then row.moving = true end
    else
      word.s = nil
    end
    local y = top + inset + word.row * row.line + lift * size
    if word.letters then
      draw_letters(painter, row, word, x + word.x, y, live, position, dt, word_state, scale, size, weight, lit, unlit,
        blur, opacity)
    else
      local glow_alpha = glow > 0.01 and min(glow * 0.35, 1) * opacity or nil
      piece(painter, word.t, x + word.x, y, word.width, size, weight, fill, lit, unlit, scale, blur, 4 + 2 * glow,
        glow_alpha)
    end
  end
end

-- A row without word times: the whole row fills from the top down while it
-- is sung, and stands a little larger.
local function draw_line(painter, row, x, top, state, position, dt, opacity, blur)
  local size = row.text
  local height = row.full
  local grown = approach(row.grown or 1, state == 1 and 1.05 or 1, dt, 0.2)
  row.grown = grown
  local glow = 0
  if state == 1 then
    row.glow = row.glow or motion.spring(1, 0.5, 0)
    local progress = clamp((position - row.at) / (row.to - row.at), 0, 1)
    glow = row.glow:step(LINE_GLOW:at(progress), dt)
  else
    row.glow = nil
  end
  local lit, unlit = lit_ink(LIT * opacity), ink(UNLIT_LINE * opacity)
  local glyphs = size * metrics.height
  local inset = (row.line - glyphs) / 2
  local centre = top + height / 2
  for index, value in ipairs(row.texts) do
    local natural = top + inset + (index - 1) * row.line
    local y = centre + (natural + glyphs / 2 - centre) * grown - glyphs / 2
    opt.origin_x, opt.origin_y = 0, 0.5
    if state == 1 then
      local progress = clamp((position - row.at) / (row.to - row.at), 0, 1)
      local from = progress * height - (natural - top)
      with_sweep(from, from + EDGE * height, lit, true)
      with_glow(4 + 8 * glow, glow * 0.5 * opacity)
      text(painter, x, y, value, size, "bold", unlit, grown, blur)
    else
      text(painter, x, y, value, size, "bold", state == 2 and lit or unlit, grown, blur)
    end
  end
end

local function draw_dots(painter, row, x, top, position, dt, size)
  local span = row.to - row.at
  local ends = { row.at + span / 3 - 183, row.at + span * 2 / 3 - 367, row.at + span - 550 }
  local text_size = size * DOT_SIZE
  local dot = metrics.dot * text_size / 100
  local group = 3 * dot + 2 * DOT_GAP
  local middle_x, middle_y = x + group / 2, top + row.full * row.open / 2
  local pop = row.pop
  row.dot = row.dot or {}
  for k = 1, 3 do
    local from = k == 1 and row.at or ends[k - 1]
    local to = max(ends[k], from + 1)
    local state = state_of(position, from, to)
    local progress = state == 1 and (position - from) / (to - from) or (state == 2 and 1 or 0)
    local set = row.dot[k]
    if not set then
      set = {
        scale = motion.spring(0.7, 0.6, DOT_SCALE:at(0)),
        lift = motion.spring(1.25, 0.4, 0),
        glow = motion.spring(1, 0.5, 0),
        opacity = motion.spring(1, 0.5, DOT_OPACITY:at(0)),
      }
      row.dot[k] = set
    end
    local scale = set.scale:step(DOT_SCALE:at(progress), dt)
    local lift = set.lift:step(DOT_LIFT:at(progress), dt)
    local glow = set.glow:step(DOT_GLOW:at(progress), dt)
    local opacity = clamp(set.opacity:step(DOT_OPACITY:at(progress), dt), 0, 1)
    local centre = x + dot / 2 + (k - 1) * (dot + DOT_GAP)
    centre = middle_x + (centre - middle_x) * pop
    local y = middle_y + lift * size * pop - text_size * metrics.height / 2
    with_glow(4 + 6 * glow, clamp(glow * 0.9, 0, 1) * opacity)
    text(painter, centre - dot / 2, y, "\u{2022}", text_size, "bold", lit_ink(LIT * opacity), max(scale * pop, 0.01), nil)
  end
end

-- Draws the model into the area `o`: { x, y, w, h, size, left, right, track,
-- middle (how far from the top the middle of the sung row sits), soft
-- (heights of the fade at the top and bottom: fully clear, fully solid),
-- passive (no hovering or clicking on rows), ink, lit and hover (colours
-- "#rrggbb" for words ahead, sung words and the row under the pointer;
-- white by default), hover_alpha, font (passed on to `painter:text`),
-- blur (false keeps every row sharp) }. Returns whether something
-- is moving quickly (words filling, rows changing), whether something is
-- moving slowly (the dots of a gap), and in how many seconds the next row
-- starts, so a caller that draws rarely can be on time for it.
function Stage:draw(ui, painter, info, o)
  local model = self.model
  if not model then return false end
  ink_rgb = rgb_of(o.ink, "ffffff")
  lit_rgb = rgb_of(o.lit, ink_rgb)
  hover_rgb = rgb_of(o.hover, ink_rgb)
  hover_alpha = o.hover_alpha or 0.1
  face = o.font
  if model.face ~= face then
    unmeasure(model)
    model.face, self.measured, self.size = face, false, nil
  end
  metrics = metrics_by_face[face or "app"] or metrics
  if not self.measured then
    self.measured = measure(model, painter, self.warm and 70 or 10)
    self.warm = true
    if not self.measured then return true end
  end
  local column = o.w - o.left - o.right
  local wrap = column * 0.95
  if self.size ~= o.size or self.width ~= wrap then
    layout(model, o.size, wrap)
    self.size, self.width, self.scroll = o.size, wrap, nil
  end

  local rows = model.rows
  local track = o.track
  local time = info.time
  local dt = clamp(info.dt or 0.016, 0, 0.1)
  local timed = model.kind ~= "static"
  local position = timed and self.position_of(track, time) or 0
  local jumped = self.last_position == nil or abs(position - self.last_position) > 1500
  self.last_position = position
  local current = timed and words.current(rows, position, self.hint) or 0
  self.hint = current

  -- Rows of dots open while their gap plays and close again before the
  -- next row starts.
  local moving, calm = false, false
  local y = 0
  for _, row in ipairs(rows) do
    row.y = y
    if row.dots then
      local showing = position >= row.at and position < row.to - 500
      local open = (position >= row.at and position < row.to) and 1 or 0
      row.open = jumped and open or approach(row.open or 0, open, dt, 0.2)
      row.pop = jumped and (showing and 1 or 0) or approach(row.pop or 0, showing and 1 or 0, dt, showing and 0.3 or 0.4)
      if row.open ~= open or row.pop ~= (showing and 1 or 0) then moving = true end
      if row.open == 0 then row.dot = nil end
      row.height = row.full * row.open
      y = y + (row.full + row.gap) * row.open
    else
      row.height = row.full
      y = y + row.full + row.gap
    end
  end
  local total = y

  local pointer = info.pointer
  local hovered, clicked = false, false
  -- Rows take clicks but leave drags to what is under them (a small window
  -- moves when dragged by its lyrics).
  if timed and not o.passive then hovered, clicked = ui:hit(o.x, o.y, o.w, o.h, { drag = false }) end
  local inside = pointer and pointer.x >= o.x and pointer.x <= o.x + o.w and pointer.y >= o.y and pointer.y <= o.y + o.h
  local wheel = inside and info.wheel or 0

  local anchor = timed and (o.middle or (o.h / 2 - 30)) or (o.top or 28)
  local focus = rows[max(current, 1)]
  local target
  if not timed then
    target = -anchor
  else
    target = focus.y + focus.height / 2 - anchor
  end
  if not self.scroll or jumped then
    self.scroll = motion.spring(1.6, 1, target)
  end
  local scroll
  if wheel ~= 0 or (not timed and self.user) then
    local from = self.user and self.user.at or self.scroll.p
    self.user = { at = clamp(from - wheel, -anchor, max(total - anchor - 40, -anchor)), until_time = time + FOLLOW_AGAIN }
  end
  -- The clock restarts in a new window: drop a hold set on the old one.
  if self.user and time < self.user.until_time - FOLLOW_AGAIN - 0.5 then self.user = nil end
  if self.user then
    scroll = self.user.at
    local seen = focus.y - scroll > 0 and focus.y + focus.height - scroll < o.h
    if timed and time > self.user.until_time and (seen or time > self.user.until_time + 6) then
      self.scroll:snap(scroll)
      self.user = nil
    end
  end
  if not self.user then
    scroll = self.scroll:step(target, dt)
    if not self.scroll:asleep() then moving = true end
  end
  local following = self.user == nil

  local left = o.x + o.left
  local hover_row
  if timed and hovered and pointer then
    for index, row in ipairs(rows) do
      local top = o.y + row.y - scroll
      if not row.dots and pointer.y >= top - 3 and pointer.y <= top + row.height + 3 then
        hover_row = index
        break
      end
      if top > pointer.y then break end
    end
  end
  if clicked and hover_row then
    local at = rows[hover_row].at
    if rows[hover_row].bg then
      for index = hover_row, 1, -1 do
        if not rows[index].bg then
          at = rows[index].at
          break
        end
      end
    end
    spotifast.seek(max(at, 0))
  end

  local soft = o.soft or { 16, 64 }
  painter:clip(o.x, o.y, o.w, o.h, function()
    painter:fade(o.y + soft[1], o.y + soft[2], o.y + o.h - soft[2], o.y + o.h - soft[1], function()
      for index, row in ipairs(rows) do
        local top = o.y + row.y - scroll
        if top > o.y + o.h + 12 then break end
        if top + row.height >= o.y - 12 then
          if row.dots then
            if row.open > 0.01 and row.pop > 0.005 then
              draw_dots(painter, row, left, top, position, dt, o.size)
              calm = track.playing
            end
          elseif not timed then
            local glyphs = row.text * metrics.height
            for at, value in ipairs(row.texts) do
              text(painter, left, top + (row.line - glyphs) / 2 + (at - 1) * row.line, value, row.text, "medium",
                ink(1), nil, nil)
            end
          else
            local state = state_of(position, row.at, row.to)
            local distance = state == 1 and 0 or abs(index - current)
            local lit_up = hover_row == index and state ~= 1
            -- Small text takes less blur, or it would stop being readable.
            local blur_goal = (lit_up or not following or o.blur == false) and 0
              or min(BLUR_STEP * distance, BLUR_MOST) * min(o.size / 30, 1)
            local opacity_goal = (state == 1 or lit_up) and 1 or (state == 0 and AHEAD or SUNG)
            local fresh = row.seen ~= self or jumped
            row.seen = self
            row.blur = fresh and blur_goal or approach(row.blur, blur_goal, dt, 0.2)
            row.opacity = fresh and opacity_goal or approach(row.opacity, opacity_goal, dt, 0.2)
            if row.blur ~= blur_goal or row.opacity ~= opacity_goal then moving = true end
            local glow_goal = lit_up and 1 or 0
            row.hover = fresh and 0 or approach(row.hover or 0, glow_goal, dt, 0.25)
            if row.hover > 0.01 then
              local grow = lerp(0.9, 1, row.hover)
              local width, height = (wrap + column * 0.03) * grow, (row.height + wrap * 0.017) * grow
              painter:rect(left + wrap / 2 - width / 2, top + row.height / 2 - height / 2, width, height,
                tint(hover_rgb, hover_alpha * row.hover), 16)
              if row.hover ~= glow_goal then moving = true end
            end
            if model.kind == "syllable" then
              local live = state == 1 or (state == 2 and row.moving and not jumped)
              if jumped then row.moving = false end
              draw_sung(painter, row, left, top, state, live, position, dt, row.opacity, row.blur)
              if row.moving then moving = true end
            else
              draw_line(painter, row, left, top, state, position, dt, row.opacity, row.blur)
              if row.grown ~= (state == 1 and 1.05 or 1) then moving = true end
            end
            -- A row being sung only moves while the song does.
            if state == 1 and track.playing then moving = true end
          end
        end
      end
    end)
  end)
  local soon
  if timed and track.playing then
    local following = current + 1
    while rows[following] and rows[following].bg do following = following + 1 end
    if rows[following] then soon = (rows[following].at - position) / 1000 end
  end
  return moving, calm, soon
end

return M
