#!/usr/bin/env bash
# Points the repository and source-code links at the fork, in the working tree
# only, for release builds. Fails when upstream moved a link out of reach.
set -euo pipefail
cd "${1:-.}"
fork="https://github.com/BoyK07/spotifast"
sed -i -E "s#^repository = \"https://github.com/crmne/spotifast\"#repository = \"$fork\"#" Cargo.toml
# The source-code link moves between files upstream (entrypoint.rs, later
# app.rs), so every Rust source that holds it is rewritten.
mapfile -t sources < <(grep -rlF --include='*.rs' '"https://github.com/crmne/spotifast"' src || true)
[ "${#sources[@]}" -gt 0 ] || { echo "fork-links: no source-code link found in src/" >&2; exit 1; }
sed -i "s#\"https://github.com/crmne/spotifast\"#\"$fork\"#g" "${sources[@]}"
grep -q "^repository = \"$fork\"" Cargo.toml || { echo "fork-links: Cargo.toml repository not updated" >&2; exit 1; }
! grep -rqF --include='*.rs' '"https://github.com/crmne/spotifast"' src || { echo "fork-links: a source-code link was not updated" >&2; exit 1; }
echo "fork-links: ${sources[*]}"
