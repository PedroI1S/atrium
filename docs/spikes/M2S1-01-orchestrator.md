# M2S1-01: can the orchestrator loop run inside Atrium?

Spike for contract `docs/contracts/m2-stage1.md` §8 ("M2S1-01 must") and §6 item 3. Run on rodrigo's machine (Linux, WSL2) on 2026-12-08, worktree `agent/opus/M2S1-01-orchestrator-spike` from `dev` at `9d3c39a`. Claude Code **2.1.340** for every recorded run (the CLI updated itself from 2.1.339 during the spike; one early 2.1.339 run hit the usage limit and is not used). Inner sessions: `--model sonnet`, subagents `model: sonnet`.

## Verdict

**No-go today. Go once the "must" items below are merged (M2S1-16) and the driver has made decisions 8–10.**

The loop's mechanics work:
- **Question 1, yes:** background completions reach an idle `claude -p` stream-json session on their own, about 20 ms after the work ends.
- **Question 2:** subagent calls take the same `PreToolUse` hook path as the parent's own calls.

Two things block the move-in:

1. **A background worker can hang forever.** A worker's approval may still be pending when any orchestrator turn ends. Turns end all the time, because every background completion wakes the orchestrator. The adapter then drops the pending request without answering the CLI. The worker's tool call never gets a reply, the user's later Allow is refused (`AlreadyResolved`), and the worker hangs until the session stops. This is reproduced live below. Every worker approval that is answered after the next completion is affected.
2. **The ask rate is unusable in every setting.** Replaying 1,433 real tool calls (7.4 active hours of one orchestrator session and its 7 subagents) through the real rev 4 gate gives these rates for the whole thread, in asks per active hour (median / p90 over work blocks):
   - rev 4 Normal: 159 / 288
   - S1 Trusted (derived): 149 / 258
   - FullAccess: 145 / 251

   That is one ask every 20 to 25 seconds. **D-218 alone causes 72%** of them (median 119/h, in every setting): 913 of its 954 lines start with `cd <dir> &&`. Most of the remaining asks come from three avoidable causes:
   - Claude's own orchestration tools have no subject, so they ask even under FullAccess (`Agent`, `SendMessage`, `Monitor`, …);
   - long inline scripts exhaust the gate's budget (Exhausted);
   - under Normal and Trusted, Unread lines.

Estimate with the fixes (changes 3 and 11 below), under FullAccess: about **18 asks/h**, or about **6/h** once inline scripts move to files. Under Normal or Trusted, removing `cd` is not enough: 652 of the 913 lines still ask as Unread.

**Proposed acceptance for "go":**
- changes 1–5 and 7 are merged;
- the workflow change (11) is in force;
- `replay` re-run on a fresh orchestrator session gives **≤ 20 asks/h median** under the preset the driver picks.

## How it was measured

Everything is in `spikes/m2s1-orchestrator/`, a crate with its own `[workspace]` (outside `cargo test --workspace`). It has three binaries:
- **`live`**: drives real `claude -p` sessions through Atrium's real `ClaudeAdapter` (stream-json, `initialize` with the `PreToolUse` hook callback, `--permission-prompt-tool stdio`, `--setting-sources ""`).
  - **The gate:** the real rev 4 `SessionGate`, in-process and built as `crates/atrium-daemon/src/sessions.rs` builds it, over an in-memory ledger that keeps `policy::Ledger`'s redeem checks (same turn, same input hash).
  - **Daemon behaviour copied in:** the driver calls `ledger.resolve` before `ResolveApproval` and `expire_turn` on every `TurnCompleted`.
  - **A spike guard:** after the real gate decides, it denies anything that leaves the run's directory. Approvals are answered by the driver: Allow when the guard accepts the call.
  - **Where it ran:** in `/home/rodrigo/.t-spike01/live/<scenario>-<preset>/`. No daemon was started.
- **`replay`**: reads the transcripts, builds each call with `atrium_agents::claude::tool_check` (the adapter's own mapping), and asks three real gates. The folder is `/home/rodrigo/atrium`, the main checkout, as for the move-in's orchestrator thread. Nothing is executed. The output holds only counts, rates and command shapes.
- **`probe`**: runs hand-written calls (`probes/*.jsonl`) through the same three gates.

**Stand-ins for the S1 presets.** S1 is not implemented. In `policy/v4/evaluate.rs` `decide()`, rev 4's `Preset::Trusted` behaves exactly as `Preset::Normal`.

| Contract preset | Setting used | How |
|---|---|---|
| Normal | rev 4 `Preset::Normal` (live). Replay also has **S1 Normal (derived)**. | Derived column: rev 4 Normal, except that a contained, non-`.git` file-tool write that FullAccess allows (so Clear, not D-218) becomes Allow. |
| Trusted | rev 4 `Preset::Trusted` (live; identical to Normal today). Replay also has **S1 Trusted (derived)**. | Derived column: rev 4 Normal, except that an Ask with no Unread or Exhausted notice that FullAccess allows becomes Allow. A Store hit can't be told apart from a Clear part through the public API. No replayed line that became Allow named a store path (0). |
| FullAccess | rev 4 `Preset::FullAccess`; the CLI runs with `--permission-mode bypassPermissions`, as the adapter does. | — |

No rules (`RulesSource` empty), so the presets alone decide. D-218 and D-219 are on `dev`'s code, unchanged.

**Attributing the asks.** Every ask gets one first reason, in this precedence:
1. **D-218:** the call asks under FullAccess and is not Exhausted. FullAccess allows Clear, Store and Unread, so only D-218 or a multiply-linked file can make it ask there.
2. **Exhausted:** the notice is `Exhausted`, split into "tool subject Unknown" and "budget".
3. **Unread:** the notice is `Unread`.
4. **Clear, not authorized by the preset.**

The gate's own Unread reason is private to `atrium-core`, so the Unread sub-labels below are a syntactic approximation.

## 1. Background completions reach an idle session

**Scenario `bg`.** The orchestrator starts two things, then ends its turn:
- `Bash` with `run_in_background: true`: `sleep 20 && date +%s%3N > <ws>/bash-done.txt`;
- `Agent` with `run_in_background: true`. The subagent itself backgrounds `sleep 40 && date … > <ws>/agent-done.txt`, because the CLI blocks a foreground `sleep 40`.

After that, the driver sends nothing for 150 s, then one message.

**Result (FullAccess, `live/bg-full`).** Every completion started a new CLI turn by itself, with no user message:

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

**"Only on the next user message?" (`bg-next`, FullAccess).** The driver sent a message 5 s after the first turn ended, before either task finished. That message became a turn of its own. The completions still arrived by themselves afterwards: at 21.6 s, 46.4 s and 47.5 s, each in its own turn. The next user message neither carries them nor is needed for them.

One side effect showed up: the message was **held by the adapter for 244 ms**. Records from the background subagent, which carry a `parent_tool_use_id`, had already made the normalizer open a turn (turn 2, at 3.7 s, while the orchestrator was idle). `SendUserMessage` waits for `turn_in_flight()` to clear, and only a later CLI `result` clears it. With a worker that runs for an hour, the user could not talk to the orchestrator for that hour (change 2).

**The hang (`bg-normal-delay25`, Normal).** Here the driver answered approvals asked after the first turn 25 s late, as a person would.
- 6.9 s: the subagent's background Bash asked, with `agent_id` set, while the orchestrator was idle. That is `req-3`; the normalizer opened turn 2 for it.
- 21.9 s: the orchestrator's own Bash finished. Its notification woke the orchestrator, and the CLI's `result` came at 22.8 s.
- At that `result`, the adapter ran `clear_requests()` (`adapter.rs` `on_stdout`, case `"result"`):
  - it withdrew `req-3` (`RequestResolved … cancelled`; the ledger row became `cancelled`);
  - it never answered the CLI's `can_use_tool` for it.
- 32 s: the late Allow got `LedgerError::AlreadyResolved`.
- The subagent waited until the session was shut down at about 264 s. Its tool result was `Tool permission request failed: AbortError: Tool permission stream closed before response received`, and `agent-done.txt` was never written.

The daemon has the same cut in another place: `sessions.rs` calls `expire_turn` on every `TurnCompleted`, and the approval was bound to turn 2. Even without the adapter's drop, the daemon would expire it when that turn completed.

## 2. How subagent calls reach the gate, and the verdicts

**Path.** A subagent's call uses the **same path** as the parent's:
- the same `PreToolUse` `hook_callback` (callback `atrium-pre-tool-use`), then `can_use_tool` when the hook answers `ask`;
- this holds under `default` and under `bypassPermissions`: with FullAccess, the hook's `ask` still produced a `can_use_tool` (2 of 2, both answered).

In the three `sub` runs, all 33 calls (11 per run; 10 with `agent_id`) passed the hook. In the `bg` runs, the background subagent's calls did too. One subagent `Bash` got no hook: the CLI rejected it itself before the hook ("Blocked: sleep 40 followed by …") and it never ran.

**What identifies a subagent's call:**

| Where | Parent's own call | Subagent's call |
|---|---|---|
| `hook_callback.input` keys | `session_id, transcript_path, cwd, prompt_id, permission_mode, effort, hook_event_name, tool_name, tool_input, tool_use_id` | the same keys plus **`agent_id`** and **`agent_type`** (e.g. `general-purpose`) |
| `can_use_tool.request` | `tool_use_id` | `tool_use_id` plus **`agent_id`** |
| `assistant`, `user` and `stream_event` records | `parent_tool_use_id: null` | **`parent_tool_use_id`** = the `Agent` call's `tool_use_id` |
| `system/task_started` | — | `task_id` (= `agent_id`) ↔ `tool_use_id` (the `Agent` call) |
| hook `cwd` | the session's cwd | the session's cwd: a subagent's Bash cwd resets on every call |

The adapter keeps only `tool_name`, `tool_input` and `tool_use_id` (`adapter.rs` `on_hook`). It drops `agent_id`, `agent_type` and `cwd`, so the gate and the inbox can't tell which worker asks.

**Verdicts through the real gate** (`live sub <preset>`; a foreground subagent makes 10 calls; `<ws>` is the thread folder, `<run>/outside` a sibling):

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

Totals: Normal 8 asks, Trusted 8 asks, FullAccess 2 asks. Every approved ask was redeemed: the binding's turn equalled the redeem's turn (1), and the status went to `redeemed`. rev 4 Trusted equals Normal today: S1's difference does not exist yet.

`probe` also shows, under rev 4 Normal and Trusted:
- `sed -n`, `echo`, `sleep` and `git -C <dir> status` ask (not on Home's read-only list);
- `grep`, `cat`, `ls`, `git status`, `git log` and `git diff` are allowed;
- `Monitor`, `BashOutput`, `TaskStop`, `SendMessage`, `ToolSearch` and `Agent` are Exhausted in **every** setting, FullAccess included.

## 3. Asks per hour, from replayed orchestrator sessions

**Input.** `~/.claude/projects/-home-rodrigo-atrium/`: the one orchestrator session on this machine and its 7 subagent transcripts. This spike's own transcript is excluded, and calls are cut at 2026-12-08T18:44Z.
- **Calls:** 1,433. The orchestrator made 297, of which 256 were Bash and 34 were `run_in_background`. The subagents (workers and reviewers) made 1,136.
- **Activity:** 7.39 active hours (gaps capped at 5 min), in 8 orchestrator work blocks (separated by ≥ 30 min); 7 of them are ≥ 15 min.

In Atrium, the subagents' calls land in the **same thread**, so the thread rate is the relevant one.

**Rates** (asks per active hour, median / p90; n = 7 blocks for thread and orchestrator, n = 6 subagent transcripts):

| Setting | Whole thread | D-218 only | Orchestrator's own calls | Per subagent |
|---|---|---|---|---|
| rev 4 Normal | 158.9 / 287.6 | 119.0 / 223.5 | 33.6 / 65.6 | 199.0 / 252.5 |
| rev 4 Trusted | 158.9 / 287.6 | 119.0 / 223.5 | 33.6 / 65.6 | 199.0 / 252.5 |
| S1 Normal (derived) | 158.9 / 286.5 | 119.0 / 223.5 | 31.9 / 64.4 | 199.0 / 252.5 |
| S1 Trusted (derived) | 148.5 / 257.8 | 119.0 / 223.5 | 31.9 / 64.4 | 174.8 / 206.3 |
| FullAccess | 145.1 / 251.1 | 119.0 / 223.5 | 31.9 / 58.6 | 164.8 / 201.6 |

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
- **Hard denies** (same in every setting): 27 calls.
  - credential-read: 10 Bash and 2 `SendMessage`. The two `SendMessage` hits are raw-text matches on message text that names a credential path.
  - recursive-delete-outside-cwd: 9 (`cd <dir> && rm -rf`, and `git worktree … --force`).
  - privilege-escalation: 5 (`sudo`, `pacman`).
  - too large to check: 1 Bash and 1 `SubagentHandback`.
- **AskUserQuestion:** 8 calls, left out. The adapter turns them into questions, not permission asks.

**D-218 in detail** (954 lines):
- 913 start with `cd <dir> &&`;
- 37 have a `cd` later in the line;
- 3 start with another `cd` form;
- 1 is the D-219 text scan only (`grep` with a `cd` token).

**What-if for the 913 leading `cd` lines:** the gate gets the rest of the line, with the directory as its cwd (that is, `git -C` or absolute paths):
- 140 become Allow under Normal;
- 120 more become Allow under S1 Trusted;
- 652 stay Unread, so they still ask under Normal and Trusted and are allowed under FullAccess;
- 1 still asks everywhere.

**Unread sub-labels** for the 652 (approximate; one line can carry several):

| Label | Lines |
|---|---|
| code runner or `sed` | 348 |
| leading assignment | 154 |
| other (pipes into `head`, glob, quoting) | 146 |
| loop or compound | 124 |
| `$VAR` | 91 |
| `$(…)` | 82 |
| here-document | 76 |
| `!` | 51 |
| build or script program | 49 |
| non-ASCII | 47 |
| `&` | 35 |

**Top command shapes that ask** (first word, subcommand, flag names; paths and values removed):

| Shape | rev 4 Normal | FullAccess | First reason |
|---|---|---|---|
| `cd <dir> && sed -n` | 212 | 212 | D-218 |
| `Edit` (tool) | 158 | 0 | Clear, preset |
| `cd <dir> && grep -n` | 132 | 132 | D-218 |
| `cd <dir> && python3` (inline script) | 81 | 81 | Exhausted (budget) |
| `cd <dir> && cat` | 41 | 41 | D-218 |
| `Write` (tool) | 39 | 0 | Clear, preset |
| `cd <dir> && sed -i` | 38 | 38 | Exhausted (budget) |
| `cd <dir> && python3 -I` | 28 | 28 | Exhausted (budget) |
| `cd <dir> && grep -rn` | 23 | 23 | D-218 |
| `SendMessage` (tool) | 18 | 18 | subject Unknown |
| `cd <dir> && git add` | 17 | 17 | D-218 |
| `cd <dir> && printf` | 16 | 16 | D-218 |
| `cd <dir> && for` | 15 | 15 | D-218 |
| `cd <dir> && ls` | 13 | 13 | D-218 |
| `cd <dir> && cargo fmt --all` | 12 | 12 | D-218 |

The four read shapes (`sed -n`, `grep -n`, `cat`, `grep -rn`: 408 asks) are what the `Read` and `Grep` tools do without asking in every preset.

**Other cwd findings:** 22 of the orchestrator's 256 Bash calls ran with a persisted cwd other than the folder (`.orchestration/logs/…`). The gate resolved their relative paths against the folder instead (change 4).

**Limits of this measurement:**
- one orchestrator session, on one machine, from one driver (none of Pedro's);
- 7 blocks, so the p90 is the second-highest block;
- the Unread labels are heuristics;
- the Store-hit/Clear split in the derived Trusted column is not exact (0 store paths were named).

## Change list

The first column gives a suggested owner: **16** = M2S1-16 within its paths; **CR** = needs a change request, because a frozen contract changes; **D** = driver decision.

| # | Owner | Change | Paths |
|---|---|---|---|
| 1 | 16 | **Never drop a background subagent's pending request at the orchestrator's `result`.** `clear_requests()` must keep requests whose hook or `can_use_tool` carried an `agent_id` of a still-running background task, or at minimum answer `deny` to every `can_use_tool` it drops (today it never answers, and the worker hangs). Fixture: a background subagent asks while the orchestrator is idle, a completion ends a turn, then the approval is answered (the `bg-normal-delay25` run). | `crates/atrium-agents/src/claude/adapter.rs` (`on_stdout` `"result"`, `clear_requests`), `fixtures/agents/claude/` |
| 2 | 16 / CR | **Background activity must not hold a turn open or own an approval's turn.** Records with a `parent_tool_use_id` from a backgrounded `Agent`, and its hook and `can_use_tool` calls, should not open a turn, keep `turn_in_flight()` true, or block `SendUserMessage` and `Interrupt`. The approval turn binding (hook-time `turn_number()` vs redeem-time) and the daemon's `expire_turn` on `TurnCompleted` must not expire a background worker's approval. If `Binding.turn` semantics change, that is a CR on M1's ledger contract. | `crates/atrium-agents/src/claude/normalizer.rs` (`ensure_turn`, `turn_in_flight`), `adapter.rs` (`dispatch_next`, `spawn_redeem`), `crates/atrium-daemon/src/sessions.rs` (`expire_turn` on `TurnCompleted`) |
| 3 | 16 (D for presets) | **Subjects for Claude's orchestration tools.** Today they are `ToolSubject::Unknown`, which is Exhausted and asks even under FullAccess (32 asks, and 2 false credential-read denies on `SendMessage` text). `Monitor` should map to `Command` (it runs one). `Agent`/`Task`, `SendMessage`, `TaskStop`, `TaskOutput`, `BashOutput`, `KillShell`, `ToolSearch`, `TodoWrite` and `SubagentHandback` should map to `ToolSubject::None`, and the gate should classify `None` per preset. The driver says where `Agent` dispatch sits in the S1 table. | `crates/atrium-agents/src/claude/tools.rs` (`tool_subject`), `crates/atrium-core/src/policy/v4/tools*` and `evaluate.rs` |
| 4 | 16 | **Use the hook's `cwd`.** When it differs from the session's cwd, put it into `ToolSubject::Command { cwd }`, which the gate already honours (`evaluate.rs` line 367). 22 orchestrator calls were evaluated against the wrong directory. | `crates/atrium-agents/src/claude/adapter.rs` (`on_hook`), `tools.rs` (`tool_check`) |
| 5 | 16 | **CLI version.** Sessions report `partial` (`untested_version`, 2.1.340). Re-record the fixtures on 2.1.340 and add `TESTED_VERSIONS`. Add scenarios to the recorder: idle background completion, subagent hook with `agent_id`, background subagent ask while idle, user message during background activity. | `crates/atrium-agents/src/claude/adapter.rs` (`TESTED_VERSIONS`), `crates/atrium-agents/examples/claude-record.rs`, `fixtures/agents/claude/` |
| 6 | CR | **Show which worker asks.** Carry `agent_id` and `agent_type` (and the launching `Agent` call's description) in `ToolCheck` and `AgentEvent::ApprovalRequested`. With one orchestrator thread, every worker's asks land in one inbox. | `crates/atrium-agents/src/lib.rs` (`ToolCheck`), `crates/atrium-protocol/src/agent.rs` (`ApprovalRequested`), `app/src/` (approval card) |
| 7 | 16 | **Daemon and attention for adapter-opened turns.** Test that turns started by a completion (`TurnStarted` with no `SendUserMessage`) move the thread state and inbox as intended (one notification per worker completion), and that their approvals follow change 2. | `crates/atrium-daemon/src/sessions.rs`, `crates/atrium-core/src/attention/` |
| 8 | D / CR | **D-218 friction** (72% of asks; median 119/h in every setting). Either (a) the workflow change 11 alone, or (b) a CR on rev 4 §2 (D-218): follow a leading literal `cd <dir> &&` into the thread's folder or a discovered worktree of the same workspace, instead of always asking. §5 already moves resolution with `cd`. | `docs/contracts/m1-policy-rev4.md` §2, `docs/agents/decisions.md`; if (b): `crates/atrium-core/src/policy/v4/evaluate.rs` (`text_changes_dir`, `units_change_dir` callers) |
| 9 | D | **The orchestrator thread's preset.** With today's command style, S1 Trusted still gives about 149 asks/h. With change 11, Unread dominates under Normal and Trusted (652 of 913 lines), so only FullAccess (a host choice by the user) gets near the target: about 18/h, or 6/h without inline scripts. Record the choice in the driver files. | `docs/agents/drivers/Rodrigo.md`, `docs/agents/drivers/Pedro.md` |
| 10 | D / CR | **S1 containment for workers' worktrees.** The workers edit `../atrium-wt/*`, which the main checkout's folder doesn't contain, so S1 Normal asks for every worker Edit and Write. Either use Trusted or FullAccess, or make a CR that treats a workspace's discovered worktrees (S18) as contained for its main-checkout thread. | `docs/contracts/m2-stage1.md` S1 |
| 11 | 16 (docs) | **Worker and orchestrator command style.** No `cd <dir> &&`: use absolute paths, `git -C`, `cargo --manifest-path` and `pnpm -C`. (`git -C` asks under Normal and Trusted but is allowed under FullAccess.) Use the Read, Grep and Glob tools instead of `sed -n`, `grep` and `cat`. No inline `python3 - <<…` or long `sed -i` scripts: write the script to a scratch file with the file tools, then run it. That is 147 budget asks, and the README already bans test data in heredocs. | `docs/agents/README.md` (rules for workers), the brief template in `docs/agents/briefs/` |
| 12 | 16 (docs) | **Orchestrator rules for the move-in.** All worker approvals arrive in the orchestrator's inbox. Until change 1 merges, answer them before any other worker finishes. Worktree removal and `rm -rf` outside the folder are hard-denied (9 replayed calls): clean up from the App (S3) or with `git worktree remove` without `--force`. `sudo` and `pacman` stay the driver's. | `docs/agents/drivers/Rodrigo.md`, `docs/agents/drivers/Pedro.md`, `docs/agents/HANDOFF.md` |
| 13 | 16 (optional) | **Map `system/task_started`, `task_notification` and `task_updated`** (today `Unmapped`) to visible events, so the thread shows which background workers are running and finishing. | `crates/atrium-agents/src/claude/normalizer.rs` |
| 14 | D | **Acceptance re-run.** After 1–5, 7 and 11, run `replay` on a fresh orchestrator session and `live bg normal --approve-delay 25`. "Go" needs ≤ 20 asks/h median under the chosen preset, and the delayed approval must redeem (`ledger_final` `redeemed`, `agent-done.txt` written). | `spikes/m2s1-orchestrator/` |

## Rerunning

Commands are written to work in fish, from the worktree root:

```
env CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8 cargo build --release --manifest-path spikes/m2s1-orchestrator/Cargo.toml
/home/rodrigo/.t-spike01/target/release/live sub normal          # also: trusted, full
/home/rodrigo/.t-spike01/target/release/live bg full --idle 150
/home/rodrigo/.t-spike01/target/release/live bg-next full --idle 90
/home/rodrigo/.t-spike01/target/release/live bg normal --idle 120 --approve-delay 25 --tag delay25
/home/rodrigo/.t-spike01/target/release/replay --until 2026-12-08T18:44:00Z --exclude <own-agent-id> --json /home/rodrigo/.t-spike01/out/replay.json ~/.claude/projects/-home-rodrigo-atrium/*.jsonl ~/.claude/projects/-home-rodrigo-atrium/*/subagents/*.jsonl
/home/rodrigo/.t-spike01/target/release/probe /home/rodrigo/atrium spikes/m2s1-orchestrator/probes/commands.jsonl
```

Each `live` run writes these files to its own directory: `summary.json` (redacted timeline, gate calls and verdicts, approvals, ledger), `raw.jsonl` (every adapter input: model text, so it stays out of the repo), `events.jsonl` and `gate.jsonl`.

**Leftovers outside the scratch dir.** The CLI wrote its own transcripts of the inner sessions to `~/.claude/projects/-home-rodrigo--t-spike01-live-*`. They hold only these test sessions; the driver may delete them.

## Prior art

None used. The protocol facts come from the live runs above and from the M0-01 report (`docs/spikes/M0-01-claude-adapter.md`).
