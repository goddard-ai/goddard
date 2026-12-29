import { employeePreviews } from './employee-preview'
import { createBackgroundWork, type BackgroundWork } from './background-work'
import type { SteerLookup } from './live-steer'
import { retireInput } from './input-draft'
import { planMeter } from './plan-usage'
import { updatePreviews, type Preview } from './computer-preview'
import { computerAppGrant, hasComputerGrant, rememberComputerGrant } from './computer-approval'
import type {
  AgentSession,
  PlanUsage,
  PendingPermission,
  PendingUserInput,
  RuntimeEventCursor,
  SequencedEvent,
  UserInputAnswer,
  WakuClient,
} from '@waku/client'
import {
  AGENT_ARCHIVE_REQUEST_PREFIX,
  AGENT_RENAME_REQUEST_PREFIX,
  PLAN_FINALIZE_REQUEST_PREFIX,
} from '@waku/client'
import { proxy, readonly, ref } from 'onyxia/valtio'
import {
  applyLiveTranscriptEvent,
  materializeLiveTranscript,
  prependLiveHistory,
  type LiveTranscript,
} from './live-transcript'
import { createRuntimeHandoff } from './runtime-handoff'
import { readEarlierTranscript, readSavedTranscript } from './transcript-data'
import { createTaskObserver } from './task-observer'
import { reportMissingRuntime } from './missing-runtime'
import { utf8Length } from './utf8'
import { readActivityPatch } from './reasoning-payload'
import { invalidateTaskWorkspace } from './workspace-invalidation'
import { noteIncognitoActivity } from './incognito-continuity'
import { watchRuntimePresence } from './runtime-presence'

type LiveState = {
  work: BackgroundWork | null
  previews: Preview[]
  selectPreview(card: Preview, dismiss: boolean): void
  taskId: string | null
  runtimeId: string | null
  live: LiveTranscript | null
  error: string | null
  permissionRevision: number
  daemonRequestRevision: number
  userInputRevision: number
  permission: PendingPermission | null
  daemonRequest: PendingPermission | null
  userInput: PendingUserInput | null
  supportsUserInputActions: boolean
  supportsSteer: boolean
  loadingEarlier: boolean
  loadingPayload: string | null
  respondPermission(requestId: string, optionId: string): Promise<void>
  respondUserInput(requestId: string, answers: UserInputAnswer[]): Promise<void>
  clarifyUserInput(requestId: string, content: string): Promise<void>
  dismissUserInput(requestId: string): Promise<void>
  earlier(client: WakuClient): Promise<void>
  moreMessage(client: WakuClient, id: string): Promise<void>
  moreActivity(
    client: WakuClient,
    id: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ): Promise<void>
  open(client: WakuClient, task: AgentSession): Promise<void>
  park(client: WakuClient): () => void
  clear(): void
}

// Provider IDs are scoped to a runtime and can be reused within it. Bind the
// rendered controls to the actual request, including across a same-ID reconnect.
export function bindAttention(live: ReturnType<typeof createLiveRuntimeStore>, current: () => boolean) {
  const { taskId, runtimeId, permission, daemonRequest, userInput } = live
  function guard(active: boolean) {
    if (!active || !current() || live.taskId !== taskId || live.runtimeId !== runtimeId)
      throw new Error('This request is no longer active.')
  }
  function checkInput(id: string) {
    guard(userInput?.requestId === id && live.userInput === userInput)
  }
  return {
    async respondPermission(id: string, option: string) {
      guard(
        (permission?.requestId === id && live.permission === permission) ||
        (daemonRequest?.requestId === id && live.daemonRequest === daemonRequest),
      )
      await live.respondPermission(id, option)
    },
    async respondUserInput(id: string, answers: UserInputAnswer[]) {
      checkInput(id)
      await live.respondUserInput(id, answers)
    },
    async clarifyUserInput(id: string, content: string) {
      checkInput(id)
      await live.clarifyUserInput(id, content)
    },
    async dismissUserInput(id: string) {
      checkInput(id)
      await live.dismissUserInput(id)
    },
  }
}

/** Selected-task runtime state; snapshots and deltas are scoped to one visit. */
export function createLiveRuntimeStore(
  onSettled: () => void,
  presenceIntervalMs = 15_000,
  steerLookup?: SteerLookup,
) {
  let visit = 0
  let snapshotGeneration = 0
  let observer: ReturnType<typeof createTaskObserver> | undefined
  let handoff: ReturnType<typeof createRuntimeHandoff> | undefined
  let recoveryTimer: ReturnType<typeof setTimeout> | undefined
  let stabilityTimer: ReturnType<typeof setTimeout> | undefined
  let presence: ReturnType<typeof watchRuntimePresence> | undefined
  let connection: { client: WakuClient; taskId: string; runtimeId: string } | undefined
  // Drop frames on navigation, but remember dismissals if the same turn is revisited.
  type Dismissals = { runtimeId: string; turn: string; windows: Set<number> }
  const hidden = new WeakMap<WakuClient, Map<string, Dismissals>>()
  function dismissed(save = false): Set<number> {
    if (!connection) return new Set<number>()
    const { client, runtimeId, taskId } = connection
    const turn = state$.live?.session.turns.at(-1)?.id ?? ''
    const tasks = hidden.get(client)
    const entry = tasks?.get(taskId)
    if (entry?.runtimeId === runtimeId && entry.turn === turn) return entry.windows
    const windows = new Set<number>()
    if (save) {
      const next = tasks ?? new Map<string, Dismissals>()
      next.set(taskId, { runtimeId, turn, windows })
      hidden.set(client, next)
    }
    return windows
  }
  const state$ = proxy<LiveState>({
    work: null,
    previews: [],
    selectPreview(card, dismiss) {
      const current = state$.previews.find(item => item.instance === card.instance)
      if (!current) return
      const rest = state$.previews.filter(item => item !== current)
      if (dismiss) dismissed(true).add(card.windowId)
      else rest.push(current)
      state$.previews = ref(rest)
    },
    taskId: null,
    runtimeId: null,
    live: null,
    error: null,
    permissionRevision: 0,
    daemonRequestRevision: 0,
    userInputRevision: 0,
    permission: null,
    daemonRequest: null,
    userInput: null,
    supportsUserInputActions: false,
    supportsSteer: false,
    loadingEarlier: false,
    loadingPayload: null,
    open,
    park,
    clear,
    respondPermission,
    respondUserInput,
    clarifyUserInput,
    dismissUserInput,
    earlier,
    moreMessage,
    moreActivity,
  })

  async function earlier(client: WakuClient) {
    const live = state$.live
    if (!live || state$.loadingEarlier || !live.window.hasMoreBefore) return
    const currentVisit = visit
    const request = snapshotGeneration
    state$.loadingEarlier = true
    state$.error = null
    try {
      const window = await readEarlierTranscript(client, live.window)
      const current = state$.live
      if (
        visit !== currentVisit ||
        snapshotGeneration !== request ||
        !current ||
        current.window !== live.window
      )
        return
      state$.live = ref(prependLiveHistory(current, window))
    } catch (cause) {
      if (visit === currentVisit && snapshotGeneration === request)
        state$.error = cause instanceof Error ? cause.message : 'Could not load earlier history.'
    } finally {
      if (visit === currentVisit && snapshotGeneration === request) state$.loadingEarlier = false
    }
  }

  async function moreMessage(client: WakuClient, id: string) {
    const message = state$.live?.session.messages.find((item) => item.id === id)
    if (!message) return
    const field = message.display_content != null ? 'displayContent' : 'content'
    await morePayload(client, id, field)
  }

  async function moreActivity(
    client: WakuClient,
    id: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ) {
    if (field === 'reasoning' || field === 'fileChanges' || field === 'imageUrls') {
      const live = state$.live
      const descriptor = live?.payloads.get(id)?.find((item) => item.field === field)
      if (!live || !descriptor?.available || state$.loadingPayload) return
      const currentVisit = visit
      const request = snapshotGeneration
      state$.loadingPayload = id
      state$.error = null
      try {
        const initialActivity = live.session.transcript_blocks
          .flatMap((block) => (block.content.kind === 'activities' ? block.content.data : []))
          .find((item) => item.id === id)
        if (!initialActivity) return
        const property =
          field === 'fileChanges'
            ? 'file_changes'
            : field === 'imageUrls'
              ? 'image_urls'
              : 'reasoning'
        const initial = JSON.stringify(initialActivity[property])
        const patch = await readActivityPatch(client, live.session.id, id, descriptor, field)
        const current = state$.live
        if (
          visit !== currentVisit ||
          snapshotGeneration !== request ||
          !current ||
          current.payloads.get(id)?.find((item) => item.field === field)?.revision !==
            descriptor.revision
        )
          return
        const session = structuredClone(current.session)
        const target = session.transcript_blocks
          .flatMap((block) => (block.content.kind === 'activities' ? block.content.data : []))
          .find((item) => item.id === id)
        if (!target || JSON.stringify(target[property]) !== initial) return
        Object.assign(target, patch)
        const entries = current.window.entries.map((entry) =>
          entry.data.kind === 'activity' && entry.data.activity.id === id
            ? { ...entry, data: { ...entry.data, activity: { ...entry.data.activity, ...patch } } }
            : entry,
        )
        state$.live = ref({ ...current, session, window: { ...current.window, entries } })
      } catch (cause) {
        if (visit === currentVisit && snapshotGeneration === request)
          state$.error = cause instanceof Error ? cause.message : 'Could not load activity details.'
      } finally {
        if (visit === currentVisit && snapshotGeneration === request) state$.loadingPayload = null
      }
      return
    }
    await morePayload(client, id, field)
  }

  async function morePayload(
    client: WakuClient,
    id: string,
    field: 'displayContent' | 'content' | 'arguments' | 'output' | 'detail',
  ) {
    const live = state$.live
    if (!live || state$.loadingPayload) return
    const descriptor = live.payloads.get(id)?.find((item) => item.field === field)
    const message = live.session.messages.find((item) => item.id === id)
    const activity = live.session.transcript_blocks
      .flatMap((block) => (block.content.kind === 'activities' ? block.content.data : []))
      .find((item) => item.id === id)
    const initial =
      field === 'displayContent'
        ? message?.display_content
        : field === 'content'
          ? message?.content
          : (activity?.[field] ?? '')
    if (initial == null || !descriptor?.available) return
    const offset = utf8Length(initial)
    if (offset >= descriptor.bytes) return
    const currentVisit = visit
    const request = snapshotGeneration
    state$.loadingPayload = id
    state$.error = null
    try {
      const response = await client.request({
        type: 'readTranscriptPayload',
        request: {
          sessionId: live.session.id,
          entryId: id,
          field,
          expectedRevision: descriptor.revision,
          offset,
          limit: 65536,
        },
      })
      if (visit !== currentVisit || snapshotGeneration !== request) return
      if (response.type !== 'transcriptPayload')
        throw new Error('The daemon returned an invalid payload.')
      const payload = response.payload
      const end = payload.offset + utf8Length(payload.content)
      if (
        payload.entryId !== id ||
        payload.field !== field ||
        payload.stale ||
        payload.revision !== descriptor.revision ||
        payload.unavailable ||
        payload.offset !== offset ||
        payload.totalBytes !== descriptor.bytes ||
        !payload.content ||
        end > payload.totalBytes ||
        payload.complete !== (end === payload.totalBytes)
      )
        throw new Error('The payload changed or is unavailable. Reload the task to continue.')
      const current = state$.live
      if (
        !current ||
        current.payloads.get(id)?.find((item) => item.field === field)?.revision !==
          descriptor.revision
      )
        return
      const session = structuredClone(current.session)
      const targetMessage = session.messages.find((item) => item.id === id)
      const targetActivity = session.transcript_blocks
        .flatMap((block) => (block.content.kind === 'activities' ? block.content.data : []))
        .find((item) => item.id === id)
      if (field === 'displayContent' && targetMessage?.display_content === initial)
        targetMessage.display_content += payload.content
      else if (field === 'content' && targetMessage?.content === initial)
        targetMessage.content += payload.content
      else if (
        field !== 'displayContent' &&
        field !== 'content' &&
        targetActivity &&
        (targetActivity[field] ?? '') === initial
      ) {
        targetActivity[field] = initial + payload.content
        if (payload.complete && descriptor.truncated) targetActivity.output_truncated = true
      } else return
      const entries = current.window.entries.map((entry) => {
        if (
          entry.data.kind === 'message' &&
          entry.data.message.id === id &&
          (field === 'content' || field === 'displayContent')
        ) {
          const stored = entry.data.message
          const value = field === 'content' ? stored.content : stored.display_content
          if (value !== initial) return entry
          return {
            ...entry,
            data: {
              ...entry.data,
              message: {
                ...stored,
                ...(field === 'content'
                  ? { content: initial + payload.content }
                  : { display_content: initial + payload.content }),
              },
            },
          }
        }
        if (
          entry.data.kind === 'activity' &&
          entry.data.activity.id === id &&
          field !== 'content' &&
          field !== 'displayContent' &&
          (entry.data.activity[field] ?? '') === initial
        ) {
          return {
            ...entry,
            data: {
              ...entry.data,
              activity: { ...entry.data.activity, [field]: initial + payload.content },
            },
          }
        }
        return entry
      })
      state$.live = ref({ ...current, session, window: { ...current.window, entries } })
    } catch (cause) {
      if (visit === currentVisit && snapshotGeneration === request)
        state$.error = cause instanceof Error ? cause.message : 'Could not load content.'
    } finally {
      if (visit === currentVisit && snapshotGeneration === request) state$.loadingPayload = null
    }
  }

  // A permission replay may be followed by settlement in the same snapshot.
  // Never answer after the request, runtime, or owning connection changes.
  let checking: PendingPermission | null = null

  function receivePermission(permission: PendingPermission | null) {
    checking = null
    const target = connection
    const grant = permission && computerAppGrant(permission)
    if (!permission || !target || !grant) {
      state$.permission = permission
      return
    }
    checking = permission
    state$.permission = null
    const current = () => connection === target && checking === permission
    void hasComputerGrant(target.client, grant)
      .then(async (allowed) => {
        if (!allowed || !current() || !target.client.connected) return
        const response = await target.client.request(
          { type: 'respond', requestId: permission.requestId, optionId: 'task' },
          target.taskId,
          target.runtimeId,
        )
        if (current() && response.type === 'ack') checking = null
      })
      .catch(() => {
        // If settings or approval are unavailable, leave the decision to the user.
      })
      .finally(() => {
        if (!current()) return
        checking = null
        state$.permission = permission
      })
  }

  async function respondPermission(requestId: string, optionId: string) {
    const target = connection
    if (
      !target ||
      (state$.permission?.requestId !== requestId && state$.daemonRequest?.requestId !== requestId)
    )
      throw new Error('This permission request is no longer active.')
    const { permission, daemonRequest } = state$
    const grant =
      optionId === 'always' && permission?.requestId === requestId
        ? computerAppGrant(permission)
        : null
    const response = await target.client.request(
      { type: 'respond', requestId, optionId },
      target.taskId,
      target.runtimeId,
    )
    if (response.type !== 'ack')
      throw new Error('The daemon did not accept the permission response.')
    if (connection !== target) return
    if (permission?.requestId === requestId && state$.permission === permission)
      state$.permission = null
    if (daemonRequest?.requestId === requestId && state$.daemonRequest === daemonRequest)
      state$.daemonRequest = null
    if (grant) {
      try {
        await rememberComputerGrant(target.client, grant, () => connection === target)
      } catch {
        if (connection === target)
          state$.error = 'The request was accepted, but the app grant could not be saved.'
      }
    }
  }

  async function respondUserInput(requestId: string, answers: UserInputAnswer[]) {
    const target = connection
    const input = state$.userInput
    if (!target || input?.requestId !== requestId)
      throw new Error('This input request is no longer active.')
    const response = await target.client.request(
      { type: 'respondUserInput', requestId, answers },
      target.taskId,
      target.runtimeId,
    )
    if (response.type !== 'ack') throw new Error('The daemon did not accept the input response.')
    retireInput(input)
    if (connection === target && state$.userInput === input) state$.userInput = null
  }

  async function userInputAction(requestId: string, content?: string) {
    const target = connection
    const input = state$.userInput
    if (!target || input?.requestId !== requestId)
      throw new Error('This input request is no longer active.')
    if (!state$.supportsUserInputActions && !requestId.startsWith('agent-ask-'))
      throw new Error('This provider does not support that action.')
    const command =
      content === undefined
        ? { type: 'cancelUserInput' as const, requestId }
        : { type: 'clarifyUserInput' as const, requestId, content }
    const response = await target.client.request(command, target.taskId, target.runtimeId)
    if (response.type !== 'ack') throw new Error('The daemon did not accept the input action.')
    retireInput(input)
    if (connection === target && state$.userInput === input) state$.userInput = null
  }

  function clarifyUserInput(requestId: string, content: string) {
    if (!content.trim()) return Promise.reject(new Error('Enter a clarification first.'))
    return userInputAction(requestId, content)
  }

  function dismissUserInput(requestId: string) {
    return userInputAction(requestId)
  }

  // The daemon exposes one task-view subscription per connection. Keep the
  // parked snapshot mounted, but let the overlay own that subscription.
  let requested: { client: WakuClient; task: AgentSession } | undefined
  let parked: { client: WakuClient } | undefined
  function park(client: WakuClient) {
    const ticket = { client }
    parked = ticket
    if (requested?.client === client) detach()
    return () => {
      if (parked !== ticket) return
      parked = undefined
      if (requested?.client === client && client.connected) void open(client, requested.task)
    }
  }

  function detach() {
    checking = null
    visit++
    presence?.stop()
    presence = undefined
    snapshotGeneration++
    if (recoveryTimer !== undefined) clearTimeout(recoveryTimer)
    recoveryTimer = undefined
    if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
    stabilityTimer = undefined
    handoff?.stop()
    handoff = undefined
    observer?.stop()
    observer = undefined
    state$.work?.retire()
    state$.work = null
    connection = undefined
  }

  function clear() {
    requested = undefined
    detach()
    state$.taskId = null
    state$.runtimeId = null
    state$.live = null
    state$.previews = []
    state$.error = null
    state$.permission = null
    state$.daemonRequest = null
    state$.userInput = null
    state$.supportsUserInputActions = false
    state$.supportsSteer = false
    state$.loadingEarlier = false
    state$.loadingPayload = null
  }

  async function open(client: WakuClient, task: AgentSession) {
    clear()
    requested = { client, task }
    if (parked?.client === client) return
    const currentVisit = visit
    let workCursor: RuntimeEventCursor | undefined
    let recoveryAttempts = 0
    state$.taskId = task.id
    if (!client.transcriptWindowsAvailable) return

    function settled() {
      invalidateTaskWorkspace(client, task.id)
      onSettled()
    }

    function recover(reason: string, replaced = false) {
      if (visit !== currentVisit || recoveryTimer !== undefined) return
      // A snapshot can arrive before the daemon confirms attachment. Fence
      // its subscription and pending reads before scheduling another attempt.
      void observer?.select(null)
      detachRuntime(replaced)
      if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
      stabilityTimer = undefined
      state$.error = reason
      if (recoveryAttempts >= 3) return
      const delay = Math.min(500 * 2 ** recoveryAttempts++, 2000)
      recoveryTimer = setTimeout(() => {
        recoveryTimer = undefined
        if (visit !== currentVisit || !observer) return
        void observer
          .select(task.id)
          .then((result) => {
            if (visit === currentVisit && result === 'idle') {
              state$.error = null
              if (['connecting', 'working', 'waiting', 'background'].includes(task.status))
                reportMissingRuntime(client, task.id)
              settled()
            }
          })
          .catch((cause) => {
            if (visit === currentVisit)
              recover(cause instanceof Error ? cause.message : 'Could not reconnect to the task.')
          })
      }, delay)
    }

    function beginSnapshot(runtimeId: string, taskView?: RuntimeEventCursor) {
      handoff?.stop()
      state$.loadingEarlier = false
      state$.loadingPayload = null
      if (connection?.runtimeId !== runtimeId) state$.previews = []
      state$.work?.retire()
      state$.work = ref(createBackgroundWork(client, task.id, runtimeId))
      workCursor = taskView && { ...taskView }
      connection = { client, taskId: task.id, runtimeId }
      state$.runtimeId = runtimeId
      state$.permission = null
      state$.daemonRequest = null
      state$.userInput = null
      const request = ++snapshotGeneration
      let invalidated = false
      let snapshotCursor: RuntimeEventCursor | null = null
      let snapshotWaiting = false
      let installed = false
      function invalidateSnapshot(reason: string) {
        if (visit !== currentVisit || request !== snapshotGeneration || invalidated) return
        invalidated = true
        recover(reason)
      }
      const nextHandoff = createRuntimeHandoff(task.id, runtimeId, {
        taskView,
        onCoveredSettlement: () => {
          hidden.get(client)?.delete(task.id)
          state$.previews = []
          planMeter(client, task.provider).invalidate()
          settled()
        },
        onEvent: (next) => {
          if (visit !== currentVisit || request !== snapshotGeneration || !state$.live) return
          if (
            !client.taskViewsAvailable && snapshotCursor && next.epoch === snapshotCursor.epoch &&
            next.sequence <= snapshotCursor.sequence && !snapshotWaiting &&
            (next.event.kind === 'permission' || next.event.kind === 'userInputRequested')
          ) {
            const payload = next.event.payload
            const id =
              payload && typeof payload === 'object' && 'requestId' in payload &&
              typeof payload.requestId === 'string' ? payload.requestId : ''
            const daemonRequest = next.event.kind === 'permission' &&
              (id.startsWith(AGENT_RENAME_REQUEST_PREFIX) ||
                id.startsWith(AGENT_ARCHIVE_REQUEST_PREFIX) ||
                id.startsWith(PLAN_FINALIZE_REQUEST_PREFIX))
            if (!daemonRequest) return
          }
          const { kind, payload } = next.event
          if (!workCursor) applyWork(next)
          if (kind === 'backgroundWork') return
          if (kind === 'planUsageUpdated' && payload && typeof payload === 'object' &&
              'windows' in payload && Array.isArray(payload.windows)) {
            planMeter(client, state$.live.session.provider).receive(payload as PlanUsage)
          }
          if (kind === 'turnFinished' || kind === 'turnCancelled')
            planMeter(client, state$.live.session.provider).invalidate()
          if (kind === 'computerUseUpdated') {
            const cards = updatePreviews(state$.previews, payload, dismissed())
            if (cards !== state$.previews) state$.previews = ref(cards)
            return
          }
          if (kind === 'turnFinished' || kind === 'processExited' || kind === 'turnCancelled') {
            hidden.get(client)?.delete(task.id)
            state$.previews = []
          }
          if (kind === 'steerRejected') employeePreviews(client).reject(task.id, payload)
          const lookup = kind === 'steerAccepted'
            ? (session: string, id: string) =>
                steerLookup?.(session, id) ?? employeePreviews(client).lookup(session, id)
            : steerLookup
          const { transcript, result } = applyLiveTranscriptEvent(state$.live, next, lookup)
          if (kind === 'permission' && !result.permission && !result.daemonRequest) return 'defer'
          if (kind === 'userInputRequested' && !result.userInput) return 'defer'
          state$.live = ref(transcript)
          if (installed && result.activity)
            state$.work?.observeCommand(transcript.session.provider, result.activity)
          if (result.permission !== undefined) {
            state$.permissionRevision++
            receivePermission(result.permission)
          }
          if (result.settledRequestId && result.settledRequestId === checking?.requestId)
            checking = null
          if (result.daemonRequest !== undefined) {
            state$.daemonRequestRevision++
            state$.daemonRequest = result.daemonRequest
          }
          if (result.userInput !== undefined) {
            retireInput(state$.userInput)
            state$.userInputRevision++
            state$.userInput = result.userInput ? ref(result.userInput) : null
          }
          if (result.settledRequestId === state$.permission?.requestId) state$.permission = null
          if (result.settledRequestId === state$.daemonRequest?.requestId)
            state$.daemonRequest = null
          if (state$.userInput && result.settledRequestId === state$.userInput.requestId) {
            retireInput(state$.userInput)
            state$.userInput = null
          }
          if (result.error) state$.error = result.error
          if (result.settled || result.removeRuntime) settled()
        },
        onResnapshot: invalidateSnapshot,
      })
      handoff = nextHandoff
      async function readSnapshot() {
        while (visit === currentVisit && request === snapshotGeneration && !invalidated) {
          nextHandoff.beginRead()
          if (invalidated) return
          const data = await readSavedTranscript(client, task.id)
          if (visit !== currentVisit || request !== snapshotGeneration || invalidated) return
          if (data.kind !== 'window')
            throw new Error('A bounded transcript is required for live output.')
          snapshotCursor = data.window.eventCursor ?? null
          snapshotWaiting = (data.window.sessionHeader ?? task).status === 'waiting'
          const nextLive = materializeLiveTranscript(task, data.window)
          if (state$.live?.session.turns.at(-1)?.id !== nextLive.session.turns.at(-1)?.id)
            state$.previews = []
          state$.live = ref(nextLive)
          state$.error = null
          if (nextHandoff.install(data.window.eventCursor) === 'retry') {
            await new Promise<void>((resolve) => setTimeout(() => resolve(), 50))
            continue
          }
          if (!invalidated) {
            // Replay may have already finished commands present in the saved window.
            installed = true
            if (state$.live) state$.work?.restoreCommands(state$.live.session)
            if (stabilityTimer !== undefined) clearTimeout(stabilityTimer)
            stabilityTimer = setTimeout(() => {
              stabilityTimer = undefined
              if (visit === currentVisit && request === snapshotGeneration && state$.live)
                recoveryAttempts = 0
            }, 30_000)
          }
          return
        }
      }
      void readSnapshot().catch((cause) => {
        if (visit !== currentVisit || request !== snapshotGeneration) return
        nextHandoff.stop()
        invalidateSnapshot(
          cause instanceof Error ? cause.message : 'Could not load live output.',
        )
      })
    }

    function applyWork({ event: { kind, payload } }: SequencedEvent) {
      const work = state$.work
      if (kind === 'backgroundWork') work?.receive(payload)
      if (kind === 'turnParked') work?.settle('completed')
      if (kind === 'turnCancelled') work?.settle('stopped')
      if (kind === 'turnFinished') work?.settle(
        payload && typeof payload === 'object' && 'success' in payload && payload.success === false
          ? 'failed' : 'completed',
      )
      if (kind === 'processExited') work?.retire()
    }

    function handleEvent(event: SequencedEvent) {
      if (visit !== currentVisit || event.sessionId !== task.id) return
      if (task.incognito) noteIncognitoActivity(client, task.id)
      if (event.event.kind === 'taskViewSnapshot') {
        beginSnapshot(event.runtimeId, {
          runtime_id: event.runtimeId, epoch: event.epoch, sequence: event.sequence,
        })
        return
      }
      // The daemon restores process output separately from transcript history.
      // Its upserts and deltas may predate the transcript window's cursor.
      if (workCursor && event.runtimeId === workCursor.runtime_id && event.epoch === workCursor.epoch) {
        if (event.sequence > workCursor.sequence) {
          workCursor.sequence = event.sequence
          applyWork(event)
        }
        if (event.event.kind === 'backgroundWork') return
      }
      handoff?.accept(event)
    }

    function detachRuntime(replaced: boolean) {
      if (visit !== currentVisit) return
      checking = null
      snapshotGeneration++
      handoff?.stop()
      handoff = undefined
      state$.work?.retire()
      connection = undefined
      state$.runtimeId = null
      state$.live = null
      state$.previews = []
      state$.permission = null
      state$.daemonRequest = null
      // A transient attachment failure does not close the provider question.
      if (replaced) retireInput(state$.userInput)
      state$.userInput = null
      state$.loadingEarlier = false
      state$.loadingPayload = null
      state$.supportsUserInputActions = false
      state$.supportsSteer = false
    }

    observer = createTaskObserver(client, {
      allowUnfiltered: true,
      onEvent: handleEvent,
      onRuntimeRetired: () => detachRuntime(true),
      onRuntime: (runtimeId, supports, supportsSteer) => {
        if (visit !== currentVisit) return
        if (!client.taskViewsAvailable && connection?.runtimeId !== runtimeId)
          beginSnapshot(runtimeId)
        if (connection?.runtimeId === runtimeId || !connection) {
          state$.supportsUserInputActions = Boolean(supports)
          state$.supportsSteer = Boolean(supportsSteer)
        }
      },
      onError: (error) => {
        if (visit === currentVisit) state$.error = error.message
      },
    })
    presence = watchRuntimePresence({
      intervalMs: presenceIntervalMs,
      current: () => {
        const live = state$.live?.session
        return visit === currentVisit && client.connected && live &&
          ['connecting', 'working', 'waiting', 'background'].includes(live.status)
          ? connection?.runtimeId ?? null
          : null
      },
      probe: async () => {
        const response = await client.request({ type: 'attachSession' }, task.id, undefined, {
          timeoutMs: 5000,
        })
        if (response.type !== 'sessionRuntime') throw new Error('Invalid runtime attachment.')
        return response.runtimeId
      },
      missing: () => reportMissingRuntime(client, task.id),
      replaced: () => recover('The task runtime changed. Reconnecting…', true),
    })
    try {
      const result = await observer.select(task.id)
      if (
        visit === currentVisit &&
        result === 'idle' &&
        ['connecting', 'working', 'waiting', 'background'].includes(task.status)
      )
        reportMissingRuntime(client, task.id)
    } catch (cause) {
      recover(cause instanceof Error ? cause.message : 'Could not attach to the task.')
    }
  }

  return readonly(state$)
}
