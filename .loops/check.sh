#!/usr/bin/env bash
# Linux part of the project check: typecheck the React UI. The Rust unit
# tests need the macOS or Windows toolchain, so they run through mac_check
# and windows_check in .loops/config.yaml.
set -euo pipefail
cd "$(dirname "$0")/.."

# Use the Bun pinned in package.json, installing it into .tools when the Bun
# on PATH is missing or another version.
want=$(sed -n 's/.*"packageManager": *"bun@\([^"]*\)".*/\1/p' package.json)
if [ "$(bun --version 2>/dev/null)" != "$want" ]; then
  tools="$PWD/.tools/bun"
  export PATH="$tools/node_modules/.bin:$PATH"
  if [ "$(bun --version 2>/dev/null)" != "$want" ]; then
    mkdir -p "$tools"
    [ -f "$tools/package.json" ] || echo '{"private":true}' > "$tools/package.json"
    npm install --silent --prefix "$tools" "bun@$want"
  fi
fi
echo "bun $(bun --version)"

bun install --frozen-lockfile
bun x tsc --noEmit
