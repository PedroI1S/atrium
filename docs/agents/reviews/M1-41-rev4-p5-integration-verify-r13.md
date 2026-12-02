# M1-41-rev4-p5-integration (P5): verification of round 13 (integrated review 2)

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-02. Temporary branch = branch @ `c5bb179` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0; protocol, typecheck, vitest 373/373, build. Notes: `adversarial_gate` went from 0.4 s to 21.4 s, the cost of round 13's regression fixtures (4,096 `.ssh` files, 4,097 redirects); `adversarial_fuzz` 37.0 s (round 12: 30.2 s), still close to its 40 s limit.

```
##### M1-41-verify-r13 801dddc,
FMT_OK
CLIPPY_OK
workspace rc=0
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.86 s rc=0
TIME dev-linux adversarial_fuzz 22.50 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.18 s rc=0
TIME dev-linux adversarial_regression 1.97 s rc=0
TIME dev-linux adversarial_ordinary 0.29 s rc=0
TIME dev-linux adversarial_gate 0.15 s rc=0
TIME dev-linux adversarial_m1_18 0.98 s rc=0
TIME dev-linux adversarial_ledger 0.25 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r13 policy 7.47 s rc=0
TIME M1-41-verify-r13 adversarial_fuzz 37.04 s rc=0
TIME M1-41-verify-r13 adversarial_fuzz_disk 5.75 s rc=0
TIME M1-41-verify-r13 adversarial_policy 0.33 s rc=0
TIME M1-41-verify-r13 adversarial_regression 5.86 s rc=0
TIME M1-41-verify-r13 adversarial_ordinary 0.39 s rc=0
TIME M1-41-verify-r13 adversarial_gate 21.35 s rc=0
TIME M1-41-verify-r13 adversarial_m1_18 1.51 s rc=0
TIME M1-41-verify-r13 adversarial_ledger 0.36 s rc=0
TIME M1-41-verify-r13 policy_rev4_section10 0.18 s rc=0
TIME M1-41-verify-r13 policy_rev4_properties 2.41 s rc=0
```
