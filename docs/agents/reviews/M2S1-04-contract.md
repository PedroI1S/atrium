# Terminal contract review for #32

**Approve, zero open findings.** Codex Sol reviewed `25c10739` against `248ab703` on 2026-12-15.

The exit future and login-shell signatures match the implementation at `ac3a7110` and D-248. The exit wait supports concurrent close, preserves the shell for reaping and can be dropped safely. The login-shell contract records the fallback, failure conditions and blocking behavior. Section 2 records the dependency choice from CR-31. The reviewer checked the diff, signatures and consistency with S10 and S13. The implementation is reviewed in #31.
