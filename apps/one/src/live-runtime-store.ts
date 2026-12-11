import type { AgentSession, PendingPermission, PendingUserInput, SequencedEvent, WakuClient } from '@waku/client'
import { proxy, readonly, ref } from 'onyxia/valtio'
import { applyLiveTranscriptEvent, materializeLiveTranscript, type LiveTranscript } from './live-transcript'
import { createRuntimeHandoff } from './runtime-handoff'
import { readSavedTranscript } from './transcript-data'
import { createTaskObserver } from './task-observer'

type LiveState = {
  taskId: string | null
  live: LiveTranscript | null
  error: string | null
  permission: PendingPermission | null
  userInput: PendingUserInput | null
  open(client: WakuClient, task: AgentSession): Promise<void>
  clear(): void
}

/** Selected-task runtime state; snapshots and deltas are scoped to one visit. */
export function createLiveRuntimeStore(onSettled: () => void) {
  let visit = 0
  let snapshotGeneration = 0
  let observer: ReturnType<typeof createTaskObserver> | undefined
  let handoff: ReturnType<typeof createRuntimeHandoff> | undefined
  const state$ = proxy<LiveState>({ taskId: null, live: null, error: null, permission: null, userInput: null, open, clear })

  function clear() {
    visit++
    snapshotGeneration++
    handoff?.stop()
    handoff = undefined
    observer?.stop()
    observer = undefined
    state$.taskId = null
    state$.live = null
    state$.error = null
    state$.permission = null
    state$.userInput = null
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
        const request = ++snapshotGeneration
        let invalidated = false
        const nextHandoff = createRuntimeHandoff(task.id, event.runtimeId, {
          onEvent: (next) => {
            if (visit !== currentVisit || request !== snapshotGeneration || !state$.live) return
            const { transcript, result } = applyLiveTranscriptEvent(state$.live, next)
            state$.live = ref(transcript)
            if (result.permission !== undefined) state$.permission = result.permission
            if (result.userInput !== undefined) state$.userInput = result.userInput
            if (result.settledRequestId === state$.permission?.requestId) state$.permission = null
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
        void readSavedTranscript(client, task.id).then((data) => {
          if (visit !== currentVisit || request !== snapshotGeneration || invalidated) return
          if (data.kind !== 'window') throw new Error('A bounded transcript is required for live output.')
          state$.live = ref(materializeLiveTranscript(task, data.window))
          state$.error = null
          nextHandoff.install(data.window.eventCursor)
        }).catch((cause) => {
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
      onError: (error) => { if (visit === currentVisit) state$.error = error.message },
    })
    try {
      await observer.select(task.id)
    } catch (cause) {
      if (visit === currentVisit) state$.error = cause instanceof Error ? cause.message : 'Could not attach to the task.'
    }
  }

  return readonly(state$)
}
