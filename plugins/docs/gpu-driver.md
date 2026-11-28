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
created for Spotifast, or the value the existing profile held itself (a value
it only inherited from the global profile, or NVIDIA's predefined one, is put
back by removing Spotifast's own). A profile named Spotifast that holds just
Spotifast and just this setting counts as created for it, also when it was
already native.

The change belongs to every plugin that asks for `gpu_driver`, not only the
one that made it: it stays while at least one of them is switched on and
allowed. Once none is (switched off, uninstalled or revoked, also while
Spotifast was closed), the host puts the setting back, effective at the next
start. A profile the owner has since added programs or settings to is kept;
only the present method is removed from it. When the NVIDIA driver is gone,
there is nothing to put back and the host forgets the change.
