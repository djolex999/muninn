Budget: 8
Model: opus

# Review D: independent second review and triage, against the user's rules
Follow tasks/jobs/_review.md (method) and tasks/jobs/_user-rules.md (the user's rules). Report: `tasks/reviews/reviewd.md`. You are a DIFFERENT model from the three first reviewers on purpose: do not defer to them.

Do, in this order:
1. **Status block.** For reviewa, reviewb, reviewc: read `tasks/reviews/<name>.md`; report each as `completed` (a verdict and a findings table exist), `failed`, or `not_run` (missing or empty). An empty or truncated report is never a clean pass.
2. **Triage every finding** in those three reports. For each: re-trace it in the CURRENT code (it may be wrong or already fixed) and write: `verified: CONFIRMED | PARTLY | NOT REPRODUCED`, your own severity, and `PROPOSE_FIX` or `CONTEST` with ONE line of reasoning. Merge duplicates across reports. Do not edit anything.
3. **Your own pass against the user's rules** over the whole repo (src, src-tauri/src, Cargo.toml, package.json, scripts, tasks/jobs): `any` in TypeScript, default exports, barrel index files, blanket try/catch or swallowed errors, `console.log`/`println!`/`eprintln!` used as error handling, any secret or key in a tracked file, `.env` edits, dependencies not on the approved list (compare Cargo.toml and package.json with the list), unverified claims in job reports, and refactors or changes outside a job's scope (compare each `feat(...)` commit's changed files with its spec). Also check that tsconfig is strict and `scripts/check.sh` still runs clippy with `-D warnings` and tsc.
4. **Fix plan.** An ordered list of proposed fixes (HIGH and certain first), grouped into batches small enough for one headless job each, each with the files it would touch. The user approves before anything is edited.
5. **Accepted trade-offs.** List what you would leave alone and why (the user's rule: one re-review, then list the rest).

Report format: a verdict paragraph, the status block, the triage table (id, source, verified, severity, PROPOSE_FIX/CONTEST, one-line reason), the rules-violations table (file:line, rule, evidence), the fix plan, the accepted trade-offs, and "What I could not check". Under 300 lines.
