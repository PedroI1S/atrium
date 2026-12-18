# M2S1-09-client · issue #10

- Read the brief, worker rules, S11, S14, S16, M1 peer check and current transport and bridge.
- Wrote Linux S16 peer, client and upgrade tests before implementation. Cargo red run blocked by read-only assigned target and failed sandbox approval. The bridge supplies host verification so the frozen dependency graph stays intact.
- Implemented client framing, generation-scoped streams, independent output accounting, and workspace snapshot and replay.
- Frontend red run — both new tests failed as expected.
- Implemented raw Tauri streams and handlers, workspace reducer, Linux pidfd verification, handshake binding, replacement and macOS interim branches.
- Frontend typecheck passed. Full pnpm test passed 397 tests with 42 unrelated todos. Cargo fmt completed.
- Pending — review, mutation check and Rust verification. Cargo check also hit the read-only target. Escalation returned "approval request failed".
- Run the interim rows on macOS before M2S1-18. Live daemon coverage waits for M2S1-07b.
