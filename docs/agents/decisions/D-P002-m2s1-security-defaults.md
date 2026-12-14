# D-P002: S1, S2, S16 and the macOS 14.2 minimum are confirmed

**2026-12-14, decided by Pedro** under D-013. rodrigo adopted these in D-245 and D-256, and Pedro's confirmation was open. All four stand as written in `docs/contracts/m2-stage1.md`:

- **S1, presets for workspace threads:** the contract's table, with Normal as the default.
- **S2, checks:** only the main checkout's `atrium.toml`, trusted by the hash of its exact bytes. Automatic checks are off by default.
- **S16, daemon identity:** stays in stage 1. The macOS half still needs its demonstration on a Mac before M2S1-18 starts.
- **macOS 14.2** is the minimum version, for the reason in D-256.

S1 does not settle how often Atrium asks. That is the auto-approved command list (D-240), which has not started.
