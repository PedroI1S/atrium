// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Hostile S11 (13b's UI path, contract §2).
// The orchestrator wrote these stubs; each `test.todo` is M2S1-13b's, which
// turns it into a real test as it implements it (contract §8).
import { describe, test } from "vitest";

describe("M2S1-13b", () => {
  test.todo("hostile S11: OSC 52 set and query, split across frames");
  test.todo("hostile S11: OSC 8 with file:, javascript:, data: and percent-encoded schemes, and over-long URIs");
  test.todo("hostile S11: 1 MB and control-character titles, and title escapes split across frames");
  test.todo("hostile S11: sixel, iTerm2 and kitty image sequences");
  test.todo("hostile S11: strings shaped like Tauri commands, window labels and capabilities in output, check logs, diffs and config");
});
