import type {
  AgentSession,
  PendingPermission,
  PendingUserInput,
  SequencedEvent,
  UserInputAnswer,
  WakuClient,
} from '@waku/client'
import { proxy, readonly, ref } from 'onyxia/valtio'
import {
  applyLiveTranscriptEvent,
  materializeLiveTranscript,
  type LiveTranscript,
} from './live-transcript'
import { createRuntimeHandoff } from './runtime-handoff'
import { readSavedTranscript } from './transcript-data'
import { createTaskObserver } from './task-observer'

type LiveState = {
  taskId: string | null
  live: LiveTranscript | null
  error: string | null
  permission: PendingPermission | null
  daemonRequest: PendingPermission | null
  userInput: PendingUserInput | null
  supportsUserInputActions: boolean
  respondPermission(requestId: string, optionId: string): Promise<void>
  respondUserInput(requestId: string, answers: UserInputAnswer[]): Promise<void>
  clarifyUserInput(requestId: string, content: string): Promise<void>
  dismissUserInput(requestId: string): Promise<void>
  open(client: WakuClient, task: AgentSession): Promise<void>
  clear(): void
}

/** Selected-task runtime state; snapshots and deltas are scoped to one visit. */
export function createLiveRuntimeStore(onSettled: () => void) {
  let visit = 0
  let snapshotGeneration = 0
  let observer: ReturnType<typeof createTaskObserver> | undefined
  let handoff: ReturnType<typeof createRuntimeHandoff> | undefined
  let connection: { client: WakuClient; taskId: string; runtimeId: string } | undefined
  const state$ = proxy<LiveState>({
    taskId: null,
    live: null,
    error: null,
    permission: null,
    daemonRequest: null,
    userInput: null,
    supportsUserInputActions: false,
    open,
    clear,
    respondPermission,
    respondUserInput,
    clarifyUserInput,
    dismissUserInput,
  })

  async function respondPermission(requestId: string, optionId: string) {
    const target = connection
    if (
      !target ||
      (state$.permission?.requestId !== requestId && state$.daemonRequest?.requestId !== requestId)
    )
      throw new Error('This permission request is no longer active.')
    const response = await target.client.request(
      { type: 'respond', requestId, optionId },
      target.taskId,
      target.runtimeId,
    )
    if (response.type !== 'ack')
      throw new Error('The daemon did not accept the permission response.')
    if (connection !== target) return
    if (state$.permission?.requestId === requestId) state$.permission = null
    if (state$.daemonRequest?.requestId === requestId) state$.daemonRequest = null
  }

  async function respondUserInput(requestId: string, answers: UserInputAnswer[]) {
    const target = connection
    if (!target || state$.userInput?.requestId !== requestId)
      throw new Error('This input request is no longer active.')
    const response = await target.client.request(
      { type: 'respondUserInput', requestId, answers },
      target.taskId,
      target.runtimeId,
    )
    if (response.type !== 'ack') throw new Error('The daemon did not accept the input response.')
    if (connection === target && state$.userInput?.requestId === requestId) state$.userInput = null
  }

  async function userInputAction(requestId: string, content?: string) {
    const target = connection
    if (!target || state$.userInput?.requestId !== requestId)
      throw new Error('This input request is no longer active.')
    if (!state$.supportsUserInputActions && !requestId.startsWith('agent-ask-'))
      throw new Error('This provider does not support that action.')
    const command =
      content === undefined
        ? { type: 'cancelUserInput' as const, requestId }
        : { type: 'clarifyUserInput' as const, requestId, content }
    const response = await target.client.request(command, target.taskId, target.runtimeId)
    if (response.type !== 'ack') throw new Error('The daemon did not accept the input action.')
    if (connection === target && state$.userInput?.requestId === requestId) state$.userInput = null
  }

  function clarifyUserInput(requestId: string, content: string) {
    if (!content.trim()) return Promise.reject(new Error('Enter a clarification first.'))
    return userInputAction(requestId, content)
  }

  function dismissUserInput(requestId: string) {
    return userInputAction(requestId)
  }

  function clear() {
    visit++
    snapshotGeneration++
    handoff?.stop()
    handoff = undefined
    observer?.stop()
    observer = undefined
    connection = undefined
    state$.taskId = null
    state$.live = null
    state$.error = null
    state$.permission = null
    state$.daemonRequest = null
    state$.userInput = null
    state$.supportsUserInputActions = false
  }

  async function open(client: WakuClient, task: AgentSession) {
    clear()
    const currentVisit = visit
    state$.taskId = task.id
    if (!client.taskViewsAvailable || !client.transcriptWindowsAvailable) return

    function handleEvent(event: SequencedEvent) {
      if (visit !== currentVisit || event.sessionId !== task.id) return
      if (event.event.kind === 'taskViewSnapshot') {
        handoff?.stop()
        connection = { client, taskId: task.id, runtimeId: event.runtimeId }
        state$.permission = null
        state$.daemonRequest = null
        state$.userInput = null
        const request = ++snapshotGeneration
        let invalidated = false
        const nextHandoff = createRuntimeHandoff(task.id, event.runtimeId, {
          onEvent: (next) => {
            if (visit !== currentVisit || request !== snapshotGeneration || !state$.live) return
            const { transcript, result } = applyLiveTranscriptEvent(state$.live, next)
            state$.live = ref(transcript)
            if (result.permission !== undefined) state$.permission = result.permission
            if (result.daemonRequest !== undefined) state$.daemonRequest = result.daemonRequest
            if (result.userInput !== undefined) state$.userInput = result.userInput
            if (result.settledRequestId === state$.permission?.requestId) state$.permission = null
            if (result.settledRequestId === state$.daemonRequest?.requestId)
              state$.daemonRequest = null
            if (result.settledRequestId === state$.userInput?.requestId) state$.userInput = null
            if (result.error) state$.error = result.error
            if (result.settled || result.removeRuntime) onSettled()
          },
          onResnapshot: (reason) => {
            if (visit === currentVisit && request === snapshotGeneration) {
              invalidated = true
              state$.live = null
              state$.error = reason
            }
          },
        })
        handoff = nextHandoff
        void readSavedTranscript(client, task.id)
          .then((data) => {
            if (visit !== currentVisit || request !== snapshotGeneration || invalidated) return
            if (data.kind !== 'window')
              throw new Error('A bounded transcript is required for live output.')
            state$.live = ref(materializeLiveTranscript(task, data.window))
            state$.error = null
            nextHandoff.install(data.window.eventCursor)
          })
          .catch((cause) => {
            if (visit !== currentVisit || request !== snapshotGeneration) return
            nextHandoff.stop()
            state$.live = null
            state$.error = cause instanceof Error ? cause.message : 'Could not load live output.'
          })
        return
      }
      handoff?.accept(event)
    }

    observer = createTaskObserver(client, {
      onEvent: handleEvent,
      onRuntime: (runtimeId, supports) => {
        if (visit !== currentVisit) return
        if (connection?.runtimeId === runtimeId || !connection)
          state$.supportsUserInputActions = supports
      },
      onError: (error) => {
        if (visit === currentVisit) state$.error = error.message
      },
    })
    try {
      await observer.select(task.id)
    } catch (cause) {
      if (visit === currentVisit)
        state$.error = cause instanceof Error ? cause.message : 'Could not attach to the task.'
    }
  }

  return readonly(state$)
}
