// M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md §8, M2S1-17; CR-27).
// Bodies are M2S1-17's.
import { describe, it } from "vitest";

describe("M2S1-17: thinking in the transcript", () => {
  it.todo("a reasoning message shows its time and is closed by default");
  it.todo("it opens only when there is text, also from the keyboard");
  it.todo("time-only reasoning shows no expander");
  it.todo("reasoning text goes through the sanitized markdown path");
  it.todo("text without elapsed_ms shows no time, never 0");
  it.todo("neither text nor time shows nothing");
});
