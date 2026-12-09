# librespot-metadata, vendored

librespot 0.8's `metadata` crate from https://github.com/crmne/librespot at revision
`8ba22cd44168155b490e56aba80875771f27b75c` (the revision `Cargo.toml` pinned every
librespot crate to). `[patch.crates-io]` in `Cargo.toml` points at this folder.
It is the revision's crate unchanged apart from the Cargo.toml edits below. It is
vendored so every librespot crate resolves to one copy: a git copy next to the
vendored `core` would be a second `librespot-core`.

`Cargo.toml` here is written the way `cargo vendor` writes it: workspace-inherited
fields are literals and `path = "../..."` lines are dropped, so dependencies
resolve through the patch table.

To make it again, check out that revision in a librespot clone and run

    python vendor/vendor-librespot.py <clone>

(it exports all seven crates and applies `vendor/librespot-dj.patch`; the READMEs
are kept), then run `cargo build` once without `--locked` so `Cargo.lock` follows.

To move the pin: rebase the DJ patch onto the new revision (it conflicts only in
`connect/src/spirc.rs` and `playback/src/player.rs`), regenerate the patch with
`git diff <revision> HEAD -- connect core playback protocol`, and run the script
again. Drop the DJ patch once upstream librespot plays the DJ.
