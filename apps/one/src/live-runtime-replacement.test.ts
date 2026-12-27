import { expect, test } from 'bun:test'
import type { SequencedEvent, WakuClient } from '@waku/client'
import { readInputDraft, saveInputDraft, type InputDraft } from './input-draft'
import { bindAttention, createLiveRuntimeStore } from './live-runtime-store'
import { newTask, prepareNewTask } from './new-task'

async function until(check: () => boolean) {
  const deadline = Date.now() + 2000
  while (!check() && Date.now() < deadline) await Bun.sleep(5)
  expect(check()).toBe(true)
}

for (const taskViewsAvailable of [true, false]) {
  test(`a replacement retires old controls before reconnect (task views ${taskViewsAvailable})`, async () => {
    const { task } = prepareNewTask(newTask('project'), 'start')
    task.status = 'working'
    let runtime = 'old'
    let listener!: (event: SequencedEvent) => void
    let released = false
    const answers: string[] = []
    function question(send: typeof listener, id: string) {
      send({
        sessionId: task.id,
        runtimeId: id,
        epoch: 'epoch',
        sequence: 2,
        event: {
          kind: 'userInputRequested',
          payload: {
            requestId: 'agent-ask-reused',
            questions: [{ id: 'q', question: id }],
          },
        },
      })
    }
    const client = {
      connected: true,
      taskViewsAvailable,
      runtimeEventsEnabled: true,
      transcriptWindowsAvailable: true,
      subscribe(_task: string, id: string, next: typeof listener) {
        listener = next
        return () => {
          if (id === 'old') released = true
        }
      },
      async request(command: { type: string; detail?: boolean }, _task: string, id: string) {
        if (command.type === 'attachSession')
          return { type: 'sessionRuntime', runtimeId: runtime, supportsSteer: true }
        if (command.type === 'setTaskView') {
          if (command.detail)
            listener({
              sessionId: task.id,
              runtimeId: id,
              epoch: 'epoch',
              sequence: 1,
              event: { kind: 'taskViewSnapshot', payload: { session: task, detail: true } },
            })
          return { type: 'ack' }
        }
        if (command.type === 'respondUserInput') {
          answers.push(id)
          return { type: 'ack' }
        }
        if (command.type !== 'readTranscriptWindow') throw new Error(command.type)
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: task.id,
            revision: 1,
            entries: [],
            entryCount: 0,
            messageBase: 0,
            messageCount: 0,
            hasMoreBefore: false,
            hasMoreAfter: false,
            turns: task.turns,
            queuedMessages: [],
            sessionHeader: task,
            eventCursor: { runtime_id: runtime, epoch: 'epoch', sequence: 1 },
          },
        }
      },
    } as unknown as WakuClient
    const live = createLiveRuntimeStore(() => {}, 5)
    try {
      await live.open(client, task)
      await until(() => !!live.live)
      const oldListener = listener
      question(oldListener, 'old')
      expect(live.userInput?.questions[0]?.question).toBe('old')
      const old = bindAttention(live, () => true)
      const drafts = new Map<string, InputDraft>()
      saveInputDraft(drafts, 'key', {
        owner: live.userInput!,
        index: 0,
        selections: {},
        custom: { q: 'old answer' },
      })
      runtime = 'new'
      await until(() => !!live.error)
      expect(released).toBe(true)
      expect(live.runtimeId).toBeNull()
      expect(live.supportsSteer).toBe(false)
      expect(readInputDraft(drafts, 'key')).toBeUndefined()
      question(oldListener, 'old')
      expect(live.userInput).toBeNull()
      await expect(old.respondUserInput('agent-ask-reused', [])).rejects.toThrow('no longer active')
      await until(() => live.runtimeId === 'new' && !!live.live)
      question(listener, 'new')
      expect(live.userInput?.questions[0]?.question).toBe('new')
      await expect(old.respondUserInput('agent-ask-reused', [])).rejects.toThrow('no longer active')
      expect(answers).toEqual([])
      expect(live.supportsSteer).toBe(true)
      expect(live.error).toBeNull()
    } finally {
      live.clear()
    }
  })
}

for (const taskViewsAvailable of [true, false]) {
  test(`failed setup clears provisional actions and retries without losing an answer (task views ${taskViewsAvailable})`, async () => {
    const { task } = prepareNewTask(newTask('project'), 'start')
    task.status = 'working'
    const confirmation = Promise.withResolvers<void>()
    let reads = 0
    let attaches = 0
    let subscriptions = 0
    let releases = 0
    let send!: (event: SequencedEvent) => void
    const event = (sequence: number, event: SequencedEvent['event']): SequencedEvent => ({
      runtimeId: 'same',
      sessionId: task.id,
      epoch: 'epoch',
      sequence,
      event,
    })
    const snapshot = event(1, {
      kind: 'taskViewSnapshot',
      payload: { session: task, detail: true },
    })
    const question = event(2, {
      kind: 'userInputRequested',
      payload: {
        requestId: 'agent-ask-one',
        questions: [{ id: 'q', question: 'Continue?' }],
      },
    })
    const client = {
      connected: true,
      taskViewsAvailable,
      runtimeEventsEnabled: true,
      transcriptWindowsAvailable: true,
      subscribe(_task: string, _runtime: string, next: typeof send) {
        subscriptions++
        send = next
        return () => {
          releases++
        }
      },
      async request(command: { type: string; detail?: boolean }) {
        if (command.type === 'attachSession') {
          attaches++
          if (!taskViewsAvailable && attaches === 2) await confirmation.promise
          return { type: 'sessionRuntime', runtimeId: 'same', supportsSteer: true }
        }
        if (command.type === 'setTaskView') {
          if (command.detail) {
            send(snapshot)
            if (subscriptions === 1) await confirmation.promise
          }
          return { type: 'ack' }
        }
        if (command.type !== 'readTranscriptWindow') throw new Error(command.type)
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: task.id,
            revision: ++reads,
            entries: [],
            entryCount: 0,
            messageBase: 0,
            messageCount: 0,
            hasMoreBefore: false,
            hasMoreAfter: false,
            turns: task.turns,
            queuedMessages: [],
            sessionHeader: task,
            eventCursor: { runtime_id: 'same', epoch: 'epoch', sequence: 1 },
          },
        }
      },
    } as unknown as WakuClient
    const live = createLiveRuntimeStore(() => {})
    try {
      const opening = live.open(client, task)
      await until(() => !!live.live)
      const stale = send
      stale(question)
      expect(live.userInput?.requestId).toBe('agent-ask-one')
      const bound = bindAttention(live, () => true)
      const drafts = new Map<string, InputDraft>()
      saveInputDraft(drafts, 'key', {
        owner: live.userInput!,
        index: 0,
        selections: {},
        custom: { q: 'unfinished' },
      })
      confirmation.reject(new Error('setup failed'))
      await opening
      expect(live.error).toBe('setup failed')
      expect(releases).toBe(1)
      expect(live.runtimeId).toBeNull()
      expect(live.live).toBeNull()
      expect(live.supportsSteer).toBe(false)
      stale(snapshot)
      stale(question)
      expect(live.userInput).toBeNull()
      expect(readInputDraft(drafts, 'key')?.custom.q).toBe('unfinished')
      await until(() => live.live?.window.revision === 2)
      send(question)
      expect(live.userInput?.requestId).toBe('agent-ask-one')
      expect(live.error).toBeNull()
      await expect(bound.respondUserInput('agent-ask-one', [])).rejects.toThrow('no longer active')
      expect(subscriptions).toBe(2)
    } finally {
      live.clear()
    }
  })
}
