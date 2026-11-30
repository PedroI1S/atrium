# M1-41-rev4-p5-integration (P5): verification of round 6

Orchestrator, rodrigo's shift, **Linux**, 2026-11-30. Temporary branch = branch @ `65c0809` + `dev` (clean merge). **First fully green run:** fmt, clippy, workspace rc=0, three clean core runs; protocol, typecheck, vitest 373/373, build.

```
##### M1-41-verify-r6 389ecb9,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.78 s rc=0
TIME dev-linux adversarial_fuzz 25.74 s rc=0
TIME dev-linux adversarial_policy 0.20 s rc=0
TIME dev-linux adversarial_regression 2.56 s rc=0
TIME dev-linux adversarial_ordinary 0.26 s rc=0
TIME dev-linux adversarial_gate 0.15 s rc=0
TIME dev-linux adversarial_m1_18 1.16 s rc=0
TIME dev-linux adversarial_ledger 0.26 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r6 policy 9.28 s rc=0
TIME M1-41-verify-r6 adversarial_fuzz 37.31 s rc=0
TIME M1-41-verify-r6 adversarial_policy 0.31 s rc=0
TIME M1-41-verify-r6 adversarial_regression 8.76 s rc=0
TIME M1-41-verify-r6 adversarial_ordinary 0.59 s rc=0
TIME M1-41-verify-r6 adversarial_gate 1.65 s rc=0
TIME M1-41-verify-r6 adversarial_m1_18 3.19 s rc=0
TIME M1-41-verify-r6 adversarial_ledger 1.07 s rc=0
TIME M1-41-verify-r6 policy_rev4_section10 0.59 s rc=0
TIME M1-41-verify-r6 policy_rev4_properties 8.84 s rc=0
```
