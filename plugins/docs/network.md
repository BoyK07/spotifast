# Network

A plugin never opens a connection itself. It asks the host, which checks the
request against the hosts the owner approved, runs it in the background with
the app's proxy settings, and calls the plugin's callback later.

## Declare and get approval

List the hosts in the manifest:

```toml
[permissions]
network = ["api.example.com"]
```

Until the owner approves them, every request fails with
`network access to <host> is not permitted for this plugin`. On the Plugins page,
the plugin's detail view shows what it asks for with Allow and Deny buttons; an
allowed grant can be revoked there. A plugin whose manifest later asks for
more hosts than were approved is back to waiting for approval, and installing
or updating a plugin from the catalog clears the decision.

Rules for hosts: at most 16; plain lowercase DNS names or IPv4 addresses with
at least one dot (or `localhost`); no scheme, port, path, user name or
wildcard. Matching is exact: `api.example.com` does not allow
`example.com` or `cdn.api.example.com`.

## `spotifast.http.get(url, callback)`

```lua
spotifast.http.get(url, function(response) end)
```

## `spotifast.http.post(url, body, callback [, options])`

```lua
spotifast.http.post(url, body, function(response) end, { content_type = "application/json" })
```

`body` is a string (up to 256 KiB). `options` has one key, `content_type`, one
of `"text/plain"` (the default), `"application/json"` or
`"application/x-www-form-urlencoded"`. Any other option or content type
raises an error. There are no custom headers, cookies or credentials.

## The response

`callback` is called on a later pass (never inside `get` or `post`) with one
table:

| Field | When | Meaning |
|---|---|---|
| `ok` | always | `true` for an HTTP status 200 to 299 |
| `status` | the server answered | The HTTP status code |
| `body` | the server answered | The response body, as a Lua string |
| `error` | the request failed | A message. `ok` is `false`. |

A non-2xx status still has `status` and `body`; `error` is for requests that
did not complete (refused URL, timeout, too large, connection failure).

```lua
-- Needs permissions.network = ["api.example.com"]
spotifast.http.get("https://api.example.com/quote", function(response)
  if not response.ok then
    spotifast.log("failed:", response.error or response.status)
    return
  end
  local data = spotifast.json.decode(response.body)
  spotifast.toast(data.text)
end)

spotifast.http.post(
  "https://api.example.com/scrobble",
  spotifast.json.encode({ title = "Song" }),
  function(response) spotifast.log("posted:", response.status) end,
  { content_type = "application/json" }
)
```

## Limits

| Limit | Value |
|---|---|
| URL | `https` only; no credentials, no custom port; at most 2048 bytes of plain ASCII without spaces or backslashes (percent-encode everything else) |
| Time per request | 15 seconds, including redirects |
| Response size | 1 MiB |
| Request body | 256 KiB |
| Redirects | up to 3 for `get`, every hop must pass the same host check; `post` does not follow redirects |
| Callbacks waiting per plugin | 4; the next request is answered with `too many pending requests` |
| Requests in flight across all plugins | 8 (`too many requests in flight`) |

A callback that raises an error stops the plugin, like any other callback.
A result that arrives after the plugin was reloaded is dropped.
