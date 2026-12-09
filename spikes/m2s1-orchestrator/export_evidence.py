#!/usr/bin/env python3
"""Exports the sanitized evidence of the M2S1-01 spike into `evidence/`.

    python3 -I export_evidence.py SCRATCH_ROOT OUT_DIR

SCRATCH_ROOT is the spike's scratch dir (`~/.t-spike01`): it reads
`live/*/summary.json` (written by `live`) and `out/replay-r3.json` and `out/replay-r4-rules.json` (written
by `replay --json`).

What is kept: timings, record and event types, tool names, gate verdicts,
ledger states and the scenario's own synthetic commands (paths replaced by
`<run>`). What is dropped: wall-clock times, message text (already reduced
to lengths by `live`), tool-use and agent ids (replaced by short stable
labels), the enforcement report, file paths outside the run dir.
The replay files already hold only counts, rates and command shapes; it is
copied with the input file names reduced to labels (it never had paths).
"""

import json
import re
import sys
from pathlib import Path

# Without rules (round 3), and with the sample thread rules (round 4).
REPLAYS = ["replay-r3.json", "replay-r4-rules.json"]
SCENARIOS = ["bg-full", "bg-next-full", "bg-normal-delay25", "sub-normal", "sub-trusted", "sub-full"]
DROP_KEYS = {"wall", "start_wall_ms", "bash_done_wall", "agent_done_wall", "enforcement", "keys", "hook_keys", "request_keys"}
ID_KEYS = {"call_id", "tool_use_id", "parent_tool_use_id", "agent_id", "task_id"}


class Ids:
    def __init__(self):
        self.map = {}

    def label(self, v):
        if v is None:
            return None
        if v not in self.map:
            prefix = "tool" if str(v).startswith("toolu_") else "agent"
            n = sum(1 for k in self.map.values() if k.startswith(prefix)) + 1
            self.map[v] = f"{prefix}-{n}"
        return self.map[v]


RUN_RE = re.compile(r"(?:~|/home/[^/\s\"]+)/\.t-spike01/live/[^/\s\"]+")


def clean(v, ids, key=None):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if k in DROP_KEYS:
                continue
            if k in ID_KEYS:
                out[k] = ids.label(x)
            elif k == "tool_use" and isinstance(x, dict):
                out[k] = {"id": ids.label(x.get("id")), "name": x.get("name")}
            else:
                out[k] = clean(x, ids, k)
        return out
    if isinstance(v, list):
        return [clean(x, ids, key) for x in v]
    if isinstance(v, str):
        s = RUN_RE.sub("<run>", v)
        s = re.sub(r"toolu_[A-Za-z0-9]+", lambda m: ids.label(m.group(0)), s)
        if "/home/" in s:
            return "<path>"
        return s
    return v


def acceptance(b):
    """Mirror of `live.rs` `acceptance` (report §3c); the two must agree.

    A `bg` run must write both completion files. The delayed-approval
    regression (`approve_delay_s` > 0) must exercise the bug: a worker
    approval (an `agent_id` on its hook or `can_use_tool`) asked after the
    first parent turn completed, answered late, with a turn completing
    while it was pending. Without one the run is "inconclusive"; with one
    it passes only if that request was redeemed and the worker completed.
    """
    completed = [t["ms"] for t in b.get("turns_completed", [])]
    scenario = b.get("scenario", "")
    delayed = (b.get("approve_delay_s") or 0) > 0
    agent_done = b.get("agent_done_ms") is not None
    failures, reasons, exercised = [], [], []
    if scenario.startswith("bg") and b.get("bash_done_ms") is None:
        failures.append("bash-done.txt missing")
    if scenario.startswith("bg") and not agent_done:
        failures.append("agent-done.txt missing")
    if delayed:
        worker_calls = {
            t.get("tool_use_id")
            for t in b.get("timeline", [])
            if t.get("agent_id") and t.get("request_subtype") in ("hook_callback", "can_use_tool")
        }
        late = {l["request_id"]: l["ms"] for l in b.get("late_answers", [])}
        first_end = completed[0] if completed else None
        for a in b.get("approvals", []):
            rid, asked = a.get("request_id"), a.get("ms")
            if rid not in late or asked is None:
                continue
            answered = late[rid]
            if (
                a.get("call_id") in worker_calls
                and first_end is not None
                and asked > first_end
                and any(asked < c < answered for c in completed)
            ):
                exercised.append(rid)
        if not exercised:
            reasons.append(
                "no worker approval was asked after the first parent turn and left pending "
                "across an orchestrator turn completion"
            )
        for rid in exercised:
            if not any(
                g.get("op") == "redeem" and g.get("ticket") == rid and g.get("verdict") == "allow"
                for g in b.get("gate", [])
            ):
                failures.append(f"late worker approval {rid} was not redeemed")
        if exercised and not agent_done and not scenario.startswith("bg"):
            failures.append("the worker did not complete")
    status = "fail" if failures else ("inconclusive" if reasons else "pass")
    return {
        "delayed_approval_scenario": delayed,
        "exercised_requests": exercised,
        "status": status,
        "failures": failures,
        "reasons": reasons,
    }


def main():
    root, out = Path(sys.argv[1]), Path(sys.argv[2])
    (out / "live").mkdir(parents=True, exist_ok=True)
    for sc in SCENARIOS:
        b = json.loads((root / "live" / sc / "summary.json").read_text())
        ids = Ids()
        # Recomputed from the record, so old summaries get the current check.
        acc = acceptance(b)
        e = clean(b, ids)
        e["acceptance"] = acc
        e = {"acceptance": e.pop("acceptance"), **e}
        (out / "live" / f"{sc}.json").write_text(json.dumps(e, indent=1, ensure_ascii=False) + "\n")
    for name in REPLAYS:
        r = json.loads((root / "out" / name).read_text())
        (out / name).write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n")
    # A last guard: nothing that looks like a home path, an email or a token.
    bad = re.compile(r"/home/|[A-Za-z0-9._-]+@[a-z0-9-]+\.[a-z]{2,}|\b(?:sk-|ghp_|gho_|github_pat_|xox[bp]-)[A-Za-z0-9_-]{16,}")
    for f in sorted(out.rglob("*.json")):
        text = f.read_text()
        m = bad.search(text)
        if m:
            sys.exit(f"{f}: refuses to export, matched {m.group(0)[:12]!r}")
    print("ok")


if __name__ == "__main__":
    main()
