#!/usr/bin/env bash
# Linux part of the project check: typecheck the React UI. The Rust unit
# tests need the macOS or Windows toolchain, so they run through mac_check
# and windows_check in .loops/config.yaml.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v bun >/dev/null; then
  tools="$PWD/.tools/bun"
  export PATH="$tools/node_modules/.bin:$PATH"
  if ! command -v bun >/dev/null; then
    mkdir -p "$tools"
    [ -f "$tools/package.json" ] || echo '{"private":true}' > "$tools/package.json"
    npm install --silent --prefix "$tools" bun
  fi
fi

bun install --frozen-lockfile
bun x tsc --noEmit
