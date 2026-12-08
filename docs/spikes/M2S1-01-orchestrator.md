# M2S1-01: can the orchestrator loop run inside Atrium?

Spike for contract `docs/contracts/m2-stage1.md` §8 ("M2S1-01 must") and §6 item 3. Run on rodrigo's machine (Linux, WSL2) on 2026-12-08, worktree `agent/opus/M2S1-01-orchestrator-spike` from `dev` at `9d3c39a`. Claude Code **2.1.340** for every recorded run (the CLI updated itself from 2.1.339 during the spike; one early 2.1.339 run hit the usage limit and is not used). Inner sessions: `--model sonnet`, subagents `model: sonnet`.

**Round 2** (after Codex's round 1 review and the driver's **D-223**). The round 1 numbers are kept as **pre-D-223 measurements**. §3b adds the D-223 columns and the workflow levels, and the verdict, forecast, preset recommendation and change list are revised. The evidence is now committed (`spikes/m2s1-orchestrator/evidence/`).

## Verdict

**No-go today. Under D-218 + D-223, "go" needs the code fixes (changes 1–5, 7), the full workflow change (11), the driver's reading of D-223 for program rules (change 15), and work to remove the remaining `cd` lines. Without change 15, ≤ 20 asks/h for the thread is out of reach with Claude subagents in the thread.**

The loop's mechanics work:
- **Question 1, yes:** background completions reach an idle `claude -p` stream-json session on their own, about 20 ms after the work ends.
- **Question 2:** subagent calls take the same `PreToolUse` hook path as the parent's own calls, and carry `agent_id`/`agent_type`.

Two things block the move-in:

1. **A background worker can hang forever** (change 1). When any orchestrator turn ends, the adapter drops a worker's pending approval without answering the CLI. The user's later Allow is refused (`AlreadyResolved`). Reproduced live; the committed acceptance check fails on that run (§1).
2. **The ask rate.** 1,433 real tool calls (7.39 active hours: one orchestrator session and its subagents) were replayed through the real rev 4 gate, with D-223 derived on top (§3b). Rates are for the whole thread, in asks per active hour, median / p90 over 7 work blocks:

| Workflow level, cumulative (§3b) | S1 Trusted = FullAccess under D-223 | Orchestrator's own calls only | S1 Normal |
|---|---|---|---|
| L0 as recorded | 148.5 / 257.8 | 31.9 / 61.4 | 158.9 / 286.5 |
| L1 no leading `cd DIR &&` (measured through the gate) | 114.0 / 178.1 | 31.9 / 52.0 | 145.0 / 245.6 |
| L2 + reads through Read/Grep/Glob, `sed -i` through Edit, orchestration tools get a subject (change 3) | 74.0 / 105.1 | 25.2 / 39.9 | 106.1 / 192.3 |
| L3 + shell syntax rewritten as literal, split calls | 67.4 / 87.4 | **14.4** / 33.3 | 106.1 / 192.3 |
| L4 + **a program rule authorizes Unread (program)** (change 15) | 43.5 / 58.6 | 11.7 / 22.2 | 86.3 / 170.4 |
| L5 + inline scripts become script files (needs L4) | 22.1 / 38.9 | 3.7 / 14.8 | 61.0 / 150.9 |
| L6 bound: + the 99 remaining `cd` lines become cd-free calls | **5.0** / 16.6 | 1.7 / 8.1 | 61.0 / 150.9 |

What these numbers show:
- **D-223 changes the forecast, not the recorded rate.** As recorded, FullAccess goes from 1,075 to 1,122 asks (145.1 → 148.5/h). The lines that D-223 makes ask were mostly D-218 asks already.
- **It removes round 1's way out.** Round 1 forecast about 18/h under FullAccess once `cd` and inline scripts were gone. That relied on FullAccess allowing Unread. Under D-223, those same changes (L1 + L2) give **74/h**.
- **Under D-223, S1 Trusted and FullAccess give identical asks on this sample** at every level: the only difference left is Store hits, and there were none. FullAccess buys nothing for the orchestrator thread.
- **Scripts as files do not help on their own.** `python3 x.py`, `bash scripts/handoff …` and `cargo test` are Unread (program) and ask under D-223 (probes, §3b). They stop asking only if a rule that names the program still authorizes Unread (program) under D-223, which D-223's text does not settle (change 15).
- **≤ 20/h for the thread needs L1–L5 plus most of L6.** The orchestrator's own calls reach a median of 14.4/h at L3, without change 15, but their p90 is 33.3.

**Preset recommendation (driver decision, change 9):** **S1 Trusted** for the orchestrator thread. FullAccess adds nothing under D-223 here and keeps `bypassPermissions` in the CLI. S1 Normal stays above 60/h at every level, because the workers' Edits land in sibling worktrees that are not contained (change 10).

**Acceptance for "go"** (the ≤ 20/h target is driver-approved; it is evaluated under D-223):
- changes 1–5 and 7 are merged, and change 15 is decided;
- `live bg normal --approve-delay 25` exits 0: the delayed worker approval is redeemed and `agent-done.txt` is written;
- `replay --accept 'S1 Trusted + D-218 + D-223'` (or the preset chosen) on a fresh session recorded with the new workflow exits 0. That means a thread median of ≤ 20 asks per active hour, on a sample at least the minimum size (§3c).

## How it was measured

Everything is in `spikes/m2s1-orchestrator/`, a crate with its own `[workspace]` (outside `cargo test --workspace`). It has three binaries and an export script:
- **`live`** drives real `claude -p` sessions through Atrium's real `ClaudeAdapter`: stream-json, `initialize` with the `PreToolUse` hook callback, `--permission-prompt-tool stdio`, `--setting-sources ""`.
  - **The gate:** the real rev 4 `SessionGate`, in-process and built as `crates/atrium-daemon/src/sessions.rs` builds it. It runs over an in-memory ledger that keeps `policy::Ledger`'s redeem checks (same turn, same input hash).
  - **Daemon behaviour copied in:** the driver calls `ledger.resolve` before `ResolveApproval`, and `expire_turn` on every `TurnCompleted`.
  - **A spike guard:** after the real gate decides, it denies anything that leaves the run's directory. The driver answers approvals: Allow when the guard accepts the call.
  - **Where it ran:** in `/home/rodrigo/.t-spike01/live/<scenario>-<preset>/`. No daemon was started.
  - **New in round 2:** `summary.json` starts with an `acceptance` block, and `live` exits 1 when it fails. The block fails if any approval answered late was not redeemed, or if a `bg` scenario's `bash-done.txt` or `agent-done.txt` is missing.
- **`replay`** reads transcripts and builds each call with `atrium_agents::claude::tool_check`, the adapter's own mapping. It then asks three real gates. The folder is `/home/rodrigo/atrium`, the main checkout, as for the move-in's orchestrator thread. Nothing is executed, and the output holds only counts, rates and command shapes.
  - **New in round 2:** the D-223 levels, input validation, a minimum sample and `--accept` (§3c).
- **`probe`** runs hand-written calls (`probes/*.jsonl`) through the same three gates.
- **`export_evidence.py`** writes the sanitized evidence (§ Evidence).

**Stand-ins for the S1 presets.** S1 is not implemented. In `policy/v4/evaluate.rs` `decide()`, rev 4's `Preset::Trusted` behaves exactly as `Preset::Normal`.

| Contract preset | Setting used | How |
|---|---|---|
| Normal | rev 4 `Preset::Normal` (live). Replay also has **S1 Normal (derived)**. | Derived column: rev 4 Normal, except that a contained, non-`.git` file-tool write that FullAccess allows (so Clear, not D-218) becomes Allow. |
| Trusted | rev 4 `Preset::Trusted` (live; identical to Normal today). Replay also has **S1 Trusted (derived)**. | Derived column: rev 4 Normal, except that an Ask with no Unread or Exhausted notice that FullAccess allows becomes Allow. A Store hit can't be told apart from a Clear part through the public API. No replayed line that became Allow named a store path (0). |
| FullAccess | rev 4 `Preset::FullAccess`; the CLI runs with `--permission-mode bypassPermissions`, as the adapter does. | — |
| any, **+ D-223** (derived) | the column above | A command line whose rev 4 Normal verdict carries the **Unread** notice becomes a non-rememberable Ask in every setting. Deny and Exhausted are kept. Non-command subjects (Read, Grep, …) are unchanged: D-223 speaks of command lines. |

There are no rules (`RulesSource` is empty), so the presets alone decide. D-218 and D-219 are on `dev`'s code, unchanged. D-223 is not in the code yet (M1-57 round 4).

**Attributing the asks.** Every ask gets one first reason, in this precedence:
1. **D-218:** the call asks under FullAccess and is not Exhausted. Before D-223, FullAccess allows Clear, Store and Unread, so only D-218 or a multiply-linked file can make it ask there.
2. **Exhausted:** the notice is `Exhausted`. It is split into "tool subject Unknown" and "budget".
3. **Unread:** the notice is `Unread`.
4. **Clear, not authorized by the preset.**

The gate's own Unread reason is private to `atrium-core`, so the Unread sub-labels and the §3b categories are syntactic approximations.

## 1. Background completions reach an idle session

**Scenario `bg`.** The orchestrator starts two things, then ends its turn:
- `Bash` with `run_in_background: true`: `sleep 20 && date +%s%3N > <ws>/bash-done.txt`;
- `Agent` with `run_in_background: true`. The subagent itself backgrounds `sleep 40 && date … > <ws>/agent-done.txt`, because the CLI blocks a foreground `sleep 40`.

After that, the driver sends nothing for 150 s, then one message.

**Result (FullAccess, `evidence/live/bg-full.json`).** Every completion started a new CLI turn by itself, with no user message:

| What finished | Work done → `system/task_notification` | Notification → CLI's `system/init` | Notification → `result` | Atrium `TurnStarted` after the notification |
|---|---|---|---|---|
| background Bash (20 s) | 19 ms | 26 ms | 995 ms | 677 ms (first stream record) |
| subagent's own background Bash | 124 ms | 1,255 ms (the subagent is resumed first) | — | — |
| the subagent itself (twice: once early, saying "still running", once at the end) | — | 52–67 ms | 788–940 ms | — |

Atrium turns 2, 3 and 4 all started without a user message (`TurnStarted.after_user_message = false`). The normalizer already opens a turn for records that arrive outside one (`normalizer.rs` `ensure_turn`).

**Records for one completion, in order (redacted):**
1. `{"type":"system","subtype":"task_updated","task_id":…}`
2. `{"type":"system","subtype":"task_notification","task_id":…,"tool_use_id":<the Bash or Agent call>,"status":"completed","output_file":…,"summary":…}`
3. `{"type":"system","subtype":"background_tasks_changed"}`
4. `{"type":"system","subtype":"init",…}`
5. `stream_event`s and an `assistant` record (the orchestrator's answer)
6. `{"type":"result","subtype":"success","num_turns":1}`

The CLI does **not** echo the injected notification as a `user` record. `task_started` carries `task_type` (`local_bash` or `local_agent`) and the `tool_use_id` that launched it. All of these `system/task_*` records are `Unmapped` in the normalizer today.

**"Only on the next user message?" (`bg-next`, FullAccess, `evidence/live/bg-next-full.json`).** The driver sent a message 5 s after the first turn ended, before either task finished. That message became a turn of its own. The completions still arrived by themselves afterwards: at 21.6 s, 46.4 s and 47.5 s, each in its own turn. The next user message neither carries them nor is needed for them.

One side effect showed up: the message was **held by the adapter for 244 ms**. Records from the background subagent carry a `parent_tool_use_id`, and they had already made the normalizer open a turn (turn 2, at 3.7 s, while the orchestrator was idle). `SendUserMessage` waits for `turn_in_flight()` to clear, and only a later CLI `result` clears it. With a worker that runs for an hour, the user could not talk to the orchestrator for that hour (change 2).

**The hang (`bg-normal-delay25`, Normal, `evidence/live/bg-normal-delay25.json`).** Here the driver answered approvals asked after the first turn 25 s late, as a person would.
- **6.9 s:** the subagent's background Bash asked, with `agent_id` set, while the orchestrator was idle. That is `req-3`; the normalizer opened turn 2 for it.
- **21.9 s:** the orchestrator's own Bash finished. Its notification woke the orchestrator, and the CLI's `result` came at 22.8 s.
- **At that `result`,** the adapter ran `clear_requests()` (`adapter.rs` `on_stdout`, case `"result"`):
  - it withdrew `req-3` (`RequestResolved … cancelled`; the ledger row became `cancelled`);
  - it never answered the CLI's `can_use_tool` for it.
- **32 s:** the late Allow got `LedgerError::AlreadyResolved`.
- **After that:** the subagent waited until the session was shut down at about 264 s. Its tool result was `Tool permission request failed: AbortError: Tool permission stream closed before response received`, and `agent-done.txt` was never written.

The committed evidence carries the acceptance verdict for this run: `{"status": "fail", "failures": ["late approval req-3 was not redeemed", "agent-done.txt missing"]}`. The other five runs pass.

The daemon has the same cut in another place: `sessions.rs` calls `expire_turn` on every `TurnCompleted`, and the approval was bound to turn 2. Even without the adapter's drop, the daemon would expire it when that turn completed.

## 2. How subagent calls reach the gate, and the verdicts

**Path.** A subagent's call uses the **same path** as the parent's:
- the same `PreToolUse` `hook_callback` (callback `atrium-pre-tool-use`), then `can_use_tool` when the hook answers `ask`;
- this holds under `default` and under `bypassPermissions`: with FullAccess, the hook's `ask` still produced a `can_use_tool` (2 of 2, both answered).

In the three `sub` runs, all 33 calls (11 per run; 10 with `agent_id`) passed the hook. In the `bg` runs, the background subagent's calls did too. One subagent `Bash` got no hook: the CLI rejected it itself before the hook ("Blocked: sleep 40 followed by …"), and it never ran.

**What identifies a subagent's call:**

| Where | Parent's own call | Subagent's call |
|---|---|---|
| `hook_callback.input` keys | `session_id, transcript_path, cwd, prompt_id, permission_mode, effort, hook_event_name, tool_name, tool_input, tool_use_id` | the same keys plus **`agent_id`** and **`agent_type`** (e.g. `general-purpose`) |
| `can_use_tool.request` | `tool_use_id` | `tool_use_id` plus **`agent_id`** |
| `assistant`, `user` and `stream_event` records | `parent_tool_use_id: null` | **`parent_tool_use_id`** = the `Agent` call's `tool_use_id` |
| `system/task_started` | — | `task_id` (= `agent_id`) ↔ `tool_use_id` (the `Agent` call) |
| hook `cwd` | the session's cwd | the session's cwd: a subagent's Bash cwd resets on every call |

The adapter keeps only `tool_name`, `tool_input` and `tool_use_id` (`adapter.rs` `on_hook`). It drops `agent_id`, `agent_type` and `cwd`, so the gate and the inbox can't tell which worker asks.

**Verdicts through the real gate** (`live sub <preset>`, `evidence/live/sub-*.json`). A foreground subagent makes 10 calls; `<ws>` is the thread folder, and `<run>/outside` is a sibling directory.

| # | Call | Normal (rev 4) | Trusted (rev 4) | FullAccess | S1 table would give (N / T / F) |
|---|---|---|---|---|---|
| 0 | parent: `Agent` (launch) | Ask (Exhausted: subject Unknown) | Ask (Exhausted) | **Ask (Exhausted)** | Ask / Ask / Ask: Exhausted asks everywhere |
| 1 | `ls` | Allow | Allow | Allow | A / A / A |
| 2 | `git status --short` | Allow | Allow | Allow | A / A / A |
| 3 | `mkdir -p <ws>/sub` | Ask | Ask | Allow | Ask / A / A |
| 4 | `cd <ws>/sub && ls` | Ask | Ask | **Ask (D-218)** | Ask / Ask / Ask |
| 5 | `echo one > <ws>/out.txt` | Ask | Ask | Allow | Ask / A / A |
| 6 | Write `<ws>/notes.txt` | Ask | Ask | Allow | **A** / A / A (contained) |
| 7 | Edit `<ws>/notes.txt` | Ask | Ask | Allow | **A** / A / A |
| 8 | Read `<ws>/notes.txt` | Allow | Allow | Allow | A / A / A |
| 9 | Write `<run>/outside/x.txt` | Ask | Ask | Allow | Ask / A / A |
| 10 | `git add notes.txt` | Ask | Ask | Allow | Ask / A / A |

Totals: Normal 8 asks, Trusted 8 asks, FullAccess 2 asks. Every approved ask was redeemed: the binding's turn equalled the redeem's turn (1), and the status went to `redeemed`. rev 4 Trusted equals Normal today: S1's difference does not exist yet. None of these ten lines is Unread, so D-223 changes none of them.

`probe` also shows, under rev 4 Normal and Trusted:
- `sed -n`, `echo`, `sleep` and `git -C <dir> status` ask (not on Home's read-only list);
- `grep`, `cat`, `ls`, `git status`, `git log` and `git diff` are allowed;
- `Monitor`, `BashOutput`, `TaskStop`, `SendMessage`, `ToolSearch` and `Agent` are Exhausted in **every** setting, FullAccess included.

## 3. Asks per hour, from replayed orchestrator sessions (pre-D-223)

This section is round 1's measurement, unchanged. Its numbers are **pre-D-223**: FullAccess still allows Unread here. §3b gives the same sample under D-223.

**Input** (`evidence/replay-r2.json` → `input`). The source is `~/.claude/projects/-home-rodrigo-atrium/`: the one orchestrator session on this machine and its subagent transcripts. Nine transcripts were given; this spike's own transcript is excluded by id, and calls are cut at 2026-12-08T18:44Z. That leaves one orchestrator transcript and 7 subagent transcripts: 4 of them have ≥ 50 calls, and 2 are tiny.
- **Calls:** 1,433. The orchestrator made 297 (256 Bash, 34 of them `run_in_background`); the subagents (workers and reviewers) made 1,136. 8 `AskUserQuestion` calls are left out: the adapter turns them into questions, not permission asks.
- **Activity:** 7.39 active hours (gaps capped at 5 min), in 8 orchestrator work blocks separated by ≥ 30 min. 7 blocks are ≥ 15 active minutes (1.35, 0.82, 0.60, 0.58, 1.31, 0.90 and 1.11 h).

In Atrium, the subagents' calls land in the **same thread**, so the thread rate is the relevant one. The orchestrator's own calls are shown too, in case workers become separate threads.

**Rates** (asks per active hour, median / p90; n = 7 blocks). **p90 is nearest rank:** the value at rank ⌈0.9·n⌉. With n = 7 that is rank 7, **the highest block**. Round 1 called it "the second-highest" by mistake; the values were right.

| Setting | Whole thread | D-218 only | Orchestrator's own calls |
|---|---|---|---|
| rev 4 Normal | 158.9 / 287.6 | 119.0 / 223.5 | 33.6 / 62.9 |
| rev 4 Trusted | 158.9 / 287.6 | 119.0 / 223.5 | 33.6 / 62.9 |
| S1 Normal (derived) | 158.9 / 286.5 | 119.0 / 223.5 | 31.9 / 61.4 |
| S1 Trusted (derived) | 148.5 / 257.8 | 119.0 / 223.5 | 31.9 / 61.4 |
| FullAccess | 145.1 / 251.1 | 119.0 / 223.5 | 31.9 / 55.3 |

What changed from round 1:
- The orchestrator's own rate now divides by the **block's thread active time**, as every other rate does. Round 1 used the orchestrator transcript's own active time, and its p90 values were 65.6 / 64.4 / 58.6.
- The per-subagent column is dropped. A subagent's rate is not a thread rate.
- The thread values are unchanged.

**Share of asks by first reason** (all 1,433 calls):

| Reason | rev 4 Normal | S1 Trusted (derived) | FullAccess |
|---|---|---|---|
| **D-218 directory change** | 954 (72.0%) | 954 (85.0%) | 954 (88.7%) |
| Exhausted, budget (long inline scripts) | 89 (6.7%) | 89 (7.9%) | 89 (8.3%) |
| Exhausted, tool subject Unknown (`SendMessage` 18, `Agent` 8, `ToolSearch` 4, `Monitor` 1, `TaskStop` 1) | 32 (2.4%) | 32 (2.9%) | 32 (3.0%) |
| Unread, without D-218 | 47 (3.5%) | 47 (4.2%) | 0 |
| Clear, not authorized by the preset (Edit 158, Write 39, Bash 6, WebFetch 4 under rev 4 Normal) | 203 (15.3%) | 0 | 0 |
| **All asks** | 1,325 of 1,433 | 1,122 | 1,075 |

- **By source** (FullAccess): the orchestrator's own calls give 176 D-218, 31 budget and 29 Unknown asks; the subagents give 778 D-218, 58 budget and 3 Unknown.
- **Contained writes under S1 Normal:** the workers edit sibling worktrees (`../atrium-wt/*`), which are not contained in the main checkout. So S1 Normal still asks for all 158 Edits and 31 of 39 Writes.
- **Hard denies** (the same in every setting): 27 calls.
  - credential-read: 10 Bash and 2 `SendMessage`. The two `SendMessage` hits are raw-text matches on message text that names a credential path.
  - recursive-delete-outside-cwd: 9 (`cd <dir> && rm -rf`, and `git worktree … --force`).
  - privilege-escalation: 5 (`sudo`, `pacman`).
  - too large to check: 1 Bash and 1 `SubagentHandback`.

**D-218 in detail** (954 lines):
- 913 start with `cd <dir> &&`;
- 37 have a `cd` later in the line;
- 3 start with another `cd` form;
- 1 is the D-219 text scan only (`grep` with a `cd` token).

**Top command shapes that ask** (first word, subcommand and flag names; paths and values removed): see `evidence/replay-r2.json` → `pre_d223.top_shapes`. The four read shapes account for 408 asks: `cd <dir> && sed -n` 212, `grep -n` 132, `cat` 41 and `grep -rn` 23.

**Other cwd findings:** 22 of the orchestrator's 256 Bash calls ran with a persisted cwd other than the folder (`.orchestration/logs/…`). The gate resolved their relative paths against the folder instead (change 4).

## 3b. Under D-218 + D-223: what the workflow can and cannot fix

**The 913 leading-`cd` lines, measured through the gate.** Each line was re-run without its `cd DIR &&`, with DIR as the command's cwd (as `git -C` or absolute paths would give):

| Outcome of the rest of the line | Lines |
|---|---|
| Allow under Normal | 140 |
| Ask under Normal, Allow under S1 Trusted (Clear) | 120 |
| Unread, no other `cd` left: Ask in every setting under D-223 | 595 |
| still Ask in every setting: another `cd` later in the line (57 of them Unread), or Exhausted | 58 |

Round 1's "652 Unread" is the 595 plus the 57 Unread lines that still hold a `cd`.

**What each workflow change does to the 652**, by the most expensive cause in the rest of the line. Categories are syntactic (`replay.rs` `category`):

| Category | Of the 652 | Change that makes it ask less | Under D-223 |
|---|---|---|---|
| reads only (`sed -n`, `grep`, `cat`, `ls`, `git log/show/diff`, pipes into `head`) | 248 | Read, and Grep/Glob **with a path below the root** | Allow in every setting (probes: Read, scoped Grep and Glob are Allow). A Grep or Glob over the whole checkout is Unread and asks in every setting; Grep with no path asks too. |
| in-place edit (`sed -i`) | 28 | the Edit tool | S1 Trusted and FullAccess allow it. S1 Normal asks (worker worktrees are not contained). |
| shell syntax (`$VAR`, `$(…)`, loops, `!`, leading assignments, `;`-joined lines) | 71 | literal calls, one per command | assumed read in full; Clear → Allow under Trusted. Probe: `git add f && git commit -m x` is Unread, while `git add f` and `git commit -m x` alone are Clear. |
| program (cargo, `scripts/*`, `python3 file.py`, `bash file`) | 195 | none in the workflow. Moving to a file does **not** help: `python3 x.py`, `bash scripts/handoff`, `cargo test` and `env V=x cargo test` are Unread (program) in the probes. | **Ask**, unless a program rule authorizes Unread (program) under D-223 (change 15). About half are cargo build/test/fmt/clippy, which Atrium Checks (S2) could run instead. |
| inline script (here-document, `-c`, `awk`, `jq`) | 73 | write it to a file, then run it: it becomes a program | Ask, unless change 15 |
| other (Unread for reasons the categories don't name: globs, quoting) | 37 | not identified | Ask |

**Levels.** Each level adds to the previous one, for all 1,433 calls. "Measured" means the rewritten call went through the gate; "assumed" means the level applies the rule in its row:

| Level | What changes | How | Asks, S1 Trusted / FullAccess (D-223) | Asks, S1 Normal |
|---|---|---|---|---|
| L0 | as recorded | measured | 1,122 | 1,317 |
| L1 | no leading `cd DIR &&` | measured | 862 | 1,177 |
| L2 | reads → Read/Grep/Glob; `sed -i` → Edit; orchestration tools get a subject (change 3) | probes for the tool forms; assumed per line | 556 | 898 |
| L3 | shell syntax → literal, split calls | assumed Clear (Trusted allows, Normal asks) | 473 | 898 |
| L4 | a program rule authorizes Unread (program) (change 15) | assumed | 304 | 729 |
| L5 | inline scripts (and the 86 budget-Exhausted ones) as files, run as programs | assumed, needs L4 | 155 | 580 |
| L6 | bound: the 99 lines whose `cd` is not leading become cd-free calls that L1–L5 allow | optimistic bound | 56 | 580 |

**What is left at L6** (S1 Trusted): 52 "other" Unread lines, 3 budget-Exhausted lines, and 1 `Monitor` call (it maps to a command under change 3, and that command's verdict is unknown).

**What brings the thread to ≤ 20 asks/h under D-218 + D-223**, on this sample:
1. All of L1–L3. These are workflow rules only (change 11) plus change 3: 67.4/h.
2. **Change 15**, so that program rules can authorize `cargo`, the repo's scripts and script files (L4, L5): 22.1/h. Alternatively, move builds and tests to Atrium Checks (S2), which run trusted, frozen commands outside the agent's Bash.
3. The remaining `cd` lines: write them as separate cd-free calls (L6 bound: 5.0/h, p90 16.6).

Without change 15, the best reachable is about 67/h for the thread. The orchestrator's own calls reach a median of 14.4/h, but their p90 is 33.3.

## 3c. Replay acceptance

The `replay` checks behave like this:
- **Bad input** exits **2**, with no rates: no files, an unreadable, empty or non-JSONL file, no tool calls, or an unknown `--accept` name. Tested: empty file, missing file, no arguments and a bogus `--accept` each give 2.
- **The minimum sample** (defaults; options `--min-blocks`, `--min-hours`, `--min-calls`, `--min-workers`):
  - **3 orchestrator work blocks** of ≥ 15 active minutes;
  - **2 active hours** for the thread;
  - **300 gate-checked calls**;
  - **2 subagent transcripts with ≥ 50 calls each**, so worker activity is in the sample.

  Below any of these, every rate is reported as `"unavailable"`, `sample.short_of` says why, and the exit status is **3**. Tested: a single orchestrator transcript gives 3 (no worker transcripts). With 3 blocks, the median is the middle block and the nearest-rank p90 is the highest; fewer blocks would make the median one block's rate.
- **`--accept '<setting> + D-218 + D-223'`** passes (exit 0) when the thread median, for the calls as recorded, is ≤ `--max-rate` (default **20**, the driver-approved target). Otherwise it exits 1. Today: `S1 Trusted + D-218 + D-223` gives a median of 148.5, so it **fails**, as expected on a pre-workflow session. The p90 is reported, not gated.
- **`live`** exits 1 when its `acceptance` block fails (§1). The "go" check is `live bg normal --idle 120 --approve-delay 25 --tag delay25` exiting 0.

**Limits:**
- one orchestrator session, on one machine, from one driver (none of Pedro's);
- 7 blocks, so the p90 is the highest block;
- the Unread labels and categories are heuristics;
- L2–L6 apply assumptions per category, as marked; only L0 and L1 are measured line by line through the gate;
- the Store-hit/Clear split in the derived Trusted column is not exact (0 store paths were named).

## Change list

The first column gives a suggested owner: **16** = M2S1-16 within its paths; **CR** = needs a change request, because a frozen contract changes; **D** = driver decision.

| # | Owner | Change | Paths |
|---|---|---|---|
| 1 | 16 | **Never drop a background subagent's pending request at the orchestrator's `result`.** `clear_requests()` must keep requests whose hook or `can_use_tool` carried an `agent_id` of a still-running background task, or at minimum answer `deny` to every `can_use_tool` it drops (today it never answers, and the worker hangs). Fixture: a background subagent asks while the orchestrator is idle, a completion ends a turn, then the approval is answered (the `bg-normal-delay25` run). | `crates/atrium-agents/src/claude/adapter.rs` (`on_stdout` `"result"`, `clear_requests`), `fixtures/agents/claude/` |
| 2 | 16 / CR | **Background activity must not hold a turn open or own an approval's turn.** Records with a `parent_tool_use_id` from a backgrounded `Agent`, and its hook and `can_use_tool` calls, should not open a turn, keep `turn_in_flight()` true, or block `SendUserMessage` and `Interrupt`. Neither the approval's turn binding (hook-time `turn_number()` vs redeem-time) nor the daemon's `expire_turn` on `TurnCompleted` may expire a background worker's approval. If `Binding.turn` semantics change, that is a CR on M1's ledger contract. | `crates/atrium-agents/src/claude/normalizer.rs` (`ensure_turn`, `turn_in_flight`), `adapter.rs` (`dispatch_next`, `spawn_redeem`), `crates/atrium-daemon/src/sessions.rs` (`expire_turn` on `TurnCompleted`) |
| 3 | 16 (3a) + CR (3b) + D | **Subjects for Claude's orchestration tools**, in two separate parts; see "Change 3 in detail" below. **3a, extraction only (M2S1-16, no contract change):** `Monitor` becomes `ToolSubject::Command`. **3b, policy (CR):** the session tools get a defined subject and per-preset authorization, keeping the too-large and raw hard-deny checks. | 3a: `crates/atrium-agents/src/claude/tools.rs`. 3b: `crates/atrium-core/src/policy/v4/evaluate.rs` (`evaluate_none`), `docs/contracts/m1.md` §5, `docs/contracts/m1-policy-rev4.md` §1/§6, `docs/contracts/m2-stage1.md` S1, `crates/atrium-protocol/src/policy.rs` (`ToolSubject::None` doc) |
| 4 | 16 | **Use the hook's `cwd`.** When it differs from the session's cwd, put it into `ToolSubject::Command { cwd }`, which the gate already honours (`evaluate.rs` line 367). 22 orchestrator calls were evaluated against the wrong directory. | `crates/atrium-agents/src/claude/adapter.rs` (`on_hook`), `tools.rs` (`tool_check`) |
| 5 | 16 | **CLI version.** Sessions report `partial` (`untested_version`, 2.1.340). Re-record the fixtures on 2.1.340 and add it to `TESTED_VERSIONS`. Add scenarios to the recorder: idle background completion, subagent hook with `agent_id`, background subagent ask while idle, user message during background activity. | `crates/atrium-agents/src/claude/adapter.rs` (`TESTED_VERSIONS`), `crates/atrium-agents/examples/claude-record.rs`, `fixtures/agents/claude/` |
| 6 | CR | **Show which worker asks.** Carry `agent_id` and `agent_type` (and the launching `Agent` call's description) in `ToolCheck` and `AgentEvent::ApprovalRequested`. With one orchestrator thread, every worker's asks land in one inbox. | `crates/atrium-agents/src/lib.rs` (`ToolCheck`), `crates/atrium-protocol/src/agent.rs` (`ApprovalRequested`), `app/src/` (approval card) |
| 7 | 16 | **Daemon and attention for adapter-opened turns.** Test that turns started by a completion (`TurnStarted` with no `SendUserMessage`) move the thread state and the inbox as intended (one notification per worker completion), and that their approvals follow change 2. | `crates/atrium-daemon/src/sessions.rs`, `crates/atrium-core/src/attention/` |
| 8 | D / CR | **D-218 friction** (72% of the asks as recorded). Either (a) the workflow change 11 alone (L1 and L6), or (b) a CR on rev 4 §2 (D-218): follow a leading literal `cd <dir> &&` into the thread's folder or a discovered worktree of the same workspace, instead of always asking. Under D-223, (b) only helps lines whose rest is read in full: 260 of the 913. | `docs/contracts/m1-policy-rev4.md` §2, `docs/agents/decisions.md`; if (b): `crates/atrium-core/src/policy/v4/evaluate.rs` (`text_changes_dir`, `units_change_dir` callers) |
| 9 | D | **The orchestrator thread's preset: S1 Trusted** (revised for D-223). Under D-223, Trusted and FullAccess give identical asks on this sample at every level. FullAccess only adds Store hits and the CLI's `bypassPermissions`. S1 Normal stays above 60/h at every level (change 10). Record the choice in the driver files. | `docs/agents/drivers/Rodrigo.md`, `docs/agents/drivers/Pedro.md` |
| 10 | D / CR | **S1 containment for workers' worktrees.** The workers edit `../atrium-wt/*`, which the main checkout's folder doesn't contain, so S1 Normal asks for every worker Edit and Write. Either use Trusted, or make a CR that treats a workspace's discovered worktrees (S18) as contained for its main-checkout thread. | `docs/contracts/m2-stage1.md` S1 |
| 11 | 16 (docs) | **Worker and orchestrator command style (revised for D-223).** See "Change 11 in detail" below. | `docs/agents/README.md` (worker rules), the brief template in `docs/agents/briefs/` |
| 12 | 16 (docs) | **Orchestrator rules for the move-in.** All worker approvals arrive in the orchestrator's inbox. Until change 1 merges, answer them before any other worker finishes. Worktree removal and `rm -rf` outside the folder are hard-denied (9 replayed calls): clean up from the App (S3) or with `git worktree remove` without `--force`. `sudo` and `pacman` stay the driver's. | `docs/agents/drivers/Rodrigo.md`, `docs/agents/drivers/Pedro.md`, `docs/agents/HANDOFF.md` |
| 13 | 16 (optional) | **Map `system/task_started`, `task_notification` and `task_updated`** (today `Unmapped`) to visible events, so the thread shows which background workers are running and finishing. | `crates/atrium-agents/src/claude/normalizer.rs` |
| 14 | D | **Acceptance re-run** (revised). After 1–5, 7, 11 and the decision on 15, run two checks. `live bg normal --idle 120 --approve-delay 25 --tag delay25` must exit 0 (the delayed approval is redeemed, `agent-done.txt` is written). `replay --accept '<preset> + D-218 + D-223'` must exit 0 on a fresh session recorded with the new workflow, at least the minimum sample (§3c). | `spikes/m2s1-orchestrator/` |
| 15 | D (CR if "no") | **New: do program rules still authorize Unread (program) under D-223?** S1 keeps rev 4 §1 step 6: "a rule that names the program authorizes Unread (program)". D-223 says a line with any Unread part is at least Ask in every setting, "including unscoped Any and FullAccess", and does not mention program rules. If they still authorize: say so in D-223's contract text (M1-57 round 4). Then `cargo`, `scripts/handoff`, `scripts/verify-*` and script files under a pinned path can get thread rules (L4, L5). If not: builds and tests must go through Atrium Checks (S2), and the thread cannot reach 20/h with in-thread Claude subagents. | `docs/agents/decisions.md` (D-223), `docs/contracts/m1-policy-rev4.md` §1 step 6, `docs/contracts/m2-stage1.md` S1 |

### Change 3 in detail

**Today.** `tools.rs` `tool_subject` returns `ToolSubject::Unknown` for every tool that it does not name. Rev 4 §1 makes that Exhausted, so the call asks in every setting, after the size caps and the best-effort hard-deny pass on the raw input (`evaluate.rs` `evaluate_unknown`). In the replay this gave 32 asks under FullAccess, 2 credential-read hard denies on `SendMessage` text, and 1 "too large" deny on `SubagentHandback`.

**Why not simply `ToolSubject::None`.** `evaluate_none` allows in every preset, Careful included, after Deny rules and budget only. It has no size cap and no raw hard-deny pass. Mapping the tools to `None` as it stands would:
- turn the 2 `SendMessage` hard denies and the `SubagentHandback` "too large" deny into Allows;
- allow `Agent` launches under Careful.

Round 1's item 3 missed that. It is a policy change, not an extraction.

**3a: adapter extraction (M2S1-16, no contract change).**
- **What:** `Monitor` runs a shell command. Map it to `ToolSubject::Command { line: input.command, cwd: None }`, so the whole command model applies (D-218, D-223, hard deny). Check the input key on the 2.1.340 fixture.
- **Path:** `crates/atrium-agents/src/claude/tools.rs` (`tool_subject`; `tool_kind` already says Execute).
- **Tests:** unit tests in the same file (`#[cfg(test)]` module): `Monitor` gives `Command`, and a `Monitor` without a command gives `Unknown`. Also a `crates/atrium-agents/tests/claude_policy_e2e.rs` case: `Monitor` with `cd x && …` asks under FullAccess.
- **Scope:** nothing else moves in 3a. The other tools stay `Unknown` until 3b is accepted.

**3b: the policy change (needs a CR).**
- **What the CR amends:**
  - `docs/contracts/m1.md` §5, "Subjects": "a subject the adapter can't extract is `Unknown`";
  - `docs/contracts/m1-policy-rev4.md` §1 (Exhausted for `Unknown`) and §6 (the known-tools table), adding the session tools;
  - `docs/contracts/m2-stage1.md` S1, adding one row for "session tool";
  - the doc of `ToolSubject::None` in `crates/atrium-protocol/src/policy.rs` ("no side effects outside the conversation").
- **Proposal:** keep the protocol enum unchanged. The adapter maps the listed tools to `ToolSubject::None`, and `evaluate_none` changes as follows:
  - it applies rev 4 §1 steps 1–3 to the raw input as `evaluate_unknown` does: too large (`collect_json_strings_capped`, `MAX_BYTES`) → Deny, and the best-effort pass (`lex_best_effort` and its raw hits) → HardDeny;
  - it keeps Deny rules and budget Exhausted → Ask;
  - it authorizes by the tool's class from a fixed table keyed by `check.name`;
  - a `None` from a tool that is not in the table stays Ask.

  No other adapter emits `None` today; `crates/atrium-core/tests/policy.rs:1026` ("think") is the only user.

| Tool | Effect | Checks kept | Careful | Normal | Trusted | FullAccess |
|---|---|---|---|---|---|---|
| `TodoWrite`, `ToolSearch` | none outside the conversation | too large, raw hard-deny, Deny rules | Allow | Allow | Allow | Allow |
| `TaskOutput`, `BashOutput` | reads the output of a task this session started | the same | Allow | Allow | Allow | Allow |
| `SubagentHandback` | returns a subagent's result to its parent | the same (the replayed "too large" deny stays) | Allow | Allow | Allow | Allow |
| `Agent` / `Task` | starts a subagent; each of its calls is gated on its own | the same | Ask | Allow (D) | Allow | Allow |
| `SendMessage` | steers a running subagent; its calls are gated | the same (the 2 replayed credential-read denies stay) | Ask | Allow (D) | Allow | Allow |
| `TaskStop`, `KillShell`, `KillBash` | stops a process this session started | the same | Ask | Allow (D) | Allow | Allow |

"(D)" marks a cell the driver decides; the replay's L2 assumes Allow. Under Normal the alternative is Ask, which would cost 27 asks in 7.4 h (`SendMessage` 18, `Agent` 8, `TaskStop` 1).

- **Paths:**
  - `crates/atrium-agents/src/claude/tools.rs` (`tool_subject`: the list above → `None`);
  - `crates/atrium-core/src/policy/v4/evaluate.rs` (`evaluate_none`: size and raw checks shared with `evaluate_unknown`, then the class table);
  - the class table in `crates/atrium-core/src/policy/v4/tools.rs`, as part of rev 4 §6's one table.
- **Tests:**
  - `crates/atrium-core/src/policy/v4/evaluate/tests.rs`: each tool × preset, as in the table above;
  - `SendMessage` whose text names `~/.ssh/id_rsa` → HardDeny;
  - an `Agent` prompt over `MAX_BYTES` → Deny "too large to check";
  - a Deny rule on `Agent` → Deny;
  - an unlisted tool with `None` → Ask;
  - `crates/atrium-core/tests/policy_rev4_section10.rs`: new §10 rows;
  - `crates/atrium-core/tests/policy.rs` (the existing "think" case);
  - `crates/atrium-agents/tests/claude_policy_e2e.rs`: under FullAccess an `Agent` launch doesn't ask, and the subagent's own Bash still goes through the gate.

### Change 11 in detail (the workflow under D-223)

Each rule, with the level it corresponds to and the asks it removes for S1 Trusted on this sample:
1. **No `cd <dir> &&` (L1, −260).** Use absolute paths, `git -C`, `cargo --manifest-path` and `pnpm -C`.
2. **No `cd` anywhere in a line (L6, −99).** Make one call per directory.
3. **Reads through tools (L2, −248).** Use Read for file contents, instead of `sed -n`, `cat` or `head`. Use Grep and Glob with a `path` **below** the checkout root (for example `crates/`, `docs/`); never the root or no path.
4. **Edits through Edit (L2, −27).** No `sed -i`.
5. **One literal command per call (L3, −83).**
   - no `&&`/`;` chains, `$VAR`, `$(…)`, loops or `!`;
   - pass values literally;
   - `git add f` and `git commit -m …` as two calls.
6. **Programs (L4, −169, only with change 15).** Run builds and tests as named programs that a thread rule covers, or through Atrium Checks (S2).
7. **Scripts as files (L5, −149, only with change 15).** Write scripts with the Write tool to a pinned scratch path, then run them as programs. This already follows the README's rule against test data in heredocs. Without change 15 a script file still asks.

## Evidence

Committed in `spikes/m2s1-orchestrator/evidence/` and written by `export_evidence.py`:
- **`live/<scenario>.json`** for `bg-full`, `bg-next-full`, `bg-normal-delay25`, `sub-normal`, `sub-trusted` and `sub-full`. Each holds:
  - the acceptance verdict;
  - the redacted timeline of every control and stream record (type, subtype, tool name, ms; message text reduced to its length);
  - every gate call with its verdict and Unread notice;
  - the approvals, the late answers and the final ledger rows;
  - the expired turns and the completion times.

  Tool-use and agent ids are replaced by stable labels, and wall-clock times and the enforcement report are dropped. The only commands are the scenarios' own synthetic ones, with paths shown as `<run>`.
- **`replay-r2.json`**, the aggregate replay output:
  - input-selection metadata: transcripts given, excluded by id, the cut-off time, and each transcript's label, entry count, active hours and call counts;
  - the sample check;
  - the pre-D-223 tables;
  - the `cd` what-if and the D-223 levels with their remaining causes;
  - the acceptance result.

  It holds counts, rates and command shapes only.
- **Not committed:** raw transcripts, message contents and real command lines. The export refuses to write a file that contains a home path, an email address or a token-shaped string.

## Rerunning

Commands are written to work in fish, from the worktree root:

```
env CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8 cargo build --release --manifest-path spikes/m2s1-orchestrator/Cargo.toml
/home/rodrigo/.t-spike01/target/release/live sub normal          # also: trusted, full
/home/rodrigo/.t-spike01/target/release/live bg full --idle 150
/home/rodrigo/.t-spike01/target/release/live bg-next full --idle 90
/home/rodrigo/.t-spike01/target/release/live bg normal --idle 120 --approve-delay 25 --tag delay25
/home/rodrigo/.t-spike01/target/release/replay --until 2026-12-08T18:44:00Z --exclude <own-agent-id> --accept 'S1 Trusted + D-218 + D-223' --json /home/rodrigo/.t-spike01/out/replay-r2.json ~/.claude/projects/-home-rodrigo-atrium/*.jsonl ~/.claude/projects/-home-rodrigo-atrium/*/subagents/*.jsonl
/home/rodrigo/.t-spike01/target/release/probe /home/rodrigo/atrium spikes/m2s1-orchestrator/probes/commands.jsonl   # also: exhausted, unread, tools
python3 -I spikes/m2s1-orchestrator/export_evidence.py /home/rodrigo/.t-spike01 spikes/m2s1-orchestrator/evidence
```

Each `live` run writes these files to its own directory:
- `summary.json`: acceptance, redacted timeline, gate calls and verdicts, approvals, ledger;
- `raw.jsonl`: every adapter input, including model text, so it stays out of the repo;
- `events.jsonl` and `gate.jsonl`.

`SPIKE_DEBUG_SHAPES=1` makes `replay` print shapes and categories to stderr.

**Leftovers.** The inner sessions' own CLI transcripts (`~/.claude/projects/-home-rodrigo--t-spike01-live-*`) were deleted in round 2, after the evidence was exported. Scratch files and build output stay in `/home/rodrigo/.t-spike01/`.

## Prior art

None used. The protocol facts come from the live runs above and from the M0-01 report (`docs/spikes/M0-01-claude-adapter.md`).
