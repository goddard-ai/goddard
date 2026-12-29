import { describe, expect, test } from "bun:test";

import {
  bossAttention,
  bossChat,
  bossEmployeeLifecycle,
  bossListFiles,
  bossReadFile,
  bossReadPlanDocument,
  bossRequest,
  bossRoster,
  bossTerminalIntent,
  bossTranscript,
  deliverableTarget,
  deliverableUnread,
  dismissDeliverable,
  loadBossState,
  loadOlderBossChat,
  hasOlderBossChat,
  markBossGoalsViewed,
  markDeliverableViewed,
  pinDeliverable,
  planItemProgress,
  setPlanItemState,
  setPlanOutcome,
  subscribeBossTerminalIntents,
  sweepDeliverable,
  type BossClient,
} from "./boss";
import type {
  BossDeliverable,
  BossEmployee,
  BossPlan,
  BossResult,
  BossState,
  Command,
  DaemonSettings,
  PersonaDefaultsState,
  ResponsePayload,
  SequencedEvent,
} from "./generated";

function stubClient(responses: ResponsePayload[]) {
  const commands: Command[] = [];
  const queue = [...responses];
  const subscriptions: Array<{
    sessionId: string;
    runtimeId: string;
    listener: (event: SequencedEvent) => void;
  }> = [];
  const client: BossClient = {
    request: async (command) => {
      commands.push(command);
      const next = queue.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    },
    subscribe: (sessionId, runtimeId, listener) => {
      subscriptions.push({ sessionId, runtimeId, listener });
      return () => {};
    },
  };
  return { client, commands, subscriptions };
}

function bossPayload(result: BossResult): ResponsePayload {
  return { type: "boss", result };
}

const IDENTITY = { id: "boss-1", name: "Boss", avatarSeed: "seed", avatarStyle: "diceBear" as const };

const PERSONA_DEFAULTS: PersonaDefaultsState = {
  purposesSeeded: true,
  boss: { seenRevision: 0 },
  employee: { seenRevision: 0 },
  researcher: { seenRevision: 0 },
  featureDeveloper: { seenRevision: 0 },
  bugInvestigator: { seenRevision: 0 },
  verifier: { seenRevision: 0 },
};

function bossState(overrides: Partial<BossState> = {}): BossState {
  return {
    chatPrompts: [],
    chatRequests: [],
    chatEvents: [],
    chatAppearances: [],
    chatTimeline: { generation: 0, messages: {}, notices: {}, events: [], cleared: null },
    counsel: {
      sessionId: null,
      recommendations: [],
      reviewedActivity: null,
      recommendationTurns: [],
      identity: null,
      revision: 0,
    },
    identity: IDENTITY,
    personaId: "persona-1",
    personaDefaults: PERSONA_DEFAULTS,
    sessionId: "boss-session",
    personas: [],
    employees: [],
    retiredEmployees: [],
    deliverables: [],
    planning: [],
    outcomes: [],
    instructionPins: [],
    goalsViewedAt: null,
    resourcePolicy: { revision: 0, modelLimits: [] },
    nextSequence: 1,
    nextEventId: 1,
    nameCursor: 0,
    revision: 1,
    ...overrides,
  };
}

function employee(overrides: Partial<BossEmployee> = {}): BossEmployee {
  return {
    sessionId: "emp-1",
    supervisorId: "boss-session",
    identity: { id: "emp-1", name: "Owen", avatarSeed: "seed", avatarStyle: "diceBear" as const },
    jobTitle: "U0",
    personaId: "persona-1",
    workGoal: "errand",
    assignmentKind: "implementation",
    permissions: {
      bucketIds: [],
      integrationIds: [],
      summonEmployees: false,
      computerUse: false,
    },
    bossAuthority: false,
    pinnedFiles: [],
    expired: false,
    workspaceTransition: false,
    needsAttention: false,
    cancelled: false,
    state: "working",
    ...overrides,
  };
}

function deliverable(overrides: Partial<BossDeliverable> = {}): BossDeliverable {
  return {
    id: "del-1",
    name: "report.md",
    path: "/store/report.md",
    directory: false,
    createdAt: 10,
    updatedAt: 10,
    pinnedAt: null,
    dormantAt: null,
    archivedAt: null,
    viewedAt: null,
    ...overrides,
  };
}

function plan(overrides: Partial<BossPlan> = {}): BossPlan {
  return {
    approvedRevisions: [],
    id: "plan-1",
    sessionId: "plan-session",
    planFile: "plans/goddard-xplat-boss-chat.md",
    idea: "Boss chat on mobile",
    items: [],
    ...overrides,
  };
}

describe("bossRequest", () => {
  test("wraps the operation in a boss command and unwraps the result", async () => {
    const { client, commands } = stubClient([
      bossPayload({ type: "roster", roster: "1 employee" }),
    ]);

    await expect(bossRequest(client, { type: "roster" })).resolves.toEqual({
      type: "roster",
      roster: "1 employee",
    });
    expect(commands).toEqual([{ type: "boss", operation: { type: "roster" } }]);
  });

  test("throws when the daemon answers a non-boss payload", async () => {
    const { client } = stubClient([{ type: "ack" }]);
    await expect(bossRequest(client, { type: "view" })).rejects.toThrow(
      "Expected daemon response boss",
    );
  });
});

describe("loadBossState", () => {
  test("returns null without a boss request when the experiment is off", async () => {
    const { client, commands } = stubClient([
      {
        type: "settings",
        settings: { boss_experiment_enabled: false } as DaemonSettings,
      },
    ]);
    await expect(loadBossState(client)).resolves.toBeNull();
    expect(commands).toHaveLength(1);
  });

  test("fetches the boss document when the experiment is on", async () => {
    const state = bossState();
    const { client, commands } = stubClient([
      {
        type: "settings",
        settings: { boss_experiment_enabled: true } as DaemonSettings,
      },
      bossPayload({ type: "chatPage", state, reset: true, positions: [],
        cursor: { epoch: "test", generation: 0, revision: 1, first: null, hasMore: false } }),
    ]);
    await expect(loadBossState(client)).resolves.toEqual(state);
    expect(commands).toEqual([
      { type: "getSettings" },
      { type: "boss", operation: { type: "getChatPage", cursor: null } },
    ]);
  });

  test("opens through the first unread original and retains its notice on a delta", async () => {
    const settings = { type: "settings" as const, settings: { boss_experiment_enabled: true } as DaemonSettings };
    const page = (first: string, ids: string[], reset: boolean, revision: number) =>
      bossPayload({
        type: "chatPage", reset, positions: ids.map((_, i) => i),
        cursor: { epoch: "test", generation: 0, revision, first, hasMore: first === "tail" },
        state: bossState({
          revision, chatReadPosition: { firstUnread: "answer" },
          chatTimeline: {
            generation: 0, messages: {}, cleared: null,
            notices: ids.includes("prompt") ? { prompt: "started" } : {},
            events: ids.includes("answer") ? ["answer"] : [],
          },
          chatAppearances: ids.map(id => ({
            id, groupId: id, eventId: id, repeatedContext: false, priorityAfter: null,
          })),
        }),
      });
    const { client, commands } = stubClient([
      settings, page("tail", ["tail"], true, 1), page("prompt", ["prompt", "answer"], false, 1),
      settings, page("prompt", [], false, 2),
    ]);
    expect((await loadBossState(client))?.chatAppearances.map(r => r.id)).toEqual(["prompt", "answer", "tail"]);
    expect(commands[2]).toMatchObject({ operation: { type: "getChatPage", cursor: { first: "tail" } } });
    const next = await loadBossState(client);
    expect(next?.chatTimeline.notices.prompt).toBe("started");
    expect(next?.chatTimeline.events).toEqual(["answer"]);
  });

  test("replaces live text without adding provisional appearances to the page cursor", async () => {
    const settings = { type: "settings" as const, settings: { boss_experiment_enabled: true } as DaemonSettings };
    const page = (text: string, reset: boolean, saved = false) => {
      const event = {
        id: "answer", createdAt: 1, requestId: "request", parentId: "prompt",
        projectId: null, taskId: "coordinator", outcomeId: null, content: { kind: "answer" as const, text },
      };
      return bossPayload({
        type: "chatPage", reset, positions: saved ? [0] : [],
        cursor: { epoch: "test", generation: 0, revision: saved ? 2 : 1, first: null, hasMore: false },
        live: saved ? [] : [event],
        state: bossState({
          chatEvents: saved ? [event] : [],
          chatAppearances: saved ? [{
            id: event.id, eventId: event.id, groupId: event.id, repeatedContext: false, priorityAfter: null,
          }] : [],
        }),
      });
    };
    const { client } = stubClient([
      settings, page("Check", true), settings, page("Checking", false), settings, page("Checked", false, true),
    ]);
    for (const text of ["Check", "Checking", "Checked"]) {
      const state = await loadBossState(client);
      expect(state?.chatAppearances.map(row => row.id)).toEqual(["answer"]);
      expect(state?.chatEvents.map(event => event.content)).toEqual([{ kind: "answer", text }]);
    }
  });

  test("merges inline inserts and earlier pages, then resets on Clear", async () => {
    const settings = { type: "settings" as const, settings: { boss_experiment_enabled: true } as DaemonSettings };
    const page = (revision: number, ids: string[], positions: number[], reset: boolean, hasMore: boolean) =>
      bossPayload({
        type: "chatPage", reset, positions,
        cursor: { epoch: "test", generation: revision === 4 ? 1 : 0, revision, first: hasMore ? "a" : ids[0] ?? null, hasMore },
        state: bossState({ revision, chatAppearances: ids.map(id => ({
          id, groupId: id, eventId: id, repeatedContext: false, priorityAfter: null,
        })) }),
      });
    const { client, commands } = stubClient([
      settings, page(1, ["a", "b"], [0, 1], true, true),
      settings, page(2, ["reply"], [1], false, true),
      page(2, ["old"], [0], false, false),
      settings, page(4, [], [], true, false),
    ]);
    const initial = await loadBossState(client);
    expect(hasOlderBossChat(client)).toBe(true);
    expect((await loadBossState(client))?.chatAppearances.map(r => r.id)).toEqual(["a", "reply", "b"]);
    expect(commands[3]).toMatchObject({ operation: { type: "getChatChanges", cursor: { revision: 1 } } });
    expect((await loadOlderBossChat(client)).chatAppearances.map(r => r.id)).toEqual(["old", "a", "reply", "b"]);
    expect(hasOlderBossChat(client)).toBe(false);
    expect((await loadBossState(client))?.chatAppearances).toEqual([]);
    expect(initial?.chatAppearances).toHaveLength(2);
  });
});

describe("boss session discovery", () => {
  test("bossChat projects identity and chat session off the document", () => {
    expect(bossChat(bossState())).toEqual({
      identity: IDENTITY,
      sessionId: "boss-session",
    });
    expect(bossChat(bossState({ sessionId: null })).sessionId).toBeNull();
  });
});

describe("boss reads", () => {
  test("roster returns the digest text", async () => {
    const { client } = stubClient([bossPayload({ type: "roster", roster: "text" })]);
    await expect(bossRoster(client)).resolves.toBe("text");
  });

  test("transcript passes the bounded turn through", async () => {
    const transcript = {
      taskId: "emp-1",
      title: "U0",
      provider: "codex" as const,
      status: "idle" as const,
      items: [],
    };
    const { client, commands } = stubClient([
      bossPayload({ type: "transcript", transcript }),
    ]);
    await expect(bossTranscript(client, "emp-1", 3)).resolves.toEqual(transcript);
    expect(commands).toEqual([
      { type: "boss", operation: { type: "transcript", sessionId: "emp-1", turn: 3 } },
    ]);
  });

  test("file ops list directories and read plan documents", async () => {
    const { client, commands } = stubClient([
      bossPayload({ type: "files", files: [{ path: "plans/a.md", directory: false }] }),
      bossPayload({ type: "file", path: "plans/a.md", content: "# Plan" }),
      bossPayload({ type: "file", path: "plans/a.md", content: "# Plan" }),
    ]);
    await expect(bossListFiles(client, "plans")).resolves.toEqual([
      { path: "plans/a.md", directory: false },
    ]);
    await expect(bossReadFile(client, "plans/a.md")).resolves.toBe("# Plan");
    await expect(
      bossReadPlanDocument(client, plan({ planFile: "plans/a.md" })),
    ).resolves.toBe("# Plan");
    expect(commands).toEqual([
      { type: "boss", operation: { type: "listFiles", path: "plans" } },
      { type: "boss", operation: { type: "readFile", path: "plans/a.md" } },
      { type: "boss", operation: { type: "readFile", path: "plans/a.md" } },
    ]);
  });
});

describe("user-invokable ops", () => {
  test("deliverable ops send their operation variants", async () => {
    const { client, commands } = stubClient([
      bossPayload({ type: "saved" }),
      bossPayload({ type: "saved" }),
      bossPayload({ type: "saved" }),
      bossPayload({ type: "saved" }),
      bossPayload({ type: "saved" }),
    ]);
    await markDeliverableViewed(client, "del-1");
    await pinDeliverable(client, "del-1", false);
    await sweepDeliverable(client, "del-1");
    await dismissDeliverable(client, "del-1");
    await markBossGoalsViewed(client);
    expect(commands).toEqual([
      { type: "boss", operation: { type: "markDeliverableViewed", id: "del-1" } },
      { type: "boss", operation: { type: "pinDeliverable", id: "del-1", pinned: false } },
      { type: "boss", operation: { type: "sweepDeliverable", id: "del-1", dormant: true } },
      { type: "boss", operation: { type: "dismissDeliverable", id: "del-1" } },
      { type: "boss", operation: { type: "markGoalsViewed" } },
    ]);
  });

  test("plan ops return the fresh document", async () => {
    const next = bossState({ revision: 2 });
    const { client, commands } = stubClient([
      bossPayload({ type: "state", state: next }),
      bossPayload({ type: "state", state: next }),
    ]);
    await expect(
      setPlanItemState(client, "plan-1", "item-1", "done"),
    ).resolves.toEqual(next);
    await expect(
      setPlanOutcome(client, "plan-1", "completed"),
    ).resolves.toEqual(next);
    expect(commands).toEqual([
      {
        type: "boss",
        operation: { type: "setPlanItemState", plan: "plan-1", item: "item-1", state: "done" },
      },
      { type: "boss", operation: { type: "setPlanOutcome", plan: "plan-1", outcome: "completed" } },
    ]);
  });
});

describe("derived state", () => {
  test("expired projection wins over a stale lifecycle", () => {
    expect(bossEmployeeLifecycle(employee({ expired: true, state: "working" }))).toBe("expired");
    expect(bossEmployeeLifecycle(employee())).toBe("working");
  });

  test("planItemProgress derives in-progress from live linked employees", () => {
    const item = { id: "item-1", title: "U0", state: "toDo" as const };
    const target = plan({ items: [item] });
    expect(planItemProgress(target, item, [])).toBe("toDo");
    expect(
      planItemProgress(target, item, [employee({ planId: "plan-1", itemId: "item-1" })]),
    ).toBe("inProgress");
    expect(
      planItemProgress(target, item, [
        employee({ planId: "plan-1", itemId: "item-1", expired: true, state: "expired" }),
      ]),
    ).toBe("toDo");
    expect(planItemProgress(target, { ...item, state: "done" }, [])).toBe("done");
  });

  test("deliverableUnread follows the sidebar's badge rule", () => {
    expect(deliverableUnread(deliverable())).toBe(true);
    expect(deliverableUnread(deliverable({ viewedAt: 10 }))).toBe(false);
    expect(deliverableUnread(deliverable({ viewedAt: 10, updatedAt: 11 }))).toBe(true);
    expect(deliverableUnread(deliverable({ archivedAt: 5 }))).toBe(false);
    expect(deliverableUnread(deliverable({ dormantAt: 5 }))).toBe(false);
    expect(deliverableUnread(deliverable({ dormantAt: 5, pinnedAt: 6 }))).toBe(true);
  });

  test("deliverableTarget roots a directory at itself and a file at its parent", () => {
    expect(deliverableTarget(deliverable({ directory: true, path: "/store/bundle" }))).toEqual({
      root: "/store/bundle",
      relativePath: null,
    });
    expect(deliverableTarget(deliverable({ path: "/store/report.md" }))).toEqual({
      root: "/store",
      relativePath: "report.md",
    });
    expect(deliverableTarget(deliverable({ path: "C:\\store\\report.md" }))).toEqual({
      root: "C:\\store",
      relativePath: "report.md",
    });
    expect(deliverableTarget(deliverable({ path: "/report.md" }))).toEqual({
      root: "/",
      relativePath: "report.md",
    });
  });
});

describe("bossAttention", () => {
  test("reports nothing on the first sync or an identity change", () => {
    const current = bossState({ employees: [employee({ blocker: "stuck" })] });
    expect(bossAttention(undefined, current)).toEqual([]);
    expect(
      bossAttention(bossState({ identity: { ...IDENTITY, id: "other" } }), current),
    ).toEqual([]);
  });

  test("reports a newly raised blocker", () => {
    const previous = bossState({ employees: [employee()] });
    const current = bossState({ employees: [employee({ blocker: "needs a key" })] });
    expect(bossAttention(previous, current)).toEqual([
      { type: "employeeBlocker", employee: current.employees[0]! },
    ]);
    // A blocker that was already raised does not re-report.
    expect(bossAttention(current, current)).toEqual([]);
  });

  test("reports new and republished deliverables", () => {
    const published = deliverable();
    const first = bossAttention(bossState(), bossState({ deliverables: [published] }));
    expect(first).toEqual([{ type: "deliverablePublished", deliverable: published }]);

    const republished = { ...published, updatedAt: 20 };
    const second = bossAttention(
      bossState({ deliverables: [published] }),
      bossState({ deliverables: [republished] }),
    );
    expect(second).toEqual([{ type: "deliverableUpdated", deliverable: republished }]);
  });

  test("reports a plan that crossed into finalized", () => {
    const draft = plan();
    const finalized = plan({ finalizedAt: 30 });
    expect(
      bossAttention(bossState({ planning: [draft] }), bossState({ planning: [finalized] })),
    ).toEqual([{ type: "planFinalized", plan: finalized }]);
    // A plan that appears already finalized reports too — the client missed
    // the transition between polls.
    expect(bossAttention(bossState(), bossState({ planning: [finalized] }))).toEqual([
      { type: "planFinalized", plan: finalized },
    ]);
  });
});

describe("bossTerminalIntent", () => {
  const intentEvent: SequencedEvent = {
    sessionId: "boss-session",
    runtimeId: "runtime",
    epoch: "epoch",
    sequence: 1,
    event: {
      kind: "bossTerminalIntent",
      payload: { title: "Logs", cwd: "/tmp", command: "tail -f x" },
    },
  };

  test("decodes the wire event and ignores other kinds", () => {
    expect(bossTerminalIntent(intentEvent.event)).toEqual({
      title: "Logs",
      cwd: "/tmp",
      command: "tail -f x",
    });
    expect(
      bossTerminalIntent({ kind: "textDelta", payload: "nope" }),
    ).toBeNull();
    expect(
      bossTerminalIntent({ kind: "bossTerminalIntent", payload: { title: 1 } }),
    ).toBeNull();
  });

  test("subscribeBossTerminalIntents filters the session stream", () => {
    const { client, subscriptions } = stubClient([]);
    const received: string[] = [];
    subscribeBossTerminalIntents(client, "boss-session", "runtime", (intent) =>
      received.push(intent.title),
    );
    const subscription = subscriptions[0]!;
    expect([subscription.sessionId, subscription.runtimeId]).toEqual(["boss-session", "runtime"]);
    subscription.listener(intentEvent);
    subscription.listener({ ...intentEvent, event: { kind: "textDelta", payload: "x" } });
    expect(received).toEqual(["Logs"]);
  });
});
