# eframe, vendored

This is eframe 0.36.2 from https://github.com/crmne/egui at revision
`df1eace6bd5b30e4764d8dfcf4ef0132477630a0` (the revision every other egui
crate in `Cargo.toml` comes from), as `cargo vendor` writes it, with:

- `Cargo.toml`: the `path = "../..."` lines of its egui dependencies removed,
  so they resolve through the `[patch.crates-io]` entries, and the optional
  `egui_inspection` dependency dropped (the `inspection` feature is unused).
- `src/native/glow_integration.rs`: a frame whose shapes, size, scale, clear
  colour and textures match the frame on screen is not painted. egui runs a
  frame for every pointer move, at up to the display's refresh rate; without
  this each of those frames cleared, drew and presented the whole window.
- `src/native/frame_profile.rs` and its calls in `glow_integration.rs`: with
  the environment variable `SPOTIFAST_PROFILE` set, the passes and painted
  frames a second and the time spent updating, comparing, tessellating,
  painting and swapping are logged once a second.

When `Cargo.toml` moves the other egui crates to a new revision, vendor that
revision's eframe the same way and apply the change again (`git log -p --
vendor/eframe/src` shows it).
