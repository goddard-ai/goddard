import { expect, test } from "bun:test";
import type { AgentSession, ResponsePayload, WakuClient } from "@waku/client";
import { createIncognitoContinuity } from "./incognito-continuity";
import { newTask } from "./new-task";

type Catalog = Extract<ResponsePayload, { type: "taskState" }>;
const task = (id: string) =>
  ({
    ...newTask("project"),
    id,
    incognito: true,
    detail_loaded: undefined,
    messages: [{ id: "message", content: "private" }],
  }) as unknown as AgentSession;
const catalog = (sessions: AgentSession[], project = true) =>
  ({
    type: "taskState",
    sessions,
    projects: project ? [{ id: "project", path: "/work" }] : [],
    defaultCwd: "",
    projectlessRoot: null,
  }) as unknown as Catalog;
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

test("restores a fully hydrated temporary task and its project on a fresh connection", async () => {
  const privateTask = task("private");
  const continuity = createIncognitoContinuity();
  const calls: any[] = [];
  const client = {
    request: async (request: any) => {
      calls.push(request);
      if (request.type === "hydrateSession")
        return { type: "session", session: privateTask };
      if (request.type === "saveTaskState")
        return { type: "taskStateSaved", sessions: [privateTask] };
      if (request.type === "loadTaskState") return catalog([privateTask]);
      throw new Error(request.type);
    },
  } as unknown as WakuClient;
  await continuity.reconcile(client, catalog([privateTask]), false, () => true);
  await tick();
  const result = await continuity.reconcile(
    client,
    catalog([], false),
    true,
    () => true,
  );
  expect(result.sessions[0]?.id).toBe("private");
  const save = calls.find((call) => call.type === "saveTaskState");
  expect(save.sessions).toEqual([privateTask]);
  expect(save.projects).toEqual([{ id: "project", path: "/work" }]);
  expect(save.sessionTails).toEqual([]);
});

test("ordinary catalog deletion and late hydration cannot resurrect a task", async () => {
  const privateTask = task("private");
  let resolve!: (reply: unknown) => void;
  const calls: string[] = [];
  const client = {
    request: (request: any) => {
      calls.push(request.type);
      if (request.type === "hydrateSession")
        return new Promise((done) => {
          resolve = done;
        });
      throw new Error("unexpected save");
    },
  } as unknown as WakuClient;
  const continuity = createIncognitoContinuity();
  await continuity.reconcile(client, catalog([privateTask]), false, () => true);
  await continuity.reconcile(client, catalog([]), false, () => true);
  resolve({ type: "session", session: privateTask });
  await tick();
  await continuity.reconcile(client, catalog([]), true, () => true);
  expect(calls).toEqual(["hydrateSession"]);
});

test("never recovers a list projection or a session belonging to another owner", async () => {
  const continuity = createIncognitoContinuity();
  const skeleton = { ...task("one"), detail_loaded: false };
  const calls: string[] = [];
  const client = {
    request: async (request: any) => {
      calls.push(request.type);
      return { type: "session", session: skeleton };
    },
  } as unknown as WakuClient;
  await continuity.reconcile(client, catalog([skeleton]), false, () => true);
  await tick();
  await continuity.reconcile(client, catalog([]), true, () => true);
  const otherOwner = createIncognitoContinuity();
  await otherOwner.reconcile(client, catalog([]), true, () => true);
  expect(calls).toEqual(["hydrateSession"]);
});

test("a lost restore acknowledgement retains the memory snapshot for the next connection", async () => {
  const privateTask = task("private");
  const continuity = createIncognitoContinuity();
  let saving = 0;
  const client = {
    request: async (request: any) => {
      if (request.type === "hydrateSession")
        return { type: "session", session: privateTask };
      if (request.type === "saveTaskState") {
        if (++saving === 1) throw new Error("connection lost");
        return { type: "taskStateSaved", sessions: [privateTask] };
      }
      if (request.type === "loadTaskState") return catalog([privateTask]);
      throw new Error(request.type);
    },
  } as unknown as WakuClient;
  await continuity.reconcile(client, catalog([privateTask]), false, () => true);
  await tick();
  await expect(
    continuity.reconcile(client, catalog([]), true, () => true),
  ).rejects.toThrow();
  const recovered = await continuity.reconcile(
    client,
    catalog([]),
    true,
    () => true,
  );
  expect(recovered.sessions[0]?.id).toBe("private");
  expect(saving).toBe(2);
});
