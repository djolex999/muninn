#!/usr/bin/env bash
# Muninn checks: Rust clippy (warnings are errors) and TypeScript typecheck.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "== cargo clippy"
(cd src-tauri && cargo clippy --all-targets -- -D warnings)

echo "== tsc"
pnpm tsc --noEmit

echo "OK"
