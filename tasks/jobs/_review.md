# Method for every review job (read-only)

You review code written by earlier headless jobs. You change NO code. You write ONE report to `tasks/reviews/<job>.md` (the only place you may write). You cannot run builds or tests: read the code and trace paths.

Read first: CLAUDE.md, BRIEF.md, BRIEF2.md, meet.py (reference behaviour), tasks/jobs/_rules.md (the spec decisions), tasks/lessons.md, .klin/reports/*.txt (what each job said it did and did NOT verify), then your area (list files with Glob; read them fully, do not skim).

Look for, in this order of importance:
1. Data loss or corruption of the user's notes and audio (overwrites, non-atomic writes, wrong paths, deleting audio too early, write-back that changes other bytes).
2. Wrong behaviour against the spec: SYSTEM_PROMPT verbatim; note contract frontmatter (BRIEF2 section 0); `delete_audio_after_note` default false; merge/gap rules from meet.py; Europe/Belgrade times; action line format.
3. Concurrency and lifetime bugs, `unsafe` blocks, panics reachable from user input, blocking calls on the main thread, resource leaks.
4. Security: API key handling (never logged, never in a file in the repo, Keychain only), path traversal or injection from note titles / file names / URLs / AppleScript, anything sent off the machine in Ollama mode.
5. Tests that cannot fail (assert nothing, mock the thing under test) and important paths with no test.
Skip style and naming nits.

For each finding: id (A1, A2 ...), severity HIGH/MED/LOW, `file:line`, what is wrong (one or two sentences), the concrete failure scenario (inputs and outcome), confidence (CERTAIN = you traced it end to end, LIKELY, or GUESS) and a suggested fix in one or two sentences. Do not report anything you did not trace; say GUESS if you must mention it.

Report format: a one-paragraph verdict first, then the findings table sorted by severity, then "What I could not check". Keep it under 250 lines. Do NOT classify findings as fix or contest; the user decides.
