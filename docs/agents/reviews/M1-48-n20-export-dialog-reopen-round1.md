# M1-48-n20-export-dialog-reopen: review round 1

Reviewer: Codex GPT-6.1 Sol `high`, read-only, at `a30a876`. Orchestrator verification on Linux: green (fmt, clippy, workspace, typecheck, vitest 379/379, build).

## Verdict

**Rework.** Three minor findings remain; D-120 requires no open findings. No files were modified.

## Findings

1. **Minor — `free_save_name` accepts traversal and absolute filenames.**  
   [save.rs:140](/home/rodrigo/atrium-wt/M1-48-n20-export-dialog-reopen/app/src-tauri/src/save.rs:140) passes unchecked arguments into `folder.join(name)`. For example, `name="../Cargo.toml"` probes outside `folder`; an absolute name replaces `folder` entirely. The command can return a path instead of a basename.  
   **Fix:** require an existing absolute directory and exactly one normal filename component; reject separators, absolute names, `.`, `..`, empty names and NULs before probing. The command currently performs metadata reads only, with no follow-on writes.

2. **Minor — the suggested name can still be taken.**  
   [save.rs:110](/home/rodrigo/atrium-wt/M1-48-n20-export-dialog-reopen/app/src-tauri/src/save.rs:110) returns the original occupied name when enumeration fails. A concrete case is an existing filename consisting of 252 ASCII characters plus `.md`: it fits Linux’s 255-byte component limit, but every numbered candidate exceeds it. All probes fail with `ENAMETOOLONG`, then the dialog reopens with the refused name. Exhausting `(2)` through `(10000)` produces the same result.  
   **Fix:** shorten long stems while preserving the extension and suffix, distinguish filesystem errors from collisions, and propagate search failure instead of returning an occupied name. Update the [TypeScript fallback](/home/rodrigo/atrium-wt/M1-48-n20-export-dialog-reopen/app/src/chat/thread-actions.ts:138) accordingly.

3. **Minor — an unavailable home folder restores the cwd fallback.**  
   [save.rs:136](/home/rodrigo/atrium-wt/M1-48-n20-export-dialog-reopen/app/src-tauri/src/save.rs:136) returns `None` when neither supplied folder nor home exists. Consequently, [save.rs:228](/home/rodrigo/atrium-wt/M1-48-n20-export-dialog-reopen/app/src-tauri/src/save.rs:228) skips `set_current_folder`, permitting the original GTK cwd behavior—for example, with `HOME` pointing to a removed directory.  
   **Fix:** select another verified absolute fallback or return an error before opening the dialog without an explicit folder.

The daemon still enforces exclusive creation, rejects existing files and symlinks, and creates mode `0600` files. Plain Cancel remains silent; `MAX_ASKS` remains five; notifications follow dialog closure.

## Test gaps

- Add regression tests for invalid command arguments, long filenames, search exhaustion, and unavailable home folders. The current unavailable-home test explicitly expects `None`, preserving finding 3.
- The ordinary brief scenarios are covered across the TypeScript seams and Rust filesystem tests.
- macOS remains uncompiled. The new NSURL constructor and `setDirectoryURL` calls match the cached objc2 0.3.2 signatures; [the setter’s published API agrees](https://docs.rs/objc2-app-kit/latest/objc2_app_kit/struct.NSSavePanel.html#method.setDirectoryURL).
- KDE portal behavior remains pending rodrigo’s manual check. I relied on the reported green Linux verification; I did not rerun suites.
