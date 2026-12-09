#!/usr/bin/env bash
# Points the repository and source-code links at the fork, in the working tree
# only, for release builds. Fails when upstream moved a link out of reach.
set -euo pipefail
cd "${1:-.}"
fork="https://github.com/BoyK07/spotifast"
sed -i -E "s#^repository = \"https://github.com/crmne/spotifast\"#repository = \"$fork\"#" Cargo.toml
sed -i "s#\"https://github.com/crmne/spotifast\"#\"$fork\"#" src/entrypoint.rs
grep -q "^repository = \"$fork\"" Cargo.toml || { echo "fork-links: Cargo.toml repository not updated" >&2; exit 1; }
grep -q "\"$fork\"" src/entrypoint.rs || { echo "fork-links: src/entrypoint.rs link not updated" >&2; exit 1; }
