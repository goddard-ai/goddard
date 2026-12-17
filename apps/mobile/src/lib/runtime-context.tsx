import { markSessionRepliesSeen } from './unseen-replies';
import { useQueryClient } from '@tanstack/react-query';
import type {
  AgentSession,
  GoalOperation,
  MessageAttachment,
  PromptConfiguration,
  PendingPermission,
  PendingUserInput,
  ProviderKind,
  SequencedEvent,
  UserInputAnswer,
} from '@waku/client';
import {
  acceptQueuedSteerPreview,
  continuationPrompt,
  dropQueuedMessage,
  managedGoalDecision,
  managedGoalEvaluation,
  managedGoalOperation,
  MANAGED_GOAL_QUESTION,
  sessionAcceptsImmediateSteer,
  sameSessionRuntimeOptions,
  promptConfigurationForSession,
} from '@waku/client';
import { isAgentQueuedMessage, reduceRuntimeEvent } from '@waku/client/event-reducer';
import { writeProviderProbeCache } from '@waku/client/provider-probe-cache';
import * as Crypto from 'expo-crypto';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';

import {
  attachDaemonSession,
  daemonKeys,
  hydrateSession,
  loadDaemonSettings,
  loadTaskState,
  materializeWorktree,
  persistSession,
  probeProvider,
  removeDaemonSession,
  type TaskState,
} from './daemon-api';
import { persistentStorageSync } from './composer-preferences-store';
import { useDaemon } from './daemon-context';
import { sessionHasStarted } from './session-presentation';
import {
  applySessionOptions,
  beginTurn,
  createSession,
  providerPromptForSubmission,
  queueSteerSubmission,
  queueSubmission,
  sessionBusy,
  sessionCwd,
  sessionIsRunning,
  shouldApplyRuntimeEvent,
  submittedTurnIdentity,
  type NewSessionOptions,
  type SessionOptionChanges,
} from './mobile-runtime';
import {
  clearDaemonDisconnectErrors,
  isDaemonDisconnectError,
} from './runtime-errors';

export interface MobileRuntime {
  runtimeId: string;
  supportsSteer: boolean;
  supportsUserInputActions: boolean;
  starting: boolean;
  running: boolean;
}

interface RuntimeEntry extends MobileRuntime {
  /** Latest full projection, retained while subscribed even if the screen's
   * query is evicted. Never fall back to the snapshot captured on attach. */
  session: AgentSession;
  lastDriverError: string | null;
  unsubscribe: () => void;
  /** Buffered runtime events awaiting the next commit. */
  pending: SequencedEvent[];
  flushTimer: ReturnType<typeof setTimeout> | null;
  lastFlushAt: number;
}

interface PendingSubmission {
  providerPrompt: string;
  displayContent: string;
  attachments: MessageAttachment[];
  queuedId?: string;
  configuration: PromptConfiguration;
}

/** Stream deltas commit at ≤ ~8.3 Hz, the desktop stream pump's cadence: the
 * transcript re-renders per commit, not per provider chunk. Interactive
 * events (permissions, turn lifecycle) flush the buffer immediately. */
const STREAM_COMMIT_MS = 120;

function deferrableEvent(event: SequencedEvent): boolean {
  const kind = event.event.kind;
  return kind === 'textItem' || kind === 'textDelta' || kind === 'reasoningDelta' || kind === 'usageUpdated';
}

interface RuntimeContextValue {
  runtimes: Record<string, MobileRuntime | undefined>;
  permissions: Record<string, PendingPermission | undefined>;
  /** Daemon-owned `agentRenameSelf`/`agentProposeArchive` requests: they
   * outlive the turn that raised them, so they ride their own map — turn
   * settles never clear them, `requestSettled` events and answers do. */
  daemonRequests: Record<string, PendingPermission | undefined>;
  userInputs: Record<string, PendingUserInput | undefined>;
  errors: Record<string, string | undefined>;
  attachSession: (session: AgentSession) => Promise<boolean>;
  sendPrompt: (
    session: AgentSession,
    prompt: string,
    attachments?: MessageAttachment[],
    providerPromptOverride?: string,
    hidden?: boolean,
    configuration?: PromptConfiguration,
  ) => Promise<AgentSession>;
  steerPrompt: (
    session: AgentSession,
    prompt: string,
    attachments?: MessageAttachment[],
    providerPromptOverride?: string,
  ) => Promise<void>;
  createTask: (
    projectId: string,
    provider: ProviderKind,
    isolated: boolean,
    prompt: string,
    options?: NewSessionOptions,
    providerPromptOverride?: string,
    onCreated?: (session: AgentSession) => void,
  ) => Promise<AgentSession>;
  cancel: (sessionId: string) => Promise<void>;
  compactSession: (sessionId: string) => Promise<void>;
  rollbackSession: (sessionId: string, turns: number) => Promise<void>;
  rewindSessionToMessage: (
    sessionId: string,
    turnCount: number,
  ) => Promise<{ session: AgentSession; warning: string | null }>;
  forkSessionFromResponse: (
    sessionId: string,
    turnCount: number,
  ) => Promise<{ session: AgentSession; warning: string | null }>;
  respond: (sessionId: string, requestId: string, optionId: string) => Promise<void>;
  respondUserInput: (
    sessionId: string,
    requestId: string,
    answers: UserInputAnswer[],
  ) => Promise<void>;
  clarifyUserInput: (sessionId: string, requestId: string, content: string) => Promise<void>;
  cancelUserInput: (sessionId: string, requestId: string) => Promise<void>;
  updateSessionOptions: (sessionId: string, changes: SessionOptionChanges) => Promise<void>;
  grantAgentRename: (sessionId: string) => Promise<void>;
  sendGoalOperation: (session: AgentSession, operation: GoalOperation, managed?: boolean) => Promise<void>;
  renameSession: (sessionId: string, title: string) => Promise<void>;
  setSessionPinned: (sessionId: string, pinned: boolean) => Promise<void>;
  setSessionArchived: (sessionId: string, archived: boolean) => Promise<void>;
  deleteSession: (sessionId: string) => Promise<void>;
  removeQueuedMessage: (sessionId: string, messageId: string) => Promise<void>;
  dismissError: (sessionId: string) => void;
}

const RuntimeContext = createContext<RuntimeContextValue | null>(null);
const clock = {
  nowSeconds: () => Math.floor(Date.now() / 1_000),
  nowMillis: () => Date.now(),
  randomUUID: Crypto.randomUUID,
};

export function RuntimeProvider({ children }: { children: ReactNode }) {
  const daemon = useDaemon();
  const queryClient = useQueryClient();
  const [runtimes, setRuntimes] = useState<Record<string, MobileRuntime | undefined>>({});
  const [permissions, setPermissions] = useState<Record<string, PendingPermission | undefined>>({});
  const [daemonRequests, setDaemonRequests] = useState<Record<string, PendingPermission | undefined>>({});
  const [userInputs, setUserInputs] = useState<Record<string, PendingUserInput | undefined>>({});
  const [errors, setErrors] = useState<Record<string, string | undefined>>({});
  const hasRecoveredDisconnectError = daemon.phase === 'connected'
    && Object.values(errors).some(isDaemonDisconnectError);
  const entries = useRef(new Map<string, RuntimeEntry>());
  const attachRequests = useRef(new Map<string, Promise<boolean>>());
  /** The daemon connection count whose runtimes were last revalidated. */
  const revalidatedConnections = useRef(0);
  const persistTails = useRef(new Map<string, Promise<AgentSession>>());
  const persistTimers = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  /** Advanced on every cache write of new local state, so a save reply that
   * lands after newer runtime events cannot roll the cache back to the
   * snapshot it saved. */
  const cacheGenerations = useRef(new Map<string, number>());
  const pendingSteers = useRef(new Map<string, PendingSubmission[]>());
  const drainingQueues = useRef(new Set<string>());
  const sendPromptRef = useRef<
    ((
      session: AgentSession,
      prompt: string,
      attachments?: MessageAttachment[],
      providerPromptOverride?: string,
      hidden?: boolean,
      configuration?: PromptConfiguration,
    ) => Promise<AgentSession>) | null
  >(null);
  const managedGoalSettleRef = useRef<((session: AgentSession) => Promise<void>) | null>(null);

  /** Writes a session into the query cache without advancing its
   * generation: the daemon's echo of a snapshot this client already holds. */
  const writeSessionCache = useCallback((session: AgentSession) => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId) return;
    const entry = entries.current.get(session.id);
    if (entry) entry.session = session;
    queryClient.setQueryData(daemonKeys.session(profileId, session.id), session);
    queryClient.setQueryData<TaskState>(daemonKeys.taskState(profileId), (current) => {
      if (!current) return current;
      const sessions = current.sessions.some((item) => item.id === session.id)
        ? current.sessions.map((item) => item.id === session.id ? session : item)
        : [...current.sessions, session];
      return { ...current, sessions };
    });
  }, [daemon.activeProfile?.id, queryClient]);

  /** Caches new local state — a submission, a runtime event, an edit. */
  const cacheSession = useCallback((session: AgentSession) => {
    cacheGenerations.current.set(
      session.id,
      (cacheGenerations.current.get(session.id) ?? 0) + 1,
    );
    const entry = entries.current.get(session.id);
    const running = sessionIsRunning(session);
    if (entry && entry.running !== running) {
      entry.running = running;
      setRuntimes((current) => ({ ...current, [session.id]: publicRuntime(entry) }));
    }
    writeSessionCache(session);
  }, [writeSessionCache]);

  /** Full session from the query cache, hydrating from the daemon when only
   * the list skeleton is known. A skeleton must never be persisted back — it
   * would blank the stored transcript. */
  const loadFullSession = useCallback(async (sessionId: string): Promise<AgentSession> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) throw new Error('Goddard daemon is disconnected');
    const cached = queryClient.getQueryData<AgentSession>(
      daemonKeys.session(profileId, sessionId),
    ) ?? entries.current.get(sessionId)?.session;
    if (cached) return cached;
    // Share the screen's in-flight hydration. An independent fetch could
    // finish after subscription and overwrite events already applied live.
    const hydrated = await queryClient.fetchQuery({
      queryKey: daemonKeys.session(profileId, sessionId),
      queryFn: () => hydrateSession(client, sessionId),
    });
    if (!hydrated) throw new Error('This task no longer exists on the daemon');
    return hydrated;
  }, [daemon.activeProfile?.id, daemon.client, queryClient]);

  const persistOrdered = useCallback((session: AgentSession): Promise<AgentSession> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) return Promise.reject(new Error('Goddard daemon is disconnected'));
    const generation = cacheGenerations.current.get(session.id);
    const cached = queryClient.getQueryData<AgentSession>(daemonKeys.session(profileId, session.id));
    const previous = persistTails.current.get(session.id);
    const operation = (previous ?? Promise.resolve(session))
      .catch(() => session)
      .then(() => persistSession(client, session))
      .then((saved) => {
        // The reply describes the snapshot that was saved. Runtime events
        // committed while it was in flight are newer than that snapshot, so
        // once the cache has moved on keep it and take only what the daemon
        // owns — turn checkpoints — from the reply.
        if (cacheGenerations.current.get(session.id) === generation
          && queryClient.getQueryData(daemonKeys.session(profileId, session.id)) === cached) {
          writeSessionCache(saved);
        } else {
          const latest = queryClient.getQueryData<AgentSession>(
            daemonKeys.session(profileId, session.id),
          );
          if (latest) writeSessionCache(withDaemonCheckpoints(latest, saved));
        }
        return saved;
      });
    persistTails.current.set(session.id, operation);
    void operation.finally(() => {
      if (persistTails.current.get(session.id) === operation) persistTails.current.delete(session.id);
    }).catch(() => {});
    return operation;
  }, [daemon.activeProfile?.id, daemon.client, queryClient, writeSessionCache]);

  const schedulePersist = useCallback((sessionId: string) => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId) return;
    const previous = persistTimers.current.get(sessionId);
    if (previous) clearTimeout(previous);
    const timer = setTimeout(() => {
      persistTimers.current.delete(sessionId);
      const latest = queryClient.getQueryData<AgentSession>(
        daemonKeys.session(profileId, sessionId),
      );
      if (latest) void persistOrdered(latest).catch((cause) => {
        setErrors((current) => ({ ...current, [sessionId]: errorMessage(cause) }));
      });
    }, 500);
    persistTimers.current.set(sessionId, timer);
  }, [daemon.activeProfile?.id, persistOrdered, queryClient]);

  const removeRuntime = useCallback((sessionId: string) => {
    const entry = entries.current.get(sessionId);
    entry?.unsubscribe();
    entries.current.delete(sessionId);
    pendingSteers.current.delete(sessionId);
    setRuntimes((current) => removeKey(current, sessionId));
  }, []);

  /** After a settled turn is persisted, submit the oldest queued message as
   * the next turn. Guarded per session so one settle drains one message. */
  const drainQueue = useCallback(async (sessionId: string) => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId || drainingQueues.current.has(sessionId)) return;
    const latest = queryClient.getQueryData<AgentSession>(
      daemonKeys.session(profileId, sessionId),
    );
    if (!latest) return;
    if (latest.status === 'failed') {
      await managedGoalSettleRef.current?.(latest);
      return;
    }
    if (latest.status !== 'idle' || latest.turns.at(-1)?.status !== 'completed') return;
    // Daemon-owned entries drain on the daemon's schedule — submitting one
    // here would double-deliver it once the daemon's drain fires.
    const next = latest.queued_messages?.find((message) => !isAgentQueuedMessage(message));
    if (!next) {
      await managedGoalSettleRef.current?.(latest);
      return;
    }
    drainingQueues.current.add(sessionId);
    try {
      // A parked steer's preview message leaves the transcript with its
      // queue entry — the delivered turn writes its own row.
      const dequeued = dropQueuedMessage(latest, next.id);
      cacheSession(dequeued);
      const persisted = await persistOrdered(dequeued);
      await sendPromptRef.current?.(
        persisted,
        next.display_content ?? next.content,
        next.attachments ?? [],
        next.content,
        next.hidden,
        next.configuration ?? undefined,
      );
    } catch (cause) {
      setErrors((values) => ({ ...values, [sessionId]: errorMessage(cause) }));
    } finally {
      drainingQueues.current.delete(sessionId);
    }
  }, [cacheSession, daemon.activeProfile?.id, persistOrdered, queryClient]);

  const subscribe = useCallback((
    session: AgentSession,
    runtimeId: string,
    supportsSteer = false,
    supportsUserInputActions = false,
    starting = true,
  ): RuntimeEntry => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) throw new Error('Goddard daemon is disconnected');
    const existing = entries.current.get(session.id);
    if (existing) return existing;

    const entry: RuntimeEntry = {
      session,
      runtimeId,
      supportsSteer,
      supportsUserInputActions,
      starting,
      running: sessionIsRunning(session),
      lastDriverError: null,
      unsubscribe: () => {},
      pending: [],
      flushTimer: null,
      lastFlushAt: 0,
    };
    entries.current.set(session.id, entry);
    cacheSession(session);
    setRuntimes((current) => ({ ...current, [session.id]: publicRuntime(entry) }));

    /** Apply one (possibly coalesced) event to `current` and collect its
     * side effects; the caller commits once per flush. */
    interface FlushState {
      current: AgentSession;
      mutated: boolean;
      settled: boolean;
      drainQueue: boolean;
      removeRuntime: boolean;
    }
    const reduceOne = (state: FlushState, event: SequencedEvent) => {
      if (event.event.kind === 'connected' || event.event.kind === 'turnStarted' || event.event.kind === 'turnFinished') {
        entry.lastDriverError = null;
      } else if (event.event.kind === 'error' && typeof event.event.payload === 'string') {
        entry.lastDriverError = event.event.payload;
      }
      if (event.event.kind === 'steerAccepted') {
        const payload = event.event.payload as { message?: string; hidden?: boolean };
        // A hidden steer is daemon-injected context — provider-facing
        // only, so nothing lands in the transcript.
        if (payload.hidden) return;
        // The provider folded a steer into the live turn. Ours is pending
        // here; another client's is not, and its message belongs in this
        // transcript just the same — the desktop mirrors it too.
        const pending = pendingSteers.current.get(session.id)?.shift();
        const daemonAddress = daemon.activeProfile?.address;
        if (pending && daemonAddress) void markSessionRepliesSeen(daemonAddress, state.current);
        const content = payload.message ?? pending?.providerPrompt;
        if (content) {
          const queuedId = pending?.queuedId ?? (state.current.boss_managed
            ? state.current.queued_messages?.find((message) => message.content === content)?.id
            : undefined);
          state.current = queuedId
            ? acceptQueuedSteerPreview(
                state.current,
                queuedId,
                content,
                state.current.turns.at(-1)?.id ?? null,
              )
            : {
                ...state.current,
                messages: [
                  ...state.current.messages,
                  {
                    id: clock.randomUUID(),
                    turn_id: state.current.turns.at(-1)?.id ?? null,
                    role: 'user',
                    content,
                    display_content: pending && (
                      pending.attachments.length || pending.providerPrompt !== pending.displayContent
                    ) ? pending.displayContent : null,
                    attachments: pending?.attachments ?? [],
                    created_at: clock.nowSeconds(),
                    streaming: false,
                  },
                ],
              };
        }
      } else if (event.event.kind === 'steerRejected') {
        const pending = pendingSteers.current.get(session.id)?.shift();
        if (pending) {
          // A rejection behind a live turn parks behind a transcript
          // preview; one landing after settle keeps the queue chip.
          const alreadyQueued = pending.queuedId !== undefined
            && state.current.queued_messages?.some((message) => message.id === pending.queuedId);
          const settledCleanly = !sessionBusy(state.current)
            && state.current.archived_at == null
            && state.current.turns.at(-1)?.status === 'completed';
          if (!alreadyQueued) {
            state.current = sessionBusy(state.current)
              ? queueSteerSubmission(
                  state.current,
                  pending.displayContent,
                  clock,
                  pending.attachments,
                  pending.providerPrompt,
                  pending.queuedId,
                  pending.configuration,
                )
              : queueSubmission(
                  state.current,
                  pending.displayContent,
                  clock,
                  pending.attachments,
                  pending.providerPrompt,
                  false,
                  pending.queuedId,
                  pending.configuration,
                );
            if (!settledCleanly) void persistOrdered(state.current).catch(() => {});
          }
          state.drainQueue = settledCleanly;
          setErrors((values) => ({
            ...values,
            [session.id]: 'The agent couldn’t take that mid-turn, so it was queued for the next turn.',
          }));
        }
      }
      const result = reduceRuntimeEvent(state.current, event, clock, entry.lastDriverError);
      state.current = result.session;
      state.mutated = true;
      if (result.permission !== undefined) {
        setPermissions((values) => ({ ...values, [session.id]: result.permission ?? undefined }));
      }
      if (result.daemonRequest !== undefined) {
        setDaemonRequests((values) => ({ ...values, [session.id]: result.daemonRequest ?? undefined }));
      }
      if (result.settledRequestId !== undefined) {
        const settled = result.settledRequestId;
        const drop = <T extends { requestId: string }>(values: Record<string, T | undefined>) =>
          values[session.id]?.requestId === settled ? { ...values, [session.id]: undefined } : values;
        setPermissions(drop);
        setDaemonRequests(drop);
        setUserInputs(drop);
      }
      if (result.userInput !== undefined) {
        setUserInputs((values) => ({ ...values, [session.id]: result.userInput ?? undefined }));
      }
      if (result.error) setErrors((values) => ({ ...values, [session.id]: result.error }));
      if (result.settled) state.settled = true;
      if (result.removeRuntime) state.removeRuntime = true;
    };

    /** Drain the buffer as one commit. Adjacent same-kind stream deltas
     * coalesce into a single reduce (the desktop's `pop_stream_batch`), with
     * per-event dedupe gates so a replay straddling the cursor stays exact. */
    const flush = () => {
      entry.flushTimer = null;
      entry.lastFlushAt = Date.now();
      if (entries.current.get(session.id) !== entry) {
        entry.pending.length = 0;
        return;
      }
      const batch = entry.pending.splice(0);
      if (!batch.length) return;
      const key = daemonKeys.session(profileId, session.id);
      const state: FlushState = {
        current: queryClient.getQueryData<AgentSession>(key) ?? entry.session,
        mutated: false,
        settled: false,
        drainQueue: false,
        removeRuntime: false,
      };
      let run: { kind: 'textDelta' | 'reasoningDelta' | 'textItem'; itemId?: string; text: string; envelope: SequencedEvent } | null = null;
      const flushRun = () => {
        if (!run) return;
        const payload = run.itemId ? { id: run.itemId, text: run.text, complete: false } : run.text;
        reduceOne(state, { ...run.envelope, event: { kind: run.kind, payload } });
        run = null;
      };
      for (const event of batch) {
        if (!shouldApplyRuntimeEvent(state.current, event)) continue;
        const { kind, payload } = event.event;
        const item = kind === 'textItem' && payload && typeof payload === 'object' && !Array.isArray(payload)
          && payload.complete === false && typeof payload.id === 'string' && typeof payload.text === 'string'
          ? { id: payload.id, text: payload.text } : null;
        const text = item?.text ?? payload;
        if ((kind === 'textDelta' || kind === 'reasoningDelta' || (kind === 'textItem' && item)) && typeof text === 'string') {
          if (run && run.kind === kind && run.itemId === item?.id) {
            run.text += text;
            run.envelope = event;
          } else {
            flushRun();
            run = { kind, itemId: item?.id, text, envelope: event };
          }
          continue;
        }
        flushRun();
        reduceOne(state, event);
      }
      flushRun();
      if (!state.mutated) return;
      cacheSession(state.current);
      if (state.settled || state.drainQueue) {
        const timer = persistTimers.current.get(session.id);
        if (timer) clearTimeout(timer);
        persistTimers.current.delete(session.id);
        void persistOrdered(state.current)
          .then(() => queryClient.invalidateQueries({ queryKey: daemonKeys.taskState(profileId) }))
          .then(() => drainQueue(session.id))
          .catch((cause) => {
            setErrors((values) => ({ ...values, [session.id]: errorMessage(cause) }));
          });
      } else {
        schedulePersist(session.id);
      }
      if (state.removeRuntime) removeRuntime(session.id);
    };

    const unsubscribe = client.subscribe(session.id, runtimeId, (event) => {
      if (entries.current.get(session.id) !== entry) return;
      entry.pending.push(event);
      if (!deferrableEvent(event)) {
        if (entry.flushTimer) {
          clearTimeout(entry.flushTimer);
          entry.flushTimer = null;
        }
        flush();
        return;
      }
      if (entry.flushTimer) return;
      const wait = Math.max(0, STREAM_COMMIT_MS - (Date.now() - entry.lastFlushAt));
      entry.flushTimer = setTimeout(flush, wait);
    });
    const teardown = () => {
      if (entry.flushTimer) {
        clearTimeout(entry.flushTimer);
        entry.flushTimer = null;
      }
      entry.pending.length = 0;
      unsubscribe();
    };
    if (entries.current.get(session.id) === entry) entry.unsubscribe = teardown;
    else teardown();
    return entry;
  }, [cacheSession, daemon.activeProfile?.address, daemon.activeProfile?.id, daemon.client, drainQueue, persistOrdered, queryClient, removeRuntime, schedulePersist]);

  const attachSession = useCallback((session: AgentSession): Promise<boolean> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId || daemon.phase !== 'connected') return Promise.resolve(false);
    if (entries.current.has(session.id)) return Promise.resolve(true);
    const pending = attachRequests.current.get(session.id);
    if (pending) return pending;

    const request = (async () => {
      // The screen may still be displaying a list placeholder. Its empty
      // arrays are not a transcript, so hydrate before replaying any events.
      const hydrated = await loadFullSession(session.id);
      const attached = await attachDaemonSession(client, session.id);
      if (!client.connected || !attached) return false;
      const current = queryClient.getQueryData<AgentSession>(
        daemonKeys.session(profileId, session.id),
      ) ?? hydrated;
      subscribe(current, attached.runtimeId, attached.supportsSteer, attached.supportsUserInputActions, false);
      return true;
    })().finally(() => {
      if (attachRequests.current.get(session.id) === request) attachRequests.current.delete(session.id);
    });
    attachRequests.current.set(session.id, request);
    return request;
  }, [daemon.activeProfile?.id, daemon.client, daemon.phase, loadFullSession, queryClient, subscribe]);

  const sendPrompt = useCallback(async (
    inputSession: AgentSession,
    rawPrompt: string,
    attachments: MessageAttachment[] = [],
    providerPromptOverride?: string,
    hidden = false,
    submittedConfiguration?: PromptConfiguration,
  ): Promise<AgentSession> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId || daemon.phase !== 'connected') {
      throw new Error('Goddard daemon is disconnected');
    }
    const prompt = rawPrompt.trim();
    if (!prompt && attachments.length === 0) return inputSession;
    const providerPrompt = providerPromptOverride === undefined
      ? providerPromptForSubmission(prompt, attachments)
      : providerPromptOverride.trim();
    // The screen can hand over a task-list skeleton while hydration is
    // still in flight; building the turn on that would persist a transcript
    // with only the new messages. Always start from the full session.
    let current = await loadFullSession(inputSession.id);
    const configuration = submittedConfiguration ?? promptConfigurationForSession(current);
    const cachedRuntime = entries.current.get(current.id);
    if (cachedRuntime) {
      const generation = cacheGenerations.current.get(current.id);
      const attached = await attachDaemonSession(client, current.id);
      if (entries.current.get(current.id) !== cachedRuntime) {
        throw new Error('The task changed while preparing this prompt. Retry after its current changes finish.');
      }
      if (attached?.runtimeId === cachedRuntime.runtimeId) {
        const latest = queryClient.getQueryData<AgentSession>(
          daemonKeys.session(profileId, current.id),
        ) ?? cachedRuntime.session;
        if (!sameSessionRuntimeOptions(current, latest)) {
          throw new Error('The task changed while preparing this prompt. Retry after its current changes finish.');
        }
        current = latest;
      } else {
        // A stopped rewind can retire its runtime without an exit event.
        // Quiesce this projection before loading the authoritative history.
        cachedRuntime.unsubscribe();
        const timer = persistTimers.current.get(current.id);
        if (timer !== undefined) clearTimeout(timer);
        persistTimers.current.delete(current.id);
        await persistTails.current.get(current.id);
        const fresh = await hydrateSession(client, current.id);
        if (!fresh) throw new Error('This task no longer exists on the daemon');
        if (entries.current.get(current.id) !== cachedRuntime
          || cacheGenerations.current.get(current.id) !== generation) {
          throw new Error('The task changed while preparing this prompt. Retry after its current changes finish.');
        }
        const optionsChanged = !sameSessionRuntimeOptions(current, fresh);
        removeRuntime(current.id);
        current = fresh;
        cacheSession(current);
        if (optionsChanged) {
          throw new Error('The task changed while preparing this prompt. Retry after its current changes finish.');
        }
      }
    }
    if (sessionBusy(current)) {
      const queued = queueSubmission(current, prompt, clock, attachments, providerPrompt, hidden, undefined, configuration);
      cacheSession(queued);
      return persistOrdered(queued);
    }

    if (!entries.current.has(current.id)) await attachSession(current);
    let runtime = entries.current.get(current.id);
    let startup: { binary: string; cwd: string } | null = null;
    if (!runtime) {
      const state = await loadTaskState(client);
      const project = state.projects.find((item) => item.id === current.project_id);
      if (!project) throw new Error('This task’s project is no longer available on the daemon');
      if (current.workspace?.kind === 'newWorktree') {
        current = await materializeWorktree(client, current, project.path);
        cacheSession(current);
        current = await persistOrdered(current);
      }
      const settings = await loadDaemonSettings(client);
      const probe = await probeProvider(client, current.provider, settings);
      if (!probe.installed || !probe.path) {
        throw new Error(`${current.provider} is not installed on the daemon host`);
      }
      if (daemon.activeProfile) {
        writeProviderProbeCache(
          persistentStorageSync(),
          daemon.activeProfile.address,
          current.provider,
          settings.provider_binary_overrides?.[current.provider] ?? null,
          probe,
        );
      }
      startup = { binary: probe.path, cwd: sessionCwd(current, project) };
    }

    const daemonAddress = daemon.activeProfile?.address;
    current = beginTurn(current, prompt, clock, attachments, providerPrompt, hidden);
    // The ids beginTurn gave the turn and its user message ride along with
    // the prompt, so every other client attached to the runtime mirrors the
    // same rows instead of minting its own.
    const submitted = submittedTurnIdentity(current);
    cacheSession(current);
    const prepared = current;
    current = await persistOrdered(current);
    const latestPrepared = queryClient.getQueryData<AgentSession>(
      daemonKeys.session(profileId, current.id),
    ) ?? current;
    if ((prepared.history_generation ?? 0) !== (current.history_generation ?? 0)
      || !sameSessionRuntimeOptions(prepared, current)
      || !sameSessionRuntimeOptions(prepared, latestPrepared)
      || entries.current.get(current.id) !== runtime) {
      // The canonical acknowledgement did not admit this prepared intent.
      // Keep newer selections/owners and require retry before provider work.
      if (entries.current.get(current.id) === runtime) removeRuntime(current.id);
      throw new Error('The task changed while preparing this prompt. Retry after its current changes finish.');
    }
    try {
      if (!runtime) {
        const runtimeId = Crypto.randomUUID();
        runtime = subscribe(current, runtimeId);
        const response = await client.request({
          type: 'start',
          options: {
            provider: current.provider,
            binary: startup!.binary,
            cwd: startup!.cwd,
            mode: current.runtime_mode,
            model: current.model ?? null,
            reasoningEffort: current.reasoning_effort ?? null,
            serviceTier: current.service_tier ?? null,
            contextWindow: current.context_window ?? null,
            agentPreset: current.agent_preset ?? null,
            computerUseEnabled: false,
            readOwnTranscript: current.side_chat_of != null
              || Boolean(current.suspended_provider_sessions?.length)
              || current.pending_provider_context != null,
            providerCursor: current.provider_cursor as never,
          },
        }, current.id, runtimeId);
        if (response.type !== 'started') {
          throw new Error(`Expected daemon response started, received ${response.type}`);
        }
        runtime.supportsSteer = response.supportsSteer;
        runtime.supportsUserInputActions = response.supportsUserInputActions;
        runtime.starting = false;
        setRuntimes((values) => ({ ...values, [current.id]: publicRuntime(runtime!) }));
      }
      await client.request(
        {
          type: 'promptWithConfiguration',
          configuration,
          prompt: providerPrompt,
          turnId: submitted.turnId,
          messageId: submitted.messageId,
          hidden,
          attachments,
        },
        current.id,
        runtime.runtimeId,
      );
      if (!hidden && daemonAddress) void markSessionRepliesSeen(daemonAddress, current);
      setErrors((values) => removeKey(values, current.id));
      return current;
    } catch (cause) {
      const latest = queryClient.getQueryData<AgentSession>(
        daemonKeys.session(profileId, current.id),
      ) ?? current;
      // The old reply cannot settle a turn created after Stop or rewind.
      if (entries.current.get(current.id) !== runtime
        || (latest.history_generation ?? 0) !== (current.history_generation ?? 0)
        || latest.turns.at(-1)?.id !== submitted.turnId
        || latest.turns.at(-1)?.status !== 'running') throw cause;
      if (runtime?.starting) removeRuntime(current.id);
      const cursor = latest.runtime_event_cursor;
      const failed = reduceRuntimeEvent(latest, {
        sessionId: latest.id,
        runtimeId: runtime?.runtimeId ?? Crypto.randomUUID(),
        epoch: cursor?.epoch ?? `mobile-${Date.now()}`,
        sequence: (cursor?.sequence ?? 0) + 1,
        event: { kind: 'turnFinished', payload: { success: false, summary: errorMessage(cause) } },
      }, clock).session;
      cacheSession(failed);
      await persistOrdered(failed).catch(() => failed);
      try { await managedGoalSettleRef.current?.(failed); } catch { /* retain the provider error */ }
      throw cause;
    }
  }, [attachSession, cacheSession, daemon.activeProfile?.address, daemon.activeProfile?.id, daemon.client, daemon.phase, loadFullSession, persistOrdered, queryClient, removeRuntime, subscribe]);

  useEffect(() => {
    sendPromptRef.current = sendPrompt;
  }, [sendPrompt]);

  managedGoalSettleRef.current = async (settled) => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) return;
    const plan = managedGoalEvaluation(settled);
    if (!plan) return;
    // A parked follow-up means the task is still working through the user's
    // queue, not resting: that prompt drains next and its own settle re-runs
    // this check, so the goal is only evaluated — and a reminder only
    // decided — once the queue is actually empty.
    const current = queryClient.getQueryData<AgentSession>(daemonKeys.session(profileId, settled.id));
    if (!current || current.thread_goal?.managedId !== plan.goalId
      || current.thread_goal.status !== 'active'
      || current.turns.at(-1)?.id !== plan.turnId
      || current.messages.length !== settled.messages.length
      || current.queued_messages?.length) return;
    let shouldEvaluate = !plan.stop;
    if (shouldEvaluate) {
      try {
        const claim = await client.request({
          type: 'claimManagedGoalTurn', goalId: plan.goalId, turnId: plan.turnId,
        }, settled.id);
        if (claim.type !== 'managedGoalTurnClaimed') shouldEvaluate = false;
        else if (!claim.claimed) return;
      } catch {
        shouldEvaluate = false;
      }
    }
    const marked: AgentSession = {
      ...current,
      thread_goal: { ...current.thread_goal, managedLastTurn: plan.turnId },
    };
    cacheSession(marked);
    await persistOrdered(marked);
    let decision: ReturnType<typeof managedGoalDecision> = 'paused';
    if (shouldEvaluate) {
      try {
        const response = await client.request({
          type: 'evaluate',
          state: plan.state,
          questions: MANAGED_GOAL_QUESTION,
          feature: 'managed-goal',
        }, settled.id);
        if (response.type === 'evaluation') {
          decision = managedGoalDecision(response.evaluation.answers.next);
        }
      } catch {
        // A missing or failed evaluator pauses the loop.
      }
    }
    const latest = queryClient.getQueryData<AgentSession>(daemonKeys.session(profileId, settled.id));
    if (!latest || latest.thread_goal?.managedId !== plan.goalId
      || latest.thread_goal.managedLastTurn !== plan.turnId
      || latest.thread_goal.status !== 'active'
      || latest.turns.at(-1)?.id !== plan.turnId
      || latest.queued_messages?.length) return;
    if (decision === 'continue') {
      await sendPromptRef.current?.(latest, continuationPrompt(latest.thread_goal.objective), [], undefined, true);
    } else {
      const updated: AgentSession = {
        ...latest,
        thread_goal: { ...latest.thread_goal, status: decision },
      };
      cacheSession(updated);
      await persistOrdered(updated);
    }
  };

  /** Inject a prompt while the open turn can still consume it. */
  const steerPrompt = useCallback(async (
    session: AgentSession,
    rawPrompt: string,
    attachments: MessageAttachment[] = [],
    providerPromptOverride?: string,
  ) => {
    const client = daemon.client;
    const prompt = rawPrompt.trim();
    if (!prompt && attachments.length === 0) return;
    const providerPrompt = providerPromptOverride === undefined
      ? providerPromptForSubmission(prompt, attachments)
      : providerPromptOverride.trim();
    if (!client || daemon.phase !== 'connected') throw new Error('Goddard daemon is disconnected');
    const latest = queryClient.getQueryData<AgentSession>(
      daemonKeys.session(daemon.activeProfile?.id ?? '', session.id),
    ) ?? session;
    // A steer into a settled session is just a send — the same retargeting
    // a desktop steer takes.
    if (!sessionBusy(latest)) {
      await sendPrompt(latest, prompt, attachments, providerPrompt);
      return;
    }
    const runtime = entries.current.get(session.id);
    // The provider can't fold a steer into the running turn right now —
    // assistant text is streaming or it can't steer at all — so the message
    // parks in the follow-up queue behind a transcript preview that trails
    // the working strip. Delivery is unchanged: the parked entry still
    // drains when the turn settles.
    if (!runtime || !runtime.supportsSteer || !sessionAcceptsImmediateSteer(latest)) {
      const parked = queueSteerSubmission(latest, prompt, clock, attachments, providerPrompt);
      cacheSession(parked);
      await persistOrdered(parked);
      return;
    }
    const pending = pendingSteers.current.get(session.id) ?? [];
    const queuedId = latest.boss_managed ? clock.randomUUID() : undefined;
    const queued = queuedId
      ? queueSteerSubmission(latest, prompt, clock, attachments, providerPrompt, queuedId)
      : undefined;
    if (queued) cacheSession(queued);
    const submission = { providerPrompt, displayContent: prompt, attachments, queuedId,
      configuration: promptConfigurationForSession(latest) };
    pending.push(submission);
    pendingSteers.current.set(session.id, pending);
    try {
      await client.request({
        type: 'steer',
        prompt: providerPrompt,
        ...(queuedId
          ? { queuedMessage: queued?.queued_messages?.find((message) => message.id === queuedId) }
          : {}),
      }, session.id, runtime.runtimeId);
    } catch (error) {
      const waiting = pendingSteers.current.get(session.id);
      const index = waiting?.indexOf(submission) ?? -1;
      if (waiting && index >= 0) waiting.splice(index, 1);
      throw error;
    }
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, daemon.phase, persistOrdered, queryClient, sendPrompt]);

  const createTask = useCallback(async (
    projectId: string,
    provider: ProviderKind,
    isolated: boolean,
    prompt: string,
    options: NewSessionOptions = {},
    providerPromptOverride?: string,
    onCreated?: (session: AgentSession) => void,
  ): Promise<AgentSession> => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId || !daemon.client || daemon.phase !== 'connected') {
      throw new Error('Goddard daemon is disconnected');
    }
    const draft = createSession(projectId, provider, isolated, clock, options);
    cacheSession(draft);
    const saved = await persistOrdered(draft);
    onCreated?.(saved);
    try {
      return await sendPrompt(saved, prompt, [], providerPromptOverride);
    } catch (cause) {
      setErrors((values) => ({ ...values, [saved.id]: errorMessage(cause) }));
      return queryClient.getQueryData<AgentSession>(
        daemonKeys.session(profileId, saved.id),
      ) ?? saved;
    }
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, daemon.phase, persistOrdered, queryClient, sendPrompt]);

  /** Local /goal commands use the native provider operation without adding
   * a user prompt. A fresh task still needs a subscribed provider runtime;
   * its goalUpdated/turnStarted events supply the authoritative state. */
  const sendGoalOperation = useCallback(async (inputSession: AgentSession, operation: GoalOperation, managed = false) => {
    const client = daemon.client;
    if (!client || daemon.phase !== 'connected') throw new Error('Goddard daemon is disconnected');
    let current = await loadFullSession(inputSession.id);
    if (managed || current.provider !== 'codex' || current.thread_goal?.managedId) {
      let base = current;
      if (operation.kind === 'set' && operation.objective) {
        base = {
          ...base,
          messages: [...base.messages, {
            id: Crypto.randomUUID(),
            turn_id: null,
            role: 'system',
            content: `Goal set: ${operation.objective}`,
            created_at: Math.floor(Date.now() / 1000),
            streaming: false,
          }],
        };
      }
      const updated = managedGoalOperation(base, operation, Crypto.randomUUID);
      cacheSession(updated.session);
      const saved = await persistOrdered(updated.session);
      if (updated.prompt) await sendPromptRef.current?.(saved, updated.prompt, [], undefined, true);
      return;
    }
    if (!entries.current.has(current.id)) await attachSession(current);
    let runtime = entries.current.get(current.id);
    if (!runtime) {
      const state = await loadTaskState(client);
      const project = state.projects.find((item) => item.id === current.project_id);
      if (!project) throw new Error('This task’s project is no longer available on the daemon');
      const settings = await loadDaemonSettings(client);
      const probe = await probeProvider(client, current.provider, settings);
      if (!probe.installed || !probe.path) throw new Error('Codex is not installed on the daemon host');
      current = await materializeWorktree(client, current, project.path);
      cacheSession(current);
      current = await persistOrdered(current);
      const runtimeId = Crypto.randomUUID();
      runtime = subscribe(current, runtimeId);
      try {
        const response = await client.request({
          type: 'start',
          options: {
            provider: current.provider,
            binary: probe.path,
            cwd: sessionCwd(current, project),
            mode: current.runtime_mode,
            model: current.model ?? null,
            reasoningEffort: current.reasoning_effort ?? null,
            serviceTier: current.service_tier ?? null,
            contextWindow: current.context_window ?? null,
            agentPreset: current.agent_preset ?? null,
            computerUseEnabled: false,
            readOwnTranscript: current.side_chat_of != null
              || Boolean(current.suspended_provider_sessions?.length)
              || current.pending_provider_context != null,
            providerCursor: current.provider_cursor as never,
          },
        }, current.id, runtimeId);
        if (response.type !== 'started') throw new Error('The daemon could not start Codex');
        runtime.supportsSteer = response.supportsSteer;
        runtime.supportsUserInputActions = response.supportsUserInputActions;
        runtime.starting = false;
        setRuntimes((values) => ({ ...values, [current.id]: publicRuntime(runtime!) }));
      } catch (cause) {
        removeRuntime(current.id);
        throw cause;
      }
    }
    await client.request({ type: 'goal', operation }, current.id, runtime.runtimeId);
  }, [attachSession, cacheSession, daemon.client, daemon.phase, loadFullSession, persistOrdered, removeRuntime, subscribe]);

  const cancel = useCallback(async (sessionId: string) => {
    const client = daemon.client;
    if (!client) throw new Error('Goddard daemon is disconnected');
    const runtime = entries.current.get(sessionId);
    if (!runtime) throw new Error('This task has no live agent runtime');
    await client.request({ type: 'cancel' }, sessionId, runtime.runtimeId);
  }, [daemon.client]);

  const compactSession = useCallback(async (sessionId: string) => {
    const client = daemon.client;
    if (!client) throw new Error('Goddard daemon is disconnected');
    const runtime = entries.current.get(sessionId);
    if (!runtime) throw new Error('This task has no live agent runtime');
    await client.request({ type: 'compact' }, sessionId, runtime.runtimeId);
  }, [daemon.client]);

  const rollbackSession = useCallback(async (sessionId: string, turns: number) => {
    const client = daemon.client;
    if (!client) throw new Error('Goddard daemon is disconnected');
    const runtime = entries.current.get(sessionId);
    if (!runtime) throw new Error('This task has no live agent runtime');
    await client.request({ type: 'rollback', turns }, sessionId, runtime.runtimeId);
  }, [daemon.client]);

  /** Rewind to before one user turn — the daemon restores the checkpoint,
   * truncates the provider conversation, and returns the rewritten session. */
  const rewindSessionToMessage = useCallback(async (
    sessionId: string,
    turnCount: number,
  ): Promise<{ session: AgentSession; warning: string | null }> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) throw new Error('Goddard daemon is disconnected');
    const response = await client.request(
      { type: 'rewindSessionToMessage', turnCount },
      sessionId,
    );
    if (response.type !== 'sessionRewound') {
      throw new Error(`Expected sessionRewound, received ${response.type}`);
    }
    const next = { ...response.session, detail_loaded: true };
    cacheSession(next);
    void queryClient.invalidateQueries({ queryKey: daemonKeys.taskState(profileId) });
    return { session: next, warning: response.cleanupWarning };
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, queryClient]);

  /** Fork the session through one response — the daemon copies the provider
   * conversation and checkpoint refs into a new task and returns it. */
  const forkSessionFromResponse = useCallback(async (
    sessionId: string,
    turnCount: number,
  ): Promise<{ session: AgentSession; warning: string | null }> => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) throw new Error('Goddard daemon is disconnected');
    const response = await client.request(
      { type: 'forkSessionFromResponse', turnCount },
      sessionId,
    );
    if (response.type !== 'sessionForked') {
      throw new Error(`Expected sessionForked, received ${response.type}`);
    }
    const next = { ...response.session, detail_loaded: true };
    cacheSession(next);
    void queryClient.invalidateQueries({ queryKey: daemonKeys.taskState(profileId) });
    return { session: next, warning: response.checkpointWarning };
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, queryClient]);

  const markWorking = useCallback((sessionId: string) => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId) return;
    const key = daemonKeys.session(profileId, sessionId);
    const session = queryClient.getQueryData<AgentSession>(key);
    if (!session) return;
    const updated = { ...session, status: 'working' as const };
    cacheSession(updated);
    void persistOrdered(updated).catch((cause) => {
      setErrors((values) => ({ ...values, [sessionId]: errorMessage(cause) }));
    });
  }, [cacheSession, daemon.activeProfile?.id, persistOrdered, queryClient]);

  const respond = useCallback(async (sessionId: string, requestId: string, optionId: string) => {
    const client = daemon.client;
    const runtime = entries.current.get(sessionId);
    if (!client || !runtime) throw new Error('This task has no live agent runtime');
    await client.request({ type: 'respond', requestId, optionId }, sessionId, runtime.runtimeId);
    setPermissions((values) => ({ ...values, [sessionId]: undefined }));
    setDaemonRequests((values) => ({ ...values, [sessionId]: undefined }));
    markWorking(sessionId);
  }, [daemon.client, markWorking]);

  const respondUserInput = useCallback(async (
    sessionId: string,
    requestId: string,
    answers: UserInputAnswer[],
  ) => {
    const client = daemon.client;
    const runtime = entries.current.get(sessionId);
    if (!client || !runtime) throw new Error('This task has no live agent runtime');
    await client.request(
      { type: 'respondUserInput', requestId, answers },
      sessionId,
      runtime.runtimeId,
    );
    setUserInputs((values) => ({ ...values, [sessionId]: undefined }));
    markWorking(sessionId);
  }, [daemon.client, markWorking]);

  const clarifyUserInput = useCallback(async (
    sessionId: string,
    requestId: string,
    content: string,
  ) => {
    const client = daemon.client;
    const runtime = entries.current.get(sessionId);
    if (!client || !runtime) throw new Error('This task has no live agent runtime');
    await client.request(
      { type: 'clarifyUserInput', requestId, content },
      sessionId,
      runtime.runtimeId,
    );
    setUserInputs((values) => ({ ...values, [sessionId]: undefined }));
    markWorking(sessionId);
  }, [daemon.client, markWorking]);

  const cancelUserInput = useCallback(async (sessionId: string, requestId: string) => {
    const client = daemon.client;
    const runtime = entries.current.get(sessionId);
    if (!client || !runtime) throw new Error('This task has no live agent runtime');
    await client.request(
      { type: 'cancelUserInput', requestId },
      sessionId,
      runtime.runtimeId,
    );
    setUserInputs((values) => ({ ...values, [sessionId]: undefined }));
    markWorking(sessionId);
  }, [daemon.client, markWorking]);

  /** Change model traits / access mode. Applied live via
   * applyOptions when a runtime exists; a runtime that can't take the change
   * is closed so the next prompt restarts with the new options. */
  const updateSessionOptions = useCallback(async (
    sessionId: string,
    changes: SessionOptionChanges,
  ) => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId || daemon.phase !== 'connected') {
      throw new Error('Goddard daemon is disconnected');
    }
    const current = await loadFullSession(sessionId);
    const next = applySessionOptions(current, changes, clock);
    cacheSession(next);
    try {
      const runtime = entries.current.get(sessionId);
      if (runtime && !runtime.starting) {
        const response = await client.request({
          type: 'applyOptions',
          options: {
            mode: next.runtime_mode,
            model: next.model ?? null,
            reasoningEffort: next.reasoning_effort ?? null,
            serviceTier: next.service_tier ?? null,
            contextWindow: next.context_window ?? null,
          },
        }, sessionId, runtime.runtimeId);
        if (response.type !== 'optionsApplied' || !response.applied) {
          await client.request({ type: 'closeSession' }, sessionId, runtime.runtimeId);
          removeRuntime(sessionId);
        }
      }
      await persistOrdered(next);
    } catch (cause) {
      cacheSession(current);
      throw cause;
    }
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, daemon.phase, loadFullSession, persistOrdered, removeRuntime]);

  const renameSession = useCallback(async (sessionId: string, title: string) => {
    const current = await loadFullSession(sessionId);
    const trimmed = title.trim();
    const next = {
      ...current,
      title: trimmed || 'New task',
      agent_rename_allowed: false,
      updated_at: clock.nowSeconds(),
    };
    cacheSession(next);
    await persistOrdered(next);
  }, [cacheSession, loadFullSession, persistOrdered]);

  const grantAgentRename = useCallback(async (sessionId: string) => {
    const current = await loadFullSession(sessionId);
    if (current.agent_rename_allowed) return;
    const next = {
      ...current,
      agent_rename_allowed: true,
      updated_at: clock.nowSeconds(),
    };
    cacheSession(next);
    await persistOrdered(next);
  }, [cacheSession, loadFullSession, persistOrdered]);

  /** Pin/unpin — desktop's toggle_session_pin: a plain flag flip plus save,
   * limited to started, unarchived tasks. */
  const setSessionPinned = useCallback(async (sessionId: string, pinned: boolean) => {
    const current = await loadFullSession(sessionId);
    if (!sessionHasStarted(current) || current.archived_at != null) return;
    const now = clock.nowSeconds();
    const next = {
      ...current,
      pinned_at: pinned ? now : null,
      updated_at: now,
    };
    cacheSession(next);
    await persistOrdered(next);
  }, [cacheSession, loadFullSession, persistOrdered]);

  /** Archive/unarchive — desktop's finish_archive_session minus its
   * app-local bookkeeping. The daemon cascades the flag to side chats and
   * purges past the retention window; a busy runtime is closed first so a
   * mobile archive stops the turn the way desktop's does. */
  const setSessionArchived = useCallback(async (sessionId: string, archived: boolean) => {
    const client = daemon.client;
    const current = await loadFullSession(sessionId);
    if (!sessionHasStarted(current) || current.side_chat_of != null) return;
    if ((current.archived_at != null) === archived) return;
    if (archived) {
      const runtime = entries.current.get(sessionId);
      if (runtime && client) {
        await client
          .request({ type: 'closeSession' }, sessionId, runtime.runtimeId)
          .catch(() => {});
        removeRuntime(sessionId);
      }
    }
    const now = clock.nowSeconds();
    const next = {
      ...current,
      archived_at: archived ? now : null,
      updated_at: now,
    };
    cacheSession(next);
    await persistOrdered(next);
    if (archived) {
      setPermissions((values) => removeKey(values, sessionId));
      setDaemonRequests((values) => removeKey(values, sessionId));
      setUserInputs((values) => removeKey(values, sessionId));
    }
  }, [cacheSession, daemon.client, loadFullSession, persistOrdered, removeRuntime]);

  const deleteSession = useCallback(async (sessionId: string) => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId || daemon.phase !== 'connected') {
      throw new Error('Goddard daemon is disconnected');
    }
    const runtime = entries.current.get(sessionId);
    if (runtime) {
      await client.request({ type: 'closeSession' }, sessionId, runtime.runtimeId).catch(() => {});
      removeRuntime(sessionId);
    }
    const timer = persistTimers.current.get(sessionId);
    if (timer) clearTimeout(timer);
    persistTimers.current.delete(sessionId);
    await persistTails.current.get(sessionId)?.catch(() => {});
    await removeDaemonSession(client, sessionId);
    queryClient.removeQueries({ queryKey: daemonKeys.session(profileId, sessionId) });
    queryClient.setQueryData<TaskState>(daemonKeys.taskState(profileId), (current) => (
      current
        ? { ...current, sessions: current.sessions.filter((item) => item.id !== sessionId) }
        : current
    ));
    setPermissions((values) => removeKey(values, sessionId));
    setDaemonRequests((values) => removeKey(values, sessionId));
    setUserInputs((values) => removeKey(values, sessionId));
    setErrors((values) => removeKey(values, sessionId));
  }, [daemon.activeProfile?.id, daemon.client, daemon.phase, queryClient, removeRuntime]);

  const removeQueuedMessage = useCallback(async (sessionId: string, messageId: string) => {
    const profileId = daemon.activeProfile?.id;
    if (!profileId) throw new Error('Goddard daemon is disconnected');
    const current = queryClient.getQueryData<AgentSession>(
      daemonKeys.session(profileId, sessionId),
    );
    if (!current) return;
    const message = (current.queued_messages ?? []).find((item) => item.id === messageId);
    // A daemon-owned chip is cancelled at the source: the daemon drops the
    // parked prompt and the `queuedMessagesChanged` echo removes the row.
    // Mutating locally would only hide a prompt that still delivers.
    if (message && isAgentQueuedMessage(message)) {
      const client = daemon.client;
      if (!client) throw new Error('Goddard daemon is disconnected');
      await client.request({ type: 'cancelQueuedPrompt', queuedMessageId: messageId }, sessionId);
      return;
    }
    const next = dropQueuedMessage(current, messageId);
    cacheSession(next);
    await persistOrdered(next);
  }, [cacheSession, daemon.activeProfile?.id, daemon.client, persistOrdered, queryClient]);

  const dismissError = useCallback((sessionId: string) => {
    setErrors((values) => removeKey(values, sessionId));
  }, []);

  // A request in flight when the socket drops rejects with a transport error.
  // The connection banner owns that outage; once the link is live again the
  // task must not keep displaying the old rejection indefinitely.
  useEffect(() => {
    if (!hasRecoveredDisconnectError) return;
    setErrors(clearDaemonDisconnectErrors);
  }, [hasRecoveredDisconnectError]);

  // After a reconnect the daemon replays whatever each followed runtime
  // emitted while the link was down, so streams resume by themselves. What
  // it cannot replay is a runtime that no longer exists (the daemon
  // restarted) or one another client replaced: confirm each entry's runtime
  // and either drop it, so the next prompt starts fresh, or follow the new
  // one, whose events are already buffered on the client.
  useEffect(() => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId || daemon.phase !== 'connected') return;
    if (daemon.connections <= 1 || revalidatedConnections.current === daemon.connections) return;
    revalidatedConnections.current = daemon.connections;
    for (const [sessionId, entry] of entries.current) {
      void attachDaemonSession(client, sessionId).then((attached) => {
        if (entries.current.get(sessionId) !== entry) return;
        if (attached?.runtimeId === entry.runtimeId) return;
        removeRuntime(sessionId);
        if (attached) {
          const current = queryClient.getQueryData<AgentSession>(
            daemonKeys.session(profileId, sessionId),
          );
          if (current) subscribe(current, attached.runtimeId, attached.supportsSteer, attached.supportsUserInputActions, false);
        }
        void queryClient.invalidateQueries({
          queryKey: daemonKeys.session(profileId, sessionId),
        });
      }).catch(() => {});
    }
  }, [
    daemon.activeProfile?.id,
    daemon.client,
    daemon.connections,
    daemon.phase,
    queryClient,
    removeRuntime,
    subscribe,
  ]);

  // Another client (the desktop, the web app) persisting a session announces
  // itself through taskStateChanged. Refetch any hydrated session we are not
  // already following live, so watching a desktop-driven task stays current.
  useEffect(() => {
    const client = daemon.client;
    const profileId = daemon.activeProfile?.id;
    if (!client || !profileId) return;
    return client.subscribeTaskState(() => {
      void queryClient.invalidateQueries({
        queryKey: ['daemon', profileId, 'session'],
        predicate: (query) => {
          const sessionId = query.queryKey[3];
          return typeof sessionId === 'string' && !entries.current.has(sessionId);
        },
      });
    });
  }, [daemon.activeProfile?.id, daemon.client, queryClient]);

  useEffect(() => {
    setRuntimes({});
    setPermissions({});
    setDaemonRequests({});
    setUserInputs({});
    setErrors({});
    revalidatedConnections.current = 0;
    return () => {
      for (const entry of entries.current.values()) entry.unsubscribe();
      entries.current.clear();
      attachRequests.current.clear();
      persistTails.current.clear();
      pendingSteers.current.clear();
      drainingQueues.current.clear();
      for (const timer of persistTimers.current.values()) clearTimeout(timer);
      persistTimers.current.clear();
    };
  }, [daemon.activeProfile?.id, daemon.client]);

  return (
    <RuntimeContext.Provider value={{
      runtimes,
      permissions,
      daemonRequests,
      userInputs,
      errors,
      attachSession,
      sendPrompt,
      steerPrompt,
      createTask,
      cancel,
      compactSession,
      rollbackSession,
      rewindSessionToMessage,
      forkSessionFromResponse,
      respond,
      respondUserInput,
      clarifyUserInput,
      cancelUserInput,
      updateSessionOptions,
      grantAgentRename,
      sendGoalOperation,
      renameSession,
      setSessionPinned,
      setSessionArchived,
      deleteSession,
      removeQueuedMessage,
      dismissError,
    }}>
      {children}
    </RuntimeContext.Provider>
  );
}

export function useRuntime() {
  const context = useContext(RuntimeContext);
  if (!context) throw new Error('useRuntime must be used inside RuntimeProvider');
  return context;
}

function publicRuntime(entry: RuntimeEntry): MobileRuntime {
  return {
    runtimeId: entry.runtimeId,
    supportsSteer: entry.supportsSteer,
    supportsUserInputActions: entry.supportsUserInputActions,
    starting: entry.starting,
    running: entry.running,
  };
}

function removeKey<T>(record: Record<string, T | undefined>, key: string): Record<string, T | undefined> {
  const next = { ...record };
  delete next[key];
  return next;
}

function errorMessage(cause: unknown): string {
  return cause instanceof Error && cause.message.trim() ? cause.message : String(cause);
}

/** The daemon captures ending checkpoints itself, so a reply's checkpoint for
 * a turn is the one part of it that can be newer than the local cache. */
function withDaemonCheckpoints(latest: AgentSession, saved: AgentSession): AgentSession {
  let changed = false;
  const turns = latest.turns.map((turn) => {
    const stored = saved.turns.find((candidate) => candidate.turn_count === turn.turn_count);
    if (
      !stored?.checkpoint
      || JSON.stringify(stored.checkpoint) === JSON.stringify(turn.checkpoint)
    ) {
      return turn;
    }
    changed = true;
    return { ...turn, checkpoint: stored.checkpoint };
  });
  return changed ? { ...latest, turns } : latest;
}
