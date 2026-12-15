# D-P004: S1's contained paths and recursive reads, made precise

**2026-12-14, decided by Pedro** under D-013, while M2S1-06 was being built. It makes S1's definitions precise and changes no row of its table.

Two cases S1 didn't settle, both decided on the safe side:

- **A link outside the folder that points inside it.** Deleting or moving it is not "contained": what the call changes is the link, and the link is outside. In general a path is contained only if both what it leads to and the entry it names (its folder resolved, plus its last name) are inside the folder. So a call through a link inside that leads out isn't contained either.
- **Recursive searches** (a file tool's, or a command on Home's read-only list) of the home folder, of a folder that holds it, or of one that holds Atrium's paths or a credential store, existing or not, are "any other Clear part": they ask in Careful and Normal. rev 4 still comes first: a root that reaches a store that asks is a Store hit, so it asks in Trusted too, and one that holds Atrium's data is a hard deny.

**Why:** a contained write is allowed without asking from Normal up. A rule that looked only at a link's target, or that took a search of the whole home folder for a plain read, would let a call reach further than the folder S1 promises to stay in.

**Where:** `m2-stage1.md` S1's definitions; tests in `crates/atrium-core/tests/m2s1_policy.rs`.
