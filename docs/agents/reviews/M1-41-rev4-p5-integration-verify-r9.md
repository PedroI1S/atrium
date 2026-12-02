# M1-41-rev4-p5-integration (P5): verification of round 9

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-01. Temporary branch = branch @ `22ff6ae` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0; protocol, typecheck, vitest 373/373, build. Quiet machine this time (round 8 overlapped the writer's run): fuzz 28.6 s against `dev`'s 21.1 s, `policy` 1.2×, `adversarial_regression` 2.2×.

```
##### M1-41-verify-r9 a320bcb,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 6.68 s rc=0
TIME dev-linux adversarial_fuzz 21.13 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.20 s rc=0
TIME dev-linux adversarial_regression 2.57 s rc=0
TIME dev-linux adversarial_ordinary 0.24 s rc=0
TIME dev-linux adversarial_gate 0.16 s rc=0
TIME dev-linux adversarial_m1_18 0.89 s rc=0
TIME dev-linux adversarial_ledger 0.27 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r9 policy 8.24 s rc=0
TIME M1-41-verify-r9 adversarial_fuzz 28.55 s rc=0
TIME M1-41-verify-r9 adversarial_fuzz_disk 6.26 s rc=0
TIME M1-41-verify-r9 adversarial_policy 0.34 s rc=0
TIME M1-41-verify-r9 adversarial_regression 5.67 s rc=0
TIME M1-41-verify-r9 adversarial_ordinary 0.52 s rc=0
TIME M1-41-verify-r9 adversarial_gate 0.45 s rc=0
TIME M1-41-verify-r9 adversarial_m1_18 1.78 s rc=0
TIME M1-41-verify-r9 adversarial_ledger 0.41 s rc=0
TIME M1-41-verify-r9 policy_rev4_section10 0.18 s rc=0
TIME M1-41-verify-r9 policy_rev4_properties 2.49 s rc=0
```
