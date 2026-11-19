#!/usr/bin/env bash
# Run jobs in order on branch build/m2-m7. Usage: tasks/jobs/chain.sh [job ...]   (default: tasks/jobs/ORDER.txt)
# After each job: scripts/check.sh and cargo test must pass and no "# BLOCKED" note may exist, then the
# SCRIPT commits that job (the model never commits). Any failure stops the chain; nothing is reverted.
set -euo pipefail
cd "$(dirname "$0")/../.."
branch="build/m2-m7"
if [ "$(git rev-parse --abbrev-ref HEAD)" != "$branch" ]; then
  git switch "$branch" 2>/dev/null || git switch -c "$branch"
fi
if [ -n "$(git status --porcelain)" ]; then
  git add -A && git commit -q -m "chore: v2 spec, design files and job specs"
fi
# macOS bash 3.2 has no mapfile: read the order file with a loop.
jobs=("$@")
if [ ${#jobs[@]} -eq 0 ]; then
  while IFS= read -r j; do [ -n "$j" ] && jobs+=("$j"); done < <(grep -v '^[[:space:]]*$' tasks/jobs/ORDER.txt)
fi
for job in "${jobs[@]}"; do
  echo "=================== $job"
  tasks/jobs/run.sh "$job"
  if grep -q '^# BLOCKED' tasks/jobs/BLOCKED.md 2>/dev/null; then echo "STOP: $job wrote a blocker (tasks/jobs/BLOCKED.md)"; exit 3; fi
  ./scripts/check.sh || { echo "STOP: check.sh failed after $job"; exit 4; }
  cargo test --manifest-path src-tauri/Cargo.toml || { echo "STOP: cargo test failed after $job"; exit 5; }
  git add -A && git commit -q -m "feat($job): built headless on the API (see .klin/reports/$job.txt)" || echo "(nothing to commit for $job)"
  echo "committed $job"
done
echo "chain finished"
