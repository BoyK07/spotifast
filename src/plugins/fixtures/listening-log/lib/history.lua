-- The latest tracks, kept in plugin storage so they survive a restart.
local history = {}

local MAX_ENTRIES = 8
local entries = spotifast.storage.get("recent") or {}

function history.entries()
  return entries
end

function history.last_uri()
  return spotifast.storage.get("last_uri")
end

function history.add(track)
  spotifast.storage.set("last_uri", track.uri)
  table.insert(entries, 1, {
    title = track.title,
    artist = table.concat(track.artists, ", "),
  })
  while #entries > MAX_ENTRIES do
    table.remove(entries)
  end
  spotifast.storage.set("recent", entries)
end

function history.total()
  return spotifast.storage.get("total") or 0
end

function history.count_play()
  spotifast.storage.set("total", history.total() + 1)
end

return history
