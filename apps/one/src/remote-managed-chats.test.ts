import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import {
  observeRemoteChats,
  openRemoteChat,
  remoteChatIds,
  remoteManagedInspection,
  type RemoteChatHost,
} from './remote-managed-chats'
import { managedProject, counselReviewPrompt } from './managed-chats'
import { newTask } from './new-task'
import { remoteDateGroups } from './remote-date-groups'
import { remoteComposerActions } from './remote-composer'

const task = { ...newTask('private'), id: 'same', boss_managed: true, detail_loaded: false }
function daemon(name: string, counselEnabled = true) {
  const calls: Command[] = []
  let bossId = 'boss'
  let onOpen = () => {}
  let unsubscribed = 0
  const client = {
    connected: true,
    subscribeSettings() {
      return () => {
        unsubscribed++
      }
    },
    subscribeTaskState() {
      return () => {
        unsubscribed++
      }
    },
    subscribeConnectionState(fn: (state: string) => void) {
      fn('connected')
      return () => {
        unsubscribed++
      }
    },
    async request(command: Command) {
      calls.push(command)
      switch (command.type) {
        case 'getSettings':
          return {
            type: 'settings',
            settings: { boss_experiment_enabled: true, counsel_experiment_enabled: counselEnabled },
          }
        case 'boss': {
          const op = command.operation
          const counsel = { identity: null, sessionId: 'same' }
          if (op.type === 'view')
            return {
              type: 'boss',
              result: {
                type: 'state',
                state: { identity: { id: name, name }, sessionId: bossId, counsel },
              },
            }
          if (op.type === 'counsel' && op.action.type === 'view')
            return { type: 'boss', result: { type: 'counsel', state: counsel } }
          onOpen()
          return {
            type: 'boss',
            result: {
              type: 'session',
              session: task,
              project: { id: task.project_id, path: '/' + name },
            },
          }
        }
        case 'hydrateSession':
          return { type: 'session', session: task }
        case 'loadTaskState':
          return { type: 'taskState', projects: [] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: name }
        case 'workspace':
        case 'promptWithConfiguration':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  return {
    client,
    calls,
    identity: {},
    rotate(id: string) {
      bossId = id
    },
    onOpen(fn: () => void) {
      onOpen = fn
    },
    unsubscribed: () => unsubscribed,
  }
}

async function fixture(rotated?: Parameters<typeof observeRemoteChats>[2]) {
  const hosts = proxy<Record<string, { name: string; phase: string }>>({
    a: { name: 'Alpha', phase: 'connected' },
    b: { name: 'Beta', phase: 'connected' },
    c: { name: 'Parked', phase: 'offline' },
  })
  const daemons: Record<string, ReturnType<typeof daemon>> = {
    a: daemon('a'),
    b: daemon('b', false),
    c: daemon('c'),
  }
  const refreshes: string[] = []
  const remotes = {
    state: proxy({ hosts }),
    clientFor: (id: string) => daemons[id]?.client,
    identityFor: (id: string) => daemons[id]?.identity,
    async connect(id: string) {
      refreshes.push(id)
    },
  } as unknown as Parameters<typeof observeRemoteChats>[0]
  let rows: RemoteChatHost[] = []
  const stop = observeRemoteChats(
    remotes,
    (next) => {
      rows = next
    },
    rotated,
  )
  await Bun.sleep(0)
  return { remotes, hosts, daemons, refreshes, rows: () => rows, stop }
}

test('remote flags and identical chat IDs stay host-scoped without connecting offline hosts', async () => {
  const f = await fixture()
  try {
    expect(f.rows().map((host) => [host.name, host.rows.map((row) => row.role)])).toEqual([
      ['Alpha', ['boss', 'counsel']],
      ['Beta', ['boss']],
    ])
    expect(f.daemons.c!.calls).toEqual([])
    const groups = remoteDateGroups(
      ['a', 'b'].map((hostId) => ({
        target: {
          hostId,
          sessionId: task.id,
          identity: f.daemons[hostId]!.identity,
          projectId: task.project_id,
        },
        task: { ...task, pinned_at: 1 },
        status: null,
        hostName: hostId,
      })),
      Date.now(),
      4,
      null,
      false,
      remoteChatIds(f.rows()),
    )
    expect(groups.targets.size).toBe(2)
    expect(groups.merge('pinned', [], 'last_updated').map((row) => row.id)).toEqual([
      JSON.stringify(['b', 'same']),
    ])
    f.hosts.a!.name = 'Renamed'
    await Bun.sleep(0)
    expect(f.rows()[0]?.name).toBe('Renamed')
    f.hosts.a!.phase = 'offline'
    await Bun.sleep(0)
    expect(f.rows().map((host) => host.hostId)).toEqual(['b'])
    expect(f.daemons.a!.unsubscribed()).toBe(3)
    expect(f.refreshes).toEqual([])
  } finally {
    f.stop()
  }
})

test('repointing a remote during Open drops the response and disposes the old roster', async () => {
  const f = await fixture()
  try {
    const old = f.rows()[0]!
    const previous = f.daemons.a!
    previous.onOpen(() => {
      f.daemons.a = daemon('next')
      f.hosts.a!.name = 'Replacement'
    })
    expect(await openRemoteChat(f.remotes, old, 'counsel', task, () => true)).toBeUndefined()
    await Bun.sleep(0)
    expect(f.refreshes).toEqual([])
    expect(previous.unsubscribed()).toBe(3)
    expect(f.rows().find((host) => host.hostId === 'a')?.identity).toBe(f.daemons.a!.identity)
  } finally {
    f.stop()
  }
})

test('remote review uses the opening host private workspace and never posts to the other host', async () => {
  const f = await fixture()
  try {
    const [a, b] = f.rows()
    expect(await openRemoteChat(f.remotes, b!, 'counsel', task, () => true)).toBeUndefined()
    const target = await openRemoteChat(f.remotes, a!, 'counsel', task, () => true)
    expect(target?.hostId).toBe('a')
    expect(target?.identity).toBe(a!.identity)
    expect(f.refreshes).toEqual(['a'])
    const actions = remoteComposerActions(
      a!.client,
      () => true,
      async () => {},
      () => {},
      async () => [],
    )
    await actions.send(task, counselReviewPrompt, [], false, undefined, 'continue')
    expect(f.daemons.a!.calls).toContainEqual(
      expect.objectContaining({
        type: 'workspace',
        operation: expect.objectContaining({ cwd: '/a' }),
      }),
    )
    expect(f.daemons.a!.calls.at(-1)).toMatchObject({
      type: 'promptWithConfiguration',
      hidden: true,
      prompt: counselReviewPrompt,
    })
    expect(await managedProject(b!.client, task, () => true)).toBeUndefined()
    expect(f.daemons.b!.calls.some((c) => c.type === 'promptWithConfiguration')).toBe(false)
  } finally {
    f.stop()
  }
})

test('a remote reset reopens only the originating host and does not replay after replacement', async () => {
  const f = await fixture()
  try {
    const [a, b] = f.rows()
    const reset = { sessionId: 'boss', current: () => true }
    const target = await openRemoteChat(f.remotes, a!, 'boss', task, () => true, reset)
    expect(target?.hostId).toBe('a')
    expect(target?.sessionId).toBe(task.id)
    expect(f.refreshes).toEqual(['a'])
    const clear: Command = { type: 'boss', operation: { type: 'clear' } }
    expect(f.daemons.a!.calls).toContainEqual(clear)
    expect(f.daemons.b!.calls).not.toContainEqual(clear)
    f.daemons.b = daemon('replacement')
    expect(await openRemoteChat(f.remotes, b!, 'boss', task, () => true, reset)).toBeUndefined()
    expect(f.daemons.b.calls).toEqual([])
  } finally {
    f.stop()
  }
})

test('only the connected owner receives a Boss swap for identical remote session IDs', async () => {
  const swaps: string[][] = []
  const f = await fixture((host, from, to) => swaps.push([host.hostId, from, to]))
  try {
    f.daemons.b!.rotate('replacement')
    for (const host of f.rows()) host.chats.refresh()
    await Bun.sleep(0)
    expect(swaps).toEqual([['b', 'boss', 'replacement']])
    f.daemons.a!.rotate('late')
    f.rows()
      .find((host) => host.hostId === 'a')!
      .chats.refresh()
    f.hosts.a!.phase = 'offline'
    await Bun.sleep(0)
    expect(swaps).toHaveLength(1)
  } finally {
    f.stop()
  }
})

test('Counsel inspects ordinary archived sources on its own live host without restoring them', async () => {
  const f = await fixture()
  try {
    const host = f.rows().find(row => row.hostId === 'a')!
    const source = { ...newTask('repo'), id: 'report', archived_at: 123, metadata_revision: 9 }
    const catalog = { type: 'taskState', sessions: [source] }
    Object.assign(f.hosts.b!, { catalog })
    const inspect = () => remoteManagedInspection(f.remotes, host, source.id)
    expect(inspect()).toBeNull()
    Object.assign(f.hosts.a!, { catalog: { sessions: [source] } })
    expect(inspect()).toBeNull()
    Object.assign(f.hosts.a!, { catalog })
    const target = { hostId: 'a', identity: host.identity, projectId: 'repo', sessionId: 'report' }
    expect(inspect()).toEqual({ ...target, inspection: { at: 123, revision: 9 } })
    Object.assign(f.hosts.a!, { catalog: { ...catalog, sessions: [{ ...source, archived_at: null }] } })
    expect(inspect()).toEqual(target)
    f.hosts.a!.phase = 'offline'
    expect(inspect()).toBeNull()
    f.daemons.a = daemon('replacement')
    f.hosts.a!.phase = 'connected'
    expect(inspect()).toBeNull()
    expect(f.refreshes).toEqual([])
  } finally {
    f.stop()
  }
})

test('source inspection follows a rotated Boss chat without redirecting an archived employee', async () => {
  const f = await fixture()
  try {
    const host = f.rows().find(row => row.hostId === 'a')!
    const retired = { ...task, project_id: 'a', id: 'old', archived_at: 123 }
    const active = { ...task, project_id: 'a', id: 'boss' }
    const employee = { ...retired, project_id: 'repo', id: 'employee' }
    Object.assign(f.hosts.a!, { catalog: { type: 'taskState', sessions: [retired, active, employee] } })
    expect(remoteManagedInspection(f.remotes, host, 'old')?.sessionId).toBe('boss')
    expect(remoteManagedInspection(f.remotes, host, 'employee')).toMatchObject({
      sessionId: 'employee', inspection: { at: 123 },
    })
  } finally {
    f.stop()
  }
})
