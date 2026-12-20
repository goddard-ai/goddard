import { expect, test } from "bun:test";
import type { SequencedEvent } from "./generated";
import { UnfilteredAttention } from "./unfiltered-attention";

function event(sequence: number, kind: string, requestId?: string, epoch = "e"): SequencedEvent {
  return {
    sessionId: "s",
    runtimeId: "r",
    epoch,
    sequence,
    event: { kind, payload: requestId ? { requestId } : null },
  };
}

test("retains distinct pending controls and clears them on settlement, turn end and runtime exit", () => {
  const cache = new UnfilteredAttention();
  cache.observe("key", event(1, "permission", "approval"));
  cache.observe("key", event(2, "userInputRequested", "question"));
  cache.observe("key", event(3, "permission", "agent-rename-123"));
  cache.observe("key", event(4, "requestSettled", "question"));
  expect(cache.forRuntime("key").map((value) => value.sequence)).toEqual([1, 3]);
  cache.observe("key", event(5, "turnFinished"));
  expect(cache.forRuntime("key").map((value) => value.sequence)).toEqual([3]);
  cache.observe("key", event(6, "processExited"));
  cache.observe("key", event(2, "permission", "old"));
  expect(cache.forRuntime("key")).toEqual([]);
  cache.observe("key", event(1, "permission", "new", "next"));
  expect(cache.forRuntime("key").map((value) => value.epoch)).toEqual(["next"]);
});

test("bounds cached runtimes and drops oversized replacements instead of retaining an older request", () => {
  const cache = new UnfilteredAttention();
  cache.observe("old", event(1, "permission", "previous"));
  cache.observe("old", event(2, "permission", "x".repeat(40000)));
  expect(cache.forRuntime("old")).toEqual([]);
  for (let index = 0; index < 129; index++)
    cache.observe(String(index), event(1, "permission", "request"));
  expect(cache.forRuntime("0")).toEqual([]);
  expect(cache.forRuntime("128")).toHaveLength(1);
});
