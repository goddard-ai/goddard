import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import {
  createRemoteDaemons,
  remoteRetryDelay,
  RemoteTransportCleanupError,
  type RemoteLinkFactory,
} from './remote-daemons'
import { readRemoteHosts, type RemoteHost } from './remote-host-records'

const id = '00000000-0000-0000-0000-000000000001'
const host = (address: string): RemoteHost => ({
  id,
  name: 'Remote',
  transport: { kind: 'direct', address, token: 'secret' },
})
const catalog = (name: string) =>
  ({ type: 'taskState', projects: [{ id: name }], sessions: [] }) as unknown as Extract<
    ResponsePayload,
    { type: 'taskState' }
  >
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

test('reads existing direct and SSH host records without accepting invalid destinations', () => {
  const records = readRemoteHosts({
    remote_hosts: [
      { id, name: 'Direct', address: ' host:34123 ', token: 'secret' },
      {
        id: '00000000-0000-0000-0000-000000000002',
        name: 'SSH',
        ssh_destination: ' user@server ',
        address: '',
        token: '',
      },
      {
        id: '00000000-0000-0000-0000-000000000003',
        name: 'Bad',
        ssh_destination: '-oProxyCommand=bad',
      },
      { id, name: 'Duplicate', address: 'other', token: 'other' },
    ],
  })
  expect(records).toEqual([
    { id, name: 'Direct', transport: { kind: 'direct', address: 'host:34123', token: 'secret' } },
    {
      id: '00000000-0000-0000-0000-000000000002',
      name: 'SSH',
      transport: { kind: 'ssh', destination: 'user@server' },
    },
  ])
})

test('repointing a host fences a late connection and closes its old link', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  const finishClose = deferred<void>()
  let closed = 0
  let opened = 0
  const oldLink = {
    client: {} as WakuClient,
    close: async () => {
      closed++
      await finishClose.promise
    },
    load: async () => catalog('old'),
    subscribe: () => () => {},
  }
  const newLink = {
    client: {} as WakuClient,
    close: () => {},
    load: async () => catalog('new'),
    subscribe: () => () => {},
  }
  const store = createRemoteDaemons(async (record) => {
    opened++
    return record.transport.kind === 'direct' && record.transport.address === 'old'
      ? pending.promise
      : newLink
  })
  store.setHosts([host('old')])
  const old = store.connect(id)
  await Promise.resolve()
  store.setHosts([host('new')])
  const replacement = store.connect(id)
  pending.resolve(oldLink)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(opened).toBe(1)
  finishClose.resolve()
  await old
  await replacement
  expect(closed).toBe(1)
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('new')
  expect(store.clientFor(id)).toBe(newLink.client)
  store.stop()
})

test('failed cleanup prevents a replacement from reusing the host transport', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  let opened = 0
  const store = createRemoteDaemons(async () => {
    opened++
    return pending.promise
  })
  store.setHosts([host('old')])
  const old = store.connect(id).catch(() => {})
  await Promise.resolve()
  store.setHosts([host('new')])
  const replacement = store.connect(id)
  pending.resolve({
    client: {} as WakuClient,
    close: async () => {
      throw new Error('sensitive output')
    },
    load: async () => catalog('old'),
    subscribe: () => () => {},
  })
  await old
  await replacement
  expect(opened).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('error')
  expect(JSON.stringify(store.state)).not.toContain('sensitive output')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
})

test('coalesces catalog changes and retains the last catalog when disconnected', async () => {
  const waiting = deferred<ReturnType<typeof catalog>>()
  let change!: () => void
  let disconnect!: () => void
  let loads = 0
  const link = {
    client: {} as WakuClient,
    close: () => {},
    load: async () =>
      ++loads === 1 ? catalog('first') : loads === 2 ? waiting.promise : catalog('latest'),
    subscribe: (onChange: () => void, onDisconnect: () => void) => {
      change = onChange
      disconnect = onDisconnect
      return () => {}
    },
  }
  const store = createRemoteDaemons(async () => link)
  store.setHosts([host('remote')])
  await store.connect(id)
  change()
  change()
  expect(loads).toBe(2)
  waiting.resolve(catalog('intermediate'))
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(loads).toBe(3)
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('latest')
  disconnect()
  expect(store.state.hosts[id]?.phase).toBe('offline')
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('latest')
  expect(store.clientFor(id)).toBeNull()
  store.stop()
})

test('a late catalog event from a disconnected link cannot stall or reload its replacement', async () => {
  const links: Array<{ change: () => void; disconnect: () => void }> = []
  const loads: number[] = []
  const store = createRemoteDaemons(async () => {
    const index = links.length
    return {
      client: {} as WakuClient,
      close: () => {},
      load: async () => {
        loads.push(index)
        return catalog('project-' + index)
      },
      subscribe(change, disconnect) {
        links.push({ change, disconnect })
        return () => {}
      },
    }
  })
  store.setHosts([host('remote')])
  await store.connect(id)
  const retired = links[0]!
  retired.disconnect()
  retired.change()
  await store.connect(id)
  expect(store.state.hosts[id]?.phase).toBe('connected')
  expect(store.state.hosts[id]?.catalog?.projects[0]?.id).toBe('project-1')
  retired.change()
  await store.connect(id)
  expect(loads).toEqual([0, 1, 1])
  await store.stop()
})

test('connection errors do not expose credentials and automatic attempts stay noninteractive', async () => {
  const modes: boolean[] = []
  const store = createRemoteDaemons(async (_host, interactive) => {
    modes.push(interactive)
    throw new Error('secret')
  })
  store.setHosts([host('remote')])
  await store.connect(id)
  expect(modes).toEqual([false])
  expect(store.state.hosts[id]?.error).toBe('Could not connect to the remote host.')
  expect(JSON.stringify(store.state)).not.toContain('secret')
  store.stop()
})

test('an unconfirmed transport cleanup blocks a new connection on the same host', async () => {
  let attempts = 0
  const store = createRemoteDaemons(async () => {
    attempts++
    throw new RemoteTransportCleanupError('private')
  })
  store.setHosts([host('remote')])
  await store.connect(id)
  await store.connect(id)
  expect(attempts).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('error')
  expect(JSON.stringify(store.state)).not.toContain('private')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
})

test('stopping while a connection is pending closes the late link', async () => {
  const pending = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  let closed = 0
  const store = createRemoteDaemons(() => pending.promise)
  store.setHosts([host('remote')])
  const connecting = store.connect(id)
  await Promise.resolve()
  const stopping = store.stop()
  pending.resolve({
    client: {} as WakuClient,
    close: () => {
      closed++
    },
    load: async () => catalog('late'),
    subscribe: () => () => {},
  })
  await connecting
  await stopping
  expect(closed).toBe(1)
  expect(store.state.hosts[id]?.phase).toBe('offline')
  expect(store.state.hosts[id]?.catalog).toBeNull()
})

test('every shutdown caller waits for the same remote cleanup result', async () => {
  let finish!: () => void
  const cleanup = new Promise<void>((resolve) => {
    finish = resolve
  })
  const store = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    close: () => cleanup,
    load: async () => catalog('remote'),
    subscribe: () => () => {},
  }))
  store.setHosts([host('remote')])
  await store.connect(id)
  const first = store.stop()
  let secondFinished = false
  const second = store.stop().then(() => {
    secondFinished = true
  })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(secondFinished).toBe(false)
  finish()
  await Promise.all([first, second])
  expect(secondFinished).toBe(true)
})

test('shutdown waits for every host even when another host fails to close', async () => {
  const cleanup = deferred<void>()
  const store = createRemoteDaemons(async (remote) => ({
    client: {} as WakuClient,
    close: () => (remote.id === id ? Promise.reject(new Error('private')) : cleanup.promise),
    load: async () => catalog('remote'),
    subscribe: () => () => {},
  }))
  const other = '00000000-0000-0000-0000-000000000002'
  store.setHosts([host('one'), { ...host('two'), id: other }])
  await Promise.all([store.connect(id), store.connect(other)])
  let settled = false
  const first = store.stop().catch((error: Error) => {
    settled = true
    return error.message
  })
  const second = store.stop().catch((error: Error) => error.message)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(settled).toBe(false)
  cleanup.resolve()
  expect(await first).toBe('Could not close a remote connection.')
  expect(await second).toBe('Could not close a remote connection.')
})

test('a disconnect observed during subscription retires the link and listener', async () => {
  let closed = 0
  let unsubscribed = 0
  let loaded = 0
  const store = createRemoteDaemons(async () => ({
    client: {} as WakuClient,
    close: () => {
      closed++
    },
    load: async () => {
      loaded++
      return catalog('unexpected')
    },
    subscribe: (_change, disconnected) => {
      disconnected()
      return () => {
        unsubscribed++
      }
    },
  }))
  store.setHosts([host('remote')])
  await store.connect(id)
  expect(closed).toBe(1)
  expect(unsubscribed).toBe(1)
  expect(loaded).toBe(0)
  expect(store.state.hosts[id]?.phase).toBe('offline')
  store.stop()
})

test('background reconnects use bounded jittered backoff and stop cancels retries', async () => {
  const timers: Array<{ run: () => void; delay: number; cancelled: boolean }> = []
  const clock = {
    random: () => 0,
    schedule: (run: () => void, delay: number) => {
      const item = { run, delay, cancelled: false }
      timers.push(item)
      return () => {
        item.cancelled = true
      }
    },
  }
  let attempts = 0
  let disconnected!: () => void
  const modes: boolean[] = []
  const store = createRemoteDaemons(async (_host, interactive) => {
    modes.push(interactive)
    if (++attempts < 3) throw new Error('offline')
    return {
      client: {} as WakuClient,
      close: () => {},
      load: async () => catalog('ready'),
      subscribe: (_change, callback) => {
        disconnected = callback
        return () => {}
      },
    }
  }, clock)
  store.setHosts([host('remote')])
  store.start()
  await store.connect(id)
  expect(timers[0]?.delay).toBe(2500)
  timers[0]!.run()
  await store.connect(id)
  expect(timers[1]?.delay).toBe(5000)
  timers[1]!.run()
  await store.connect(id)
  expect(store.state.hosts[id]?.phase).toBe('connected')
  disconnected()
  expect(timers[2]?.delay).toBe(2500)
  await store.stop()
  expect(timers[2]?.cancelled).toBe(true)
  expect(modes).toEqual([false, false, false])
  expect(remoteRetryDelay(20, 0.999999)).toBeLessThan(300_000)
})

test('a user-requested interactive SSH attempt waits for an in-flight background attempt', async () => {
  const release = deferred<void>()
  const modes: boolean[] = []
  const store = createRemoteDaemons(async (_host, interactive) => {
    modes.push(interactive)
    if (!interactive) {
      await release.promise
      throw new Error('authentication required')
    }
    return {
      client: {} as WakuClient,
      close: () => {},
      load: async () => catalog('ready'),
      subscribe: () => () => {},
    }
  })
  store.setHosts([{ id, name: 'SSH', transport: { kind: 'ssh', destination: 'host' } }])
  const background = store.connect(id)
  await Promise.resolve()
  const interactive = store.connect(id, true)
  release.resolve()
  await background
  await interactive
  expect(modes).toEqual([false, true])
  expect(store.state.hosts[id]?.phase).toBe('connected')
  await store.stop()
})

test('interactive SSH attempts are serialized across hosts', async () => {
  const first = deferred<Awaited<ReturnType<RemoteLinkFactory>>>()
  const secondId = '00000000-0000-0000-0000-000000000002'
  const opened: string[] = []
  const link = {
    client: {} as WakuClient,
    close: () => {},
    load: async () => catalog('ready'),
    subscribe: () => () => {},
  }
  const store = createRemoteDaemons(async (record, interactive) => {
    expect(interactive).toBe(true)
    opened.push(record.id)
    return record.id === id ? first.promise : link
  })
  store.setHosts([
    { id, name: 'First', transport: { kind: 'ssh', destination: 'first' } },
    { id: secondId, name: 'Second', transport: { kind: 'ssh', destination: 'second' } },
  ])
  const a = store.connect(id, true)
  const b = store.connect(secondId, true)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(opened).toEqual([id])
  first.resolve(link)
  await Promise.all([a, b])
  expect(opened).toEqual([id, secondId])
  await store.stop()
})

test('durable terminal scope follows the transport without exposing its credentials', async () => {
  const store = createRemoteDaemons()
  store.setHosts([host('remote')])
  const identity = store.identityFor(id)!
  expect(store.knownTerminalScope(id, identity)).toBeUndefined()
  const first = await store.terminalScopeFor(id, identity)
  expect(store.knownTerminalScope(id, identity)).toBe(first!)
  expect(first).toMatch(/^remote-terminal-v1:[0-9a-f]{64}$/)
  expect(first).not.toContain('secret')
  store.setHosts([{ ...host('remote'), name: 'Renamed' }])
  expect(await store.terminalScopeFor(id, identity)).toBe(first)
  const nextStore = createRemoteDaemons()
  nextStore.setHosts([host('remote')])
  expect(await nextStore.terminalScopeFor(id, nextStore.identityFor(id)!)).toBe(first)
  store.setHosts([
    { ...host('remote'), transport: { kind: 'direct', address: 'remote', token: 'other' } },
  ])
  expect(store.knownTerminalScope(id, identity)).toBeUndefined()
  expect(await store.terminalScopeFor(id, identity)).toBeNull()
  expect(await store.terminalScopeFor(id, store.identityFor(id)!)).not.toBe(first)
  store.setHosts([])
  expect(store.knownTerminalScope(id, identity)).toBeUndefined()
  expect(await store.terminalScopeFor(id, identity)).toBeNull()
})

test('reconnect restores private tasks only to the same remote host identity', async () => {
  const { newTask } = await import('./new-task')
  const privateTask = {
    ...newTask('project'),
    id: 'private',
    incognito: true,
    messages: [{ id: 'message', content: 'private' }],
  } as unknown as import('@waku/client').AgentSession
  let disconnect = () => {}
  let connections = 0
  const saves: string[] = []
  const store = createRemoteDaemons(async (record) => {
    const initial = ++connections === 1
    const replacement = record.transport.kind === 'direct' && record.transport.address === 'replacement'
    const state = initial ? [privateTask] : []
    const client = {
      async request(command: any) {
        if (command.type === 'hydrateSession') return { type: 'session', session: privateTask }
        if (command.type === 'saveTaskState') {
          saves.push(replacement ? 'replacement' : 'original')
          state.push(...command.sessions)
          return { type: 'taskStateSaved', sessions: command.sessions }
        }
        if (command.type === 'loadTaskState') return { ...catalog('project'), sessions: state }
        throw new Error(command.type)
      },
    } as unknown as WakuClient
    return {
      client,
      close: () => {},
      load: async () => ({ ...catalog('project'), sessions: state }),
      subscribe: (_change, onDisconnect) => {
        disconnect = onDisconnect
        return () => {}
      },
    }
  })
  store.setHosts([host('original')])
  await store.connect(id)
  await new Promise((resolve) => setTimeout(resolve, 0))
  disconnect()
  await store.connect(id)
  expect(saves).toEqual(['original'])
  expect(store.state.hosts[id]?.catalog?.sessions.map((session) => session.id)).toEqual(['private'])
  store.setHosts([host('replacement')])
  await store.connect(id)
  expect(saves).toEqual(['original'])
  await store.stop()
})

test('a fresh remote catalog checks a busy ordinary task on its owning connection', async () => {
  const { newTask } = await import('./new-task')
  const running = { ...newTask('project'), id: 'task', status: 'working' as const }
  const calls: string[] = []
  const client = { request: async (command: any, sessionId?: string) => {
    calls.push(`${command.type}:${sessionId}`)
    if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'live' }
    throw new Error(command.type)
  } } as unknown as WakuClient
  const store = createRemoteDaemons(async () => ({
    client, close: () => {},
    load: async () => ({ ...catalog('project'), sessions: [running] }),
    subscribe: () => () => {},
  }))
  store.setHosts([host('original')])
  await store.connect(id)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual(['attachSession:task'])
  await store.stop()
})

test('unconfirmed recovery is reported with its owning remote host and task', async () => {
  const { newTask } = await import('./new-task')
  const running = {
    ...newTask('project'),
    id: 'task',
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as import('@waku/client').AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  let resident = running
  let report!: (value: string) => void
  const warning = new Promise<string>((resolve) => {
    report = resolve
  })
  const client = {
    request: async (command: any) => {
      switch (command.type) {
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: null }
        case 'hydrateSession':
          return { type: 'session', session: resident }
        case 'checkLostTurnRecovery':
          return { type: 'ack' }
        case 'settleLostTurn':
          resident = settled
          return { type: 'session', session: settled }
        case 'loadTaskState':
          return { ...catalog('project'), sessions: [resident] }
        case 'getSettings':
          throw new Error('provider settings unavailable')
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const store = createRemoteDaemons(
    async () => ({
      client,
      close: () => {},
      load: async () => ({ ...catalog('project'), sessions: [running] }),
      subscribe: () => () => {},
    }),
    undefined,
    (owner, task) => report(`${owner.id}:${task.id}`),
  )
  store.setHosts([host('original')])
  await store.connect(id)
  expect(await warning).toBe(`${id}:task`)
  await store.stop()
})

test('a replaced remote does not receive an old recovery warning', async () => {
  const { newTask } = await import('./new-task')
  const running = {
    ...newTask('project'),
    id: 'task',
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as import('@waku/client').AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  let resident = running
  const warnings: string[] = []
  let dispatched!: () => void
  let rejectPrompt!: (error: Error) => void
  const sent = new Promise<void>((resolve) => {
    dispatched = resolve
  })
  const client = {
    request: async (command: any) => {
      switch (command.type) {
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: null }
        case 'hydrateSession':
          return { type: 'session', session: resident }
        case 'checkLostTurnRecovery':
          return { type: 'ack' }
        case 'settleLostTurn':
          resident = settled
          return { type: 'session', session: settled }
        case 'loadTaskState':
          return { ...catalog('project'), sessions: [resident] }
        case 'getSettings':
          return {
            type: 'settings',
            settings: { provider_binary_overrides: {} },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { installed: true, path: '/provider' },
          }
        case 'startIfAbsent':
          return { type: 'started' }
        case 'resumeLostTurnPrompt':
          dispatched()
          return await new Promise((_, reject) => {
            rejectPrompt = reject
          })
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
    removeItem: (key: string) => { values.delete(key) },
  } as Storage
  const store = createRemoteDaemons(
    async () => ({
      client,
      close: () => {},
      load: async () => ({ ...catalog('project'), sessions: [running] }),
      subscribe: () => () => {},
    }),
    undefined,
    (owner, task) => warnings.push(`${owner.id}:${task.id}`),
    () => storage,
  )
  store.setHosts([host('original')])
  await store.connect(id)
  await sent
  store.setHosts([host('replacement')])
  rejectPrompt(new Error('disconnected'))
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(warnings).toEqual([])
  await store.stop()
})

test('a remote dispatch record is restored only for its original transport', async () => {
  const { newTask } = await import('./new-task')
  const { createRecoveryDispatchJournal } =
    await import('./recovery-dispatch-journal')
  const task = { ...newTask('project'), id: 'task', status: 'idle' as const }
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => {
      entries.set(key, value)
    },
    removeItem: (key: string) => {
      entries.delete(key)
    },
  } as Storage
  const warnings: string[] = []
  const client = {} as WakuClient
  const store = createRemoteDaemons(
    async () => ({
      client,
      close: () => {},
      load: async () => ({ ...catalog('project'), sessions: [task] }),
      subscribe: () => () => {},
    }),
    undefined,
    (owner, session) => warnings.push(`${owner.transport.kind}:${session.id}`),
    () => storage,
  )
  store.setHosts([host('original')])
  const identity = store.identityFor(id)!
  const scope = await store.terminalScopeFor(id, identity)
  createRecoveryDispatchJournal(scope!, storage).begin('task')
  await store.connect(id)
  expect(warnings).toEqual(['direct:task'])
  store.setHosts([host('replacement')])
  await store.connect(id)
  expect(warnings).toEqual(['direct:task'])
  await store.stop()
})

test('a verified SSH reconnect recovers moved panes by ID without relying on the retired bridge', async () => {
  const { rememberRemoteDock, remoteDockMoveOnVisit } = await import('./remote-terminal-move')
  const { remoteDock } = await import('./remote-terminals')
  let disconnect = () => {}
  const store = createRemoteDaemons(async () => ({
    client: { connected: true } as WakuClient,
    load: async () => catalog('project'),
    close() {},
    subscribe(_change, onDisconnect) {
      disconnect = onDisconnect
      return () => {}
    },
  }))
  const ssh = { id, name: 'SSH', transport: { kind: 'ssh' as const, destination: 'server' } }
  store.setHosts([ssh])
  await store.connect(id)
  const identity = store.identityFor(id)!
  const transport = (await store.terminalScopeFor(id, identity))!
  const from = {
    identity,
    host: { hostId: id, transport },
    client: store.clientFor(id)!,
    task: 'task',
    cwd: '/old',
  }
  const dock = remoteDock(identity, from.task, from.cwd)
  dock.open()
  const pane = dock.state.panes[0]!
  pane.started = true
  dock.followers.set(pane.id, () => true)
  rememberRemoteDock(from)
  disconnect()
  expect(remoteDockMoveOnVisit({ ...from, cwd: '/new' }, store)).toBeUndefined()
  const stale = { ...from, cwd: '/new', client: { connected: true } as WakuClient }
  expect(remoteDockMoveOnVisit(stale, store)).toBeUndefined()
  await store.connect(id)
  expect(remoteDockMoveOnVisit(stale, store)).toBeUndefined()
  const to = { ...stale, client: store.clientFor(id)! }
  expect(to.client).not.toBe(from.client)
  const move = remoteDockMoveOnVisit(to, store)!
  expect(move.client).toBe(to.client)
  expect(move.retire).toEqual([])
  expect(move.detached).toMatchObject([{ id: pane.id, resume: true, cwd: '/old' }])
  store.setHosts([{ ...ssh, transport: { ...ssh.transport, destination: 'elsewhere' } }])
  await store.connect(id)
  expect(remoteDockMoveOnVisit({ ...to, client: store.clientFor(id)! }, store)).toBeUndefined()
  await store.stop()
})
