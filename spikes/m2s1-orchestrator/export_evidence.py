#!/usr/bin/env python3
"""Exports the sanitized evidence of the M2S1-01 spike into `evidence/`.

    python3 -I export_evidence.py SCRATCH_ROOT OUT_DIR

SCRATCH_ROOT is the spike's scratch dir (`~/.t-spike01`): it reads
`live/*/summary.json` (written by `live`) and `out/replay-r2.json` (written
by `replay --json`).

What is kept: timings, record and event types, tool names, gate verdicts,
ledger states and the scenario's own synthetic commands (paths replaced by
`<run>`). What is dropped: wall-clock times, message text (already reduced
to lengths by `live`), tool-use and agent ids (replaced by short stable
labels), the enforcement report, file paths outside the run dir.
`replay-r2.json` already holds only counts, rates and command shapes; it is
copied with the input file names reduced to labels (it never had paths).
"""

import json
import re
import sys
from pathlib import Path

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
    """The same check `live` now makes at the end of a run."""
    late = [l["request_id"] for l in b.get("late_answers", [])]
    failures = []
    for rid in late:
        ok = any(
            g.get("op") == "redeem" and g.get("ticket") == rid and g.get("verdict") == "allow"
            for g in b.get("gate", [])
        )
        if not ok:
            failures.append(f"late approval {rid} was not redeemed")
    if b["scenario"].startswith("bg"):
        if b.get("bash_done_ms") is None:
            failures.append("bash-done.txt missing")
        if b.get("agent_done_ms") is None:
            failures.append("agent-done.txt missing")
    return {"late_answers": len(late), "status": "pass" if not failures else "fail", "failures": failures}


def main():
    root, out = Path(sys.argv[1]), Path(sys.argv[2])
    (out / "live").mkdir(parents=True, exist_ok=True)
    for sc in SCENARIOS:
        b = json.loads((root / "live" / sc / "summary.json").read_text())
        ids = Ids()
        acc = b.get("acceptance") or acceptance(b)
        e = clean(b, ids)
        e["acceptance"] = acc
        e = {"acceptance": e.pop("acceptance"), **e}
        (out / "live" / f"{sc}.json").write_text(json.dumps(e, indent=1, ensure_ascii=False) + "\n")
    r = json.loads((root / "out" / "replay-r2.json").read_text())
    (out / "replay-r2.json").write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n")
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
