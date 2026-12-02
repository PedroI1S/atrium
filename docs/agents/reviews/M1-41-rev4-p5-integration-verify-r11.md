# M1-41-rev4-p5-integration (P5): verification of round 11

Orchestrator, rodrigo's shift, **Linux** (power profile: balanced), 2026-12-02. Temporary branch = branch @ `e57f750` + `dev` (clean merge). **Green:** fmt, clippy, workspace rc=0; protocol, typecheck, vitest 373/373, build. Fuzz 26.0 s against `dev`'s 23.3 s; `policy` 1.5×, `adversarial_regression` 2.6×. With review 11's approve, D-120 is met.

```
##### M1-41-verify-r11 e4d1880,
FMT_OK
CLIPPY_OK
workspace rc=0
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.18 s rc=0
TIME dev-linux adversarial_fuzz 23.28 s rc=0
TIME dev-linux adversarial_fuzz_disk n/a
TIME dev-linux adversarial_policy 0.19 s rc=0
TIME dev-linux adversarial_regression 2.11 s rc=0
TIME dev-linux adversarial_ordinary 0.22 s rc=0
TIME dev-linux adversarial_gate 0.14 s rc=0
TIME dev-linux adversarial_m1_18 0.90 s rc=0
TIME dev-linux adversarial_ledger 0.24 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r11 policy 7.92 s rc=0
TIME M1-41-verify-r11 adversarial_fuzz 26.03 s rc=0
TIME M1-41-verify-r11 adversarial_fuzz_disk 6.13 s rc=0
TIME M1-41-verify-r11 adversarial_policy 0.30 s rc=0
TIME M1-41-verify-r11 adversarial_regression 5.59 s rc=0
TIME M1-41-verify-r11 adversarial_ordinary 0.46 s rc=0
TIME M1-41-verify-r11 adversarial_gate 0.42 s rc=0
TIME M1-41-verify-r11 adversarial_m1_18 1.66 s rc=0
TIME M1-41-verify-r11 adversarial_ledger 0.34 s rc=0
TIME M1-41-verify-r11 policy_rev4_section10 0.16 s rc=0
TIME M1-41-verify-r11 policy_rev4_properties 2.30 s rc=0
```
