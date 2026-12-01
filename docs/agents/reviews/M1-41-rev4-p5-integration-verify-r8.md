# M1-41-rev4-p5-integration (P5): verification of round 8

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-01. Temporary branch = branch @ `e7d9bf4` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0, three clean core runs; protocol, typecheck, vitest 373/373, build.

```
##### M1-41-verify-r8 6bafd85,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 6.77 s rc=0
TIME dev-linux adversarial_fuzz 32.85 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.26 s rc=0
TIME dev-linux adversarial_regression 2.60 s rc=0
TIME dev-linux adversarial_ordinary 0.35 s rc=0
TIME dev-linux adversarial_gate 0.18 s rc=0
TIME dev-linux adversarial_m1_18 1.25 s rc=0
TIME dev-linux adversarial_ledger 0.29 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r8 policy 11.86 s rc=0
TIME M1-41-verify-r8 adversarial_fuzz 47.23 s rc=0
TIME M1-41-verify-r8 adversarial_fuzz_disk 7.66 s rc=0
TIME M1-41-verify-r8 adversarial_policy 0.38 s rc=0
TIME M1-41-verify-r8 adversarial_regression 6.52 s rc=0
TIME M1-41-verify-r8 adversarial_ordinary 0.53 s rc=0
TIME M1-41-verify-r8 adversarial_gate 0.56 s rc=0
TIME M1-41-verify-r8 adversarial_m1_18 2.06 s rc=0
TIME M1-41-verify-r8 adversarial_ledger 0.49 s rc=0
TIME M1-41-verify-r8 policy_rev4_section10 0.25 s rc=0
TIME M1-41-verify-r8 policy_rev4_properties 3.05 s rc=0
```
