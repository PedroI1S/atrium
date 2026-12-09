#!/usr/bin/env python3
"""Checks the delayed-approval acceptance on synthetic variants of the
recorded `bg-normal-delay25` run (pass / fail / inconclusive), and that
`live check` (Rust) and `export_evidence.acceptance` (Python) agree.

    python3 check_acceptance.py LIVE_BINARY SCRATCH_DIR

Reads `evidence/live/bg-normal-delay25.json` beside this script; writes the
variants to SCRATCH_DIR. Exits 1 if any verdict differs from the expected
one or the two implementations disagree.
"""
import copy, json, subprocess, sys
from pathlib import Path

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here))
from export_evidence import acceptance

live, out = sys.argv[1], sys.argv[2]
src = json.loads((here / "evidence" / "live" / "bg-normal-delay25.json").read_text())
src.pop("acceptance", None)
expected = {"recorded": "fail", "fixed": "pass", "no-late-answer": "inconclusive",
            "no-turn-between": "inconclusive", "not-a-worker": "inconclusive"}
codes = {"pass": 0, "fail": 1, "inconclusive": 4}
bad = 0
variants = {}
variants["recorded"] = copy.deepcopy(src)

# Fixed adapter: the late answer redeems and the worker completes.
v = copy.deepcopy(src)
v["gate"].append({"op": "redeem", "ticket": "req-3", "verdict": "allow", "ms": 32000})
v["agent_done_ms"] = 75000
variants["fixed"] = v

# Worker finished before the parent turn ended: no late answer at all.
v = copy.deepcopy(src)
v["late_answers"] = []
v["agent_done_ms"] = 45000
variants["no-late-answer"] = v

# Late answer, but no turn completed while it was pending.
v = copy.deepcopy(src)
v["turns_completed"] = [t for t in v["turns_completed"] if not (6958 < t["ms"] < 31960)]
v["agent_done_ms"] = 75000
v["gate"].append({"op": "redeem", "ticket": "req-3", "verdict": "allow", "ms": 32000})
variants["no-turn-between"] = v

# The late request is the parent's own call, not a worker's.
v = copy.deepcopy(src)
for t in v["timeline"]:
    t.pop("agent_id", None)
v["agent_done_ms"] = 75000
variants["not-a-worker"] = v

for name, v in variants.items():
    p = f"{out}/variant-{name}.json"
    json.dump(v, open(p, "w"))
    r = subprocess.run([live, "check", p], capture_output=True, text=True)
    rust = json.loads(r.stdout)
    py = acceptance(v)
    ok = rust == py and py["status"] == expected[name] and r.returncode == codes[expected[name]]
    bad += not ok
    print(f"{name:16} {py['status']:12} exit={r.returncode} {'ok' if ok else 'MISMATCH'}")
sys.exit(1 if bad else 0)
