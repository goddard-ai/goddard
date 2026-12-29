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
  function displayPermission() {
    Object.assign(selection.live, {
      runtimeId: 'runtime',
      permission: { requestId: 'request', title: 'Permission', detail: '', options: [] },
      async respondPermission(_id: string, option: string) {
        answers.push(option)
      },
    })
  }
  await selection.select(first)
  displayPermission()
  const old = selection.attention('a', 'same', 'runtime')!
  expect(selection.answersFor(first.identity)).toBe(old.drafts)
  expect(selection.answersFor({})).not.toBe(old.drafts)
  old.drafts.set('question', {
    owner: { requestId: 'question' },
    index: 0, custom: { text: 'first' }, selections: {},
  })
  await selection.select({ ...first, hostId: 'b', identity: {} })
  displayPermission()
  const current = selection.attention('b', 'same', 'runtime')!
  expect(current.drafts.size).toBe(0)
  await expect(old.respondPermission('request', 'allow')).rejects.toThrow('no longer active')
  await current.respondPermission('request', 'deny')
  expect(answers).toEqual(['deny'])
  await selection.select(first)
  displayPermission()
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

test('remote message visits survive transport loss and ignore the dropped connection’s reply', async () => {
  const hosts = proxy({ online: true })
  const delayed = Promise.withResolvers<void>()
  const reads: string[] = []
  function transport(name: string) {
    return {
      connected: true,
      transcriptWindowsAvailable: true,
      runtimeEventsEnabled: true,
      subscribe: () => () => {},
      async request(command: any) {
        if (command.type !== 'readTranscriptWindow') return { type: 'ack' }
        const target = command.request.target
        const entries = []
        if (target.kind === 'around') {
          reads.push(name + '/' + target.entryId)
          if (name === 'first') await delayed.promise
          entries.push({ data: { kind: 'message', message: { id: target.entryId, content: name } } })
        }
        return { type: 'transcriptWindow', window: { sessionId: 'same', entries } }
      },
    } as unknown as WakuClient
  }
  let client = transport('first')
  const selection = createRemoteTaskSelection(
    hosts,
    async () => ({ client }),
    () => ({ client: hosts.online ? client : null, task: { id: 'same', status: 'idle' } }),
  )
  const target = { hostId: 'east', identity: {}, sessionId: 'same', projectId: 'repo' }
  function reconnect(name: string) {
    hosts.online = false
    client = transport(name)
    hosts.online = true
  }
  try {
    await selection.select(target, 'linked')
    const visit = selection.state.landing!.visit
    const stale = selection.captureVisit('east', 'same', client)
    reconnect('second')
    await Bun.sleep(0)
    delayed.resolve()
    await Bun.sleep(0)
    expect(selection.state.landing?.visit).toBe(visit)
    const saved = selection.landingTranscript.data
    expect(saved?.kind === 'window' && saved.window.entries[0]?.data).toMatchObject({
      message: { id: 'linked', content: 'second' },
    })
    selection.reveal('obsolete', stale)
    selection.reveal({ entryId: 'match' }, selection.captureVisit('east', 'same', client))
    selection.consumeLanding(visit)
    reconnect('third')
    expect(selection.landingTranscript.targetMessage).toBe('match')
    selection.consumeLanding(selection.state.landing!.visit)
    reconnect('fourth')
    expect(selection.landingTranscript.targetMessage).toBeNull()
    expect(reads).toEqual(['first/linked', 'second/linked', 'second/match', 'third/match'])
  } finally {
    selection.dispose()
  }
})
