# M1-41-rev4-p5-integration (P5): verification of round 14 (M1 demo, real home)

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-02. Temporary branch = branch @ `ae139b0` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0; protocol, typecheck, vitest 373/373, build; and **`app/scripts/m1_demo.py` 27/27 on rodrigo's real home** (it failed at step 2c on `dev` @ `246e126` before this round, and passed 27/27 there only with an empty fake HOME).

```
##### M1-41-verify-r14 60e5fe5,
FMT_OK
CLIPPY_OK
workspace rc=0
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.15 s rc=0
TIME dev-linux adversarial_fuzz 19.49 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.19 s rc=0
TIME dev-linux adversarial_regression 1.94 s rc=0
TIME dev-linux adversarial_ordinary 0.24 s rc=0
TIME dev-linux adversarial_gate 0.15 s rc=0
TIME dev-linux adversarial_m1_18 0.89 s rc=0
TIME dev-linux adversarial_ledger 0.23 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r14 policy 8.03 s rc=0
TIME M1-41-verify-r14 adversarial_fuzz 25.61 s rc=0
TIME M1-41-verify-r14 adversarial_fuzz_disk 6.30 s rc=0
TIME M1-41-verify-r14 adversarial_policy 0.31 s rc=0
TIME M1-41-verify-r14 adversarial_regression 5.85 s rc=0
TIME M1-41-verify-r14 adversarial_ordinary 0.45 s rc=0
TIME M1-41-verify-r14 adversarial_gate 23.25 s rc=0
TIME M1-41-verify-r14 adversarial_m1_18 1.61 s rc=0
TIME M1-41-verify-r14 adversarial_ledger 0.35 s rc=0
TIME M1-41-verify-r14 policy_rev4_section10 0.18 s rc=0
TIME M1-41-verify-r14 policy_rev4_properties 2.31 s rc=0
DEMO rc=0
```
