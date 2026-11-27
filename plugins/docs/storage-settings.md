# Storage and settings

## Storage

`spotifast.storage` is a small key-value store that survives restarts. It is
private to the plugin: no other plugin can read it. Values are JSON data:
strings, numbers, booleans and tables of those (a table with keys `1..n` is
an array, otherwise an object). Functions, userdata and tables that cannot be
turned into JSON raise an error.

Keys are strings of 1 to 128 bytes. All keys and values of a plugin together
may take at most 1 MiB (as encoded JSON).

The values live in memory while the plugin runs. They are written to
`plugin-storage/<id>.json` in Spotifast's state folder about a second after
the first unsaved change, and once more when the app exits. It lives outside the
plugin folder, so updating the plugin keeps it.

### `spotifast.storage.get(key)`

Returns the stored value, or `nil` when the key is not set.

```lua
local launches = spotifast.storage.get("launches") or 0
```

### `spotifast.storage.set(key, value)`

Stores a value and returns `true`. Passing `nil` deletes the key (and also
returns `true`). Returns `false`, changing nothing, when the plugin would
then hold more than the limit.

```lua
local ok = spotifast.storage.set("recent", { "a", "b" })
if not ok then
  spotifast.toast("Storage is full")
end
```

### `spotifast.storage.delete(key)`

Removes a key. Nothing happens when it does not exist.

```lua
spotifast.storage.delete("recent")
```

### `spotifast.storage.keys()`

Returns a list of all keys, in no guaranteed order.

```lua
for _, key in ipairs(spotifast.storage.keys()) do
  spotifast.log(key, spotifast.json.encode(spotifast.storage.get(key)))
end
```

### `spotifast.storage.limit_bytes`

A number, not a function: the size limit (1 048 576).

```lua
spotifast.log("storage limit:", spotifast.storage.limit_bytes)
```

## Settings

Settings are declared in the [manifest](manifest.md#settings), shown to the
owner in Settings, Plugins, and read by the plugin. A plugin cannot change its
own settings: they belong to the owner. Use [storage](#storage) for state the
plugin keeps itself.

### `spotifast.settings.get(key)`

Returns the current value of a declared setting, or `nil` for a key the
manifest does not declare. Numbers are always floats (`20.0`): use
`math.floor` before formatting them with `%d`. The type follows the declaration: a boolean for
`bool`, a number for `number`, a string for `string`, `choice` and `color`
(colours are `#rrggbb` or `#rrggbbaa` in lowercase). Without a stored choice
by the owner, it is the `default`.

```lua
local speed = spotifast.settings.get("speed")
```

### `spotifast.settings.all()`

Returns a table of every declared setting: key to current value.

```lua
local settings = spotifast.settings.all()
spotifast.log("mode is", settings.mode)
```

### Reacting to changes

Values are read when you call `get` or `all`, so a copy you keep goes stale.
Listen for [`settings_changed`](events.md#settings_changed) to refresh it:

```lua
local settings = spotifast.settings.all()

spotifast.on("settings_changed", function(change)
  settings[change.key] = change.value
end)
```

The owner's choices are kept in `plugins.json` beside `settings.json`, not
inside the plugin folder, so updating a plugin keeps them (a fresh install starts clean). A
stored value that no longer fits the schema (for example after you narrow a
`min`/`max`) falls back to the default.
