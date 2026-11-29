# Utilities

Small helpers on the `spotifast` table that are not about the player or the
interface.

## `spotifast.api_version`

A number: the plugin API version this Spotifast implements (`1`). The
manifest's `api_version` must equal it.

```lua
spotifast.log("running on plugin API", spotifast.api_version)
```

## `spotifast.log(...)` and `print(...)`

Writes the arguments, converted to text and joined by tabs, to Spotifast's log
at info level with the prefix `[plugin <id>]`. `print` is the same function.

```lua
spotifast.log("track", 3, true)   --> [plugin my-plugin] track	3	true
print("also logged")
```

## `spotifast.toast(message)`

See [Buttons, menus, shortcuts, dialogs, features and toasts](interface.md#spotifasttoastmessage).

## `spotifast.json`

### `spotifast.json.decode(text)`

Parses JSON text into Lua values: objects and arrays become tables, strings,
numbers and booleans become their Lua equivalents. JSON `null` becomes a
special null value that is not `nil` and counts as true in a condition, so
check for the type you expect (`type(value) == "string"`) instead of testing
for `nil`. `text` can be at most 1 MiB. Invalid JSON, or text over the
limit, raises an error: wrap the call in `pcall` when the input is not
trusted.

```lua
local data = spotifast.json.decode('{"name": "Ada", "scores": [1, 2, 3]}')
spotifast.log(data.name, #data.scores)

local ok, err = pcall(spotifast.json.decode, "{oops")
if not ok then spotifast.log("bad json:", err) end
```

### `spotifast.json.encode(value)`

Turns a Lua value into JSON text. Tables with keys `1..n` become arrays, other
tables objects with string keys; an empty table becomes `{}`. Functions and
other values JSON cannot hold raise an error, and so does a result over
1 MiB.

```lua
local text = spotifast.json.encode({ title = "Song", plays = 3, tags = { "a", "b" } })
spotifast.log(text)
```

## `spotifast.text.split(subject, separator)`

Splits `subject` at every occurrence of the plain-text `separator` (not a
pattern) and returns the pieces as a list. An empty `separator` raises an
error, and so does a `subject` over 1 MiB. It is the way to split large
texts, because pattern matching on long strings is limited (see
[Sandbox](sandbox.md#library-limits)).

```lua
for _, line in ipairs(spotifast.text.split("a,b,c", ",")) do
  spotifast.log(line)
end
```

## `require(name)`

Loads a Lua file from the plugin's own folder; see [Sandbox](sandbox.md#require).
