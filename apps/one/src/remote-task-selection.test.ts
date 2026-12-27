import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { createRemoteTaskSelection } from './remote-task-selection'

test('a remote open cannot publish a task after the caller has moved on', async () => {
  const client = { connected: true } as WakuClient
  const connection = Promise.withResolvers<{ client: WakuClient }>()
  const selection = createRemoteTaskSelection(
    proxy({}),
    () => connection.promise,
    () => ({ client, task: { status: 'idle' } }),
  )
  let current = true
  try {
    const pending = selection.select(
      { hostId: 'remote', identity: {}, projectId: 'project', sessionId: 'task' },
      'message',
      () => current,
    )
    current = false
    connection.resolve({ client })
    expect(await pending).toBe(false)
    expect(selection.state).toMatchObject({ sessionId: null, landing: null, connecting: false })
  } finally {
    selection.dispose()
  }
})

test('live interest follows the selected transport even when task IDs match', async () => {
  const hosts = proxy({ online: true })
  const watching = new Set<string>()
  function clientFor(host: string) {
    return {
      connected: true,
      taskViewsAvailable: true,
      transcriptWindowsAvailable: true,
      runtimeEventsEnabled: true,
      subscribe() {
        watching.add(host)
        return () => watching.delete(host)
      },
      async request(command: { type: string }) {
        if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: host }
        if (command.type === 'readTranscriptWindow')
          return { type: 'transcriptWindow', window: { sessionId: 'same', entries: [] } }
        return { type: 'ack' }
      },
    } as unknown as WakuClient
  }
  const clients = new Map(['a', 'b'].map((id) => [id, clientFor(id)]))
  const selection = createRemoteTaskSelection(
    hosts,
    async ({ hostId }) => ({ client: clients.get(hostId)! }),
    ({ hostId }) => ({
      client: hosts.online ? clients.get(hostId)! : null,
      task: { id: 'same', status: 'working' },
    }),
  )
  for (const hostId of ['a', 'b']) {
    await selection.select({ hostId, identity: {}, projectId: 'project', sessionId: 'same' })
    expect([...watching]).toEqual([hostId])
  }
  hosts.online = false
  expect(watching.size).toBe(0)
  expect(selection.live.taskId).toBeNull()
  hosts.online = true
  await Promise.resolve()
  expect([...watching]).toEqual(['b'])
  selection.dispose()
  expect(watching.size).toBe(0)
})

test('remote answer drafts and stale response callbacks cannot cross hosts with matching IDs', async () => {
  const clients = new Map(
    ['a', 'b'].map((id) => [
      id,
      {
        connected: true,
        request: async () => ({ type: 'session', session: { id: 'same' } }),
      } as unknown as WakuClient,
    ]),
  )
  const selection = createRemoteTaskSelection(
    proxy({}),
    async ({ hostId }) => ({ client: clients.get(hostId)! }),
    ({ hostId }) => ({ client: clients.get(hostId)!, task: { status: 'waiting' } }),
  )
  const first = { hostId: 'a', identity: {}, projectId: 'project', sessionId: 'same' }
  const answers: string[] = []
  selection.live.respondPermission = async (_id, option) => {
    answers.push(option)
  }
  await selection.select(first)
  selection.live.runtimeId = 'runtime'
  selection.live.permission = { requestId: 'request', title: 'Permission', detail: '', options: [] }
  const old = selection.attention('a', 'same', 'runtime')!
  old.drafts.set('question', { index: 0, custom: { text: 'first' }, selections: {} })
  await selection.select({ ...first, hostId: 'b', identity: {} })
  selection.live.runtimeId = 'runtime'
  selection.live.permission = { requestId: 'request', title: 'Permission', detail: '', options: [] }
  const current = selection.attention('b', 'same', 'runtime')!
  expect(current.drafts.size).toBe(0)
  await expect(old.respondPermission('request', 'allow')).rejects.toThrow('no longer active')
  await current.respondPermission('request', 'deny')
  expect(answers).toEqual(['deny'])
  await selection.select(first)
  selection.live.runtimeId = 'runtime'
  selection.live.permission = { requestId: 'request', title: 'Permission', detail: '', options: [] }
  expect(selection.attention('a', 'same', 'runtime')!.drafts.get('question')?.custom.text).toBe(
    'first',
  )
  await expect(old.dismissUserInput('question')).rejects.toThrow('no longer active')
  selection.dispose()
})

test('remote reading positions survive leaving the transcript and stay scoped to the host identity', () => {
  const selection = createRemoteTaskSelection(
    proxy({}),
    async () => {
      throw new Error('unexpected connection')
    },
    () => null,
  )
  const host = {}
  const anchor = { kind: 'row' as const, key: 'message-1', viewOffset: -12, revision: 7 }
  selection.savePosition(host, 'same', anchor)
  selection.clear()
  expect(selection.position(host, 'same')).toEqual(anchor)
  expect(selection.position({}, 'same')).toBeUndefined()
  for (let n = 0; n < 7; n++) selection.savePosition(host, String(n), { kind: 'tail' })
  selection.savePosition(host, 'same', { kind: 'tail' })
  selection.savePosition(host, 'new', anchor)
  expect(selection.position(host, 'same')).toEqual({ kind: 'tail' })
  expect(selection.position(host, '0')).toBeUndefined()
  selection.dispose()
})

test('returning to the same transport and task never revives an earlier composer visit', async () => {
  const client = {
    request: async () => ({ type: 'session', session: { id: 'same' } }),
  } as unknown as WakuClient
  const selection = createRemoteTaskSelection(
    proxy({}),
    async () => ({ client }),
    () => ({ client, task: { status: 'idle' } }),
  )
  const target = { hostId: 'host', identity: {}, projectId: 'project', sessionId: 'same' }
  await selection.select(target)
  const original = selection.captureVisit('host', 'same', client)
  expect(original()).toBe(true)
  selection.clear()
  await selection.select(target)
  expect(original()).toBe(false)
  expect(selection.captureVisit('host', 'same', client)()).toBe(true)
  selection.dispose()
})

test('palette message landings belong to one successful selection and cannot clear newer requests', async () => {
  const client = {
    request: async () => ({ type: 'session', session: { id: 'task' } }),
  } as unknown as WakuClient
  const selection = createRemoteTaskSelection(
    proxy({}),
    async () => ({ client }),
    () => ({ client, task: { status: 'idle' } }),
  )
  const target = { hostId: 'host', sessionId: 'task', projectId: 'project', identity: {} }
  await selection.select(target, 'older')
  const first = selection.state.landing!.visit
  await selection.select(target, 'newer')
  selection.consumeLanding(first)
  expect(selection.state.landing?.messageId).toBe('newer')
  selection.consumeLanding(selection.state.landing!.visit)
  expect(selection.state.landing).toBeNull()
  await selection.select(target, 'another')
  selection.clear()
  expect(selection.state.landing).toBeNull()
  selection.dispose()
})
