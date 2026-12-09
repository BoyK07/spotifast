-- The host keeps the setting only while this plugin is switched on and
-- allowed to; it puts it back otherwise.
spotifast.gpu.native_present(function(status, reason)
  if status == "applied" then
    spotifast.toast("NVIDIA setting changed. Restart Spotifast to stop GPU memory growing on resize.")
  elseif status ~= "active" then
    spotifast.log("NVIDIA resize fix:", status, reason)
  end
end)
