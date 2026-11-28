# Graphics driver

On Windows, NVIDIA's driver presents Spotifast's OpenGL through a DirectX
swapchain by default, and that keeps a window-sized buffer in GPU memory for
every resize. Presenting natively does not. A plugin may ask the host to make
that one change, for Spotifast's own executable only, and nothing else about
the driver.

## Declare and get approval

```toml
[permissions]
gpu_driver = true
```

Until the owner allows it on the Plugins page (Allow and Deny buttons in the
plugin's detail view, Revoke once allowed), every call answers `"denied"`.
Installing or updating a plugin from the catalog clears the decision.

## `spotifast.gpu.native_present(callback)`

```lua
spotifast.gpu.native_present(function(status, reason)
  if status == "applied" then
    spotifast.toast("Restart Spotifast to finish")
  elseif status ~= "active" then
    spotifast.log(status, reason)
  end
end)
```

The host talks to the driver in the background and calls `callback` on a
later pass with:

| `status` | Meaning |
|---|---|
| `"active"` | The present method already is native. Nothing changed. |
| `"applied"` | Set to native now. The driver reads it when Spotifast starts, so it shows after a restart. |
| `"unsupported"` | Not Windows, no NVIDIA driver, or the driver refused. `reason` says which. |
| `"denied"` | The owner has not allowed it. `reason` is `gpu driver access is not permitted for this plugin`. |

At most 4 calls per plugin can wait for an answer; another raises an error.

## Putting it back

The host remembers how the setting was before it changed it: a profile it
created for Spotifast, or the value the existing profile held. When no plugin
that asks for `gpu_driver` is both switched on and allowed any more (switched
off, uninstalled or revoked, also while Spotifast was closed), the host puts
the setting back as it was, effective at the next start.
