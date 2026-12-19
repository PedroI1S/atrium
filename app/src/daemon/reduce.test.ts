import { describe, expect, it } from "vitest";
import shapes from "./delivery-shapes.json";
import { ageLabel, initialDaemonState, isThreadDelivery, reduce, runningCount, threadOf, toneOf, type DaemonState } from "./reduce";
import type { Delivery, ThreadSummary } from "./types";

// The same examples `src-tauri/tests/delivery_shapes.rs` checks against the Rust types.
const deliveries = shapes as unknown as Delivery[];
const of = <T extends Delivery["type"]>(type: T) => deliveries.filter((d): d is Extract<Delivery, { type: T }> => d.type === type);
const run = (state: DaemonState, ...ds: Delivery[]) => ds.reduce(reduce, state);
const inbox = of("inbox")[0]!;
const summary = (over: Partial<ThreadSummary>): ThreadSummary => ({ ...inbox.threads[0]!, ...over });

describe("the delivery reducer", () => {
  it("handles every kind of delivery the client sends", () => {
    const kinds = new Set(deliveries.map((d) => d.type));
    expect([...kinds].sort()).toEqual(["connection", "event", "inbox", "inbox_updated", "snapshot", "thread_failed", "thread_removed", "thread_updated"]);
    let state = initialDaemonState();
    for (const d of deliveries) state = reduce(state, d);
    expect(state.connection.type).toBe("closed");
  });

  it("starts not connected, with the list unknown", () => {
    const state = initialDaemonState();
    expect(state.connection).toEqual({ type: "connecting", attempt: 1 });
    expect(state.loaded).toBe(false);
  });

  it("connection replaces the connection state and keeps the list (for the return)", () => {
    const loaded = run(initialDaemonState(), inbox);
    for (const d of of("connection")) {
      const next = reduce(loaded, d);
      expect(next.connection).toEqual(d.state);
      expect(next.order).toEqual(loaded.order);
    }
  });

  it("inbox replaces every thread and the whole inbox, newest thread first", () => {
    const stale = run(initialDaemonState(), { type: "thread_updated", summary: summary({ thread_id: "stale" }) });
    const state = reduce(stale, inbox);
    expect(state.loaded).toBe(true);
    expect(state.order).toEqual(["t-new", "t-old"]);
    expect(Object.keys(state.threads).sort()).toEqual(["t-new", "t-old"]);
    expect(state.inbox.map((i) => i.reason)).toEqual(["approval", "reply"]);
  });

  it("thread_updated replaces one summary, adds an unknown thread, and reorders when it moved", () => {
    const [updated, added] = of("thread_updated");
    const state = run(initialDaemonState(), inbox, updated!);
    expect(state.threads["t-old"]!.state).toEqual({ type: "interrupted", cleanup: "unverified" });
    expect(state.order).toEqual(["t-old", "t-new"]);
    const more = reduce(state, added!);
    expect(more.order).toEqual(["t-third", "t-old", "t-new"]);
  });

  it("keeps the order's identity when a thread changed without moving", () => {
    const state = run(initialDaemonState(), inbox);
    const next = reduce(state, { type: "thread_updated", summary: summary({ title: "Renamed" }) });
    expect(next.order).toBe(state.order);
    expect(next.threads["t-old"]!.title).toBe("Renamed");
  });

  it("thread_removed drops the thread; an unknown one changes nothing", () => {
    const state = run(initialDaemonState(), inbox);
    const next = reduce(state, of("thread_removed")[0]!);
    expect(next.order).toEqual(["t-old"]);
    expect(next.threads["t-new"]).toBeUndefined();
    expect(reduce(next, of("thread_removed")[0]!)).toBe(next);
  });

  it("inbox_updated replaces the inbox", () => {
    const state = run(initialDaemonState(), inbox, of("inbox_updated")[0]!);
    expect(state.inbox).toHaveLength(1);
    expect(state.inbox[0]!.thread_id).toBeNull();
  });

  it("history deliveries leave this state alone and name their thread", () => {
    const state = run(initialDaemonState(), inbox);
    for (const d of [...of("snapshot"), ...of("event"), ...of("thread_failed")]) {
      expect(reduce(state, d)).toBe(state);
      expect(isThreadDelivery(d)).toBe(true);
    }
    expect(threadOf(of("snapshot")[0]!)).toBe("t-old");
    expect(threadOf(of("event")[0]!)).toBe("t-old");
    expect(threadOf(of("thread_failed")[0]!)).toBe("t-gone");
    expect(isThreadDelivery(inbox)).toBe(false);
  });
});

describe("how a thread reads", () => {
  it("every state has a tone and a label", () => {
    const states: ThreadSummary["state"][] = [
      { type: "starting" }, { type: "running" }, { type: "needs_approval" }, { type: "needs_input" }, { type: "idle" },
      { type: "paused", resets_at_ms: null }, { type: "failed", message: "x" }, { type: "interrupted", cleanup: "verified" },
      { type: "interrupted", cleanup: "unverified" }, { type: "ended" },
    ];
    expect(states.map((state) => toneOf(summary({ state, unread: false })).tone)).toEqual(["running", "running", "needs-you", "needs-you", "idle", "needs-you", "failed", "idle", "failed", "idle"]);
    for (const state of states) expect(toneOf(summary({ state })).label).not.toBe("");
  });
  it("an unverified cleanup is never shown as simply stopped (contract §10)", () => {
    expect(toneOf(summary({ state: { type: "interrupted", cleanup: "unverified" } })).label).toBe("Cleanup unverified");
  });
  it("an idle thread with a new reply says so", () => {
    expect(toneOf(summary({ state: { type: "idle" }, unread: true }))).toEqual({ tone: "ready", label: "New reply" });
  });
  it("counts starting and running threads as running", () => {
    const state = run(initialDaemonState(), { type: "inbox", inbox: [], threads: [summary({ thread_id: "a", state: { type: "running" } }), summary({ thread_id: "b", state: { type: "starting" } }), summary({ thread_id: "c", state: { type: "idle" } })] });
    expect(runningCount(state)).toBe(2);
  });
});

describe("ages", () => {
  it("reads as now, minutes, hours and days", () => {
    const t = 1_700_000_000_000;
    expect(ageLabel(t, t + 59_000)).toBe("now");
    expect(ageLabel(t, t + 5 * 60_000)).toBe("5m");
    expect(ageLabel(t, t + 3 * 3_600_000)).toBe("3h");
    expect(ageLabel(t, t + 49 * 3_600_000)).toBe("2d");
    expect(ageLabel(t, t - 1000)).toBe("now");
  });
});

it("updates terminals, marks the snapshot complete and clears stale workspace state on resync", () => {
  const terminal = {
    terminal_id: "t1", worktree_id: "w1", thread_id: null, state: { type: "running" as const }, created_at_ms: 0,
  };
  let s = reduce(initialDaemonState(), { type: "terminal_updated", terminal });
  expect(s.terminals.t1).toEqual(terminal);
  expect(s.workspacesSynced).toBe(false);
  s = reduce(s, { type: "workspaces_synced" });
  expect(s.workspacesSynced).toBe(true);
  s = reduce(s, { type: "worktree_removed", worktree_id: "w1" });
  expect(s.terminals).toEqual({});
  s = reduce(s, { type: "terminal_updated", terminal });
  s = reduce(s, { type: "workspaces_reset" });
  expect(s.terminals).toEqual({});
  expect(s.workspacesSynced).toBe(false);
});

it("keeps bounded finished history while preserving running items", () => {
  let state = initialDaemonState();
  for (let i = 0; i < 35; ++i) {
    state = reduce(state, {
      type: "terminal_updated",
      terminal: {
        terminal_id: String(i), worktree_id: "wt", created_at_ms: i, thread_id: null,
        state: i === 0 ? { type: "running" } : { type: "exited", code: 0, end: "closed", cleanup: "verified" },
      },
    });
    state = reduce(state, {
      type: "git_op_updated",
      op: {
        op_id: String(i), worktree_id: "wt", kind: "commit", started_at_ms: i,
        finished_at_ms: i === 0 ? null : i,
        state: i === 0 ? { type: "running" } : { type: "finished", outcome: { type: "committed", commit: "abc" } },
      },
    });
  }
  expect(Object.keys(state.terminals)).toHaveLength(33);
  expect(Object.keys(state.gitOps)).toHaveLength(21);
  expect(state.terminals[0]?.state.type).toBe("running");
  expect(state.gitOps[0]?.state.type).toBe("running");
  expect(state.terminals[1]).toBeUndefined();
  expect(state.gitOps[1]).toBeUndefined();
});

it("distinguishes an empty snapshot from an unsynced connection", () => {
  const synced = reduce(initialDaemonState(), { type: "workspaces_synced" });
  const reset = reduce(synced, { type: "workspaces_reset" });
  expect(synced.workspaces).toEqual(reset.workspaces);
  expect(synced.workspacesSynced).toBe(true);
  expect(reset.workspacesSynced).toBe(false);
});

it("limits finished checks by sequence and git operations by start time per worktree", () => {
  let s = initialDaemonState();
  for (const tree of ["a", "b"]) {
    for (let i = 22; i >= 0; i--) {
      const id = tree + i;
      s = reduce(s, { type: "check_run_updated", run: {
        run_id: id, worktree_id: tree, workspace_id: "w", seq: i, thread_id: null, trigger: { type: "manual" },
        state: i ? { type: "finished", outcome: { type: "passed" } } : { type: "queued" },
        results: [], complete: !!i, config_sha256: "", slot: null, changed_during_run: null,
        cleanup: null, queued_at_ms: 0, started_at_ms: null, finished_at_ms: i ? 50 - i : null,
      } });
      s = reduce(s, { type: "git_op_updated", op: {
        op_id: id, worktree_id: tree, kind: "commit", started_at_ms: i, finished_at_ms: i ? 50 - i : null,
        state: i ? { type: "finished", outcome: { type: "committed", commit: "abc" } } : { type: "running" },
      } });
    }
  }
  for (const history of [s.checkRuns, s.gitOps]) {
    expect(Object.keys(history)).toHaveLength(42);
    for (const tree of ["a", "b"]) {
      expect(history[tree + 0]).toBeDefined();
      expect(history[tree + 2]).toBeUndefined();
      expect(history[tree + 3]).toBeDefined();
    }
  }
});

it("removes a workspace's trees and terminals and only the named block", () => {
  let s = initialDaemonState();
  for (const id of ["a", "b"]) {
    s = reduce(s, { type: "worktree_updated", worktree: {
      worktree_id: id, workspace_id: id, root_id: "r", path: "/", kind: "main", state: { type: "ready" },
      branch: null, head: null, base: null, git: null, checks: null, threads: [], updated_at_ms: 0,
    } });
    s = reduce(s, { type: "terminal_updated", terminal: {
      terminal_id: id, worktree_id: id, thread_id: null, state: { type: "running" }, created_at_ms: 0,
    } });
    s = reduce(s, { type: "block_updated", block: {
      block_id: id, since_ms: 0, resource: { type: "root", root_id: "r" }, kind: { type: "lock_file", path: "lock" },
    } });
  }
  s = reduce(s, { type: "workspace_removed", workspace_id: "a" });
  expect(Object.keys(s.worktrees)).toEqual(["b"]);
  expect(Object.keys(s.terminals)).toEqual(["b"]);
  expect(Object.keys(s.blocks)).toHaveLength(2);
  s = reduce(s, { type: "block_removed", block_id: "b" });
  expect(Object.keys(s.blocks)).toEqual(["a"]);
});
