// @vitest-environment happy-dom

// The banner for a daemon that refused this app (#112): only one of another protocol version is
// "another version of Atrium" and can be restarted from here.

import { createComponent } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {},
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

vi.mock("../platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../platform")>()),
  inTauri: true,
}));

import { apply } from "../daemon/client";
// From the file that `delivery_shapes.rs` checks, not from types.ts: a number written there by
// hand would then fail here once the version changes.
import version from "../daemon/protocol-version.json";
import type { ConnectionState } from "../daemon/types";
import { MAIN } from "../window-model";
import { setWindowLabel } from "../windows";
import { ConnectionBanner } from "./ConnectionBanner";

const OURS = version.protocol_version;

type Incompatible = Extract<ConnectionState, { type: "incompatible" }>;
const refusal = (over: Partial<Incompatible>): Incompatible => ({
  type: "incompatible", protocol_version: OURS, message: "unverified client", daemon_version: "0.0.0", daemon_pid: 4242, running_turns: 0, ...over,
});

describe("the connection banner when the daemon refused this app (#112)", () => {
  let host: HTMLElement;
  let dispose: (() => void) | undefined;

  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
    host = document.body.appendChild(document.createElement("div"));
  });

  afterEach(() => {
    dispose?.();
    dispose = undefined;
    host.remove();
    setWindowLabel(MAIN);
    apply({ type: "connection", state: { type: "connecting", attempt: 1 } });
  });

  function show(state: ConnectionState): void {
    apply({ type: "connection", state });
    dispose ??= render(() => createComponent(ConnectionBanner, {}), host);
  }
  const title = () => host.querySelector(".cb-text b")?.textContent;
  const detail = () => host.querySelector(".cb-text span")?.textContent;
  const buttons = () => Array.from(host.querySelectorAll("button"));
  const labels = () => buttons().map((b) => b.textContent);

  it.each([OURS - 1, OURS + 1])("protocol %i, another version: says so and offers the restart", (protocol_version) => {
    show(refusal({ protocol_version, message: "protocol version mismatch", daemon_version: "0.0.0-other" }));
    expect(title()).toBe("The background service is from another version of Atrium");
    expect(detail()).toBe("It is 0.0.0-other. protocol version mismatch");
    expect(labels()).toEqual(["Restart it"]);
    buttons()[0]!.click();
    expect(invokeMock.mock.calls).toEqual([["replace_daemon", { force: false }]]);
  });

  it("another version with running turns: restarts when they finish, or now", () => {
    show(refusal({ protocol_version: OURS + 1, running_turns: 2 }));
    expect(labels()).toEqual(["Restart when 2 running turns finish", "Interrupt and restart now"]);
    buttons()[1]!.click();
    expect(invokeMock.mock.calls).toEqual([["replace_daemon", { force: true }]]);
  });

  it("the same version: says that it refused the app and why, and only tries again", () => {
    // Running turns too: they must not bring a restart button back.
    show(refusal({ running_turns: 2 }));
    expect(title()).toBe("The background service refused this app");
    expect(detail()).toBe("Its answer: unverified client");
    expect(host.textContent).not.toContain("another version");
    expect(labels()).toEqual(["Try again"]);
    buttons()[0]!.click();
    expect(invokeMock.mock.calls).toEqual([["bridge_reconnect", undefined]]);
  });

  it("the version decides, not the message", () => {
    show(refusal({ message: "protocol version mismatch" }));
    expect(title()).toBe("The background service refused this app");
    show(refusal({ protocol_version: OURS + 1, message: "unverified client" }));
    expect(title()).toBe("The background service is from another version of Atrium");
  });

  it("a pop-out can't restart another version, and tries again after a refusal as after a failure", () => {
    setWindowLabel("thread-1");
    show(refusal({ protocol_version: OURS + 1, running_turns: 2 }));
    expect(title()).toBe("The background service is from another version of Atrium");
    expect(labels()).toEqual([]);

    show({ type: "failed", message: "the socket folder is open to others" });
    expect(title()).toBe("Atrium can't reach its background service");
    expect(labels()).toEqual(["Try again"]);

    show(refusal({}));
    expect(title()).toBe("The background service refused this app");
    expect(labels()).toEqual(["Try again"]);
  });
});
