import { watchTaskRecovery, WorkspaceRecoveryRequired, type RepairReceipt } from './task-workspace-recovery'
import { isQueueContinuation } from './follow-up-card'
import { checkManagedQueue } from './managed-chats'
import { nextContinuation, userStopped } from './continue-turn'
import { pauseNativeGoalForDecision } from './goal-command'
import { forgetStatus, witnessStatus } from './status-store'
import { forgetPredictions, witnessTurn } from './next-action'
import { createTitleReviewer } from './title-quality'
import { queuedMessageIsManagedGoal } from '@waku/client'
import { settleManagedGoal } from './managed-goal'
import {
  promptConfigurationForSession,
  attachmentPromptToken,
  sessionAcceptsImmediateSteer,
  type AgentSession,
  type QueuedMessage,
  type MessageAttachment,
  type WakuClient,
} from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import {
  canResumeCleanup,
  loadComposerTarget,
  PromptDeliveryUncertainError,
  recoveryQueueSignature,
  sendPrompt,
} from './send-prompt'
import { expandKnownTaskWorkItems } from './composer-work-items'
import { createSteerPreviewIndex } from './steer-preview-index'
import { createSteerDeliveryLedger } from './steer-delivery-ledger'
import type { AnnotationSubmission } from './annotation-submission'
import type { QueueSaveJournal } from './queue-save-journal'

class SteerNotReadyError extends Error {}
class SteerDeliveryUncertainError extends Error {}
export class QueuedPromptSaveUncertainError extends Error {
  constructor(
    message: string,
    readonly queuedMessage: QueuedMessage,
    readonly steerTurnId?: string | null,
  ) {
    super(message)
  }
}
const uncertainMessage = 'Steer delivery could not be confirmed. Check the task before retrying.'

type State = {
  goals: Record<string, AgentSession['thread_goal']>
  observeGoal(task: AgentSession): void
  queues: Record<string, QueuedMessage[]>
  pendingWrites: Record<string, QueuedMessage[]>
  previews: Record<string, QueuedMessage[]>
  errors: Record<string, string | undefined>
  steering: Record<string, boolean | undefined>
  setClient(client: WakuClient | null): void
  rotateBoss(from: string, to: string, projectId: string, current: () => boolean): Promise<void> | undefined
  scan(tasks: readonly AgentSession[]): void
  observeLive(task: AgentSession): void
  refresh(taskId: string): Promise<void>
  annotationDraft(taskId: string, message: QueuedMessage): AnnotationSubmission['draft'] | null
  parkEmployee(owner: WakuClient, task: AgentSession, message: QueuedMessage, annotations?: AnnotationSubmission): Promise<void>
  enqueueArchiveCleanup(task: AgentSession): Promise<string>
  enqueue(
    task: AgentSession,
    text: string,
    attachments?: MessageAttachment[],
    annotations?: AnnotationSubmission,
    draftOwner?: string,
  ): Promise<string>
  enqueueSteer(
    task: AgentSession,
    text: string,
    attachments?: MessageAttachment[],
    annotations?: AnnotationSubmission,
    draftOwner?: string,
  ): Promise<string>
  checkUncertainSave(
    taskId: string,
    message: QueuedMessage,
    steerTurnId?: string | null,
  ): Promise<boolean>
  remove(taskId: string, id: string): Promise<void>
  edit(
    taskId: string,
    id: string,
    restore: (remove: () => Promise<void>) => Promise<void>,
  ): Promise<void>
  steerOldest(taskId: string, transcript: ReadonlySet<string>, turnId: string | null): Promise<void>
  steer(taskId: string, id: string, sendNow?: QueuedMessage): Promise<void>
  retry(taskId: string): void
  allowsComposerSend(taskId: string, owner: WakuClient): boolean
  beginExclusive(taskId: string, operation?: 'rewind' | 'fork'): boolean
  endExclusive(taskId: string): void
}

/** Persist user follow-ups and drain them when the previous turn completes. */
export function createFollowUpStore(
  onChange: () => void,
  observe: (task: AgentSession, client: WakuClient) => Promise<void>,
  beforeDispatch: (taskId: string) => Promise<void>,
  daemonIdentity: string | { hostId: string; scope(): string | null } = 'local',
  checkMutation: (taskId: string) => void = () => {},
  queueSaveJournal?: QueueSaveJournal,
) {
  const reviewTitle = createTitleReviewer()
  // A remote queue exists before its transport identity resolves. Open both
  // indexes together, before attaching the first client or scanning any tasks.
  let boundScope: string | undefined
  let previewIndex: ReturnType<typeof createSteerPreviewIndex>
  let deliveryLedger: ReturnType<typeof createSteerDeliveryLedger>
  const annotationDrafts = new Map<
    string,
    { taskId: string; fingerprint: string; draft: AnnotationSubmission['draft'] }
  >()
  const fingerprint = (message: QueuedMessage) =>
    JSON.stringify([
      message.content,
      message.display_content ?? null,
      (message.attachments ?? []).map((item) => [
        item.path,
        item.mention,
        item.name,
        item.is_dir,
        item.is_image,
        item.blob_reference ?? null,
        item.pasted_text_preview ?? null,
        item.session_id ?? null,
      ]),
      (message.atoms ?? []).map((item) => [item.label, item.payload, item.session_id ?? null]),
    ])
  let client: WakuClient | null = null
  let annotationOwner: WakuClient | null = null
  let generation = 0
  const running = new Map<string, number>()
  const pending = new Set<string>()
  const writes = new Map<string, Promise<void>>()
  const exclusive = new Map<string, 'rewind' | 'fork'>()
  const mutations = new Map<string, number>()
  const editing = new Set<string>()
  const signatures = new Map<string, string>()
  const bossDrains = new Map<string, {
    projectId: string
    current: () => boolean
    carried?: Map<string, string>
  }>()
  const activeTurns = new Set<string>()
  const observedTurns = new Map<string, string>()
  const armedContinuations = new Map<string, string>()
  const paused = new Set<string>()
  const recoveryPauses = new Map<string, { message: string; signature: string; repaired?: RepairReceipt }>()
  let stopRecovery: (() => void) | undefined
  const explicitCleanup = new Map<string, { messageId: string; turnId: string | undefined }>()
  const steeringTasks = new Map<string, string>()
  const steeringRequests = new Set<string>()
  const deferred = new Map<string, { taskId: string; turnId: string | null }>()
  const liveReadiness = new Map<string, string>()
  // Temporary conversations never write queue contents or identities to disk.
  const temporaryQueues = new Map<string, QueuedMessage[]>()
  const temporaryUncertain = new Set<string>()
  const temporaryInFlight = new Set<string>()
  const temporarySteers = new Map<string, () => void>()
  const savedSteers = new Map<string, () => void>()

  function stopWatchingSteer(id: string) {
    savedSteers.get(id)?.()
    savedSteers.delete(id)
  }
  const state$ = proxy<State>({
    goals: {},
    observeGoal,
    queues: {},
    pendingWrites: {},
    previews: {},
    errors: {},
    steering: {},
    setClient,
    scan,
    rotateBoss,
    observeLive,
    refresh,
    annotationDraft(taskId, message) {
      const saved = annotationDrafts.get(message.id)
      return client &&
        client === annotationOwner &&
        saved?.taskId === taskId &&
        saved.fingerprint === fingerprint(message)
        ? JSON.parse(JSON.stringify(saved.draft))
        : null
    },
    parkEmployee: (owner, task, message, annotations) => mutate(task.id, async () => {
      const binding = generation
      if (owner !== client || !owner.connected || !task.boss_managed || task.incognito ||
          message.hidden || message.durable || (message.source && message.source !== 'user'))
        throw new Error('The employee queue changed.')
      const latest = await loadComposerTarget(owner, task)
      const turn = latest.turns.at(-1)
      if (binding !== generation || !owner.connected || !latest.boss_managed || latest.planning ||
          latest.quarantined || !turn || turn.id !== task.turns.at(-1)?.id ||
          !['interrupted', 'failed'].includes(turn.status) || !['idle', 'failed'].includes(latest.status))
        throw new Error('The employee turn changed.')
      if (latest.messages.some(row => row.id === message.id)) return
      checkMutation(task.id)
      const queued: QueuedMessage = { ...message, source: 'user', durable: false,
        configuration: promptConfigurationForSession(task) }
      let saved: AgentSession
      try {
        saved = await saveClientQueue(owner, latest, queued)
      } catch (cause) {
        // The queue write may have landed before its reply was lost.
        // Read the same task once without repeating the mutation.
        if (binding !== generation || !owner.connected) throw cause
        saved = await loadComposerTarget(owner, latest)
        const row = saved.queued_messages?.find(item => item.id === message.id)
        if (!saved.messages.some(item => item.id === message.id) &&
            (!row || row.hidden || row.durable || (row.source && row.source !== 'user') ||
              fingerprint(row) !== fingerprint(queued))) throw cause
      }
      if (binding !== generation) return
      if (saved.queued_messages?.some(row => row.id === message.id)) {
        rememberAnnotations(task.id, queued, annotations)
        paused.add(message.id)
      }
      pending.add(task.id)
      onChange()
    }),
    enqueueArchiveCleanup: (task) => mutate(task.id, async () => {
      const prompt = "Prepare this task's worktree for archiving. Inspect uncommitted changes and unpushed commits, finish any necessary cleanup and verification, and commit useful work. Preserve unrelated work; do not discard changes or push without authorization. If cleanup is blocked, report the blocker and leave the task open. Once the worktree is ready, request archiving with `goddard-agent archive " +
        task.id + " --reason 'Worktree cleanup complete'`."
      const turn = task.turns.at(-1)
      const messageId = await enqueue(task, prompt)
      if (canResumeCleanup(task))
        explicitCleanup.set(task.id, { messageId, turnId: turn?.id })
      return messageId
    }),
    enqueue: (task, text, attachments, annotations, draftOwner) =>
      mutate(task.id, () => enqueue(task, text, attachments, false, annotations, draftOwner)),
    enqueueSteer: (task, text, attachments, annotations, draftOwner) =>
      mutate(task.id, () => enqueueSteer(task, text, attachments, annotations, draftOwner)),
    checkUncertainSave: (taskId, message, steerTurnId) =>
      mutate(taskId, () => checkUncertainSave(taskId, message, steerTurnId)),
    remove: (taskId, id) => mutate(taskId, () => remove(taskId, id)),
    edit: async (taskId, id, restore) => {
      if (temporaryUncertain.has(id))
        throw new Error('Check the transcript before removing this unconfirmed follow-up.')
      if (
        editing.has(taskId) ||
        running.has(taskId) ||
        mutations.has(taskId) ||
        [...steeringTasks.values()].includes(taskId)
      )
        throw new Error('Wait for the follow-up to finish updating before editing.')
      const original = client
      const originalGeneration = generation
      editing.add(taskId)
      try {
        await mutate(
          taskId,
          () =>
            restore(() => {
              checkMutation(taskId)
              if (!original || client !== original || generation !== originalGeneration)
                throw new Error('The daemon connection changed. The follow-up was kept.')
              return remove(taskId, id)
            }),
          true,
        )
      } finally {
        editing.delete(taskId)
        if (pending.delete(taskId)) void refresh(taskId)
      }
    },
    async steerOldest(taskId, transcript, turnId) {
      const owner = client
      const row = state$.queues[taskId]?.find(message =>
        !message.hidden && (!message.source || message.source === 'user') &&
        !transcript.has(message.id) && !state$.previews[taskId]?.some(item => item.id === message.id))
      if (!owner?.connected || !row || state$.steering[row.id] || deferred.has(row.id) ||
          mutations.has(taskId) || deliveryLedger.has(taskId, row.id)) return
      await mutate(taskId, () => steerSaved(owner, taskId, row.id, turnId))
    },
    steer: (taskId, id, sendNow) => mutate(taskId, () => {
      checkWrite(taskId, id)
      return sendNow ? sendQueuedNow(taskId, id, sendNow) : steer(taskId, id)
    }),
    retry,
    allowsComposerSend: (taskId: string, owner: WakuClient) => client === owner && !exclusive.has(taskId),
    beginExclusive,
    endExclusive,
  })

  function setClient(next: WakuClient | null) {
    if (client === next) return
    if (next) {
      const scope = typeof daemonIdentity === 'string' ? daemonIdentity : daemonIdentity.scope()
      if (!scope || (boundScope !== undefined && boundScope !== scope))
        throw new Error('The follow-up recovery scope is unavailable or changed.')
      if (boundScope === undefined) {
        const legacy = typeof daemonIdentity === 'string' ? undefined : JSON.stringify(['remote', daemonIdentity.hostId])
        previewIndex = createSteerPreviewIndex(scope)
        deliveryLedger = createSteerDeliveryLedger(scope, legacy)
        boundScope = scope
      }
    }
    forgetPredictions(client)
    forgetStatus(client)
    stopRecovery?.()
    recoveryPauses.clear()
    client = next
    stopRecovery = next ? watchTaskRecovery(next, ({ id, repaired }) => {
      const pause = recoveryPauses.get(id)
      if (!pause || !repaired || !paused.has(pause.message)) return
      recoveryPauses.set(id, { ...pause, repaired })
      void refresh(id)
    }) : undefined
    for (const [id, unsubscribe] of temporarySteers) {
      unsubscribe()
      temporaryUncertain.add(id)
    }
    temporarySteers.clear()
    for (const unsubscribe of savedSteers.values()) unsubscribe()
    savedSteers.clear()
    if (next && next !== annotationOwner) {
      // Temporary queues themselves survive a reconnect in this daemon's
      // service. Keep only their matching drafts; durable queue drafts stay
      // bound to the connection that originally loaded them.
      for (const [id, saved] of annotationDrafts) {
        const message = temporaryQueues.get(saved.taskId)?.find((item) => item.id === id)
        if (!message || saved.fingerprint !== fingerprint(message)) annotationDrafts.delete(id)
      }
      annotationOwner = next
    }
    generation++
    signatures.clear()
    bossDrains.clear()
    activeTurns.clear()
    observedTurns.clear()
    armedContinuations.clear()
    paused.clear()
    explicitCleanup.clear()
    running.clear()
    pending.clear()
    steeringTasks.clear()
    steeringRequests.clear()
    deferred.clear()
    liveReadiness.clear()
    state$.goals = {}
    state$.queues = {}
    state$.pendingWrites = {}
    writes.clear()
    state$.errors = {}
    state$.steering = {}
  }

  function rotateBoss(from: string, to: string, projectId: string, current: () => boolean) {
    if (!client || from === to || !current()) return
    bossDrains.delete(from)
    pending.delete(from)
    explicitCleanup.delete(from)
    for (const [id, entry] of deferred) if (entry.taskId === from) deferred.delete(id)
    bossDrains.set(to, { projectId, current })
    return refresh(to)
  }

  function scan(tasks: readonly AgentSession[]) {
    for (const task of tasks) {
      if (task.archived_at || (task.incognito && !temporaryQueues.has(task.id)) || (task.boss_managed && !bossDrains.has(task.id))) continue
      if (['connecting', 'working', 'waiting', 'background'].includes(task.status))
        activeTurns.add(task.id)
      const signature = `${task.status}:${task.updated_at}`
      if (signatures.get(task.id) === signature) continue
      signatures.set(task.id, signature)
      void refresh(task.id)
    }
  }

  function observeGoal(task: AgentSession) {
    const goal = task.thread_goal ?? null
    if (!goal && !state$.goals[task.id]) return
    state$.goals[task.id] = goal
  }

  function observeLive(task: AgentSession) {
    if (![...deferred.values()].some((entry) => entry.taskId === task.id)) {
      liveReadiness.delete(task.id)
      return
    }
    const signature = `${task.turns.at(-1)?.id ?? ''}:${sessionAcceptsImmediateSteer(task)}`
    if (liveReadiness.get(task.id) === signature) return
    liveReadiness.set(task.id, signature)
    if (sessionAcceptsImmediateSteer(task)) void refresh(task.id)
  }

  function reconcilePreviews(task: AgentSession) {
    const queued = (task.queued_messages ?? []).filter((message) => !message.hidden)
    const queuedIds = new Set(queued.map((message) => message.id))
    const index = previewIndex.ids(task.id)
    const previous = state$.previews[task.id] ?? []
    const inMemory = new Set(previous.map((message) => message.id))
    const recovered = queued.filter((message) => index.has(message.id) || inMemory.has(message.id))
    const accepted = new Set(task.messages.map((message) => message.id))
    for (const id of index) {
      if (!queuedIds.has(id) && !steeringRequests.has(id)) previewIndex.remove(task.id, id)
    }
    const awaiting = previous.filter(
      (message) => !queuedIds.has(message.id) && !accepted.has(message.id),
    )
    state$.previews[task.id] = [...recovered, ...awaiting]
  }

  async function refresh(taskId: string) {
    if (exclusive.has(taskId)) return
    if (mutations.has(taskId) || editing.has(taskId)) {
      pending.add(taskId)
      return
    }
    const current = client
    const request = generation
    if (!current) return
    if (running.has(taskId)) {
      pending.add(taskId)
      return
    }
    running.set(taskId, request)
    const recovery = recoveryPauses.get(taskId)
    try {
      const response = await current.request({ type: 'hydrateSession', sessionId: taskId })
      if (request !== generation) return
      if (response.type !== 'session' || !response.session)
        throw new Error('Could not load queued messages.')
      const task = response.session
      if (task.id !== taskId) throw new Error('Could not confirm the queued task.')
      observeGoal(task)
      reconcilePreviews(task)
      const daemonQueue = (task.incognito ? [] : task.queued_messages ?? []).filter(
        (entry) =>
          (entry.source === undefined || entry.source === 'user') && !queuedMessageIsManagedGoal(entry),
      )
      const temporary = temporaryQueues.get(taskId)
      if (temporary && !task.incognito) {
        throw new Error('The task is no longer temporary. Its temporary follow-ups were kept in memory.')
      }
      const accepted = new Set(task.messages.map((message) => message.id))
      const remaining = temporary?.filter((message) => !accepted.has(message.id)) ?? []
      for (const message of temporary ?? []) {
        if (accepted.has(message.id)) {
          if (temporaryUncertain.delete(message.id)) state$.errors[taskId] = undefined
          paused.delete(message.id)
          annotationDrafts.delete(message.id)
          temporarySteers.get(message.id)?.()
          temporarySteers.delete(message.id)
          delete state$.steering[message.id]
          steeringTasks.delete(message.id)
        }
      }
      if (temporary) {
        if (remaining.length) temporaryQueues.set(taskId, remaining)
        else temporaryQueues.delete(taskId)
      }
      const daemonIds = new Set(daemonQueue.map((message) => message.id))
      const queue = [...daemonQueue, ...remaining.filter((message) => !daemonIds.has(message.id))]
      state$.queues[taskId] = queue
      const queuedIds = new Set(queue.map((entry) => entry.id))
      const messageIds = new Set(task.messages.map((message) => message.id))
      let uncertain = false
      for (const id of deliveryLedger.ids(taskId, queuedIds)) {
        if (!queuedIds.has(id) && messageIds.has(id)) {
          stopWatchingSteer(id)
          deliveryLedger.remove(taskId, id)
          paused.delete(id)
        } else if (!steeringRequests.has(id) && !state$.steering[id]) {
          paused.add(id)
          uncertain = true
        }
      }
      if (uncertain) state$.errors[taskId] = uncertainMessage
      else if (state$.errors[taskId] === uncertainMessage) state$.errors[taskId] = undefined
      for (const id of Object.keys(state$.steering)) {
        if (
          steeringTasks.get(id) === taskId &&
          !steeringRequests.has(id) &&
          !queue.some((item) => item.id === id)
        ) {
          delete state$.steering[id]
          steeringTasks.delete(id)
        }
      }
      const turn = task.turns.at(-1)
      if (mutations.has(taskId) || editing.has(taskId)) {
        pending.add(taskId)
        return
      }
      const busy = ['connecting', 'working', 'waiting', 'background'].includes(task.status)
      // Only settle a turn this connection saw running. Opening history must never launch work.
      const settled = !busy && activeTurns.has(taskId)
      witnessTurn(current, task, settled)
      const status = witnessStatus(current, task, settled)
      if (busy) activeTurns.add(taskId)
      else if (activeTurns.delete(taskId)) {
        const valid = () =>
          request === generation && client === current && current.connected &&
          !exclusive.has(taskId) && !mutations.has(taskId) && !editing.has(taskId)
        void reviewTitle(current, task, valid).then(changed => {
          if (changed && valid()) onChange()
        })
        if (task.thread_goal?.status === 'active' && !queue.length) void status.then(needsDecision => {
          if (!valid()) return false
          if (!task.thread_goal?.managedId) {
            if (!needsDecision) return false
            return pauseNativeGoalForDecision(current, task, valid, () => observe(task, current))
          }
          return settleManagedGoal(
            current,
            task,
            valid,
            () => beforeDispatch(taskId),
            () => observe(task, current),
            needsDecision,
          )
        }).then(
          (changed) => {
            if (changed && valid()) {
              onChange()
              void refresh(taskId)
            }
          },
          (cause) => {
            if (valid())
              state$.errors[taskId] =
                cause instanceof Error ? cause.message : 'Could not update the goal.'
          },
        )
      }
      for (const [id, entry] of deferred) {
        if (entry.taskId !== taskId) continue
        if (!busy || task.archived_at || !queue.some((item) => item.id === id)) {
          deferred.delete(id)
          continue
        }
        const turnId = turn?.status === 'running' ? turn.id : null
        if (entry.turnId && turnId && entry.turnId !== turnId) {
          deferred.delete(id)
          continue
        }
        if (!entry.turnId && turnId) entry.turnId = turnId
        if (!entry.turnId || !sessionAcceptsImmediateSteer(task) || state$.steering[id]) continue
        checkMutation(taskId)
        deferred.delete(id)
        void steer(taskId, id, entry.turnId).catch((cause) => {
          if (request !== generation) return
          if (cause instanceof SteerNotReadyError) deferred.set(id, entry)
          else
            state$.errors[taskId] =
              'The steer could not be confirmed. Check the task before retrying.'
        })
      }
      // Explicit cleanup can resume a stopped task without releasing older paused prompts.
      const requested = explicitCleanup.get(taskId)
      const cleanup = requested && turn?.id === requested.turnId &&
        canResumeCleanup(task)
        ? queue.find(message => message.id === requested.messageId) : undefined
      if (!cleanup) explicitCleanup.delete(taskId)
      const next = cleanup ?? queue[0]
      // Only the visible durable message that failed workspace lookup may
      // resume. A plain catalog refresh or an uncertain repair is insufficient.
      let recovered: (RepairReceipt & { signature: string }) | undefined
      if (recovery?.repaired && recoveryPauses.get(taskId) === recovery) {
        if (!next || next.id !== recovery.message || !paused.has(next.id) ||
            cleanup || task.incognito || task.quarantined || task.planning || task.boss_managed ||
            task.status !== 'idle' || turn?.status !== 'completed' || accepted.has(next.id) ||
            recovery.signature !== recoveryQueueSignature(task, next) ||
            recovery.repaired.checkout !== JSON.stringify(task.workspace ?? { kind: 'local' })) {
          recoveryPauses.delete(taskId)
          if (next) paused.add(next.id)
          state$.errors[taskId] = next
            ? 'The task or queued prompt changed. Review the queue before sending.'
            : undefined
          return
        }
        recovered = { signature: recovery.signature, ...recovery.repaired }
      }
      // The daemon moves the queue but emits no turn settlement on a fresh
      // successor. Arm only user messages seen in that first hydration.
      const rotation = bossDrains.get(taskId)
      if (rotation) {
        if (!rotation.current() || !task.boss_managed || task.project_id !== rotation.projectId ||
          task.incognito || task.planning || task.archived_at != null || !next) {
          bossDrains.delete(taskId)
          return
        }
        rotation.carried ??= new Map(queue.filter(item => !item.hidden).map(item => [item.id, JSON.stringify(item)]))
        if (rotation.carried.get(next.id) !== JSON.stringify(next) || accepted.has(next.id) || task.quarantined) return
      }
      // Never wake a parked hidden prompt just by opening task history.
      const history = turn && JSON.stringify([turn.id, task.history_generation ?? 0])
      const ticket = next && history && !busy && !task.quarantined && turn?.provider_turn_started &&
        nextContinuation(task, true)?.id === next.id ? history + ':' + next.id : undefined
      if (ticket && settled && observedTurns.get(taskId) === history)
        armedContinuations.set(taskId, ticket)
      if (busy && history) observedTurns.set(taskId, history)
      else observedTurns.delete(taskId)
      const resume = !!ticket && armedContinuations.get(taskId) === ticket
      if (!resume) armedContinuations.delete(taskId)
      if (next && temporaryUncertain.has(next.id))
        state$.errors[taskId] = 'This follow-up may have been sent. Check the task before continuing.'
      if (
        !next ||
        exclusive.has(taskId) ||
        (!rotation && !resume && !next.durable && !(task.incognito && remaining.some((item) => item.id === next.id))) ||
        (next.hidden && !resume) ||
        state$.steering[next.id] ||
        deliveryLedger.has(taskId, next.id) ||
        (paused.has(next.id) && !recovered) ||
        task.archived_at ||
        temporaryUncertain.has(next.id) ||
        temporarySteers.has(next.id) ||
        temporaryInFlight.has(next.id) ||
        (task.boss_managed && !rotation) ||
        (rotation ? task.status !== 'idle' || (!!turn && turn.status !== 'completed') :
          cleanup || resume ? !['idle', 'failed'].includes(task.status) :
          task.status !== 'idle' || turn?.status !== 'completed')
      )
        return
      if (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
        throw new Error('The worktree belongs to another task. The follow-up remains queued.')
      // Durable rows are consumed atomically. Legacy hidden nudges instead
      // recheck the parked identity after runtime attachment.
      await beforeDispatch(taskId)
      if (
        request !== generation ||
        exclusive.has(taskId) ||
        mutations.has(taskId) ||
        editing.has(taskId) ||
        state$.steering[next.id] ||
        deliveryLedger.has(taskId, next.id) ||
        (paused.has(next.id) && !recovered)
      )
        return
      const assertConnection = () => {
        if (rotation && (bossDrains.get(taskId) !== rotation || !rotation.current()))
          throw new Error('The Boss conversation changed.')
        if (request !== generation || client !== current || !current.connected)
          throw new Error('The daemon connection changed.')
        checkMutation(taskId)
      }
      if (recovered) {
        if (recoveryPauses.get(taskId) !== recovery) return
        recoveryPauses.delete(taskId)
        paused.delete(next.id)
        state$.errors[taskId] = undefined
      }
      if (cleanup) explicitCleanup.delete(taskId)
      if (task.incognito) temporaryInFlight.add(next.id)
      try {
        await sendPrompt(
          current,
          task,
          next.content,
          () => observe(task, current),
          resume ? undefined : next,
          undefined,
          [],
          false,
          undefined,
          undefined,
          assertConnection,
          undefined,
          !!task.incognito,
          recovered ?? !!cleanup,
          resume && 'settled',
          !!rotation,
        )
        if (rotation?.carried) {
          rotation.carried.delete(next.id)
          if (!rotation.carried.size && bossDrains.get(taskId) === rotation) bossDrains.delete(taskId)
        }
        if (resume && request === generation) armedContinuations.delete(taskId)
      } catch (cause) {
        if (request === generation && cause instanceof WorkspaceRecoveryRequired &&
            next.durable && !next.hidden && !cleanup && !resume && !rotation && !task.incognito) {
          recoveryPauses.set(taskId, { message: next.id, signature: recoveryQueueSignature(task, next) })
        }
        if (resume && request === generation && cause instanceof PromptDeliveryUncertainError)
          armedContinuations.delete(taskId)
        if (task.incognito && cause instanceof PromptDeliveryUncertainError)
          temporaryUncertain.add(next.id)
        throw cause
      } finally {
        if (task.incognito) {
          temporaryInFlight.delete(next.id)
          if (request !== generation && client) void refresh(taskId)
        }
      }
      if (task.incognito) {
        if (request !== generation) temporaryUncertain.add(next.id)
        else {
          const rest = (temporaryQueues.get(taskId) ?? []).filter((item) => item.id !== next.id)
          if (rest.length) temporaryQueues.set(taskId, rest)
          else temporaryQueues.delete(taskId)
          state$.queues[taskId] = state$.queues[taskId]?.filter((item) => item.id !== next.id) ?? []
        }
      }
      if (request !== generation) return
      state$.errors[taskId] = undefined
      onChange()
    } catch (cause) {
      if (request !== generation) return
      if (recovery?.repaired && recoveryPauses.get(taskId) === recovery)
        recoveryPauses.delete(taskId)
      const first = state$.queues[taskId]?.[0]
      if (first) paused.add(first.id)
      state$.errors[taskId] =
        cause instanceof Error ? cause.message : 'Could not load queued messages.'
    } finally {
      if (running.get(taskId) === request) {
        running.delete(taskId)
        if (pending.delete(taskId)) void refresh(taskId)
      }
    }
  }

  function beginExclusive(taskId: string, operation: 'rewind' | 'fork' = 'rewind'): boolean {
    if (
      exclusive.has(taskId) ||
      editing.has(taskId) ||
      running.has(taskId) ||
      mutations.has(taskId) ||
      [...steeringTasks.values()].includes(taskId)
    )
      return false
    exclusive.set(taskId, operation)
    return true
  }

  async function mutate<T>(
    taskId: string,
    action: () => Promise<T>,
    editingOwner = false,
  ): Promise<T> {
    const operation = exclusive.get(taskId)
    if (operation)
      throw new Error(operation === 'fork' ? 'This task is being forked.' : 'This task is being rewound.')
    if (editing.has(taskId) && !editingOwner) throw new Error('This follow-up is being edited.')
    checkMutation(taskId)
    mutations.set(taskId, (mutations.get(taskId) ?? 0) + 1)
    try {
      return await action()
    } finally {
      const remaining = (mutations.get(taskId) ?? 1) - 1
      if (remaining) mutations.set(taskId, remaining)
      else {
        mutations.delete(taskId)
        if (pending.delete(taskId)) void refresh(taskId)
      }
    }
  }

  function endExclusive(taskId: string): void {
    if (exclusive.delete(taskId)) void refresh(taskId)
  }

  function armBossQueue(task: AgentSession, owner: WakuClient) {
    const binding = generation
    const drain = bossDrains.get(task.id) ?? {
      projectId: task.project_id,
      current: () => generation === binding && client === owner && owner.connected,
    }
    // Use the daemon's representation, including any normalized defaults.
    drain.carried = new Map((task.queued_messages ?? [])
      .filter(item => !item.hidden && (!item.source || item.source === 'user') && !queuedMessageIsManagedGoal(item))
      .map(item => [item.id, JSON.stringify(item)]))
    bossDrains.set(task.id, drain)
  }

  async function saveClientQueue(owner: WakuClient, task: AgentSession, edit: QueuedMessage | string) {
    // Managed merges treat a missing entry in a detail-loaded save as a
    // deletion. Append with a list projection so concurrent entries survive.
    const session = typeof edit === 'string'
      ? { ...task, queued_messages: task.queued_messages?.filter(item => item.id !== edit) }
      : { ...task, detail_loaded: false, messages: [], turns: [], transcript_blocks: [], queued_messages: [edit] }
    const result = await owner.request({
      type: 'saveTaskState', projects: [], liveSessionIds: [task.id], sessions: [session], sessionTails: [],
    })
    const saved = result.type === 'taskStateSaved' && result.sessions.find(row => row.id === task.id)
    if (!saved || saved.archived_at != null || !!saved.boss_managed !== !!task.boss_managed || saved.project_id !== task.project_id ||
      saved.history_generation !== task.history_generation || saved.detail_loaded === false)
      throw new Error('Could not confirm the saved queue.')
    if (typeof edit === 'string') {
      if (saved.queued_messages?.some(item => item.id === edit) || saved.messages.some(item => item.id === edit))
        throw new Error('Could not confirm removal of the follow-up.')
    } else {
      const queued = saved.queued_messages?.find(item => item.id === edit.id)
      if (!saved.messages.some(item => item.id === edit.id) &&
        (!queued || queued.hidden || (queued.source && queued.source !== 'user') || fingerprint(queued) !== fingerprint(edit)))
        throw new Error('Could not confirm the saved follow-up.')
    }
    return saved
  }

  function rememberAnnotations(taskId: string, message: QueuedMessage, annotations?: AnnotationSubmission) {
    if (annotations?.draft.annotations.length) {
      if (annotationDrafts.size >= 1000)
        annotationDrafts.delete(annotationDrafts.keys().next().value!)
      annotationDrafts.set(message.id, {
        taskId,
        fingerprint: fingerprint(message),
        draft: JSON.parse(JSON.stringify(annotations.draft)),
      })
    }
  }

  function checkWrite(taskId: string, id: string) {
    if (state$.pendingWrites[taskId]?.some(row => row.id === id))
      throw new Error('Wait for the follow-up to finish saving.')
  }

  // Only the queue card can see these rows until the daemon accepts them.
  // Serialize per task so overlapping writes cannot reorder two submissions.
  async function persistFollowUp(owner: WakuClient, taskId: string, message: QueuedMessage) {
    const binding = generation
    const previous = writes.get(taskId)
    let release!: () => void
    const done = new Promise<void>(resolve => { release = resolve })
    writes.set(taskId, done)
    state$.pendingWrites[taskId] = [...(state$.pendingWrites[taskId] ?? []), message]
    try {
      if (previous) await previous
      if (binding !== generation || client !== owner)
        throw new Error('The daemon connection changed.')
      const reply = await owner.request(
        { type: 'setDesktopQueuedPrompt', queuedMessageId: message.id, message },
        taskId,
      )
      if (binding === generation && reply.type === 'ack') {
        const rows = state$.queues[taskId] ?? []
        if (!rows.some(row => row.id === message.id)) state$.queues[taskId] = [...rows, message]
      }
      return reply
    } finally {
      if (binding === generation) {
        const rest = state$.pendingWrites[taskId]?.filter(row => row.id !== message.id)
        if (rest?.length) state$.pendingWrites[taskId] = rest
        else delete state$.pendingWrites[taskId]
      }
      if (writes.get(taskId) === done) writes.delete(taskId)
      release()
    }
  }

  async function enqueue(
    task: AgentSession,
    text: string,
    attachments: MessageAttachment[] = [],
    asSteer = false,
    annotations?: AnnotationSubmission,
    draftOwner?: string,
  ) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    const requestGeneration = generation
    if (task.boss_managed) {
      if ((mutations.get(task.id) ?? 0) > 1) throw new Error('Wait for the Boss queue to finish updating.')
      await checkManagedQueue(current, task)
      task = await loadComposerTarget(current, task, asSteer)
      if (requestGeneration !== generation || !current.connected || !task.boss_managed ||
        task.planning || task.quarantined || task.incognito)
        throw new Error('The Boss conversation changed.')
      checkMutation(task.id)
    }
    const message: QueuedMessage = {
      id: crypto.randomUUID(),
      content:
        `${annotations?.providerPrefix ?? ''}${annotations?.providerBody ?? [text.trim(), attachments.map(attachmentPromptToken).join(' ')].filter(Boolean).join(' ')}`.trimEnd(),
      ...(annotations?.atoms && { atoms: annotations.atoms }),
      display_content: annotations?.bubble ?? text.trim(),
      attachments,
      configuration: promptConfigurationForSession(task),
      source: 'user',
      durable: !task.incognito && !task.boss_managed,
      created_at: Math.floor(Date.now() / 1000),
    }
    if (!message.content) throw new Error('Enter a message first.')
    rememberAnnotations(task.id, message, annotations)
    if (task.incognito) {
      const messages = [...(temporaryQueues.get(task.id) ?? []), message]
      temporaryQueues.set(task.id, messages)
      state$.queues[task.id] = messages
      pending.add(task.id)
      onChange()
      return message.id
    }
    const activeTurn = task.turns.at(-1)
    const steerTurnId = asSteer
      ? activeTurn?.status === 'running'
        ? activeTurn.id
        : null
      : undefined
    // Persist only the identity before sending. If the app exits during the
    // request, the next launch must not silently submit the same draft again.
    queueSaveJournal?.begin(draftOwner ?? task.id, {
      messageId: message.id,
      ...(draftOwner ? { routedTo: task.id } : {}),
      ...(steerTurnId !== undefined ? { steerTurnId } : {}),
    })
    let response
    try {
      if (task.boss_managed) {
        const saved = await saveClientQueue(current, task, message)
        if (generation === requestGeneration) armBossQueue(saved, current)
        response = { type: 'ack' }
      } else if (!asSteer) {
        response = await persistFollowUp(current, task.id, message)
      } else {
        response = await current.request(
          { type: 'setDesktopQueuedPrompt', queuedMessageId: message.id, message },
          task.id,
        )
      }
    } catch (cause) {
      throw new QueuedPromptSaveUncertainError(
        `${cause instanceof Error ? cause.message : 'Connection failed.'} The follow-up may have been saved; check the queue before retrying.`,
        message,
        steerTurnId,
      )
    }
    if (response.type !== 'ack')
      throw new QueuedPromptSaveUncertainError(
        'The daemon did not acknowledge the follow-up. Its save may have completed.',
        message,
        steerTurnId,
      )
    if (client !== current || generation !== requestGeneration)
      throw new Error('The daemon connection changed after saving the follow-up.')
    if (asSteer && !message.hidden) {
      previewIndex.add(task.id, message.id)
      state$.previews[task.id] = [...(state$.previews[task.id] ?? []), message]
      state$.steering[message.id] = true
      steeringTasks.set(message.id, task.id)
      steeringRequests.add(message.id)
    }
    await refresh(task.id)
    if (client !== current || generation !== requestGeneration)
      throw new Error('The daemon connection changed after saving the follow-up.')
    onChange()
    return message.id
  }

  async function enqueueSteer(
    task: AgentSession,
    text: string,
    attachments: MessageAttachment[] = [],
    annotations?: AnnotationSubmission,
    draftOwner?: string,
  ) {
    const current = client
    const requestGeneration = generation
    const id = await enqueue(task, text, attachments, true, annotations, draftOwner)
    if (client !== current || generation !== requestGeneration)
      throw new Error('The daemon connection changed after saving the follow-up.')
    delete state$.steering[id]
    steeringTasks.delete(id)
    steeringRequests.delete(id)
    const turn = task.turns.at(-1)
    const turnId = turn?.status === 'running' ? turn.id : null
    await steerSaved(current!, task.id, id, turnId)
    if (client !== current || generation !== requestGeneration)
      throw new Error('The daemon connection changed after saving the follow-up.')
    return id
  }

  async function steerSaved(
    current: WakuClient,
    taskId: string,
    id: string,
    turnId: string | null,
  ) {
    try {
      await steer(taskId, id, turnId)
    } catch (cause) {
      if (cause instanceof SteerDeliveryUncertainError && client === current) {
        paused.add(id)
        state$.errors[taskId] = uncertainMessage
        return
      }
      if (cause instanceof SteerNotReadyError && client === current) {
        deferred.set(id, { taskId, turnId })
        liveReadiness.delete(taskId)
        state$.errors[taskId] = undefined
        void refresh(taskId)
        return
      }
      if (client === current && temporaryQueues.get(taskId)?.some((message) => message.id === id)) {
        state$.errors[taskId] = cause instanceof Error ? cause.message : 'Could not steer.'
        return
      }
      try {
        const latest = await current.request({ type: 'hydrateSession', sessionId: taskId })
        if (client !== current) return
        if (
          latest.type === 'session' &&
          latest.session?.messages.some((message) => message.id === id)
        )
          return
        if (
          latest.type === 'session' &&
          latest.session?.queued_messages?.some((message) => message.id === id)
        ) {
          state$.errors[taskId] =
            `${cause instanceof Error ? cause.message : 'Could not steer.'} The follow-up remains queued.`
          return
        }
      } catch {
        /* Delivery cannot be determined from this connection. */
      }
      if (client === current)
        state$.errors[taskId] =
          'The follow-up was saved, but its delivery could not be confirmed. Check the task before retrying.'
    }
  }

  async function checkUncertainSave(
    taskId: string,
    message: QueuedMessage,
    steerTurnId?: string | null,
  ) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    const requestGeneration = generation
    // Saving the same ID again can recreate a row another client removed.
    // Only resume a steer if its original message is still in the queue.
    const response = await current.request({ type: 'hydrateSession', sessionId: taskId })
    if (client !== current || generation !== requestGeneration || !current.connected)
      throw new Error('The daemon connection changed while checking the follow-up.')
    if (response.type !== 'session' || response.session?.id !== taskId)
      throw new Error('Could not check the queued task.')
    const task = response.session
    if (task.messages.some((item) => item.id === message.id)) return true
    const saved = task.queued_messages?.find((item) => item.id === message.id)
    if (!saved) return false
    if (task.boss_managed) {
      await checkManagedQueue(current, task)
      if (requestGeneration !== generation) throw new Error('The daemon connection changed.')
    }
    if (
      (!saved.durable && !task.boss_managed) ||
      saved.hidden ||
      (saved.source !== undefined && saved.source !== 'user') ||
      fingerprint(saved) !== fingerprint(message)
    )
      throw new Error('The follow-up changed. Review the queue before continuing.')
    if (task.boss_managed) armBossQueue(task, current)
    if (steerTurnId) await steerSaved(current, taskId, message.id, steerTurnId)
    await refresh(taskId)
    if (client !== current || generation !== requestGeneration || !current.connected)
      throw new Error('The daemon connection changed while checking the follow-up.')
    onChange()
    return true
  }

  async function remove(taskId: string, id: string) {
    checkWrite(taskId, id)
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    const temporary = temporaryQueues.get(taskId)
    if (temporary?.some((message) => message.id === id)) {
      if (temporaryInFlight.has(id) || (temporarySteers.has(id) && !temporaryUncertain.has(id)))
        throw new Error('Wait for the follow-up to finish sending before removing it.')
      temporarySteers.get(id)?.()
      temporarySteers.delete(id)
      const remaining = temporary.filter((message) => message.id !== id)
      if (remaining.length) temporaryQueues.set(taskId, remaining)
      else temporaryQueues.delete(taskId)
      state$.queues[taskId] = (state$.queues[taskId] ?? []).filter((message) => message.id !== id)
      annotationDrafts.delete(id)
      if (temporaryUncertain.delete(id)) state$.errors[taskId] = undefined
      paused.delete(id)
      if (remaining.length) pending.add(taskId)
      onChange()
      return
    }
    const binding = generation
    const listed = state$.queues[taskId]?.find(item => item.id === id)
    if (listed && !listed.durable) {
      if ((mutations.get(taskId) ?? 0) > 1) throw new Error('Wait for the queue to finish updating.')
      const latest = await current.request({ type: 'hydrateSession', sessionId: taskId })
      const selected = latest.type === 'session' && latest.session
      if (!selected || selected.id !== taskId || binding !== generation)
        throw new Error('Could not check the queued task.')
      // Older GPUI versions also saved ordinary follow-ups on the session.
      // Only managed conversations need a roster check before removal.
      const continuation = isQueueContinuation(listed)
      if (selected.boss_managed && !continuation) await checkManagedQueue(current, selected, 'remove')
      // Removal replaces the client-owned queue. Read it after the roster
      // check, immediately before saving, to retain intervening edits.
      const task = await loadComposerTarget(current, selected)
      if (!!selected.boss_managed !== !!task.boss_managed || task.incognito || task.planning ||
        task.quarantined || task.detail_loaded === false || task.messages.some(row => row.id === id))
        throw new Error('The queued conversation changed.')
      const item = task.queued_messages?.find(entry => entry.id === id)
      if (binding !== generation || !item || !!item.hidden !== continuation || item.durable ||
        (item.source && item.source !== 'user') || fingerprint(item) !== fingerprint(listed))
        throw new Error('The follow-up changed. Review the queue before removing it.')
      checkMutation(taskId)
      await saveClientQueue(current, task, id)
      if (binding !== generation) return
      if (continuation) armedContinuations.delete(taskId)
      bossDrains.get(taskId)?.carried?.delete(id)
    } else {
      const response = await current.request(
        { type: 'setDesktopQueuedPrompt', queuedMessageId: id, message: null },
        taskId,
      )
      if (response.type !== 'ack') throw new Error('The daemon did not remove the follow-up.')
    }
    if (binding !== generation) return
    stopWatchingSteer(id)
    if (listed && deliveryLedger.has(taskId, id)) deliveryLedger.remove(taskId, id)
    if (annotationDrafts.get(id)?.taskId === taskId)
      annotationDrafts.delete(id)
    paused.delete(id)
    deferred.delete(id)
    previewIndex.remove(taskId, id)
    state$.previews[taskId] = (state$.previews[taskId] ?? []).filter((message) => message.id !== id)
    if (client === current) {
      await refresh(taskId)
      onChange()
    }
  }

  async function sendQueuedNow(taskId: string, id: string, message: QueuedMessage) {
    const owner = client
    const binding = generation
    if (!owner?.connected || message.id !== id || message.hidden ||
      (message.source && message.source !== 'user') || state$.steering[id] ||
      deliveryLedger.has(taskId, id) || running.has(taskId))
      throw new Error('The follow-up is unavailable. Check the queue before sending.')
    function check() {
      if (binding !== generation || client !== owner || !owner?.connected ||
          mutations.get(taskId) !== 1 || deliveryLedger.has(taskId, id))
        throw new Error('The queue changed. Check the task before sending.')
      checkMutation(taskId)
    }
    state$.steering[id] = true
    steeringTasks.set(id, taskId)
    try {
      const result = await owner.request({ type: 'hydrateSession', sessionId: taskId })
      check()
      if (result.type !== 'session' || result.session?.id !== taskId)
        throw new Error('The queued task is unavailable.')
      const task = result.session
      const employee = !message.durable && task.boss_managed
      if (employee) await checkManagedQueue(owner, task, 'employee')
      else if (!message.durable && (!userStopped(task) || task.incognito || task.planning || task.quarantined))
        throw new Error('The queued prompt or task changed. Check the queue before sending.')
      check()
      await beforeDispatch(taskId)
      check()
      await sendPrompt(owner, task, message.content, () => observe(task, owner), message,
        undefined, [], false, undefined, undefined, check, undefined, false, employee ? 'employee' : 'manual')
      if (binding !== generation) return
      paused.delete(id)
      state$.errors[taskId] = undefined
      pending.add(taskId)
      onChange()
    } catch (cause) {
      if (binding === generation) paused.add(id)
      throw cause
    } finally {
      if (binding === generation) {
        delete state$.steering[id]
        steeringTasks.delete(id)
      }
    }
  }

  async function steer(taskId: string, id: string, expectedTurnId: string | null = null) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    if (deliveryLedger.has(taskId, id)) throw new SteerDeliveryUncertainError(uncertainMessage)
    if (temporaryUncertain.has(id)) throw new SteerDeliveryUncertainError(uncertainMessage)
    if (state$.steering[id]) return
    const request = generation
    state$.steering[id] = true
    steeringTasks.set(id, taskId)
    steeringRequests.add(id)
    try {
      const response = await current.request({ type: 'hydrateSession', sessionId: taskId })
      if (request !== generation) throw new Error('The daemon connection changed.')
      if (response.type !== 'session' || !response.session)
        throw new Error('Could not load the task.')
      const task = response.session
      if (task.id !== taskId || task.archived_at != null)
        throw new Error('The original task is unavailable. The follow-up remains queued.')
      if (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
        throw new Error('The worktree belongs to another task. The follow-up remains queued.')
      if (expectedTurnId && task.turns.at(-1)?.id !== expectedTurnId)
        throw new Error('The original turn ended; the follow-up remains queued.')
      const temporary = temporaryQueues.get(taskId)?.find((item) => item.id === id)
      if (temporary && !task.incognito) throw new Error('The task is no longer temporary.')
      if (task.boss_managed) {
        await checkManagedQueue(current, task, 'steer')
        if (request !== generation) throw new Error('The daemon connection changed.')
      }
      const isSavedSteer = (item: QueuedMessage) =>
        item.id === id && !task.incognito && !item.hidden &&
        (item.source === undefined || item.source === 'user')
      const message = temporary ?? task.queued_messages?.find(isSavedSteer)
      if (!message) throw new Error('The follow-up is no longer queued.')
      const listed = state$.queues[taskId]?.find(item => item.id === id)
      if (!temporary && listed && (!!listed.durable !== !!message.durable || fingerprint(listed) !== fingerprint(message)))
        throw new Error('The follow-up changed. Review the queue before steering.')
      // The daemon matches client-owned prompts by payload and durable ones
      // by ID. Preserve legacy text even when a work item could expand.
      // Preserve the original prompt if there is no separate display text.
      const providerPrompt =
        task.boss_managed || (!temporary && !message.durable) || message.display_content == null
          ? message.content
          : await expandKnownTaskWorkItems(current, task, message.content)
      if (client !== current || request !== generation) throw new Error('The daemon connection changed.')
      const attached = await current.request({ type: 'attachSession' }, taskId)
      if (request !== generation) throw new Error('The daemon connection changed.')
      if (
        attached.type !== 'sessionRuntime' ||
        !attached.runtimeId ||
        !attached.supportsSteer ||
        !sessionAcceptsImmediateSteer(task)
      )
        throw new SteerNotReadyError(
          'The task cannot accept a steer yet; the follow-up remains queued.',
        )
      checkMutation(taskId)
      // A runtime can survive a turn change. Recheck after attaching and
      // before recording any delivery attempt, including on a recovered steer.
      const latest = await loadComposerTarget(current, task, true)
      if (request !== generation || !current.connected) throw new Error('The daemon connection changed.')
      checkMutation(taskId)
      if (!!latest.boss_managed !== !!task.boss_managed || latest.quarantined || (latest.boss_managed && latest.planning))
        throw new Error('This task no longer accepts follow-ups.')
      const saved = temporary
        ? temporaryQueues.get(taskId)?.find((item) => item.id === id)
        : latest.queued_messages?.find(isSavedSteer)
      if (!saved || !!saved.durable !== !!message.durable || fingerprint(saved) !== fingerprint(message))
        throw new Error('The follow-up changed. Review the queue before steering.')
      if (!sessionAcceptsImmediateSteer(latest))
        throw new SteerNotReadyError('The task cannot accept a steer yet. The follow-up remains queued.')
      let resolved = false
      if (temporary) {
        const unsubscribe = current.subscribe(taskId, attached.runtimeId, ({ event }) => {
          if (request !== generation || !temporarySteers.has(id)) return
          if (event.kind === 'processExited') {
            temporarySteers.get(id)?.()
            temporarySteers.delete(id)
            temporaryUncertain.add(id)
            delete state$.steering[id]
            steeringTasks.delete(id)
            state$.errors[taskId] = uncertainMessage
            void refresh(taskId)
            return
          }
          if (
            (event.kind !== 'steerAccepted' && event.kind !== 'steerRejected') ||
            (event.payload as { submissionId?: string } | null)?.submissionId !== id
          ) return
          temporarySteers.get(id)?.()
          temporarySteers.delete(id)
          temporaryUncertain.delete(id)
          paused.delete(id)
          delete state$.steering[id]
          steeringTasks.delete(id)
          if (event.kind === 'steerAccepted') {
            const rest = (temporaryQueues.get(taskId) ?? []).filter((item) => item.id !== id)
            if (rest.length) temporaryQueues.set(taskId, rest)
            else temporaryQueues.delete(taskId)
            state$.queues[taskId] = (state$.queues[taskId] ?? []).filter((item) => item.id !== id)
            annotationDrafts.delete(id)
          }
          state$.errors[taskId] = undefined
          void refresh(taskId)
          onChange()
        })
        temporarySteers.set(id, unsubscribe)
      } else {
        // An RPC acknowledgement only confirms handoff to the daemon. A
        // matching provider rejection returns the prompt to the normal queue.
        // subscribe may synchronously replay events from before this attempt.
        let unsubscribe: (() => void) | undefined
        unsubscribe = current.subscribe(taskId, attached.runtimeId, ({ event }) => {
          if (!unsubscribe || request !== generation || savedSteers.get(id) !== unsubscribe) return
          if (event.kind === 'processExited') {
            stopWatchingSteer(id)
          } else {
            if (event.kind !== 'steerAccepted' && event.kind !== 'steerRejected') return
            const payload = event.payload as { submissionId?: string; hidden?: boolean } | null
            if (payload?.submissionId !== id || payload.hidden) return
            resolved = true
            stopWatchingSteer(id)
            if (event.kind === 'steerRejected') {
              deliveryLedger.remove(taskId, id)
              paused.delete(id)
            }
          }
          delete state$.steering[id]
          steeringTasks.delete(id)
          void refresh(taskId)
        })
        savedSteers.set(id, unsubscribe)
        if (!deliveryLedger.add(taskId, id)) {
          stopWatchingSteer(id)
          throw new Error('Could not save steer delivery state. The follow-up remains queued.')
        }
      }
      let result
      try {
        // The daemon validates the steer payload against the submitted prompt,
        // then resolves the durable queue entry by ID for its original text.
        const submittedMessage =
          providerPrompt === message.content
            ? message
            : {
                ...message,
                content: providerPrompt,
                display_content: message.display_content ?? message.content,
              }
        result = await current.request(
          { type: 'steer', prompt: providerPrompt, hidden: false, queuedMessage: submittedMessage },
          taskId,
          attached.runtimeId,
        )
      } catch {
        if (resolved || (temporary && request === generation && !temporarySteers.has(id))) return
        if (temporary && temporarySteers.has(id)) temporaryUncertain.add(id)
        throw new SteerDeliveryUncertainError(uncertainMessage)
      }
      if (result.type !== 'ack') {
        if (resolved || (temporary && request === generation && !temporarySteers.has(id))) return
        if (temporary && temporarySteers.has(id)) temporaryUncertain.add(id)
        throw new SteerDeliveryUncertainError(uncertainMessage)
      }
      if (client === current) {
        void refresh(taskId)
        onChange()
      }
    } catch (cause) {
      if (request === generation) {
        if (!(cause instanceof SteerDeliveryUncertainError)) stopWatchingSteer(id)
        delete state$.steering[id]
        steeringTasks.delete(id)
      }
      throw cause
    } finally {
      if (request === generation) steeringRequests.delete(id)
    }
  }

  function retry(taskId: string) {
    recoveryPauses.delete(taskId)
    const first = state$.queues[taskId]?.[0]
    if (first) paused.delete(first.id)
    state$.errors[taskId] = undefined
    void refresh(taskId)
  }

  return readonly(state$)
}
