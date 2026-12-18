// @vitest-environment happy-dom
// M2 stage 1 tests (contract docs/contracts/m2-stage1.md §8, M2S1-17; CR-27): the "Thinking"
// section, over the real transcript model and the real row component.
import { createComponent, createSignal } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentEvent, StoredEvent } from "../daemon/types";
import { type MessageItem, type Row, Transcript } from "./transcript";

vi.mock("../platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../platform")>()),
  openLink: async () => {},
  revealPath: async () => {},
}));

import { ThinkingRow } from "../ui/Transcript";

let nextId = 1;
const ev = (event: AgentEvent): StoredEvent => {
  const id = nextId++;
  return { id, thread_id: "t1", envelope: { incarnation: 1, seq: id, at_ms: 1_000 + id, event } };
};
const delta = (text: string): AgentEvent => ({ type: "message_delta", message_id: "r1", kind: "reasoning", text });
/** A thought that was streamed: the completion carries only counts. */
const streamed = (elapsed_ms?: number): AgentEvent => ({ type: "message_completed", message_id: "r1", kind: "reasoning", body: { type: "streamed", chars: 0, deltas: 0, sha256: "" }, elapsed_ms });
/** A thought the agent showed no text of. */
const textless = (elapsed_ms?: number): AgentEvent => ({ type: "message_completed", message_id: "r1", kind: "reasoning", body: { type: "inline", text: "" }, elapsed_ms });

function transcript(...events: AgentEvent[]): Transcript {
  nextId = 1;
  const t = new Transcript();
  t.apply(events.map(ev));
  return t;
}

const thinkingRows = (t: Transcript) => t.rows().filter((r): r is Extract<Row, { type: "thinking" }> => r.type === "thinking");

let dispose: (() => void) | null = null;
function unmount() {
  dispose?.();
  dispose = null;
  document.body.innerHTML = "";
}
afterEach(unmount);

/** Renders the transcript's one thought; `refresh` re-reads it, as a new batch of events does. */
function show(t: Transcript) {
  const rows = thinkingRows(t);
  expect(rows).toHaveLength(1);
  const item: MessageItem = rows[0]!.item;
  const [tick, setTick] = createSignal(0);
  const el = document.body.appendChild(document.createElement("div"));
  dispose = render(() => createComponent(ThinkingRow, { item, tick }), el);
  return {
    el,
    button: () => el.querySelector("button"),
    time: () => el.querySelector(".think-time")?.textContent ?? null,
    refresh: () => setTick((n) => n + 1),
  };
}

describe("M2S1-17: thinking in the transcript", () => {
  it("a reasoning message shows its time and is closed by default", () => {
    const row = show(transcript(delta("Seven appears "), delta("twenty times."), streamed(2_459)));
    expect(row.el.textContent).toContain("Thinking");
    // Cut to a tenth, as the Markdown export writes it.
    expect(row.time()).toBe("2.4 s");
    expect(row.button()!.getAttribute("aria-expanded")).toBe("false");
    expect(row.el.textContent).not.toContain("Seven appears");
  });

  it("it opens only when there is text, also from the keyboard", () => {
    const row = show(transcript(delta("First.\n\nSecond."), streamed(100)));
    const button = row.button()!;
    // A native button: the browser turns Enter and Space into a click and Tab reaches it.
    expect(button.tagName).toBe("BUTTON");
    expect(button.type).toBe("button");
    expect(button.tabIndex).toBe(0);
    button.focus();
    expect(document.activeElement).toBe(button);
    button.click();
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect([...row.el.querySelectorAll(".md")].map((b) => b.textContent)).toEqual(["First.", "Second."]);
    button.click();
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(row.el.querySelector(".md")).toBeNull();
  });

  it("time-only reasoning shows no expander", () => {
    const row = show(transcript(textless(2_400)));
    expect(row.time()).toBe("2.4 s");
    expect(row.button()).toBeNull();
    expect(row.el.querySelector("[aria-expanded]")).toBeNull();
    expect(row.el.querySelector(".md")).toBeNull();
  });

  it("reasoning text goes through the sanitized markdown path", () => {
    const hostile = '**bold** <img src=x onerror="alert(1)"> [run](javascript:alert(1)) <script>alert(2)</script>';
    const row = show(transcript(delta(hostile), streamed(10)));
    row.button()!.click();
    const md = row.el.querySelector(".md.reasoning")!;
    expect(md.querySelector("strong")!.textContent).toBe("bold");
    expect(md.querySelector("img, script, a, [onerror]")).toBeNull();
    expect(md.textContent).toContain("<script>alert(2)</script>");
  });

  it("text without elapsed_ms shows no time, never 0", () => {
    // Completed without a time, and cut off by the session's end before any completion.
    const ends: AgentEvent[] = [streamed(), { type: "session_ended", exit_code: 0, reason: null }];
    for (const end of ends) {
      const row = show(transcript(delta("Hmm."), end));
      expect(row.time()).toBeNull();
      expect(row.el.textContent).toContain("Thinking");
      expect(row.el.textContent).not.toMatch(/\d/);
      expect(row.button()).not.toBeNull();
      unmount();
    }
  });

  it("neither text nor time shows nothing", () => {
    expect(transcript(textless()).rows()).toEqual([]);
    expect(transcript(delta("\n\n"), streamed()).rows()).toEqual([]);
  });

  it("a thought that starts with only spaces shows as soon as text follows", () => {
    // No newline: the spaces already make an open block, which later text grows in place.
    const t = transcript(delta("  "));
    // Reading the rows here caches them while there is nothing to show.
    expect(thinkingRows(t)).toEqual([]);
    t.apply([ev(delta("Now a thought."))]);
    expect(thinkingRows(t)).toHaveLength(1);
  });

  it("the running dot is announced while the thought is open, and is gone after", () => {
    const t = transcript(delta("Hmm."));
    const row = show(t);
    const dot = () => row.el.querySelector(".dot");
    expect(dot()!.getAttribute("aria-label")).toBe("In progress");
    expect(dot()!.getAttribute("role")).toBe("img");
    expect(dot()!.hasAttribute("aria-hidden")).toBe(false);
    t.apply([ev(streamed(1_000))]);
    row.refresh();
    expect(dot()).toBeNull();
  });

  it("a time under a tenth of a second reads < 0.1 s, never 0.0 s", () => {
    for (const [ms, shown] of [[0, "< 0.1 s"], [99, "< 0.1 s"], [100, "0.1 s"]] as const) {
      const t = transcript(textless(ms));
      const row = show(t);
      expect(row.time()).toBe(shown);
      // Display only: the recorded time is kept as it is.
      expect(thinkingRows(t)[0]!.item.elapsedMs).toBe(ms);
      unmount();
    }
  });

  it("an open section takes text that arrives later, and the time when it completes", () => {
    const t = transcript(delta("One"));
    const row = show(t);
    expect(row.time()).toBeNull();
    row.button()!.click();
    t.apply([ev(delta(" and two.\n\nThree."))]);
    row.refresh();
    expect([...row.el.querySelectorAll(".md")].map((b) => b.textContent)).toEqual(["One and two.", "Three."]);
    t.apply([ev(streamed(1_000))]);
    row.refresh();
    expect(row.time()).toBe("1.0 s");
    expect(row.button()!.getAttribute("aria-expanded")).toBe("true");
  });

  it("a thought with no text gets its row when it completes, and a snapshot gives the same", () => {
    const t = transcript({ type: "turn_started", turn: 1 });
    expect(t.rows()).toEqual([]);
    const completion = ev(textless(5));
    t.apply([completion]);
    expect(thinkingRows(t).map((r) => r.item.elapsedMs)).toEqual([5]);
    const loaded = new Transcript();
    loaded.load([completion], false, false);
    expect(thinkingRows(loaded).map((r) => r.item.elapsedMs)).toEqual([5]);
  });
});
