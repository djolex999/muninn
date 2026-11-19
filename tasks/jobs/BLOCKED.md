# RESOLVED: m2a first attempt (2026-11-19)

The first m2a run stopped because `cargo` was not on the PATH of the headless shell (`command not found: cargo`). Nothing was changed in the repo.

Fix: `tasks/jobs/run.sh` now puts `~/.cargo/bin`, `/opt/homebrew/bin` and the node directory on PATH and checks that cargo, pnpm and node exist before starting. This file is history: if you are a job reading it, ignore it unless you are blocked again, and then overwrite it with the new blocker.
