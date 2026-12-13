// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Views of M2S1-10 (§8 requirements 1-4).
// The orchestrator wrote these stubs; each `test.todo` is M2S1-10's, which
// turns it into a real test as it implements it (contract §8).
import { describe, test } from "vitest";

describe("M2S1-10", () => {
  test.todo("sidebar: workspaces, worktrees (Main, owned, discovered), threads, checks badge, blocks and their actions; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("add folder (⌘⇧O): loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("workspace settings: name, roots, preset, atrium.toml review and trust, auto_checks with S2's text, slots, notifications; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("new thread (⌘N): provider, preset, location (new worktree with name and free-text base, existing worktree, main checkout); loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("thread header: branch, base, ahead count, preset, checks mode; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("rule editor: the Workspace scope only for workspace threads, Home only for Home threads (rule-form.ts, §3.4)");
  test.todo("Security page: the text for S9, S10 and S16");
  test.todo("Security page: S16 says whether this system checks its daemon, for both values");
  test.todo("archive dialog: keep (the default), remove, delete if merged; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("refresh: sends `RefreshWorktree` only on S9's gestures (a click or shortcut, opening the Changes or Checks tab or a commit, push or merge dialog), never on a timer, focus change or agent event");
  test.todo("shortcuts: ⌘⇧O and ⌘N go through the palette and collide with no existing shortcut");
  test.todo("long tasks: no UI-thread task over 50 ms during M2S1-14's benches (requirement 4: the bench's long-task report)");
});
