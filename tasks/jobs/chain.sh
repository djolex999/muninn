#!/usr/bin/env bash
# Run jobs in order on branch build/m2-m7. Usage: tasks/jobs/chain.sh [job ...]   (default: tasks/jobs/ORDER.txt)
# Per job: run it; then the checks (sandboxed); THEN the integrity checks; then the SCRIPT commits (the model never commits).
# Any failure stops the chain; nothing is reverted.
set -euo pipefail
cd "$(dirname "$0")/../.."
# The chain runs check.sh and cargo test itself (run.sh sets PATH only for its own process): same toolchain PATH here.
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if node_bin="$(command -v node)"; then export PATH="$(dirname "$node_bin"):$PATH"; fi
for tool in cargo pnpm node; do
  command -v "$tool" >/dev/null || { echo "missing $tool on PATH" >&2; exit 1; }
done
. tasks/jobs/sandbox.sh
# git with a fixed config: no hooks, no fsmonitor, no system config (a job cannot reach code through git config)
g() { GIT_CONFIG_NOSYSTEM=1 git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
branch="build/m2-m7"
if [ "$(g rev-parse --abbrev-ref HEAD)" != "$branch" ]; then
  g switch "$branch" 2>/dev/null || g switch -c "$branch"
fi
cfg_hash="$(shasum .git/config | cut -d' ' -f1)"
# Specs written by the plan job (and anything else pending before the chain starts) go in as one commit.
if [ -n "$(g status --porcelain)" ]; then
  g add -A && g commit --no-verify -q -m "chore: job specs written by the plan job"
fi
jobs=("$@")
if [ ${#jobs[@]} -eq 0 ]; then
  while IFS= read -r j; do [ -n "$j" ] && jobs+=("$j"); done < <(grep -v '^[[:space:]]*$' tasks/jobs/ORDER.txt)
fi
[ ${#jobs[@]} -gt 0 ] || { echo "no jobs to run (tasks/jobs/ORDER.txt missing or empty: did the plan job finish?)" >&2; exit 1; }
# Files a job must not change, because the chain runs them (arbitrary code otherwise).
protected=(scripts tasks/jobs/run.sh tasks/jobs/chain.sh tasks/jobs/sandbox.sh tasks/jobs/_rules.md tasks/jobs/plan.md src-tauri/build.rs)
sb=(); [ "${JOBS_NO_SANDBOX:-0}" = "1" ] || sb=(sandbox-exec -p "$(sandbox_profile)")
manifest_hash() { shasum src-tauri/Cargo.toml package.json 2>/dev/null | shasum | cut -d' ' -f1; }

for job in "${jobs[@]}"; do
  echo "=================== $job"
  tasks/jobs/run.sh "$job"
  if grep -q '^# BLOCKED' tasks/jobs/BLOCKED.md 2>/dev/null; then echo "STOP: $job wrote a blocker (tasks/jobs/BLOCKED.md)"; exit 3; fi
  # 1. the checks, inside the sandbox (a job cannot rewrite the files they run: writes there are denied)
  ${sb[@]+"${sb[@]}"} ./scripts/check.sh || { echo "STOP: check.sh failed after $job"; exit 4; }
  ${sb[@]+"${sb[@]}"} cargo test --manifest-path src-tauri/Cargo.toml || { echo "STOP: cargo test failed after $job"; exit 5; }
  # 2. integrity, AFTER the checks and right before the commit (second layer behind the sandbox's write denies)
  [ "$(shasum .git/config | cut -d' ' -f1)" = "$cfg_hash" ] || { echo "STOP: .git/config changed during $job"; exit 6; }
  [ "$(manifest_hash)" = "$(cat ".klin/tmp/manifest-$job.hash" 2>/dev/null)" ] || { echo "STOP: Cargo.toml or package.json changed after the runner installed dependencies for $job"; exit 6; }
  if ! g diff --quiet HEAD -- "${protected[@]}"; then echo "STOP: $job changed a protected file:"; g diff --stat HEAD -- "${protected[@]}"; exit 6; fi
  if g status --porcelain --ignored | grep -E '(^|/)(build\.rs|rust-toolchain(\.toml)?|\.cargo/|\.claude/|\.gitattributes|\.gitmodules)' | grep -v 'src-tauri/build.rs$'; then
    echo "STOP: $job left a build script, toolchain file, tool config or git attributes (listed above)"; exit 6
  fi
  g add -A && g commit --no-verify -q -m "feat($job): built headless on the API (see .klin/reports/$job.txt)" || echo "(nothing to commit for $job)"
  echo "committed $job"
done
echo "chain finished"
