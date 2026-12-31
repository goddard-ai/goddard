import { expect, test } from 'bun:test'
import type { SequencedEvent, WakuClient } from '@waku/client'
import { createTaskObserver, observeRetainedTask } from './task-observer'

test('switching tasks fences delayed setup and releases the old interest', async () => {
  const requests: Array<{ command: any; task: string; runtime?: string }> = []
  const listeners = new Map<string, (event: SequencedEvent) => void>()
  let finishFirst!: (value: unknown) => void
  const client = {
    connected: true,
    taskViewsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe: (task: string, _runtime: string, listener: (event: SequencedEvent) => void) => {
      listeners.set(task, listener)
      return () => {
        if (listeners.get(task) === listener) listeners.delete(task)
      }
    },
    request: (command: any, task: string, runtime?: string) => {
      requests.push({ command, task, runtime })
      if (command.type === 'attachSession')
        return Promise.resolve({ type: 'sessionRuntime', runtimeId: `runtime-${task}` })
      if (task === 'a' && command.detail)
        return new Promise((resolve) => {
          finishFirst = resolve
        })
      return Promise.resolve({ type: 'ack' })
    },
  } as unknown as WakuClient
  const seen: string[] = []
  const errors: Error[] = []
  const observer = createTaskObserver(client, {
    onEvent: (event) => seen.push(event.event.kind),
    onError: (error) => errors.push(error),
  })
  const first = observer.select('a')
  await Promise.resolve()
  const oldListener = listeners.get('a')!
  const second = observer.select('b')
  await expect(second).resolves.toBe('attached')
  finishFirst({ type: 'ack' })
  await expect(first).resolves.toBe('superseded')
  oldListener({
    sessionId: 'a',
    runtimeId: 'runtime-a',
    epoch: 'epoch',
    sequence: 1,
    event: { kind: 'textDelta', payload: 'old' },
  })
  listeners.get('b')!({
    sessionId: 'b',
    runtimeId: 'runtime-b',
    epoch: 'epoch',
    sequence: 2,
    event: { kind: 'taskViewSnapshot', payload: null },
  })
  expect(seen).toEqual(['taskViewSnapshot'])
  expect(
    requests
      .filter(({ command }) => command.type === 'setTaskView')
      .map(({ task, command }) => [task, command.detail, command.generation]),
  ).toEqual([
    ['a', true, 2],
    ['a', false, 3],
    ['b', true, 4],
  ])
  observer.stop()
  expect(listeners.size).toBe(0)
  expect(errors).toEqual([])
})

test('does not claim an attached view when the runtime retires during setup', async () => {
  let attaches = 0
  let released = false
  const client = {
    connected: true,
    taskViewsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe: () => () => {},
    request: async (command: any) => {
      if (command.type === 'attachSession')
        return { type: 'sessionRuntime', runtimeId: ++attaches === 1 ? 'runtime' : null }
      if (!command.detail) released = true
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const observer = createTaskObserver(client, { onEvent: () => {}, onError: () => {} })
  await expect(observer.select('task')).resolves.toBe('idle')
  expect(released).toBe(true)
  observer.stop()
})

test('requires runtime events and does not send task-view commands to older daemons', async () => {
  expect(() =>
    createTaskObserver({ runtimeEventsEnabled: false } as WakuClient, {
      onEvent: () => {},
      onError: () => {},
    }),
  ).toThrow('Runtime events')
  const client = { runtimeEventsEnabled: true, taskViewsAvailable: false } as WakuClient
  const observer = createTaskObserver(client, { onEvent: () => {}, onError: () => {} })
  await expect(observer.select('task')).resolves.toBe('unsupported')
  observer.stop()
})

test('unfiltered attachment subscribes and checks runtime ownership without task-view commands', async () => {
  const commands: string[] = []
  const delivered: string[] = []
  let listener!: (event: SequencedEvent) => void
  let released = false
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    subscribe(_task: string, _runtime: string, next: typeof listener) {
      listener = next
      return () => { released = true }
    },
    async request(command: { type: string }) {
      commands.push(command.type)
      return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
    },
  } as unknown as WakuClient
  const observer = createTaskObserver(client, {
    allowUnfiltered: true,
    onEvent: (event) => delivered.push(event.event.kind),
    onError: () => {},
  })
  expect(await observer.select('task')).toBe('attached')
  listener({ sessionId: 'task', runtimeId: 'runtime', epoch: 'e', sequence: 1, event: { kind: 'textDelta', payload: 'x' } })
  expect(delivered).toEqual(['textDelta'])
  observer.stop()
  expect(released).toBe(true)
  expect(commands).toEqual(['attachSession', 'attachSession'])
})

test('ignores a late attachment failure after the selection changes', async () => {
  let rejectAttach!: (error: Error) => void
  const client = {
    connected: true,
    taskViewsAvailable: true,
    runtimeEventsEnabled: true,
    request: () =>
      new Promise((_, reject) => {
        rejectAttach = reject
      }),
  } as unknown as WakuClient
  const observer = createTaskObserver(client, { onEvent: () => {}, onError: () => {} })
  const pending = observer.select('old')
  await observer.select(null)
  rejectAttach(new Error('old connection failed'))
  await expect(pending).resolves.toBe('superseded')
})

test('replacing an observer releases its interest and preserves generation ordering', async () => {
  const generations: Array<[boolean, number]> = []
  const client = {
    connected: true,
    taskViewsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe: () => () => {},
    request: async (command: any) => {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      generations.push([command.detail, command.generation])
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const options = { onEvent: () => {}, onError: () => {} }
  const first = createTaskObserver(client, options)
  await first.select('task')
  const second = createTaskObserver(client, options)
  await second.select('task')
  // A delayed recovery attempt from the previous owner cannot reclaim the view.
  expect(await first.select('task')).toBe('superseded')
  first.stop()
  expect(generations).toEqual([
    [true, 2],
    [false, 3],
    [true, 4],
  ])
  second.stop()
})

test('a retained task cannot displace interactive observation or release its successor', async () => {
  const views: Array<[string, boolean, number]> = []
  const listeners = new Map<string, (event: SequencedEvent) => void>()
  const client = {
    connected: true, runtimeEventsEnabled: true, taskViewsAvailable: true, transcriptWindowsAvailable: true,
    subscribe(id: string, _: string, listener: (event: SequencedEvent) => void) {
      listeners.set(id, listener)
      return () => listeners.delete(id)
    },
    async request(command: any, id: string) {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime-' + id }
      expect(command.payloads).toEqual({ kind: 'compact' })
      views.push([id, command.detail, command.generation])
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const active: string[] = []
  const foreground = createTaskObserver(client, {
    onEvent: event => active.push(event.sessionId),
    onError() {},
  })
  await foreground.select('a')
  expect(observeRetainedTask(client, 'a', () => {})).toBeUndefined()
  let changes = 0
  const recent = observeRetainedTask(client, 'b', () => changes++)!
  expect(await recent.ready).toBe('attached')
  const stale = listeners.get('b')!
  stale({sessionId: 'b'} as SequencedEvent)
  listeners.get('a')!({sessionId: 'a'} as SequencedEvent)
  expect(changes).toBe(1)
  expect(active).toEqual(['a'])
  await foreground.select('b')
  recent.stop()
  stale({sessionId: 'b'} as SequencedEvent)
  listeners.get('b')!({sessionId: 'b'} as SequencedEvent)
  expect(changes).toBe(1)
  expect(active).toEqual(['a', 'b'])
  expect(views).toEqual([['a', true, 2], ['b', true, 3], ['b', false, 4], ['a', false, 5], ['b', true, 6]])
  foreground.stop()
})

test('retained observation requires compact filtered events and a live connection', () => {
  const capabilities = { connected: true, runtimeEventsEnabled: true, taskViewsAvailable: true, transcriptWindowsAvailable: true }
  for (const field of Object.keys(capabilities)) {
    expect(observeRetainedTask({ ...capabilities, [field]: false } as unknown as WakuClient, 'b', () => {})).toBeUndefined()
  }
})
