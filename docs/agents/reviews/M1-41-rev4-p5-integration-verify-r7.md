# M1-41-rev4-p5-integration (P5): verification of round 7

Orchestrator, rodrigo's shift, **Linux**, 2026-12-01. Temporary branch = branch @ `9ecef7e` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0, three clean core runs; protocol, typecheck, vitest 373/373, build.

```
##### M1-41-verify-r7 ab9d190,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 7.21 s rc=0
TIME dev-linux adversarial_fuzz 29.26 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.21 s rc=0
TIME dev-linux adversarial_regression 2.17 s rc=0
TIME dev-linux adversarial_ordinary 0.28 s rc=0
TIME dev-linux adversarial_gate 0.16 s rc=0
TIME dev-linux adversarial_m1_18 1.09 s rc=0
TIME dev-linux adversarial_ledger 0.26 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r7 policy 9.71 s rc=0
TIME M1-41-verify-r7 adversarial_fuzz 48.26 s rc=0
TIME M1-41-verify-r7 adversarial_fuzz_disk 12.71 s rc=0
TIME M1-41-verify-r7 adversarial_policy 0.38 s rc=0
TIME M1-41-verify-r7 adversarial_regression 8.70 s rc=0
TIME M1-41-verify-r7 adversarial_ordinary 0.59 s rc=0
TIME M1-41-verify-r7 adversarial_gate 1.60 s rc=0
TIME M1-41-verify-r7 adversarial_m1_18 3.54 s rc=0
TIME M1-41-verify-r7 adversarial_ledger 1.13 s rc=0
TIME M1-41-verify-r7 policy_rev4_section10 0.61 s rc=0
TIME M1-41-verify-r7 policy_rev4_properties 8.71 s rc=0
```
