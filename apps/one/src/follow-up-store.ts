import { queuedMessageIsManagedGoal } from '@waku/client'
import { settleManagedGoal } from './managed-goal'
import type { AnnotationSubmission } from './annotation-submission'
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
import { sendPrompt } from './send-prompt'
import { createSteerPreviewIndex } from './steer-preview-index'
import { createSteerDeliveryLedger } from './steer-delivery-ledger'

class SteerNotReadyError extends Error {}
class SteerDeliveryUncertainError extends Error {}
const uncertainMessage = 'Steer delivery could not be confirmed. Check the task before retrying.'

type State = {
  goals: Record<string, AgentSession['thread_goal']>
  observeGoal(task: AgentSession): void
  queues: Record<string, QueuedMessage[]>
  previews: Record<string, QueuedMessage[]>
  errors: Record<string, string | undefined>
  steering: Record<string, boolean | undefined>
  setClient(client: WakuClient | null): void
  scan(tasks: readonly AgentSession[]): void
  observeLive(task: AgentSession): void
  refresh(taskId: string): Promise<void>
  enqueue(
    task: AgentSession,
    text: string,
    attachments?: MessageAttachment[],
    annotations?: AnnotationSubmission,
  ): Promise<string>
  enqueueSteer(
    task: AgentSession,
    text: string,
    attachments?: MessageAttachment[],
    annotations?: AnnotationSubmission,
  ): Promise<void>
  remove(taskId: string, id: string): Promise<void>
  steer(taskId: string, id: string): Promise<void>
  retry(taskId: string): void
}

/** Persist user follow-ups and drain them when the previous turn completes. */
export function createFollowUpStore(
  onChange: () => void,
  observe: (task: AgentSession) => Promise<void>,
  beforeDispatch: (taskId: string) => Promise<void>,
  daemonIdentity = 'local',
) {
  const previewIndex = createSteerPreviewIndex(daemonIdentity)
  const deliveryLedger = createSteerDeliveryLedger(daemonIdentity)
  let client: WakuClient | null = null
  let generation = 0
  const running = new Map<string, number>()
  const pending = new Set<string>()
  const signatures = new Map<string, string>()
  const activeTurns = new Set<string>()
  const paused = new Set<string>()
  const steeringTasks = new Map<string, string>()
  const steeringRequests = new Set<string>()
  const deferred = new Map<string, { taskId: string; turnId: string | null }>()
  const liveReadiness = new Map<string, string>()
  const state$ = proxy<State>({
    goals: {},
    observeGoal,
    queues: {},
    previews: {},
    errors: {},
    steering: {},
    setClient,
    scan,
    observeLive,
    refresh,
    enqueue: (task, text, attachments, annotations) =>
      enqueue(task, text, attachments, false, annotations),
    enqueueSteer,
    remove,
    steer,
    retry,
  })

  function setClient(next: WakuClient | null) {
    if (client === next) return
    client = next
    generation++
    signatures.clear()
    activeTurns.clear()
    paused.clear()
    running.clear()
    pending.clear()
    steeringTasks.clear()
    steeringRequests.clear()
    deferred.clear()
    liveReadiness.clear()
    state$.goals = {}
    state$.queues = {}
    state$.errors = {}
    state$.steering = {}
  }

  function scan(tasks: readonly AgentSession[]) {
    for (const task of tasks) {
      if (task.archived_at || task.incognito || task.boss_managed) continue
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
    const current = client
    const request = generation
    if (!current) return
    if (running.has(taskId)) {
      pending.add(taskId)
      return
    }
    running.set(taskId, request)
    try {
      const response = await current.request({ type: 'hydrateSession', sessionId: taskId })
      if (request !== generation) return
      if (response.type !== 'session' || !response.session)
        throw new Error('Could not load queued messages.')
      const task = response.session
      if (task.id !== taskId) throw new Error('Could not confirm the queued task.')
      observeGoal(task)
      reconcilePreviews(task)
      const queue = (task.queued_messages ?? []).filter(
        (entry) =>
          (entry.source === undefined || entry.source === 'user') && !queuedMessageIsManagedGoal(entry),
      )
      state$.queues[taskId] = queue
      const queuedIds = new Set(queue.map((entry) => entry.id))
      const messageIds = new Set(task.messages.map((message) => message.id))
      for (const id of deliveryLedger.ids(taskId)) {
        if (!queuedIds.has(id) && messageIds.has(id)) {
          deliveryLedger.remove(taskId, id)
          paused.delete(id)
          if (state$.errors[taskId] === uncertainMessage) state$.errors[taskId] = undefined
        } else if (!steeringRequests.has(id)) {
          paused.add(id)
          state$.errors[taskId] = uncertainMessage
        }
      }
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
      const busy = ['connecting', 'working', 'waiting', 'background'].includes(task.status)
      // Only settle a turn this connection saw running. Opening history must never launch work.
      if (busy) activeTurns.add(taskId)
      else if (activeTurns.delete(taskId) && task.thread_goal?.managedId && !queue.length) {
        const valid = () =>
          request === generation && client === current && current.connected
        void settleManagedGoal(
          current,
          task,
          valid,
          () => beforeDispatch(taskId),
          () => observe(task),
        ).then(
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
        deferred.delete(id)
        void steer(taskId, id, entry.turnId).catch((cause) => {
          if (request !== generation) return
          if (cause instanceof SteerNotReadyError) deferred.set(id, entry)
          else
            state$.errors[taskId] =
              'The steer could not be confirmed. Check the task before retrying.'
        })
      }
      const next = queue[0]
      if (
        !next ||
        !next.durable ||
        next.hidden ||
        state$.steering[next.id] ||
        deliveryLedger.has(taskId, next.id) ||
        paused.has(next.id) ||
        task.archived_at ||
        task.incognito ||
        task.boss_managed ||
        task.status !== 'idle' ||
        task.turns.at(-1)?.status !== 'completed'
      )
        return
      if (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
        throw new Error('The worktree belongs to another task. The follow-up remains queued.')
      // The daemon consumes the durable row atomically with the submitted
      // message; another client winning the same race cannot send it twice.
      await beforeDispatch(taskId)
      if (
        request !== generation ||
        state$.steering[next.id] ||
        deliveryLedger.has(taskId, next.id) ||
        paused.has(next.id)
      )
        return
      await sendPrompt(current, task, next.content, () => observe(task), next)
      if (request !== generation) return
      state$.errors[taskId] = undefined
      onChange()
    } catch (cause) {
      if (request !== generation) return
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

  async function enqueue(
    task: AgentSession,
    text: string,
    attachments: MessageAttachment[] = [],
    asSteer = false,
    annotations?: AnnotationSubmission,
  ) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    if (task.incognito || task.boss_managed)
      throw new Error('Follow-ups for this task are not available yet.')
    const message: QueuedMessage = {
      id: crypto.randomUUID(),
      content:
        `${annotations?.providerPrefix ?? ''}${annotations?.providerBody ?? [text.trim(), attachments.map(attachmentPromptToken).join(' ')].filter(Boolean).join(' ')}`.trimEnd(),
      display_content: annotations?.bubble ?? (attachments.length ? text.trim() : null),
      attachments,
      configuration: promptConfigurationForSession(task),
      source: 'user',
      durable: true,
      created_at: Math.floor(Date.now() / 1000),
    }
    if (!message.content) throw new Error('Enter a message first.')
    let response
    try {
      response = await current.request(
        { type: 'setDesktopQueuedPrompt', queuedMessageId: message.id, message },
        task.id,
      )
    } catch (cause) {
      throw new Error(
        `${cause instanceof Error ? cause.message : 'Connection failed.'} The follow-up may have been saved; check the queue before retrying.`,
      )
    }
    if (response.type !== 'ack') throw new Error('The daemon did not acknowledge the follow-up.')
    if (client !== current) return message.id
    if (asSteer && !message.hidden) {
      previewIndex.add(task.id, message.id)
      state$.previews[task.id] = [...(state$.previews[task.id] ?? []), message]
      state$.steering[message.id] = true
      steeringTasks.set(message.id, task.id)
      steeringRequests.add(message.id)
    }
    await refresh(task.id)
    onChange()
    return message.id
  }

  async function enqueueSteer(
    task: AgentSession,
    text: string,
    attachments: MessageAttachment[] = [],
    annotations?: AnnotationSubmission,
  ) {
    const current = client
    const id = await enqueue(task, text, attachments, true, annotations)
    if (client !== current) return
    delete state$.steering[id]
    steeringTasks.delete(id)
    steeringRequests.delete(id)
    const turn = task.turns.at(-1)
    const turnId = turn?.status === 'running' ? turn.id : null
    try {
      await steer(task.id, id, turnId)
    } catch (cause) {
      if (cause instanceof SteerDeliveryUncertainError && client === current) {
        paused.add(id)
        state$.errors[task.id] = uncertainMessage
        return
      }
      if (cause instanceof SteerNotReadyError && client === current) {
        deferred.set(id, { taskId: task.id, turnId })
        liveReadiness.delete(task.id)
        state$.errors[task.id] = undefined
        void refresh(task.id)
        return
      }
      try {
        const latest = await current!.request({ type: 'hydrateSession', sessionId: task.id })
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
          state$.errors[task.id] =
            `${cause instanceof Error ? cause.message : 'Could not steer.'} The follow-up remains queued.`
          return
        }
      } catch {
        /* Delivery cannot be determined from this connection. */
      }
      if (client === current)
        state$.errors[task.id] =
          'The follow-up was saved, but its delivery could not be confirmed. Check the task before retrying.'
    }
  }

  async function remove(taskId: string, id: string) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    const response = await current.request(
      { type: 'setDesktopQueuedPrompt', queuedMessageId: id, message: null },
      taskId,
    )
    if (response.type !== 'ack') throw new Error('The daemon did not remove the follow-up.')
    paused.delete(id)
    deferred.delete(id)
    previewIndex.remove(taskId, id)
    state$.previews[taskId] = (state$.previews[taskId] ?? []).filter((message) => message.id !== id)
    if (client === current) {
      await refresh(taskId)
      onChange()
    }
  }

  async function steer(taskId: string, id: string, expectedTurnId: string | null = null) {
    const current = client
    if (!current) throw new Error('The daemon is disconnected.')
    if (deliveryLedger.has(taskId, id)) throw new SteerDeliveryUncertainError(uncertainMessage)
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
      const message = task.queued_messages?.find(
        (item) =>
          item.id === id && item.durable && (item.source === undefined || item.source === 'user'),
      )
      if (!message) throw new Error('The follow-up is no longer queued.')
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
      if (!deliveryLedger.add(taskId, id))
        throw new Error('Could not save steer delivery state. The follow-up remains queued.')
      let result
      try {
        result = await current.request(
          { type: 'steer', prompt: message.content, hidden: false, queuedMessage: message },
          taskId,
          attached.runtimeId,
        )
      } catch {
        throw new SteerDeliveryUncertainError(uncertainMessage)
      }
      if (result.type !== 'ack') throw new SteerDeliveryUncertainError(uncertainMessage)
      if (client === current) {
        void refresh(taskId)
        onChange()
      }
    } catch (cause) {
      if (request === generation) {
        delete state$.steering[id]
        steeringTasks.delete(id)
      }
      throw cause
    } finally {
      if (request === generation) steeringRequests.delete(id)
    }
  }

  function retry(taskId: string) {
    const first = state$.queues[taskId]?.[0]
    if (first) paused.delete(first.id)
    state$.errors[taskId] = undefined
    void refresh(taskId)
  }

  return readonly(state$)
}
