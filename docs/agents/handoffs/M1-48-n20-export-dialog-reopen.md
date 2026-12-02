# M1-48 handoff: the export dialog reopens where the user was, and says why (N20)

Worker: Claude Sonnet 5.5 · Branch `agent/sonnet/M1-48-n20-export-dialog-reopen`

I ran only `cargo fmt --all` and `cargo check --workspace --tests` (clean, no warnings, Linux). I ran no tests, no `pnpm`, no app (D-123). The TypeScript was checked by reading against the existing types and `tsconfig` (`strict`, `noUncheckedIndexedAccess`).

## What changed

### Both platforms (Rust, `app/src-tauri/src/save.rs`, `lib.rs`)
- `ask_save_path(title, name, folder?)` takes an optional starting folder. `start_folder` uses it when it is an existing absolute folder, otherwise the home folder, otherwise `None` (the platform's own default). It never falls back to the process's working directory.
- `SavePick` has two new fields, `folder` and `name` (both `Option<String>`, from the picked path), next to `path` and `exists`.
- New command `free_save_name(folder, name)`, registered in `invoke_handler` next to `ask_save_path` (a small addition in `lib.rs`; the brief's "its own seam" needed a way to ask the filesystem). It calls `free_name`:
  - `name` itself when nothing is at it;
  - otherwise `stem (2).ext`, `stem (3).ext`, … (the first free number; the extension is kept);
  - an existing ` (n)` on the stem is replaced, not stacked (`a (2).md` → `a (3).md`);
  - "taken" means anything at the path, a dangling symlink included: only "not found" is free. That matches the daemon's `create_new`.
  - It stops after 10 000 tries and returns `name` (the pick is still refused by the app and the daemon).

### Linux (`run_dialog`, `gtk::FileChooserNative`)
- `dialog.set_current_folder(folder)` is called before `set_current_name`, when a start folder exists. Checked in the gtk 0.18.2 source: `set_current_folder(&self, impl AsRef<Path>) -> bool`. Compiled here.

### macOS (`run_dialog`, `NSSavePanel`)
- When a start folder exists: `NSURL::fileURLWithPath_isDirectory(&NSString, true)`, then `panel.setDirectoryURL(Some(&url))`, before `setNameFieldStringValue`.
- **Not compiled.** Read against objc2-app-kit 0.3.2 (`setDirectoryURL: Option<&NSURL>`, no extra feature beyond `NSSavePanel`, which already turns on `objc2-foundation/NSURL`) and objc2-foundation 0.3.2 (`fileURLWithPath_isDirectory(path: &NSString, is_dir: bool) -> Retained<NSURL>`, needs `NSString`, already on). `Cargo.toml` is unchanged. The first thing Pedro's Mac build should do is `cargo check -p atrium-app` there. The macOS `SAVE_MESSAGE` line is unchanged.

### The app (TypeScript)
- `app/src/platform.ts`: `SavePick` gains `folder` and `name`. `askSavePath(title, name, folder = null)` passes `folder`. New `freeSaveName(folder, name)` calls `free_save_name`. In harness runs (`setSaveDirOverride`) the dialog is still bypassed (`folder` is the override folder) and `freeSaveName` returns `name`.
- `app/src/chat/thread-actions.ts`:
  - `pickNewPath(dialog, title, name, folder, notify)` now takes a `SaveDialog` (`ask` and `freeName`, both injectable) and returns the `SavePick` (not just the path).
  - After a taken pick it reopens in **that pick's folder**, suggesting `freeName(folder, pick.name)`, with the title `…: pick a new name` kept. If `freeName` throws, or the pick has no folder, the previous name is used.
  - **No toast while a dialog is open.** `notify(NOT_EXPORTED_TEXT)` ("Nothing was exported: that file already exists.") is called only after the last dialog has closed, and only when the user cancelled after a refusal or `MAX_ASKS` (5) was used up. A cancel at the first dialog is silent. After a refusal followed by a save, nothing is said from here; `exportThread`'s own "Exported … to …" toast is the answer.
  - `exportThread` remembers the folder of the last **successful** export (`lastExportFolder`, in memory, this app session) and starts the next dialog there. The first one starts in the home folder (the Rust side).
  - `EXISTS_TEXT` and `exportFailureText` are unchanged: a daemon refusal after the dialog (a file that appeared in between) still shows the old text, which the m1 demo's step 9b checks.
- `app/src/m1-demo.ts`: **not changed.** Step 9b still sees `Couldn't export the chat: ${EXISTS_TEXT}`, because the demo's bypass returns `exists: false` and the daemon is what refuses the second export.

## Tests added

Rust (`save.rs`, temp folders only):
- `a_save_pick_carries_its_folder_and_name`: the fields, the JSON keys `folder`/`name`, and `null` for a bare path.
- `a_free_name_is_kept_as_it_is`
- `a_taken_name_gets_the_next_number_and_keeps_its_extension`: `(2)`, `(3)`, the first gap, no stacking.
- `free_names_handle_odd_names`: no extension, dotfile, `a.tar.gz`, a name that is only `(2).md`, non-ASCII.
- `a_folder_or_a_dangling_link_counts_as_taken` (the symlink half is `cfg(unix)`).
- `free_save_name_is_free_name_for_a_folder_string`
- `the_dialog_starts_in_the_given_folder_else_home_never_the_working_directory`: given folder, no/missing/relative/file/empty folder → home, nothing → `None`.

The existing `a_save_pick_says_whether_something_is_already_there` still applies, unchanged.

TypeScript (`app/src/chat/thread-actions.test.ts`, the old "export never over an existing file" block rewritten on a scripted `SaveDialog`):
- starts in the given folder with the suggested name, and says nothing on success;
- asks with `folder = null` when there is no last folder;
- a taken pick reopens in the refused pick's folder with the free name and the `pick a new name` title, and no note after the final save;
- repeated refusals: each suggestion comes from the refused pick's folder and name, so taken names are skipped (the Rust tests cover the skipping itself);
- falls back to the picked name when `freeName` throws, and when the pick has no folder;
- cancel after a refusal: the note comes only after the last dialog has closed (event order checked);
- cancel at the first dialog is silent;
- `MAX_ASKS`: 10 taken picks → 5 dialogs, one note;
- `exportFailureText` unchanged.

## For the verification task
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --no-fail-fast` (the `save::tests` module).
- In `app/`: `pnpm typecheck`, `pnpm test` (`src/chat/thread-actions.test.ts`), `pnpm build`; the m1 demo should still be 27/27.
- Watch the replace callback in the test's default `freeName` fake (`name.replace(/( \(\d+\))?\.md$/, …)`) under the typechecker.

## rodrigo's manual re-check (Linux, KDE)
Run on the host; fish syntax.

1. In `~/Downloads` keep a file `teste manual.md` and note its mtime: `stat -c '%y' ~/Downloads/teste\ manual.md`.
2. `cd ~/atrium/app; pnpm tauri dev` (any cwd is fine now: the dialog must not open in `app/src-tauri`).
3. Open a chat, thread menu, Export as Markdown.
   - **Expected:** the first dialog opens in your **home folder** (nothing was exported yet in this session), not `app/src-tauri`.
4. Go to `~/Downloads`, pick `teste manual.md`, Save.
   - **Expected:** no export; the dialog reopens **in `~/Downloads`**, the name field says `teste manual (2).md`, and the title ends with `: pick a new name` (if KDE shows the title).
5. Press Cancel.
   - **Expected:** after the dialog closes, the toast "Nothing was exported: that file already exists." appears. `teste manual.md` has the same mtime as before.
6. Repeat 3 and 4, then Save with the suggested name.
   - **Expected:** the toast "Exported … to ~/Downloads/teste manual (2).md"; the file is mode `0600` (`stat -c '%a' ~/Downloads/teste\ manual\ \(2\).md`); no "exists" text.
7. Export again.
   - **Expected:** the dialog opens in `~/Downloads` (the last successful export's folder).
8. Also repeat the plain Cancel and plain Save checks from D-140.

Pedro's Mac (once): `cargo check -p atrium-app`, then repeat steps 3–7 with the save panel. It should open in the home folder (or the last export's folder), and reopen in the refused folder with the `(2)` name and the "never replaces a file" message.

## Not done / notes
- macOS compile, as above.
- The folder is remembered only in memory (not in the settings file): the first export of each app session starts in the home folder. The brief said "this app session".
- On KDE the portal may ignore `set_current_folder` in odd cases (the file chooser portal takes the folder from the request); I could only check that the call compiles. Step 4 is the test of that. If the folder is ignored, the fallback is to pass the folder inside the suggested name's path (`set_filename` with a full path); I didn't do it, since the brief asked for `set_current_folder`.

## Round 2 (Codex review round 1: three minor findings)

Again only `cargo fmt --all` and `cargo check --workspace --tests` (clean, Linux). No tests, no `pnpm`. Where this section differs from round 1 above, this section wins.

### 1. `free_save_name` validates its arguments
- `free_name` now returns `Result<String, String>`, and `free_save_name` (the Tauri command) returns it, so the webview gets a rejected promise on bad input.
- Before any probe it requires:
  - `folder`: absolute, and an existing directory;
  - `name`: exactly one normal path component equal to the whole name. Empty, `.`, `..`, anything with `/` or NUL, `./x`, `x/`, and absolute names are refused.
- Tests: `free_name_refuses_arguments_that_are_not_a_folder_and_one_plain_file_name` (including `../outer.md` where the target exists, and an absolute name), plus a relative folder in `free_save_name_is_free_name_for_a_folder_string`.

### 2. A suggested name is never a taken one
- Each candidate is `stem (N).ext`, with the stem cut (on a character boundary) so the whole name is at most 255 bytes. The extension and the ` (N)` suffix are kept. A 252-character name plus `.md` now gets `aaa… (2).md`.
- `is_taken` returns `Result`: only "not found" is free; any other error from `symlink_metadata` (for example `ENAMETOOLONG`) is an `Err`, never "free" and never silently "taken".
- It returns `Err` instead of the occupied name when:
  - the numbers run out (the limit is a parameter of the private `free_name_up_to`, 10 000 in `free_name`);
  - nothing is left of the stem, or the suffix alone doesn't fit;
  - a probe fails.
- TypeScript (`thread-actions.ts`): `suggestFreeName` returns `null` when `freeName` rejects, or the refused pick has no folder or name. Then `pickNewPath` does **not** reopen the dialog (no taken name is ever suggested): it notifies `NO_FREE_NAME_TEXT` ("Nothing was exported: couldn't find a free name in that folder.") after the dialog has closed and returns `null`. This replaces the round 1 fallback to the picked name.
- Tests (Rust): `a_name_at_the_length_limit_still_gets_a_free_name_within_the_limit`, `a_cut_never_splits_a_character`, `no_room_for_a_number_is_a_failure_not_the_taken_name`, `a_probe_that_fails_is_an_error_not_a_free_or_taken_answer`, `running_out_of_numbers_is_a_failure_not_the_taken_name`. The existing free-name tests now unwrap the `Result`.
- Tests (TypeScript): "never reopens with a taken name: with no free name found…", "also ends when the refused pick has no folder or no name…", "ends when the free-name search fails on a later round too". They replace "falls back to the picked name…".

### 3. The dialog never opens without a folder
- `start_folder` returns `Result<PathBuf, String>`: the given folder, else home, else an error ("no folder to open the save dialog in…"). `ask_save_path` propagates it, so the app shows "Couldn't open the save dialog: …" (`exportThread` already catches it). I chose the error, not another fallback (such as the temp folder), so an export never opens somewhere surprising.
- `run_dialog` takes a required `&Path` and returns `Result<Option<String>, String>` on every platform:
  - Linux: if `set_current_folder` returns `false`, it returns an error instead of opening the dialog in the cwd. If KDE or GTK returned `false` for a real folder, exports would fail with that error: step 4 of the manual check would show it.
  - macOS: `setDirectoryURL` is always called; `MainThreadMarker::new()` failing is now an error rather than a silent cancel. **Still not compiled on macOS.** The new code is the same objc2 calls as round 1, plus `Ok(...)` wrapping.
  - Other platforms: `Ok(None)`.
- Tests: `an_unavailable_home_is_an_error_so_the_dialog_never_opens_without_a_folder` (no home, a removed home, a relative home, a file as home, a gone last-export folder with a removed home) replaces the old `None` expectation; `the_dialog_starts_in_the_given_folder_else_home_never_the_working_directory` now unwraps.

### For the verification task
Same commands as round 1: fmt, clippy, `cargo test --workspace --no-fail-fast` (`save::tests`; the long-name tests create 252–255 byte file names in a temp folder), `pnpm typecheck`, `pnpm test`, `pnpm build`, and the m1 demo 27/27.

### Manual check
Unchanged from round 1. Add one case if convenient: `env HOME=/nonexistent pnpm tauri dev`, then Export. Expected: the toast "Couldn't open the save dialog: no folder to open the save dialog in…", and no dialog.

## Round 3 (rodrigo's manual retest on Linux/KDE: no visible warning)

TypeScript only; `cargo fmt --all` and `cargo check --workspace --tests` not needed for it, and nothing in Rust changed. No tests or `pnpm` run (D-123).

- KDE's portal doesn't show the dialog title, and a successful export after a taken pick said nothing about it. Now `pickNewPath` returns the saved pick plus `refused`: the **last** refused pick (`{ name, folder }`), or `null` when none was refused.
- New pure `exportedText(bytes, picked)` builds the success toast, and `exportThread` uses it:
  - no refusal: unchanged, `Exported 4 KB to <path>` (so the m1 demo's step 9 checks still match);
  - after a refusal, when the refused pick was in the folder it was finally saved in: `Exported 4 KB to /home/me/Downloads/teste manual (2).md. “teste manual.md” was already in that folder.`;
  - saved in another folder, or the refused folder is unknown: `… “a.md” was already taken.`
  I kept the size and the full path from the old toast, and used the app's curly quotes, so the wording differs a little from the example in the message (`Exported as "…": a "…" was already in that folder.`). Say if you want that exact form.
- Cancel after a refusal still notifies `NOT_EXPORTED_TEXT`; no free name still notifies `NO_FREE_NAME_TEXT`; neither changed.
- Tests (`thread-actions.test.ts`): "hands back the last refused pick with the saved one, and none when nothing was refused" (two refusals → the second name), "says on success that a name was taken, using the last refused name; an export with no refusal keeps today's text" (all three wordings). The existing tests now expect `refused` on the result (`null` when nothing was refused; the refused pick in the reopen test).
- Manual check: repeat step 4–6 of the round 1 steps. At step 6 the toast should now read `Exported … to ~/Downloads/teste manual (2).md. “teste manual.md” was already in that folder.`
