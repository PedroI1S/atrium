# M1-41-rev4-p5-integration (P5): verification of round 5

Orchestrator, rodrigo's shift, **Linux**, 2026-11-30. Temporary branch = branch @ `f95d301` + `dev` (clean merge).

```
##### M1-41-verify-r5 6d97ad3,
FMT_OK
CLIPPY_FAIL
    random_spellings_of_sensitive_paths_are_always_hard_denied
test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 68.49s
workspace rc=101
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.95 s rc=0
TIME dev-linux adversarial_fuzz 21.54 s rc=0
TIME dev-linux adversarial_policy 0.19 s rc=0
TIME dev-linux adversarial_regression 2.26 s rc=0
TIME dev-linux adversarial_ordinary 0.25 s rc=0
TIME dev-linux adversarial_gate 0.16 s rc=0
TIME dev-linux adversarial_m1_18 1.09 s rc=0
TIME dev-linux adversarial_ledger 0.25 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r5 policy 11.30 s rc=0
TIME M1-41-verify-r5 adversarial_fuzz 49.66 s rc=101
TIME M1-41-verify-r5 adversarial_policy 0.57 s rc=0
TIME M1-41-verify-r5 adversarial_regression 18.57 s rc=0
TIME M1-41-verify-r5 adversarial_ordinary 1.13 s rc=0
TIME M1-41-verify-r5 adversarial_gate 3.14 s rc=0
TIME M1-41-verify-r5 adversarial_m1_18 7.36 s rc=0
TIME M1-41-verify-r5 adversarial_ledger 1.92 s rc=0
TIME M1-41-verify-r5 policy_rev4_section10 0.82 s rc=0
TIME M1-41-verify-r5 policy_rev4_properties 20.34 s rc=0
```

Workspace: **1133 passed, 1 failed** (the fuzz test's 40 s limit: 68.5 s). Clippy: 5 errors (needless borrows, `dev/deny.rs` 683, 689, 695, 698, 2181). The round 5 timing work changed nothing measurable: the suites are still 2–9× slower than `dev`.
