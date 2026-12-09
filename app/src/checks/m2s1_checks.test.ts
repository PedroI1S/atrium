// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Checks view and the ChecksFailed card (§8 requirements 1-4).
// The orchestrator wrote these stubs; each `test.todo` is M2S1-12's, which
// turns it into a real test as it implements it (contract §8).
import { describe, test } from "vitest";

describe("M2S1-12", () => {
  test.todo("checks: the run list, Run (⌘⇧R), Cancel (⌘.), the output view (S15), the config banner; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("output view: the \"[atrium: N bytes omitted]\" and \"[atrium: showing output from now]\" markers (S15)");
  test.todo("ChecksFailed inbox card: attention_detail with an Open action (InboxCard.tsx)");
  test.todo("inbox.ts: ChecksFailed's rows in the rank and group tables, below CleanupUnverified");
  test.todo("refresh: sends `RefreshWorktree` only on S9's gestures (a click or shortcut, opening the Changes or Checks tab or a commit, push or merge dialog), never on a timer, focus change or agent event");
  test.todo("shortcuts: ⌘⇧R and ⌘. go through the palette and collide with no existing shortcut");
  test.todo("long tasks: no UI-thread task over 50 ms during M2S1-14's benches (requirement 4: the bench's long-task report)");
});
