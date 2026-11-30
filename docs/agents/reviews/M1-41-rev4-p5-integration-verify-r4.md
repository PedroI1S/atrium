# M1-41-rev4-p5-integration (P5): verification of round 4

Orchestrator, rodrigo's shift, **Linux**, 2026-11-30. Temporary branch = branch @ `29fc5b3` + `dev` (clean merge).

```
##### M1-41-verify-r4 2e720c3,
FMT_OK
CLIPPY_FAIL
    random_spellings_of_sensitive_paths_are_always_hard_denied
test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 70.62s
    round_5_blocker_1_searches_and_walkers_reaching_a_folder_linked_into_ssh
    round_6_items_1_and_2_generated_globs_and_readers_reaching_a_linked_folder
test result: FAILED. 55 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.89s
workspace rc=101
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
PROTO_OK
TC_OK
[2m      Tests [22m [1m[32m373 passed[39m[22m[90m (373)[39m
BUILD_OK
TIME dev-linux policy 5.58 s rc=0
TIME dev-linux adversarial_fuzz 25.34 s rc=0
TIME dev-linux adversarial_policy 0.19 s rc=0
TIME dev-linux adversarial_regression 2.16 s rc=0
TIME dev-linux adversarial_ordinary 0.31 s rc=0
TIME dev-linux adversarial_gate 0.15 s rc=0
TIME dev-linux adversarial_m1_18 0.94 s rc=0
TIME dev-linux adversarial_ledger 0.25 s rc=0
TIME dev-linux policy_rev4_section10 n/a
TIME dev-linux policy_rev4_properties n/a
TIME M1-41-verify-r4 policy 12.04 s rc=0
TIME M1-41-verify-r4 adversarial_fuzz 64.58 s rc=101
TIME M1-41-verify-r4 adversarial_policy 0.55 s rc=0
TIME M1-41-verify-r4 adversarial_regression 18.02 s rc=101
TIME M1-41-verify-r4 adversarial_ordinary 1.20 s rc=0
TIME M1-41-verify-r4 adversarial_gate 3.02 s rc=0
TIME M1-41-verify-r4 adversarial_m1_18 7.12 s rc=0
TIME M1-41-verify-r4 adversarial_ledger 1.88 s rc=0
TIME M1-41-verify-r4 policy_rev4_section10 0.83 s rc=0
TIME M1-41-verify-r4 policy_rev4_properties 19.66 s rc=0
```

Workspace: **1128 passed, 3 failed** (round 3: 1098/24). Clippy: 1 error (`clippy::type_complexity`, `gate.rs` `CachedSet::key`). The protected-set cache did not improve the timings: `adversarial_fuzz` 64.6 s against `dev`'s 25.3 s (it fails its own 40 s limit), `adversarial_regression` 18.0 s against 2.2 s, `policy` 12.0 s against 5.6 s.
