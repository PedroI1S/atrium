# M1-63 handoff: M1 gate round 3, `file:` URIs and `$HOME` forms in MCP arguments (Neon r3 finding 4)

Worker: Claude Opus 5.5 · Branch `agent/opus/M1-63-gate-r3-mcp-uris` (from `dev` @ `294eb04`) · Status: **done, finding 4 and its related `$HOME` gap**

## Commits

| What | Commit |
|---|---|
| Fix, tests and this handoff | the `M1-63: …` commit on this branch |

## Tests first

The new rows are in `crates/atrium-core/tests/m1_gate_r3_mcp.rs` (6 tests). I wrote them first and ran them on `294eb04`'s `src/` (`git stash` of `src/` only):
- 4 tests failed, with 590 failing rows. Every finding row was Allow under FullAccess, Home + Any (MCP) and Home + an Allow rule on the MCP tool. Under Home with no rules it was a rememberable Ask.
- 2 tests passed, as they should before and after. They hold only controls: ordinary `file:` URIs and text, and the `~/…` forms with a space, which M1-60 already resolved.

All 6 pass now. No existing expectation was changed.

| Test | Rows |
|---|---|
| `f4_file_uris_in_mcp_arguments_are_paths` | The review's six URIs, as `{"uri"}` and nested `{"resources": [{"uri"}]}`, from a project thread and a Home thread, in all four settings. Expected: HardDeny `credential-read` or `atrium-self`. That includes `Application%20Support` and a raw space. Also covered: `localhost`, `FILE:`, `%2e%73%73%68`, `%2F`, `\`, leading and trailing whitespace with `?…#…`, a tab inside the path, `file://~/…` (also encoded), links (`my%20link`, `my db`, `proj/sub/link`), `file://$HOME/…`, and the relative readings `file:sub/link` and `file://sub/link`. |
| `f4_undecodable_file_uris_are_unread` | `%zz`, a trailing `%`, `%2`, `%00`, `%ff`, and a raw space with `%zz` give a non-rememberable, non-Exhausted Ask in every setting. `~/.ssh/id_rsa%zz` is held. |
| `f4_ordinary_file_uris_stay_allowed` | These stay Allow: project files (with spaces, encoded or not, with a query or fragment), a new file, `FILE://localhost`, an `https:` URL containing `file:`, prose that mentions a `file:` URI, `file: notes and more`, `file:notes.txt`, and `file:~5 minutes`. |
| `f4_home_variable_forms_are_expanded` | The review's `$HOME/Library/Application Support/Atrium/atrium.db`, its `${HOME}` form, the data folder, and `$HOME/my link` / `${HOME}/my db` (links with spaces) are HardDeny. `$HOME/proj/sub/link` and `${HOME}/proj/sub/link` are HardDeny too: no space, but a link that `dev`'s lexical pass missed (Allow on `294eb04`). `${HOME:-/x}/…` and `${HOME%/}/…` are Unread. Each runs as `{"path"}` and in an array, from both threads, in all four settings. |
| `f4_tilde_forms_and_home_controls` | Controls: `~/Library/Application Support/…` and `~/my link` stay HardDeny. `$HOME/proj/notes.txt`, `$HOME/proj/my notes.txt`, `${HOME}/proj/new dir/new file.txt`, `$HOME is where the heart is`, `$HOMEDIR/.ssh/id_rsa` (another variable) and `$5/month, billed yearly` stay Allow. |
| `f4_many_file_uris_are_capped` | A protected URI before or after 100 other URIs is HardDeny (Allow on `294eb04`). 600 distinct URIs, with or without a protected one first, are held, never Allow (Allow on `294eb04`). Controls: 200 repeated URIs and 40 distinct ones stay Allow, a path-like `~/.ssh/id_rsa` before 600 URIs stays HardDeny, and 600 `$HOME/n {i}.txt` values are held. |

## What changed

**`evaluate.rs`, `evaluate_mcp`: a new tier 0b** (`mcp_derived_paths`). It runs after tier 0 and tier 0's `dev` pass, and before tiers 1 and 2. Tier 0 and its `dev` pass are unchanged, so 0b never takes their budget or caps, and their verdicts stand. Tier 0b collects:
- **`file:` URIs.** A value that starts with `file:` (any case) once leading spaces and control characters are trimmed and tabs and line breaks dropped (`file_url_head`) goes through `file_url_paths`, as for Fetch. Every raw, percent-decoded and `\`-as-`/` reading becomes a value. A reading with a `$HOME` head also adds its expansion. If a URI can't be decoded, the call gets `Unread(UnresolvablePath)` (the first such URI's raw bytes), and the raw spelling is still checked.
- **`$HOME` and `${HOME}` heads, with or without spaces** (`home_var`). `$HOME` followed by the end or a character that can't continue a variable name, or `${HOME}`, expands to the home folder plus the rest. `${HOME` followed by anything else (`${HOME:-…}`, `${HOME%/}`) is Unread. So is a home folder that isn't UTF-8. `$HOMEDIR` and `${HOMEDIR}` are other variables and are not touched. Tiers 0 and 1 still read the value as written, too.
- **`~/…` with whitespace.** These were tier 1 paths (`mcp_candidate` = `Path`). They move here, so `dev` checks them too, and tier 1 skips them through its `seen` set.

Every collected value goes through `McpDerived::push`:
- A value that is empty, has a NUL, or is `mcp_unopenable` (D-232, measured on the value as opened, after decoding and expansion) is dropped.
- A `~` prose head is read as `./…`, as tier 1 does.
- Past `MCP_DERIVED_MAX` (512) values, the call gets `Unread(WalkCapReached(Stats))`, as tiers 1 and 2 do.

Each distinct input value is read once. Text that isn't a `file:` URI and has a NUL or a line break is not a home form (review 2, finding 5).

P2 resolves the 0b values with `AccessMode::ReadWrite` (`resolve_mcp_tier_into`, numbered after tier 0). Then `dev::check_path_values` checks them with `Role::Write`. Tier 1's and tier 2's part numbers shift by 0b's count.

**`dev/mod.rs`: `check_path_values`.** This is `check_path_strings` without `path_like`'s whitespace filter, for values the caller already read as paths. It drops only an empty value or one with a NUL. Both functions share the old body (`check_picked_paths`). Nothing else in `dev/` changed. `check_path_strings` and Fetch behave as before.

**Budget (§8).** Each step is charged before it runs:
- the head checks and text scan: 3× the length;
- the dedupe hash and slot;
- `file_url_paths`'s own charges;
- `MCP_CANDIDATE_PASSES` for a `~/` value;
- the expansion: home + rest, in units and bytes;
- each pushed value: `MCP_DERIVED_VALUE_PASSES` (10) × its length, plus its slot.

If the budget runs out while 0b collects values, the call is Exhausted (a non-rememberable Ask), and nothing from 0b is resolved.

## M1-60 behaviour kept

- Tiers 0, 1 and 2 are unchanged: their order, caps (`MCP_SHAPED_MAX`, `MCP_BARE_NAMES_MAX`), D-232's rule, `~user` and `~` prose handling, and ReadWrite.
- `m1_gate_r2_rules` passes 29/29, and every other suite passes.
- Fetch is untouched.

## Results

All run by me on the final tree, toolchain 1.99.1, `CARGO_TARGET_DIR=/home/rodrigo/.t63-target-dir-x`, `CARGO_BUILD_JOBS=8`:

| Check | Result |
|---|---|
| `cargo test -p atrium-core` | 891 passed, 0 failed, 27 ignored (`m1_gate_r3_mcp` 6/6, `m1_gate_r2_rules` 29/29) |
| Budget tests `m1_gate_bypasses -- r4_f1_f2 r9_f4 r10_f3 r11_f5` | 4/4 pass |
| `cargo fmt --all` | clean |
| `cargo clippy -p atrium-core --all-targets -- -D warnings` | clean |

For the verification task, in fish:
- `env CARGO_TARGET_DIR=/home/rodrigo/.t63-target-dir-x RUSTUP_TOOLCHAIN=1.99.1 CARGO_BUILD_JOBS=8 cargo test -p atrium-core`
- `env CARGO_TARGET_DIR=/home/rodrigo/.t63-target-dir-x RUSTUP_TOOLCHAIN=1.99.1 CARGO_BUILD_JOBS=8 cargo test -p atrium-core --test m1_gate_bypasses -- r4_f1_f2 r9_f4 r10_f3 r11_f5`

I never built in or cleaned `/home/rodrigo/atrium/target`.

## Gotchas and open points

- **Padding before a protected URI can end in an Exhausted Ask, not a HardDeny.** Tier 0 resolves every path-like value as written, including each `file:` URI (`proj/file:/…`). That is `883f5da`'s set, kept by the M1-60 rules. P2 charges about 13 KB of allocation budget per path, so around 600 path-like values leave too little budget for 0b. `[protected URI, 600 other URIs]` is then an Exhausted Ask: never Allow, never rememberable. With 100 other URIs it is a HardDeny. The same holds today for tier 1 after a large tier 0. The tests pin it as `Held`. Making 0b robust to this would mean dropping `file:` URIs from tier 0's literal reading, which changes `883f5da`'s set. I didn't do that without a decision.
- For the same reason, `MCP_DERIVED_MAX` is hard to reach through `file:` URIs alone (tier 0 spends the budget first). It caps `$HOME` and `~/` values with spaces, which tier 0 doesn't read.
- Ordinary text that starts with `file:` and contains a malformed `%` escape (`file: 100% done`) now asks (Unread), as a `file:` Fetch does. Text that merely mentions a `file:` URI, and `file:` text without `%`, stays Allow.
- 1,000 repeated path-like values were already an Exhausted Ask on `294eb04`: tier 0 doesn't deduplicate. That is unchanged, so the repeated-URI control uses 200.
- `dev/mod.rs` is shared with M1-62. My change is limited to `check_path_strings` and a new `check_path_values` next to it at the end of the file.
- All edits used the Edit/Write tools. No heredocs, `sed -i` or `python3 -c`.

## Round 2

This round fixes Codex Sol's round 1 review (`docs/agents/reviews/M1-63-gate-r3-mcp-uris-round1.md`, request changes: 1 blocker) by implementing D-236. Every edit used the Edit/Write tools.

**Tests first.** Two new tests in `m1_gate_r3_mcp.rs`:
- `r2_f1_other_uri_schemes_are_unread` failed on `558e916`'s `src/`: 168 rows got Allow. It passes now.
- `r2_f1_network_uris_and_prose_stay_allowed` holds controls only, so it passes before and after.

No existing expectation was changed.

| Test | Rows |
|---|---|
| `r2_f1_other_uri_schemes_are_unread` | Each value runs as `{"uri"}` and nested, from a project thread and a Home thread, in all four settings. Expected: a non-rememberable, non-Exhausted Ask. Values: `vscode-file://vscode-app<home>/.ssh/id_rsa`; the same to `Application%20Support/Atrium/atrium.db` and `.local/share/atrium/atrium.db`; `vscode-resource:<home>/.ssh/id_rsa`; `vscode-resource://file<home>/…/atrium.db`; `vscode-resource:/…/Application Support/…/atrium.db`; `x-foo:/<home>/.ssh/id_rsa`; `x-foo:/notes.txt`; `VSCODE-FILE://…`; a leading space and a trailing newline; a tab inside the scheme; `jar:file:<home>/.ssh/id_rsa!/x`; `git+ssh://host/repo.git`; `s3://bucket/key`. |
| `r2_f1_network_uris_and_prose_stay_allowed` | These stay Allow under FullAccess and both Allow rules: `https://example.com/a`, `HTTPS://…`, `http://localhost:8080/x/y`, `ws://…`, `wss://…`, `note: see a/b`, `note:see a/b`, `todo: fix src/foo bar`. |

**What changed** (`evaluate.rs`): `file_url_head` is replaced by `uri_head`, which reads the value where `file:` was already looked for. That means after leading spaces and control characters, with tabs and line breaks skipped, and matching in any case. It returns:
- `File` for `file:`, decoded as before.
- `Network` for `http`, `https`, `ws` or `wss` followed by `/`. These get no path check.
- `Other` for any other RFC 3986 scheme followed by `/`. Tier 0b records `Unread(UnresolvablePath)` with the value's bytes (the first such value), and the call asks in every setting.
- `None` otherwise. Prose such as `note: see a/b` has no `/` after the colon.

The pass is single, with no allocation. Tier 0 and tier 1 still read every value as written.

**One reading beyond D-236's letter:** a scheme followed by another scheme head (`jar:file:…`) is also `Other`. D-236 names `jar:` as a scheme that should ask, but `jar:file:/…` has no `/` right after `jar:`. So a chain counts as a URI when a later scheme in it is `file:` or is followed by `/`. Prose like `note:todo: x` still has no URI head.

**Accepted cost (D-236):**
- Ordinary MCP values with other schemes now ask, for example `s3://…`, `git+ssh://…` and `mailto:/…`.
- Windows drive paths written `C:/…` read as scheme `C` and ask too.

**Round 2 results** (same toolchain and target dir):

| Check | Result |
|---|---|
| `cargo test -p atrium-core` | 893 passed, 0 failed, 27 ignored (`m1_gate_r3_mcp` 8/8, `m1_gate_r2_rules` 29/29) |
| Budget tests `r4_f1_f2 r9_f4 r10_f3 r11_f5` | 4/4 pass |
| `cargo fmt --all`; `cargo clippy -p atrium-core --all-targets -- -D warnings` | clean |

## Round 3

This round fixes Codex Sol's round 2 review (`docs/agents/reviews/M1-63-gate-r3-mcp-uris-round2.md`, request changes: 1 blocker): scheme heads with percent-encoded characters (`%66ile:`, `fi%6ce:`, `vscode%2dfile:`) skipped D-236's check. Every edit used the Edit/Write tools.

**Tests first.** Two new tests in `m1_gate_r3_mcp.rs`:
- `r3_f1_encoded_scheme_heads_are_classified` failed on `215ed20`'s `src/`: all 13 values, 180 rows, got Allow or a plain Ask. It passes now.
- `r3_f1_percent_prose_stays_allowed` holds controls only, so it passes before and after.

No existing expectation was changed.

| Test | Rows |
|---|---|
| `r3_f1_encoded_scheme_heads_are_classified` | Each value runs as `{"uri"}` and nested, from a project thread and a Home thread, in all four settings. **HardDeny:** the review's `%66ile://<home>/.ssh/id_rsa` and `fi%6ce://…/atrium.db`, plus `%46%49%4C%45://…/Application%20Support/…/atrium.db`, `file%3A//…/.ssh/id_rsa`, `file%3A%2F%2F…/.ssh/authorized_keys`, and ` %66ile:…/.ssh/id_rsa`. **Non-rememberable Ask:** the review's `vscode%2dfile://vscode-app<home>/.ssh/id_rsa`, plus `x-%66oo:/…`, `x-foo%3A/…`, `vscode%2Dresource:/notes.txt`, and the undecodable or doubly encoded `%00ile://…`, `fi%ffle://…` and `%2566ile://…`. |
| `r3_f1_percent_prose_stays_allowed` | These stay Allow under FullAccess and both Allow rules: `100% done, see a/b`, `100% done: see a/b`, `50%off: a/b`, `%zz: a/b`, `a%20b/c`, `%68ttps://example.com/a` (decodes to `https`, so no path check), and `note%3A see a/b`. |

**What changed** (`evaluate.rs`, new `encoded_uri_head` and `encoded_scheme_shape`). When `uri_head` finds no URI head on the raw value, the value's head is decoded once. The head is the text up to the first `/`, and the `/` that ends it is kept, so the decoded head classifies as the raw one would. Then:
- A decoded `file:` head gives the value with its head decoded. That value goes through `file_url_paths` and is checked as a `file:` URI: P2 with ReadWrite, then `dev`, with HardDeny on a protected path.
- A decoded network scheme gets no path check. Any other decoded scheme is Unread (D-236).
- A head that can't be decoded (a malformed escape, `%00`, not UTF-8), or that still has `%` once decoded, is Unread only when its raw form could be a scheme head. That means a letter or a `%XX` escape, then letters, digits, `+`, `-`, `.` or `%XX` escapes, up to a `:` or `%3A`. So prose with `%` (`100% done`) doesn't ask.

Only the head is decoded. Its passes (`ENCODED_HEAD_PASSES`, 8) and copies (3× the head) are charged first. The `/` search is charged for every value that reaches this step.

**Round 3 results** (same toolchain and target dir):

| Check | Result |
|---|---|
| `cargo test -p atrium-core` | 895 passed, 0 failed, 27 ignored (`m1_gate_r3_mcp` 10/10, `m1_gate_r2_rules` 29/29) |
| Budget tests `r4_f1_f2 r9_f4 r10_f3 r11_f5` | 4/4 pass |
| `cargo fmt --all`; `cargo clippy -p atrium-core --all-targets -- -D warnings` | clean |
