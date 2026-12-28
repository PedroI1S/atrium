# issue112-refusal-banner handoff

The banner says "another version of Atrium", with its restart buttons, only when the daemon's `protocol_version` isn't the app's. Any other refusal says that the background service refused this app. The orchestrator ran the tests; see "Verified".

## What changed
1. **The version in the frontend.** `app/src/daemon/protocol-version.json` holds it, `types.ts` exports it as `PROTOCOL_VERSION`, and `delivery_shapes.rs` compares the file with `atrium_protocol::PROTOCOL_VERSION`. Who changes the Rust constant has to change this file too, or that test fails.
2. **The banner** (`ConnectionBanner.tsx`), for an `incompatible` state:

   | `protocol_version` | Text | Buttons |
   |---|---|---|
   | Not the app's | As before | As before; none in a pop-out |
   | The app's | "The background service refused this app", then "Its answer: " and the daemon's message | "Try again" (`reconnect`), in a pop-out too, as in the `failed` state |

   `message` is only shown, never compared.

**The other readers of `incompatible`** need no change: `shell.css` colours both banners by the state's type, and `runShotsIncompatible` (`roundtrip.ts`) waits for the type. Its daemon in `screenshots.py` speaks protocol 0, so that picture still shows the restart banner.

## Tests
The changes to the banner were tried, and the tests named here failed. The one in `delivery_shapes.rs` comes from reading the code.

| Test | Fails when |
|---|---|
| `connection-banner.test.ts`: "protocol %i, another version…" (one older, one newer) | The banner shows the refusal for every `incompatible` state. With `<` in place of `!==`, the newer one fails |
| Same file: "another version with running turns…" | The same, or `replace(true)` becomes `replace(false)` |
| Same file: "the same version…" | The `protocol_version` condition is removed (the old behaviour), or "Try again" doesn't call `reconnect` |
| Same file: "the version decides, not the message" | The condition looks at `message`, for example for "protocol version mismatch" |
| Same file: "a pop-out…" | `!isPopout()` is removed from the restart buttons, or "Try again" is hidden in a pop-out |
| `delivery_shapes.rs`: `the_frontend_has_the_protocol_version_of_the_app` | The number in the JSON file or the Rust constant changes alone |

The banner tests read the version from the JSON file, not from `types.ts`. If somebody writes the number by hand in `types.ts`, they fail as soon as the version changes, not before.

## To verify
From the worktree, in fish. The package store is local to each checkout (`app/pnpm-workspace.yaml`), so an offline install works only once `app/.pnpm-store` is filled; I cloned it from `~/Harness/app` and removed it again.

```
pnpm --dir app install --frozen-lockfile
pnpm --dir app typecheck
pnpm --dir app test
cargo fmt --all -- --check
env CARGO_TARGET_DIR=/Users/pedro/.t-112 cargo clippy --locked -p atrium-app --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-112 cargo test --locked -p atrium-app --test delivery_shapes
```

## Verified (orchestrator, macOS, commit `f12d075e`)
Format, clippy, `pnpm typecheck` and the frontend build are clean. Frontend: 408 tests passed, none failed. `atrium-app`: 108 passed, none failed, 3 ignored.

## Not covered or not certain
- No picture of the new banner was taken, and nobody saw it in the real app. It uses the elements and classes of the `failed` banner.
- The daemon's message is shown as it is: "unverified client" isn't plain language. Better words would have to come from the daemon (`crates/**`), because nothing here may decide by that text.
- Whether "Try again" helps depends on why the app wasn't verified. If nothing changed, the same banner comes back.
