import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { perf, resetPerf } from "../chat/perf";
import type { Delivery, ThreadDelivery, ThreadSummary } from "./types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>, options?: unknown) => Promise<unknown>>();
let activeChannel: { onmessage?: (frame: unknown) => void } | undefined;

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class MockChannel {
    onmessage?: (frame: unknown) => void;
    constructor() {
      activeChannel = this;
    }
  },
  invoke: (cmd: string, args?: Record<string, unknown>, options?: unknown) => invokeMock(cmd, args, options),
}));

vi.mock("../platform", () => ({
  inTauri: true,
}));

import { attach, daemon, viewThread, openStream, daemonCheckActive } from "./client";

const baseSummary: ThreadSummary = {
  thread_id: "t-old",
  title: "Initial",
  provider: "claude",
  model: "sonnet",
  location: { type: "home" },
  state: { type: "idle" },
  enforcement: null,
  incarnation: 1,
  native_session_id: "s-1",
  last_event: 40,
  unread: false,
  pending_approvals: 0,
  pending_questions: 0,
  attention_since_ms: null,
  attention_detail: null,
  created_at_ms: 1_700_000_000_000,
  updated_at_ms: 1_700_000_000_000,
};

const eventDelivery = (id: number, text: string): Delivery => ({
  type: "event",
  event: {
    id,
    thread_id: "t-old",
    envelope: {
      incarnation: 1,
      seq: id,
      at_ms: 1_700_000_000_000 + id,
      event: { type: "message_delta", message_id: "m-1", kind: "assistant", text },
    },
  },
});

const ackCalls = () =>
  invokeMock.mock.calls
    .filter(([cmd]) => cmd === "bridge_ack")
    .map(([, args]) => args?.seq);

describe("bridge client batch receive path", () => {
  beforeEach(async () => {
    vi.useFakeTimers();
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
    resetPerf();
    activeChannel = undefined;
    await attach();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("applies a batch in order, records per-delivery timings, and acknowledges the last seq", () => {
    const seen: ThreadDelivery[] = [];
    const stop = viewThread("t-old", (d) => seen.push(d));

    activeChannel!.onmessage!({
      batch: [
        { seq: 1, delivery: { type: "connection", state: { type: "connected", daemon_version: "0.0.0", daemon_pid: 1 } } },
        { seq: 2, delivery: { type: "inbox", threads: [baseSummary], inbox: [] } },
        { seq: 3, delivery: eventDelivery(41, "one ") },
        { seq: 4, delivery: eventDelivery(42, "two") },
        { seq: 5, delivery: { type: "thread_updated", summary: { ...baseSummary, title: "Updated" } } },
      ],
    });

    expect(daemon().connection.type).toBe("connected");
    expect(daemon().loaded).toBe(true);
    expect(daemon().threads["t-old"]?.title).toBe("Updated");
    expect(seen.map((d) => (d.type === "event" ? d.event.id : -1))).toEqual([41, 42]);
    expect(perf.counts["deliver:connection"]).toBe(1);
    expect(perf.counts["deliver:inbox"]).toBe(1);
    expect(perf.counts["deliver:event"]).toBe(2);
    expect(perf.counts["deliver:thread_updated"]).toBe(1);

    expect(ackCalls()).toEqual([]);
    vi.advanceTimersByTime(16);
    expect(ackCalls()).toEqual([5]);

    stop();
  });

  it("handles a mix of batch and single frames in order", () => {
    const seen: number[] = [];
    const stop = viewThread("t-old", (d) => {
      if (d.type === "event") seen.push(d.event.id);
    });

    activeChannel!.onmessage!({ seq: 6, delivery: eventDelivery(43, "a") });
    activeChannel!.onmessage!({
      batch: [
        { seq: 7, delivery: eventDelivery(44, "b") },
        { seq: 8, delivery: eventDelivery(45, "c") },
      ],
    });
    activeChannel!.onmessage!({
      seq: 9,
      delivery: { type: "thread_updated", summary: { ...baseSummary, title: "Final" } },
    });
    activeChannel!.onmessage!({ batch: [] });

    expect(seen).toEqual([43, 44, 45]);
    expect(daemon().threads["t-old"]?.title).toBe("Final");

    vi.advanceTimersByTime(16);
    expect(ackCalls()).toEqual([9]);

    vi.advanceTimersByTime(32);
    expect(ackCalls()).toEqual([9]);

    stop();
  });

  it("continues applying and acknowledges the last seq when one item in a batch throws", () => {
    const stop = viewThread("t-old", (d) => {
      if (d.type === "event" && d.event.id === 50) throw new Error("boom");
    });

    expect(() =>
      activeChannel!.onmessage!({
        batch: [
          { seq: 10, delivery: eventDelivery(50, "bad") },
          { seq: 11, delivery: { type: "thread_updated", summary: { ...baseSummary, title: "AfterError" } } },
        ],
      }),
    ).toThrow("boom");

    expect(daemon().threads["t-old"]?.title).toBe("AfterError");
    vi.advanceTimersByTime(16);
    expect(ackCalls()).toEqual([11]);

    stop();
  });

  it("logs every later error in a batch via console.error and rethrows the first", () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const stop = viewThread("t-old", (d) => {
        if (d.type === "event") {
          if (d.event.id === 60) throw new Error("boom-1");
          if (d.event.id === 61) throw new Error("boom-2");
          if (d.event.id === 62) throw new Error("boom-3");
        }
      });

      expect(() =>
        activeChannel!.onmessage!({
          batch: [
            { seq: 20, delivery: eventDelivery(60, "one") },
            { seq: 21, delivery: eventDelivery(61, "two") },
            { seq: 22, delivery: eventDelivery(62, "three") },
            { seq: 23, delivery: { type: "thread_updated", summary: { ...baseSummary, title: "AfterMultipleErrors" } } },
          ],
        }),
      ).toThrow("boom-1");

      expect(daemon().threads["t-old"]?.title).toBe("AfterMultipleErrors");
      expect(errSpy).toHaveBeenCalledTimes(2);
      expect((errSpy.mock.calls[0]?.[1] as Error)?.message).toBe("boom-2");
      expect((errSpy.mock.calls[1]?.[1] as Error)?.message).toBe("boom-3");

      vi.advanceTimersByTime(16);
      expect(ackCalls()).toEqual([23]);

      stop();
    } finally {
      errSpy.mockRestore();
    }
  });
});

it("keeps hostile terminal bytes on the stream channel, including OSC links and a megabyte title", async () => {
  invokeMock.mockReset().mockResolvedValue(7);
  const chunks: Uint8Array[] = [];
  const notices: unknown[] = [];
  const stream = await openStream({ type: "attach_terminal", terminal_id: "term_1", cols: 80, rows: 24 }, {
    data: bytes => chunks.push(bytes),
    dropped: count => notices.push(count),
    closed: reason => notices.push(reason),
  });
  const channel = activeChannel!;
  const control = "\x1b]52;c;eA==\x07\x1b]8;;file:///private\x07\x1b]8;;javascript:alert(1)\x07\x1b]0;";
  const bytes = new TextEncoder().encode(control + "x".repeat(1024 * 1024) + "\x07");
  for (let i = 0; i < bytes.length; i += 65536) channel.onmessage!(bytes.slice(i, i + 65536).buffer);
  expect(chunks.reduce((sum, c) => sum + c.byteLength, 0)).toBe(bytes.length);
  expect(chunks[0]).toEqual(bytes.slice(0, 65536));

  const input = new Uint8Array([0, 255]);
  await stream.input(input);
  expect(invokeMock).toHaveBeenLastCalledWith("bridge_stream_input", input, { headers: { "x-atrium-stream": "7" } });
  channel.onmessage!({ type: "stream_input_dropped", bytes: 2 });
  channel.onmessage!({ type: "stream_closed", reason: { type: "terminal_exited" } });
  expect(notices).toEqual([2, { type: "terminal_exited" }]);
  await expect(stream.input(input)).rejects.toThrow();
  expect(new Set(invokeMock.mock.calls.map(([name]) => name))).toEqual(
    new Set(["bridge_open_stream", "bridge_stream_input", "bridge_stream_ack"]),
  );
  invokeMock.mockResolvedValueOnce(false);
  expect(await daemonCheckActive()).toBe(false);
  expect(invokeMock).toHaveBeenLastCalledWith("daemon_check_active", undefined, undefined);
});

it("acknowledges early frames together after consumption, then detaches the same token", async () => {
  invokeMock.mockReset().mockResolvedValue(42);
  const data = vi.fn(() => {
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "bridge_stream_ack")).toHaveLength(0);
  });
  const opening = openStream({ type: "attach_terminal", terminal_id: "term", cols: 80, rows: 24 },
    { data, dropped: vi.fn(), closed: vi.fn() });
  activeChannel!.onmessage!(new ArrayBuffer(8));
  activeChannel!.onmessage!(new ArrayBuffer(3));
  expect(data).toHaveBeenCalledTimes(2);
  expect(invokeMock).toHaveBeenCalledTimes(1);
  const stream = await opening;
  expect(invokeMock).toHaveBeenLastCalledWith("bridge_stream_ack", { token: 42, count: 2 }, undefined);
  activeChannel!.onmessage!({ type: "stream_input_dropped", bytes: 52 });
  expect(invokeMock).toHaveBeenLastCalledWith("bridge_stream_ack", { token: 42, count: 1 }, undefined);
  const failure = { kind: "rejected", code: "busy", unaccepted: 17, message: "queue full" };
  invokeMock.mockRejectedValueOnce(failure);
  await expect(stream.input(new Uint8Array(100000))).rejects.toEqual(failure);
  await stream.detach();
  expect(invokeMock).toHaveBeenLastCalledWith("bridge_detach_stream", { token: 42 }, undefined);
});
