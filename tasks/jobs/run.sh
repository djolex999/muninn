#!/usr/bin/env bash
# Run one headless job on the API key. Usage: tasks/jobs/run.sh <job>   (job = tasks/jobs/<job>.md)
# - reads ~/.anthropic-api-key at run time (never stored in the repo)
# - reads `Budget:`, `Allow:` and `Needs:` lines from the job file header
# - keeps a running total in .klin/tmp/jobs-cost.csv and refuses to start past JOBS_TOTAL_CAP (default 90 USD)
set -euo pipefail
cd "$(dirname "$0")/../.."
job="${1:?usage: tasks/jobs/run.sh <job>}"
spec="tasks/jobs/$job.md"
[ -f "$spec" ] || { echo "no such job: $spec" >&2; exit 1; }
[ -s "$HOME/.anthropic-api-key" ] || { echo "missing ~/.anthropic-api-key" >&2; exit 1; }

# The job's shell does not load your zsh config, so set the toolchain explicitly.
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if node_bin="$(command -v node)"; then export PATH="$(dirname "$node_bin"):$PATH"; fi
for tool in cargo pnpm node; do
  command -v "$tool" >/dev/null || { echo "missing $tool on PATH" >&2; exit 1; }
done

budget="$(grep -m1 '^Budget:' "$spec" | sed 's/^Budget:[[:space:]]*//')"; budget="${budget:-3}"
while IFS= read -r need; do
  command -v "$need" >/dev/null || { echo "$job needs '$need' (install it first, e.g. brew install $need)" >&2; exit 1; }
done < <(grep '^Needs:' "$spec" | sed 's/^Needs:[[:space:]]*//')
allow=(); while IFS= read -r a; do [ -n "$a" ] && allow+=("$a"); done < <(grep '^Allow:' "$spec" | sed 's/^Allow:[[:space:]]*//')

mkdir -p .klin/tmp .klin/reports
ledger=".klin/tmp/jobs-cost.csv"; cap="${JOBS_TOTAL_CAP:-90}"
spent="$( [ -f "$ledger" ] && awk -F, '{s+=$3} END{printf "%.2f", s+0}' "$ledger" || echo 0 )"
awk -v s="$spent" -v b="$budget" -v c="$cap" 'BEGIN{exit !(s+b>c)}' && { echo "refusing: spent $spent + budget $budget would pass the total cap $cap" >&2; exit 2; }
echo ">> $job: budget $budget USD, spent so far $spent of $cap"

if [ "$job" = "plan" ]; then
  tools=("Read" "Glob" "Grep" "Write(tasks/jobs/**)" "Edit(tasks/jobs/**)" "Bash(ls:*)")
else
  tools=("Read" "Edit" "Write" "Glob" "Grep"
    "Bash(./scripts/check.sh)" "Bash(cargo test:*)" "Bash(cargo check:*)" "Bash(cargo build:*)" "Bash(cargo fetch:*)"
    "Bash(pnpm tsc:*)" "Bash(git status:*)" "Bash(git diff:*)" "Bash(git log:*)" "Bash(ls:*)" "Bash(afinfo:*)")
fi

out=".klin/tmp/job-$job.json"
ANTHROPIC_API_KEY="$(cat "$HOME/.anthropic-api-key")" claude -p \
  "Follow tasks/jobs/_rules.md and $spec. Do the whole job, then give the final report." \
  --model sonnet --max-budget-usd "$budget" --permission-mode acceptEdits --output-format json \
  --allowedTools "${tools[@]}" ${allow[@]+"${allow[@]}"} \
  --disallowedTools "Bash(git commit:*)" "Bash(git push:*)" "Bash(rm:*)" "Bash(brew:*)" "Bash(npm:*)" "Bash(curl:*)" \
  > "$out" || true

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
PY
