// This window's end of the bridge (src-tauri/src/bridge.rs): deliveries arrive in order on a
// channel, are applied, then acknowledged. Commands go through `command`, never through the
// delivery path (contract §11).

import { Channel, invoke } from "@tauri-apps/api/core";
import { batch as solidBatch, createSignal } from "solid-js";
import { inTauri } from "../platform";
import { timed } from "../chat/perf";
import { initialDaemonState, isThreadDelivery, reduce, threadOf, type WindowDelivery } from "./reduce";
import type { CommandFailure, DaemonCommand, Page, ThreadDelivery } from "./types";

import type { StreamEnd } from "../../../crates/atrium-protocol/bindings/protocol";

interface Frame { seq: number; delivery: WindowDelivery }

export const [daemon, setDaemon] = createSignal(initialDaemonState());

type ThreadListener = (delivery: ThreadDelivery) => void;
const listeners = new Map<string, Set<ThreadListener>>();

/**
 * Acknowledgements are sent at most this often, with the latest number. A timer, not an
 * animation frame: frames stop in a hidden window, and a window that stops acknowledging is
 * cut off by the client after 16 MiB.
 */
const ACK_INTERVAL_MS = 16;
let applied = 0;
let acknowledged = 0;
let ackTimer: ReturnType<typeof setTimeout> | undefined;

function scheduleAck(): void {
  if (ackTimer !== undefined) return;
  ackTimer = setTimeout(() => {
    ackTimer = undefined;
    if (applied === acknowledged) return;
    acknowledged = applied;
    void invoke("bridge_ack", { seq: acknowledged });
  }, ACK_INTERVAL_MS);
}

/** Applies one delivery. Exported for tests of the routing. */
export function apply(delivery: WindowDelivery): void {
  if (isThreadDelivery(delivery)) {
    for (const listener of listeners.get(threadOf(delivery)) ?? []) listener(delivery);
  } else {
    setDaemon((state) => reduce(state, delivery));
  }
}

export type ChannelFrame = Frame | { batch: Frame[] };

const NO_ERROR = Symbol();

function applyOne(item: Frame): unknown {
  try {
    timed(`deliver:${item.delivery.type}`, () => apply(item.delivery));
    return NO_ERROR;
  } catch (error) {
    return error;
  } finally {
    // A delivery that failed to apply is still acknowledged: holding it back would stall
    // the window, and the next snapshot replaces the state anyway.
    applied = item.seq;
  }
}

/** Handles one incoming frame (a single delivery or a batch). Exported for tests. */
export function receiveFrame(incoming: ChannelFrame): void {
  let firstError: unknown = NO_ERROR;
  if ("batch" in incoming) {
    if (incoming.batch.length === 0) return;
    solidBatch(() => {
      for (const item of incoming.batch) {
        const err = applyOne(item);
        if (err !== NO_ERROR) {
          if (firstError === NO_ERROR) {
            firstError = err;
          } else {
            console.error("batch delivery error", err);
          }
        }
      }
    });
  } else {
    firstError = applyOne(incoming);
  }
  scheduleAck();
  if (firstError !== NO_ERROR) throw firstError;
}

/** Starts receiving. Called once, before the first render; a reloaded webview calls it again. */
export async function attach(): Promise<void> {
  if (!inTauri) return;
  const channel = new Channel<ChannelFrame>();
  channel.onmessage = receiveFrame;
  if (ackTimer !== undefined) {
    clearTimeout(ackTimer);
    ackTimer = undefined;
  }
  applied = 0;
  acknowledged = 0;
  await invoke("bridge_attach", { channel });
  await invoke("bridge_show_inbox", { show: true });
}

/**
 * Views a thread: `listener` gets its snapshot, then its events. The thread is viewed in the
 * client while at least one listener is registered. Returns the function that stops it.
 */
export function viewThread(threadId: string, listener: ThreadListener): () => void {
  let set = listeners.get(threadId);
  if (!set) {
    set = new Set();
    listeners.set(threadId, set);
  }
  set.add(listener);
  if (inTauri) {
    // Viewing again asks for a fresh snapshot, which every listener of the thread receives.
    void invoke("bridge_view", { threadId });
  }
  return () => {
    const current = listeners.get(threadId);
    if (!current?.delete(listener)) return;
    if (current.size === 0) {
      listeners.delete(threadId);
      if (inTauri) void invoke("bridge_unview", { threadId });
    }
  };
}

/** Older history of a viewed thread, before the event `before`. Null when it isn't viewed. */
export function pageBefore(threadId: string, before: number, maxBytes: number): Promise<Page | null> {
  return inTauri ? invoke<Page | null>("bridge_page_before", { threadId, before, maxBytes }) : Promise.resolve(null);
}

/**
 * Sends a command and resolves with the daemon's value. Rejects with a `CommandFailure`
 * (`isCommandFailure`): a command is never sent twice, and "unknown_outcome" means it may have run.
 */
export function command<T = unknown>(cmd: DaemonCommand): Promise<T> {
  if (!inTauri) return Promise.reject({ kind: "not_connected", message: "not running in the app" });
  return invoke<T>("daemon_command", { command: cmd });
}

/** Tries to connect again now (after `incompatible` or `failed`, which are not retried). */
export function reconnect(): void {
  if (inTauri) void invoke("bridge_reconnect");
}

/** Asks the older daemon that refused this app to stop: when idle, or now (`force`). */
export function replaceDaemon(force: boolean): Promise<void> {
  return inTauri ? invoke("replace_daemon", { force }) : Promise.resolve();
}

export function daemonCheckActive(): Promise<boolean> {
  return inTauri ? invoke<boolean>("daemon_check_active") : Promise.resolve(false);
}

type OpenStream = Extract<DaemonCommand, {type: "attach_terminal" | "open_check_output"}>;
type StreamFrame = ArrayBuffer | {type: "stream_input_dropped"; bytes: number} | {type: "stream_closed"; reason: StreamEnd};

export interface StreamListener {
  data(bytes: Uint8Array): void;
  dropped(bytes: number): void;
  closed(reason: StreamEnd): void;
}

/** Why terminal input was refused. With `unaccepted`, the queue was full: that many bytes at
 * the end weren't queued, and the ones before them were. */
export type InputFailure = CommandFailure & { unaccepted?: number };

/** A channel per attachment preserves the order of bytes, notices and EOF.
 * The first frame can arrive before the invoke returns its token. */
export async function openStream(cmd: OpenStream, listener: StreamListener) {
  if (!inTauri) throw { kind: "not_connected", message: "not running in the app" };
  const channel = new Channel<StreamFrame>();
  let token: number | undefined;
  let pending = 0;
  let closed = false;
  function acknowledge() {
    if (token === undefined || pending === 0) return;
    void invoke("bridge_stream_ack", { token, count: pending });
    pending = 0;
  }
  channel.onmessage = (frame) => {
    if (closed) return;
    try {
      if (frame instanceof ArrayBuffer) listener.data(new Uint8Array(frame));
      else if (frame.type === "stream_input_dropped") listener.dropped(frame.bytes);
      else {
        closed = true;
        listener.closed(frame.reason);
      }
    } finally {
      if (!closed) {
        pending++;
        acknowledge();
      }
    }
  };
  token = await invoke<number>("bridge_open_stream", { command: cmd, channel });
  acknowledge();
  return {
    /** Any size, in order. Rejects with an `InputFailure`. */
    async input(bytes: Uint8Array): Promise<void> {
      if (closed || cmd.type !== "attach_terminal") throw new Error("No writable terminal stream");
      await invoke("bridge_stream_input", bytes, { headers: { "x-atrium-stream": String(token) } });
    },
    async detach(): Promise<void> {
      if (!closed) await invoke("bridge_detach_stream", { token });
    },
  };
}
