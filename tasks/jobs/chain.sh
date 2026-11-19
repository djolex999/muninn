#!/usr/bin/env bash
# Run jobs in order on branch build/m2-m7. Usage: tasks/jobs/chain.sh [job ...]   (default: tasks/jobs/ORDER.txt)
# After each job: the protected files must be unchanged, scripts/check.sh and cargo test must pass and no
# "# BLOCKED" note may exist; then the SCRIPT commits that job (the model never commits).
# Any failure stops the chain; nothing is reverted.
set -euo pipefail
cd "$(dirname "$0")/../.."
branch="build/m2-m7"
if [ "$(git rev-parse --abbrev-ref HEAD)" != "$branch" ]; then
  git switch "$branch" 2>/dev/null || git switch -c "$branch"
fi
# Specs written by the plan job (and anything else pending before the chain starts) go in as one commit.
if [ -n "$(git status --porcelain)" ]; then
  git add -A && git -c core.hooksPath=/dev/null commit --no-verify -q -m "chore: job specs written by the plan job"
fi
jobs=("$@")
if [ ${#jobs[@]} -eq 0 ]; then
  while IFS= read -r j; do [ -n "$j" ] && jobs+=("$j"); done < <(grep -v '^[[:space:]]*$' tasks/jobs/ORDER.txt)
fi
[ ${#jobs[@]} -gt 0 ] || { echo "no jobs to run (tasks/jobs/ORDER.txt missing or empty: did the plan job finish?)" >&2; exit 1; }
# Files a job must not change, because the chain runs them next (arbitrary code otherwise).
protected=(scripts tasks/jobs/run.sh tasks/jobs/chain.sh tasks/jobs/_rules.md tasks/jobs/plan.md src-tauri/build.rs)
for job in "${jobs[@]}"; do
  echo "=================== $job"
  tasks/jobs/run.sh "$job"
  if grep -q '^# BLOCKED' tasks/jobs/BLOCKED.md 2>/dev/null; then echo "STOP: $job wrote a blocker (tasks/jobs/BLOCKED.md)"; exit 3; fi
  if ! git diff --quiet HEAD -- "${protected[@]}"; then echo "STOP: $job changed a protected file:"; git diff --stat HEAD -- "${protected[@]}"; exit 6; fi
  if git ls-files --others --exclude-standard | grep -E '(^|/)(build\.rs|rust-toolchain(\.toml)?|\.cargo/|\.claude/|scripts/)' ; then
    echo "STOP: $job created a build script, toolchain or tool-config file (listed above)"; exit 6
  fi
  if git status --porcelain --ignored | grep -E '(^|/)(build\.rs|rust-toolchain(\.toml)?|\.cargo/|\.claude/)'; then echo "STOP: $job left a build script or tool config (listed above)"; exit 6; fi
  # Checks run in the same sandbox as the job (no ssh/aws/gpg/gh/keychain/key-file reads).
  profile="(version 1)(allow default)(deny file-read* (subpath \"$HOME/.ssh\") (subpath \"$HOME/.aws\") (subpath \"$HOME/.gnupg\") (subpath \"$HOME/.config/gh\") (literal \"$HOME/.netrc\") (literal \"$HOME/.anthropic-api-key\") (subpath \"$HOME/Library/Keychains\"))"
  sb=(); [ "${JOBS_NO_SANDBOX:-0}" = "1" ] || sb=(sandbox-exec -p "$profile")
  ${sb[@]+"${sb[@]}"} ./scripts/check.sh || { echo "STOP: check.sh failed after $job"; exit 4; }
  ${sb[@]+"${sb[@]}"} cargo test --manifest-path src-tauri/Cargo.toml || { echo "STOP: cargo test failed after $job"; exit 5; }
  # Commit without hooks: a job must not be able to run code through .git/hooks.
  git add -A && git -c core.hooksPath=/dev/null commit --no-verify -q -m "feat($job): built headless on the API (see .klin/reports/$job.txt)" || echo "(nothing to commit for $job)"
  echo "committed $job"
done
echo "chain finished"
