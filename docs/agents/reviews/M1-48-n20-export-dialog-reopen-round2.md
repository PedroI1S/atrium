# M1-48-n20-export-dialog-reopen: review round 2

Reviewer: Codex GPT-6.1 Sol `high`, read-only, at `db5e5ec`. Round 3 (a success toast naming the taken file, asked by rodrigo after his KDE retest) follows, and gets its own short review.

## Verdict

**approve** — reviewed `git diff dev...HEAD` at `db5e5ec`. No files modified.

## Findings

None. All three round-1 findings are closed; no new findings.

- The daemon still enforces exclusive creation and `0600`; free-name suggestions cannot authorize replacement.
- Plain Cancel stays silent, notifications follow dialog closure, and `MAX_ASKS` remains five.
- Folder selection errors instead of falling back to cwd. The GTK `false` check is safe for valid local paths: GTK stores a successfully accepted folder and forwards it to the portal. [GTK implementation](https://github.com/GNOME/gtk/blob/3.24.52/gtk/gtkfilechoosernative.c#L634), [portal forwarding](https://github.com/GNOME/gtk/blob/3.24.52/gtk/gtkfilechoosernativeportal.c#L362).
- `free_save_name` validates arguments, handles collisions and probe failures, and performs metadata reads without writes.
- The macOS NSURL constructor and `setDirectoryURL` calls match the cached objc2 0.3.2 APIs and enabled features.

## Test gaps

The tests cover the brief’s scenarios and round-1 regressions. Remaining verification is the planned round-2 Linux suite, rodrigo’s KDE portal check, and macOS compilation/manual validation. I did not rerun suites.
