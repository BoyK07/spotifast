-- Springs and curves the lyric animation is built from.
local M = {}

local exp, cos, sin, sqrt, pi = math.exp, math.cos, math.sin, math.sqrt, math.pi

function M.clamp(value, low, high)
  if value < low then return low end
  if value > high then return high end
  return value
end

function M.lerp(a, b, t) return a + (b - a) * t end

function M.ease_sin_out(t) return sin(t * pi / 2) end

-- Moves `value` towards `target` so that most of the way is covered in about
-- `seconds`, whatever the frame rate.
function M.approach(value, target, dt, seconds)
  if seconds <= 0 then return target end
  local next_value = target + (value - target) * exp(-dt / (seconds / 3))
  if math.abs(next_value - target) < 0.0005 then return target end
  return next_value
end

-- A damped spring: `frequency` in turns a second, `damping` 1 for no
-- overshoot and less for a bounce.
local Spring = {}
Spring.__index = Spring

function M.spring(frequency, damping, position)
  return setmetatable({ f = frequency * 2 * pi, d = damping, p = position, v = 0, g = position }, Spring)
end

function Spring:snap(position)
  self.p, self.v, self.g = position, 0, position
end

function Spring:asleep()
  return math.abs(self.v) < 0.01 and math.abs(self.p - self.g) < 0.0003
end

-- Steps `dt` seconds towards `goal` and returns the new position.
function Spring:step(goal, dt)
  self.g = goal
  if dt <= 0 then return self.p end
  if dt > 0.1 then dt = 0.1 end
  local f, d = self.f, self.d
  local offset, v = self.p - goal, self.v
  local decay = exp(-d * f * dt)
  local p1, v1
  if d == 1 then
    p1 = (offset * (1 + f * dt) + v * dt) * decay + goal
    v1 = (v * (1 - f * dt) - offset * (f * f * dt)) * decay
  elseif d < 1 then
    local c = sqrt(1 - d * d)
    local i, j = cos(f * c * dt), sin(f * c * dt)
    local z = j / c
    local y = j / (f * c)
    p1 = (offset * (i + d * z) + v * y) * decay + goal
    v1 = (v * (i - z * d) - offset * (z * f)) * decay
  else
    local c = sqrt(d * d - 1)
    local r1, r2 = -f * (d - c), -f * (d + c)
    local co2 = (v - offset * r1) / (2 * f * c)
    local co1 = offset - co2
    local e1, e2 = co1 * exp(r1 * dt), co2 * exp(r2 * dt)
    p1 = e1 + e2 + goal
    v1 = e1 * r1 + e2 * r2
  end
  self.p, self.v = p1, v1
  return p1
end

-- A smooth curve through the points (xs[i], ys[i]): a natural cubic spline.
local Curve = {}
Curve.__index = Curve

function M.curve(xs, ys)
  local n = #xs
  local a, b, c, r = {}, {}, {}, {}
  for i = 1, n do
    a[i], b[i], c[i], r[i] = 0, 0, 0, 0
  end
  for i = 2, n - 1 do
    local before, after = xs[i] - xs[i - 1], xs[i + 1] - xs[i]
    a[i] = 1 / before
    b[i] = 2 * (1 / before + 1 / after)
    c[i] = 1 / after
    r[i] = 3 * ((ys[i] - ys[i - 1]) / (before * before) + (ys[i + 1] - ys[i]) / (after * after))
  end
  local first, last = xs[2] - xs[1], xs[n] - xs[n - 1]
  b[1], c[1], r[1] = 2 / first, 1 / first, 3 * (ys[2] - ys[1]) / (first * first)
  a[n], b[n], r[n] = 1 / last, 2 / last, 3 * (ys[n] - ys[n - 1]) / (last * last)
  for i = 2, n do
    local m = a[i] / b[i - 1]
    b[i] = b[i] - m * c[i - 1]
    r[i] = r[i] - m * r[i - 1]
  end
  local k = {}
  k[n] = r[n] / b[n]
  for i = n - 1, 1, -1 do
    k[i] = (r[i] - c[i] * k[i + 1]) / b[i]
  end
  return setmetatable({ xs = xs, ys = ys, k = k }, Curve)
end

function Curve:at(x)
  local xs, ys, k = self.xs, self.ys, self.k
  local i = 2
  while i < #xs and xs[i] < x do i = i + 1 end
  local span = xs[i] - xs[i - 1]
  local t = (x - xs[i - 1]) / span
  local rise = ys[i] - ys[i - 1]
  local a = k[i - 1] * span - rise
  local b = -k[i] * span + rise
  return (1 - t) * ys[i - 1] + t * ys[i] + t * (1 - t) * (a * (1 - t) + b * t)
end

return M
