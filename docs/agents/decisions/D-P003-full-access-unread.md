# D-P003: under Full Access, a call Atrium can't read in full runs without asking

**2026-12-14, decided by Pedro** under D-013, while M2S1-06 was being prepared. It amends D-223 and D-225 for the FullAccess preset only.

**The contradiction.** S1's table, which Pedro confirmed the same day (D-P002), gives Allow\* for an Unread part under FullAccess. D-223 and D-225, which he accepted for M1 (D-240), and the code ask in every setting, FullAccess included. He was shown both, with what each one means, and chose "Passar direto" (let it run).

- **Rule:** under FullAccess, a call with an Unread part is Allow\*, for every kind of call. Examples: `make`, `python x.py`, a line with `$VAR`, or a search that stops at its cap.
- **What still comes first:** too large (Deny), a hard-deny hit, including one that only the best-effort pass finds, a Deny rule, a multiply-linked file (Ask), an exhausted budget (Ask) and a directory change (Ask, D-218).
- **Not changed:** every other preset still asks. An unscoped Any rule still covers no Unread part. S1's text said otherwise, and it is corrected to match D-223, because the question put to Pedro was only about Full Access.
- **Accepted cost:** a command can hide a credential read from Atrium (`cat "$X"`), and under Full Access it then runs without being shown. rev 4 §0 says why no parser can prevent that: real limits for Full Access come from the sandbox (D-044).
- **No one has this today:** Home threads use the Home preset, and workspace threads, which can choose FullAccess, arrive with M2 stage 1.

**The same contract change** also closes a gap: the ledger can't know a thread's workspace, so `ApprovalLedger::resolve` takes a `RuleScope` that the daemon builds (§3.4).
