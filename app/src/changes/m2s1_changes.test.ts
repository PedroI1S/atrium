// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Views of M2S1-11 (§8 requirements 1-4).
// The orchestrator wrote these stubs; each `test.todo` is M2S1-11's, which
// turns it into a real test as it implements it (contract §8).
import { describe, test } from "vitest";

describe("M2S1-11", () => {
  test.todo("changes: scope switch, base picker (S18), file list (j/k), unified CodeMirror view (n/p), Refresh (r); loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("commit dialog: S5's wording, \"hooks run\"; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("push dialog: the preview, the Unknown wording; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("PR dialog: base, title, body, draft; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("merge dialog: the preview with blockers, the cleaned result; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("refresh: sends `RefreshWorktree` only on S9's gestures (a click or shortcut, opening the Changes or Checks tab or a commit, push or merge dialog), never on a timer, focus change or agent event");
  test.todo("shortcuts: j/k, n/p and r go through the palette and collide with no existing shortcut");
  test.todo("long tasks: no UI-thread task over 50 ms during M2S1-14's benches (requirement 4: the bench's long-task report)");
});
