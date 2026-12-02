# M1-41-rev4-p5-integration (P5): verification of round 10

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-01/02. Temporary branch = branch @ `0ea431c` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0; protocol, typecheck, vitest 373/373, build. Fuzz 25.7 s against `dev`'s 20.5 s.

```
##### M1-41-verify-r10 c92d3b5,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.89 s rc=0
TIME dev-linux adversarial_fuzz 20.50 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.20 s rc=0
TIME dev-linux adversarial_regression 2.37 s rc=0
TIME dev-linux adversarial_ordinary 0.24 s rc=0
TIME dev-linux adversarial_gate 0.15 s rc=0
TIME dev-linux adversarial_m1_18 0.81 s rc=0
TIME dev-linux adversarial_ledger 0.23 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r10 policy 7.93 s rc=0
TIME M1-41-verify-r10 adversarial_fuzz 25.66 s rc=0
TIME M1-41-verify-r10 adversarial_fuzz_disk 5.86 s rc=0
TIME M1-41-verify-r10 adversarial_policy 0.30 s rc=0
TIME M1-41-verify-r10 adversarial_regression 5.69 s rc=0
TIME M1-41-verify-r10 adversarial_ordinary 0.44 s rc=0
TIME M1-41-verify-r10 adversarial_gate 0.38 s rc=0
TIME M1-41-verify-r10 adversarial_m1_18 1.74 s rc=0
TIME M1-41-verify-r10 adversarial_ledger 0.35 s rc=0
TIME M1-41-verify-r10 policy_rev4_section10 0.17 s rc=0
TIME M1-41-verify-r10 policy_rev4_properties 2.43 s rc=0
```
