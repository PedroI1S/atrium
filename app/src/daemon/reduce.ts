// What a window knows from the daemon besides thread histories: the connection, the thread
// list and the inbox. A pure reducer over deliveries, tested in reduce.test.ts.

import type { ConnectionState, Delivery, InboxItem, ThreadDelivery, ThreadSummary } from "./types";

import type { ServerMessage, WorkspaceSummary, WorktreeSummary, Block, TerminalSummary, CheckRunSummary, GitOpSummary } from "../../../crates/atrium-protocol/bindings/protocol";

export type WindowDelivery = Delivery | { type: "workspaces_reset" } | Extract<ServerMessage, { type:
  "workspace_updated" | "workspace_removed" | "worktree_updated" | "worktree_removed" |
  "block_updated" | "block_removed" | "terminal_updated" | "check_run_updated" | "git_op_updated" | "workspaces_synced"
}>;

interface WorkspaceState {
  workspacesSynced: boolean;
  workspaces: Readonly<Record<string, WorkspaceSummary>>;
  worktrees: Readonly<Record<string, WorktreeSummary>>;
  blocks: Readonly<Record<string, Block>>;
  terminals: Readonly<Record<string, TerminalSummary>>;
  checkRuns: Readonly<Record<string, CheckRunSummary>>;
  gitOps: Readonly<Record<string, GitOpSummary>>;
}

const emptyWorkspaceState = (): WorkspaceState => ({
  workspacesSynced: false, workspaces: {}, worktrees: {}, blocks: {}, terminals: {}, checkRuns: {}, gitOps: {},
});

export interface DaemonState extends WorkspaceState {
  connection: ConnectionState;
  /** False until the first `inbox` delivery of this connection: the list isn't known yet. */
  loaded: boolean;
  threads: Readonly<Record<string, ThreadSummary>>;
  /** Thread ids, most recently updated first. */
  order: readonly string[];
  /** Ranked by the daemon. */
  inbox: readonly InboxItem[];
}

export const initialDaemonState = (): DaemonState => ({ ...emptyWorkspaceState(), connection: { type: "connecting", attempt: 1 }, loaded: false, threads: {}, order: [], inbox: [] });

function ordered(threads: Readonly<Record<string, ThreadSummary>>): string[] {
  return Object.values(threads)
    .sort((a, b) => b.updated_at_ms - a.updated_at_ms || b.created_at_ms - a.created_at_ms || (a.thread_id < b.thread_id ? -1 : 1))
    .map((t) => t.thread_id);
}

function keep<T>(items: Readonly<Record<string, T>>, test: (item: T) => boolean): Record<string, T> {
  return Object.fromEntries(Object.entries(items).filter(([, item]) => test(item)));
}

// Mirror the snapshot cache's retention rules in long-lived windows.
// Active items do not count against finished history.
function withHistory<T>(
  items: Readonly<Record<string, T>>, id: string, item: T, limit: number, order: (entry: T) => number | null,
): Record<string, T> {
  const updated = { ...items, [id]: item };
  if (order(item) === null) return updated;
  const history: [string, number][] = [];
  for (const [key, value] of Object.entries(updated)) {
    const position = order(value);
    if (position !== null) history.push([key, position]);
  }
  if (history.length > limit) {
    history.sort(([a, x], [b, y]) => x - y || (a < b ? -1 : a > b ? 1 : 0));
    for (const [key] of history.slice(0, -limit)) delete updated[key];
  }
  return updated;
}

function removeTrees(state: DaemonState, ids: Set<string>): DaemonState {
  const retain = (item: {worktree_id: string}) => !ids.has(item.worktree_id);
  return {
    ...state, worktrees: keep(state.worktrees, retain), terminals: keep(state.terminals, retain),
    gitOps: keep(state.gitOps, retain), checkRuns: keep(state.checkRuns, retain),
  };
}

/** Applies a delivery. Deliveries about a thread's history don't change this state. */
export function reduce(state: DaemonState, delivery: WindowDelivery): DaemonState {
  switch (delivery.type) {
    case "workspaces_reset":
      return { ...state, ...emptyWorkspaceState() };
    case "workspaces_synced":
      return { ...state, workspacesSynced: true };
    case "workspace_updated":
      return { ...state, workspaces: { ...state.workspaces, [delivery.workspace.workspace_id]: delivery.workspace } };
    case "workspace_removed": {
      const ids = Object.values(state.worktrees).filter(w => w.workspace_id === delivery.workspace_id).map(w => w.worktree_id);
      return { ...removeTrees(state, new Set(ids)), workspaces: keep(state.workspaces, w => w.workspace_id !== delivery.workspace_id) };
    }
    case "worktree_updated":
      return { ...state, worktrees: { ...state.worktrees, [delivery.worktree.worktree_id]: delivery.worktree } };
    case "worktree_removed":
      return removeTrees(state, new Set([delivery.worktree_id]));
    case "block_updated":
      return { ...state, blocks: { ...state.blocks, [delivery.block.block_id]: delivery.block } };
    case "block_removed":
      return { ...state, blocks: keep(state.blocks, b => b.block_id !== delivery.block_id) };
    case "terminal_updated": {
      const t = delivery.terminal;
      const terminals = withHistory(state.terminals, t.terminal_id, t, 32,
        item => item.state.type === "exited" ? item.created_at_ms : null);
      return { ...state, terminals };
    }
    case "git_op_updated": {
      const op = delivery.op;
      const gitOps = withHistory(state.gitOps, op.op_id, op, 20,
        item => item.worktree_id === op.worktree_id && item.finished_at_ms !== null ? item.started_at_ms : null);
      return { ...state, gitOps };
    }
    case "check_run_updated": {
      const run = delivery.run;
      const checkRuns = withHistory(state.checkRuns, run.run_id, run, 20,
        item => item.worktree_id === run.worktree_id && item.finished_at_ms !== null ? item.seq : null);
      return { ...state, checkRuns };
    }
    case "connection":
      return { ...state, connection: delivery.state };
    case "inbox": {
      const threads = Object.fromEntries(delivery.threads.map((t) => [t.thread_id, t]));
      return { ...state, loaded: true, threads, order: ordered(threads), inbox: delivery.inbox };
    }
    case "thread_updated": {
      const before = state.threads[delivery.summary.thread_id];
      const threads = { ...state.threads, [delivery.summary.thread_id]: delivery.summary };
      const moved = !before || before.updated_at_ms !== delivery.summary.updated_at_ms;
      return { ...state, threads, order: moved ? ordered(threads) : state.order };
    }
    case "thread_removed": {
      if (!(delivery.thread_id in state.threads)) return state;
      const { [delivery.thread_id]: _gone, ...threads } = state.threads;
      return { ...state, threads, order: state.order.filter((id) => id !== delivery.thread_id) };
    }
    case "inbox_updated":
      return { ...state, inbox: delivery.items };
    case "snapshot":
    case "event":
    case "thread_failed":
      return state;
  }
}

export function isThreadDelivery(delivery: WindowDelivery): delivery is ThreadDelivery {
  return delivery.type === "snapshot" || delivery.type === "event" || delivery.type === "thread_failed";
}

/** The thread a history delivery is about. */
export function threadOf(delivery: ThreadDelivery): string {
  return delivery.type === "event" ? delivery.event.thread_id : delivery.thread_id;
}

/** How a thread's state reads in the interface (ui-direction §6: a dot plus a label, never colour alone). */
export type Tone = "needs-you" | "failed" | "ready" | "running" | "idle";

export function toneOf(thread: ThreadSummary): { tone: Tone; label: string } {
  switch (thread.state.type) {
    case "starting": return { tone: "running", label: "Starting" };
    case "running": return { tone: "running", label: "Running" };
    case "needs_approval": return { tone: "needs-you", label: "Needs approval" };
    case "needs_input": return { tone: "needs-you", label: "Has a question" };
    case "paused": return { tone: "needs-you", label: "Paused by a limit" };
    case "failed": return { tone: "failed", label: "Failed" };
    case "interrupted": return thread.state.cleanup === "unverified" ? { tone: "failed", label: "Cleanup unverified" } : { tone: "idle", label: "Interrupted" };
    case "ended": return { tone: "idle", label: "Ended" };
    case "idle": return thread.unread ? { tone: "ready", label: "New reply" } : { tone: "idle", label: "Idle" };
  }
}

/** Threads that are starting or have a turn running. */
export const runningCount = (state: DaemonState): number =>
  Object.values(state.threads).filter((t) => t.state.type === "starting" || t.state.type === "running").length;

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** "now", "5m", "3h", "2d": the age shown on a row. */
export function ageLabel(sinceMs: number, nowMs: number): string {
  const d = Math.max(0, nowMs - sinceMs);
  if (d < MINUTE) return "now";
  if (d < HOUR) return `${Math.floor(d / MINUTE)}m`;
  if (d < DAY) return `${Math.floor(d / HOUR)}h`;
  return `${Math.floor(d / DAY)}d`;
}
