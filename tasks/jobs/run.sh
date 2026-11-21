#!/usr/bin/env bash
# Run one headless job on the API key. Usage: tasks/jobs/run.sh <job>   (job = tasks/jobs/<job>.md)
# - reads ~/.anthropic-api-key at run time (never stored in the repo)
# - reads `Budget:`, `Allow:` and `Needs:` lines from the job file header, but VALIDATES them: spec files are
#   writable by the plan job, so a spec must never be able to widen the job's permissions
# - keeps a running total in .klin/tmp/jobs-cost.csv and refuses to start past JOBS_TOTAL_CAP (default 90 USD)
set -euo pipefail
cd "$(dirname "$0")/../.."
job="${1:?usage: tasks/jobs/run.sh <job>}"
[[ "$job" =~ ^[a-z0-9]+$ ]] || { echo "bad job name: $job" >&2; exit 1; }
spec="tasks/jobs/$job.md"
[ -f "$spec" ] || { echo "no such job: $spec" >&2; exit 1; }
[ -s "$HOME/.anthropic-api-key" ] || { echo "missing ~/.anthropic-api-key" >&2; exit 1; }

# The job's shell does not load your zsh config, so set the toolchain explicitly.
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if node_bin="$(command -v node)"; then export PATH="$(dirname "$node_bin"):$PATH"; fi
for tool in cargo pnpm node; do
  command -v "$tool" >/dev/null || { echo "missing $tool on PATH" >&2; exit 1; }
done

# ---- validate the spec header (never trust it) ----
budget="$(grep -m1 '^Budget:' "$spec" | sed 's/^Budget:[[:space:]]*//')"; budget="${budget:-3}"
[[ "$budget" =~ ^[0-9]+(\.[0-9]+)?$ ]] || { echo "bad Budget in $spec: $budget" >&2; exit 4; }
awk -v b="$budget" 'BEGIN{exit !(b>15)}' && { echo "Budget $budget in $spec is above the 15 USD per-job limit" >&2; exit 4; }
while IFS= read -r need; do
  [[ "$need" =~ ^[a-z0-9._+-]+$ ]] || { echo "bad Needs in $spec: $need" >&2; exit 4; }
  command -v "$need" >/dev/null || { echo "$job needs '$need' (install it first, e.g. brew install $need)" >&2; exit 1; }
done < <(grep '^Needs:' "$spec" | sed 's/^Needs:[[:space:]]*//')
# Only these installs can ever be allowed, in exactly these forms.
rust_ok='reqwest|sha2|futures-util|whisper-rs|chrono|chrono-tz|keyring|rusqlite|objc2-event-kit|block2|tauri-plugin-(global-shortcut|notification|autostart|dialog|opener)'
js_ok='@tanstack/react-query|react-markdown|remark-gfm|@tauri-apps/plugin-(global-shortcut|notification|autostart|dialog|opener)'
allow_re="^Bash\((cargo add --manifest-path src-tauri/Cargo\.toml ($rust_ok)|pnpm add ($js_ok)):\*\)$"
deps=()
while IFS= read -r a; do
  [ -z "$a" ] && continue
  [[ "$a" =~ $allow_re ]] || { echo "refusing: unapproved Allow line in $spec: $a" >&2; exit 4; }
  # The Allow line only NAMES a dependency. The runner installs it (below); the job gets no install permission.
  name="${BASH_REMATCH[2]:-${BASH_REMATCH[4]:-}}"
  [ -n "$name" ] || { echo "could not read a dependency name from: $a" >&2; exit 4; }
  deps+=("$name")
done < <(grep '^Allow:' "$spec" | sed 's/^Allow:[[:space:]]*//')

model="$(grep -m1 '^Model:' "$spec" | sed 's/^Model:[[:space:]]*//')"; model="${model:-sonnet}"
[[ "$model" =~ ^(sonnet|opus|haiku)$ ]] || { echo "bad Model in $spec: $model" >&2; exit 4; }

mkdir -p .klin/tmp .klin/reports
ledger=".klin/tmp/jobs-cost.csv"; cap="${JOBS_TOTAL_CAP:-90}"
spent="$( [ -f "$ledger" ] && awk -F, '{s+=$3} END{printf "%.2f", s+0}' "$ledger" || echo 0 )"
awk -v s="$spent" -v b="$budget" -v c="$cap" 'BEGIN{exit !(s+b>c)}' && { echo "refusing: spent $spent + budget $budget would pass the total cap $cap" >&2; exit 2; }
echo ">> $job: model $model, budget $budget USD, spent so far $spent of $cap"

# ---- the runner installs approved dependencies itself, with fixed flags (the model never runs cargo add / pnpm add) ----
install_dep() {
  local name="$1"
  case "$name" in
    @*|react-markdown|remark-gfm) grep -q "\"$name\"" package.json && return 0; pnpm add "$name" ;;
    *)  grep -Eq "^$name[[:space:]]*=" src-tauri/Cargo.toml && return 0
        case "$name" in
          reqwest)    cargo add --manifest-path src-tauri/Cargo.toml reqwest --no-default-features --features stream,rustls ;;
          whisper-rs) cargo add --manifest-path src-tauri/Cargo.toml whisper-rs --features metal ;;
          rusqlite)   cargo add --manifest-path src-tauri/Cargo.toml rusqlite --features bundled ;;
          *)          cargo add --manifest-path src-tauri/Cargo.toml "$name" ;;
        esac ;;
  esac
}
for d in ${deps[@]+"${deps[@]}"}; do echo ">> installing $d"; install_dep "$d"; done
manifest_hash() { shasum src-tauri/Cargo.toml package.json 2>/dev/null | shasum | cut -d' ' -f1; }
before_manifest="$(manifest_hash)"
mkdir -p .klin/tmp && echo "$before_manifest" > ".klin/tmp/manifest-$job.hash"

# Files no job may change: the checks the chain trusts, these scripts, the rules and specs, build scripts, local config.
deny=("Bash(git commit:*)" "Bash(git push:*)" "Bash(rm:*)" "Bash(brew:*)" "Bash(npm:*)" "Bash(curl:*)")
for f in "scripts/**" "tasks/jobs/run.sh" "tasks/jobs/chain.sh" "tasks/jobs/_rules.md" "tasks/jobs/plan.md" "tasks/jobs/plan2.md" "tasks/jobs/sandbox.sh" "src-tauri/build.rs" ".claude/**" ".cargo/**" \
         ".git/**" "node_modules/**" "src-tauri/target/**" "src-tauri/Cargo.toml" "package.json" "pnpm-lock.yaml"; do
  deny+=("Edit($f)" "Write($f)")
done
if [[ "$job" == plan* ]]; then
  tools=("Read" "Glob" "Grep" "Write(tasks/jobs/**)" "Edit(tasks/jobs/**)" "Bash(ls:*)")
  deny+=("Edit(tasks/jobs/LOG.md)" "Write(tasks/jobs/LOG.md)")
elif [[ "$job" == review* ]]; then
  # read-only reviewers: they may only write their report under tasks/reviews/
  tools=("Read" "Glob" "Grep" "Write(tasks/reviews/**)" "Edit(tasks/reviews/**)" "Bash(ls:*)" "Bash(git log:*)" "Bash(git diff:*)" "Bash(git status:*)")
  deny+=("Edit(src/**)" "Write(src/**)" "Edit(src-tauri/src/**)" "Write(src-tauri/src/**)" "Edit(tasks/jobs/**)" "Write(tasks/jobs/**)")
else
  tools=("Read" "Edit" "Write" "Glob" "Grep"
    "Bash(./scripts/check.sh)" "Bash(cargo test:*)" "Bash(cargo check:*)" "Bash(cargo build:*)" "Bash(cargo fetch:*)"
    "Bash(pnpm tsc:*)" "Bash(git status:*)" "Bash(git diff:*)" "Bash(git log:*)" "Bash(ls:*)" "Bash(afinfo:*)")
  # a build job may append to LOG.md / BLOCKED.md but not rewrite specs, ORDER.txt or the rules
  deny+=("Edit(tasks/jobs/m*.md)" "Write(tasks/jobs/m*.md)" "Edit(tasks/jobs/ORDER.txt)" "Write(tasks/jobs/ORDER.txt)")
fi

# macOS sandbox for the whole job process tree (profile in tasks/jobs/sandbox.sh).
. tasks/jobs/sandbox.sh
sb=()
if [ "${JOBS_NO_SANDBOX:-0}" != "1" ]; then
  profile="$(sandbox_profile)"
  sandbox-exec -p "$profile" /usr/bin/true 2>/dev/null || { echo "sandbox-exec cannot apply the profile here; fix it or set JOBS_NO_SANDBOX=1 to run without" >&2; exit 8; }
  sb=(sandbox-exec -p "$profile")
fi
out=".klin/tmp/job-$job.json"
ANTHROPIC_API_KEY="$(cat "$HOME/.anthropic-api-key")" ${sb[@]+"${sb[@]}"} claude -p \
  "Follow tasks/jobs/_rules.md and $spec. Do the whole job, then give the final report." \
  --model "$model" --max-budget-usd "$budget" --permission-mode acceptEdits --output-format json \
  --allowedTools "${tools[@]}" \
  --disallowedTools "${deny[@]}" \
  > "$out" || true

if [ "$(manifest_hash)" != "$before_manifest" ]; then echo "STOP: $job changed src-tauri/Cargo.toml or package.json (only the runner may)" >&2; git diff --stat -- src-tauri/Cargo.toml package.json >&2; exit 6; fi

python3 - "$out" "$job" "$ledger" ".klin/reports/$job.txt" <<'PY'
import json, sys, datetime
out, job, ledger, report = sys.argv[1:5]
raw = open(out).read()
try:
    r = json.loads(raw)
except Exception:
    print(raw[-4000:]); print("!! could not parse the JSON output"); sys.exit(0)
if isinstance(r, list):  # some versions print an array of events: take the final result event
    r = next((e for e in reversed(r) if isinstance(e, dict) and "result" in e), {})
cost = r.get("total_cost_usd") or r.get("cost_usd") or 0
text = r.get("result") or ""
open(report, "w").write(text)
open(ledger, "a").write(f"{datetime.datetime.now():%Y-%m-%d %H:%M},{job},{cost:.4f}\n")
print(text)
print(f"\n== {job}: cost {cost:.2f} USD, turns {r.get('num_turns')}, error={r.get('is_error')}")
sys.exit(7 if r.get("is_error") else 0)  # a failed job must stop `run.sh plan && chain.sh`
PY
