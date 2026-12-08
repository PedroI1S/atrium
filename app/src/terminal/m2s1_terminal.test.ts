// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Terminal view and S11 (§8 requirements 1-4).
// The orchestrator wrote these stubs; each `test.todo` is M2S1-12's, which
// turns it into a real test as it implements it (contract §8).
import { describe, test } from "vitest";

describe("M2S1-12", () => {
  test.todo("terminal tabs: WebGL with a DOM fallback, fit addon, 10k lines of client scrollback; loading, empty, error and blocked states, screenshotted light and dark");
  test.todo("reattach: shows the \"[earlier output not kept]\" line and sends a resize (S10)");
  test.todo("dropped input: StreamInputDropped shows a notice (S10)");
  test.todo("S11: OSC 52 is off (no clipboard write)");
  test.todo("S11: no image protocol is enabled");
  test.todo("S11: OSC 8 links to file: and javascript: don't open; allowed links open only on a click, under m1.md §12's rules");
  test.todo("S11: a 1 MB title is cut to 80 characters");
  test.todo("S11: no output string selects a Tauri command, a window label or a capability");
  test.todo("shortcuts: terminal shortcuts go through the palette and collide with no existing shortcut");
  test.todo("long tasks: no UI-thread task over 50 ms during M2S1-14's benches (requirement 4: the bench's long-task report)");
});
