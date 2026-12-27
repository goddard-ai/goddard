import { expect, test } from 'bun:test'
import type { SequencedEvent, WakuClient } from '@waku/client'
import { createLiveRuntimeStore } from './live-runtime-store'
import { newTask, prepareNewTask } from './new-task'

test('a cursorless view refreshes overlapping output once and keeps the pending decision', async () => {
  const { task, turnId } = prepareNewTask(newTask('project'), 'start')
  task.status = 'working'
  let listener!: (event: SequencedEvent) => void
  const secondRead = Promise.withResolvers<void>()
  const responses: string[] = []
  let reads = 0
  let sequence = 0
  function emit(event: SequencedEvent['event']) {
    listener({
      sessionId: task.id,
      runtimeId: 'runtime',
      epoch: 'epoch',
      sequence: ++sequence,
      event,
    })
  }
  const client = {
    connected: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe(_task: string, _runtime: string, next: typeof listener) {
      listener = next
      return () => {}
    },
    async request(command: { type: string; detail?: boolean; requestId?: string }) {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'setTaskView') {
        if (command.detail)
          emit({ kind: 'taskViewSnapshot', payload: { session: task, detail: true } })
        return { type: 'ack' }
      }
      if (command.type === 'respond') {
        responses.push(command.requestId ?? '')
        return { type: 'ack' }
      }
      if (command.type !== 'readTranscriptWindow') throw new Error(command.type)
      if (++reads === 1) {
        emit({ kind: 'textDelta', payload: 'hello' })
        emit({ kind: 'permission', payload: { requestId: 'approve' } })
      }
      if (reads === 2) await secondRead.promise
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: task.id,
          revision: reads,
          entryCount: 1,
          messageBase: 0,
          messageCount: 1,
          entries: [
            {
              seq: 1,
              afterMessage: 0,
              turnId,
              data: {
                kind: 'message',
                payloads: [],
                message: {
                  id: 'reply',
                  role: 'assistant',
                  content: 'hello',
                  turn_id: turnId,
                  streaming: true,
                },
              },
            },
          ],
          queuedMessages: [],
          turns: task.turns,
          sessionHeader: task,
        },
      }
    },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  try {
    await live.open(client, task)
    const deadline = Date.now() + 1000
    while (reads < 2 && !live.error && Date.now() < deadline) await Bun.sleep(5)
    expect(live.error).toBeNull()
    expect(live.permission?.requestId).toBe('approve')
    expect(reads).toBe(2)
    await live.respondPermission('approve', 'deny')
    expect(responses).toEqual(['approve'])
    secondRead.resolve()
    while (live.live?.window.revision !== 2 && Date.now() < deadline) await Bun.sleep(5)
    expect(live.live?.window.revision).toBe(2)
    expect(live.permission).toBeNull()
    expect(live.permissionRevision).toBe(1)
    emit({ kind: 'textDelta', payload: ' world' })
    expect(live.live?.session.messages[0]?.content).toBe('hello world')
  } finally {
    live.clear()
    secondRead.resolve()
  }
})

test('restored process output survives a newer transcript cursor exactly once and retires on navigation', async () => {
  const { task } = prepareNewTask(newTask('project'), 'start')
  task.status = 'working'
  let listener!: (event: SequencedEvent) => void
  const key = { kind: 'process', providerId: 'job' }
  function emit(sequence: number, kind: string, payload: SequencedEvent['event']['payload']) {
    listener({
      sessionId: task.id,
      runtimeId: 'runtime',
      epoch: 'epoch',
      sequence,
      event: { kind, payload },
    })
  }
  const client = {
    connected: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe(_task: string, _runtime: string, next: typeof listener) {
      listener = next
      return () => {}
    },
    async request(command: { type: string; detail?: boolean }) {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'setTaskView') {
        if (command.detail) {
          emit(1, 'taskViewSnapshot', { detail: true })
          emit(2, 'backgroundWork', {
            type: 'upsert',
            key,
            title: 'build',
            output: 'old',
            background: true,
            canStop: true,
            controlId: 'ctl',
            status: 'running',
            startedAtMs: 1,
            updatedAtMs: 2,
            outputTruncated: false,
          })
          emit(3, 'backgroundWork', { type: 'outputDelta', key, delta: ' new' })
          emit(3, 'backgroundWork', { type: 'outputDelta', key, delta: ' new' })
          emit(4, 'backgroundWork', { type: 'stopRequested', ...key })
        }
        return { type: 'ack' }
      }
      if (command.type !== 'readTranscriptWindow') throw new Error(command.type)
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: task.id,
          revision: 1,
          entryCount: 0,
          messageBase: 0,
          messageCount: 0,
          entries: [],
          queuedMessages: [],
          turns: task.turns,
          sessionHeader: task,
          eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 4 },
        },
      }
    },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  try {
    await live.open(client, task)
    expect(live.error).toBeNull()
    const registry = live.work!
    expect(registry.getSnapshot()[0]).toMatchObject({ status: 'stopping', output: 'old new' })
    live.clear()
    expect(live.work).toBeNull()
    expect(registry.getSnapshot()[0]?.status).toBe('lost')
  } finally {
    live.clear()
  }
})

test('reopening a task mid-command links the saved row and applies live command completion', async () => {
  const { task, turnId } = prepareNewTask(newTask('project', 'amp'), 'start')
  task.status = 'working'
  let listener!: (event: SequencedEvent) => void
  function emit(sequence: number, kind: string, payload: SequencedEvent['event']['payload']) {
    listener({
      sessionId: task.id,
      runtimeId: 'runtime',
      epoch: 'epoch',
      sequence,
      event: { kind, payload },
    })
  }
  const command = {
    id: 'row',
    source_id: 'build',
    kind: 'command',
    title: 'Build',
    display_target: 'bun run build',
    detail: null,
    complete: false,
    failed: false,
  }
  const client = {
    connected: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe(_task: string, _runtime: string, next: typeof listener) {
      listener = next
      return () => {}
    },
    async request(request: { type: string; detail?: boolean }) {
      if (request.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (request.type === 'setTaskView') {
        if (request.detail) emit(1, 'taskViewSnapshot', { detail: true })
        return { type: 'ack' }
      }
      if (request.type !== 'readTranscriptWindow') throw new Error(request.type)
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: task.id,
          revision: 1,
          messageBase: 0,
          messageCount: 0,
          entryCount: 1,
          entries: [
            {
              seq: 1,
              afterMessage: 0,
              turnId,
              data: { kind: 'activity', activity: command, payloads: [] },
            },
          ],
          turns: task.turns,
          sessionHeader: task,
          queuedMessages: [],
          eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 1 },
        },
      }
    },
  } as unknown as WakuClient
  let settles = 0
  const live = createLiveRuntimeStore(() => settles++)
  try {
    // A parked snapshot may still include the last incomplete command row.
    task.status = 'background'
    await live.open(client, task)
    expect(live.live?.session.status).toBe('background')
    expect(live.work?.forActivity('build')).toBeUndefined()
    task.status = 'working'
    await live.open(client, task)
    expect(live.error).toBeNull()
    expect(live.work?.forActivity('build')).toMatchObject({
      command: 'bun run build',
      status: 'running',
    })
    emit(2, 'richActivity', { ...command, id: 'update', complete: true })
    expect(live.work?.forActivity('build')).toBeUndefined()
    emit(3, 'activity', { kind: 'command', id: 'another', title: 'Test', complete: false })
    expect(live.work?.forActivity('another')?.title).toBe('Test')
    const key = { kind: 'process', providerId: 'job' }
    emit(4, 'backgroundWork', {
      type: 'upsert',
      key,
      title: 'Monitor',
      output: '',
      background: true,
      canStop: true,
      controlId: 'ctl',
      status: 'running',
      startedAtMs: 1,
      updatedAtMs: 2,
      outputTruncated: false,
    })
    emit(5, 'turnParked', null)
    expect(live.live?.session.status).toBe('background')
    expect(settles).toBe(0)
    expect(live.work?.forActivity('another')).toBeUndefined()
    expect(live.work?.getSnapshot()).toMatchObject([{ key, status: 'running' }])
    emit(6, 'turnStarted', null)
    emit(7, 'textDelta', 'Resumed')
    expect(live.live?.session.messages.at(-1)).toMatchObject({ turn_id: turnId, content: 'Resumed' })
    emit(8, 'activity', { kind: 'command', id: 'final', title: 'Final', complete: false })
    expect(live.work?.forActivity('final')?.title).toBe('Final')
    emit(9, 'turnFinished', { success: true })
    expect(settles).toBe(1)
    expect(live.work?.forActivity('final')).toBeUndefined()
    emit(10, 'activity', { kind: 'command', id: 'late', title: 'Late', complete: false })
    expect(live.work?.getSnapshot()).toMatchObject([{ key, status: 'running' }])
  } finally {
    live.clear()
  }
})
