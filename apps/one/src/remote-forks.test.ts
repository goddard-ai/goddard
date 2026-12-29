import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons } from './remote-daemons'
import { createForkRecovery } from './fork-recovery'

const priorStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
beforeEach(() => {
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    },
  })
})
afterEach(() => {
  if (priorStorage) Object.defineProperty(globalThis, 'localStorage', priorStorage)
  else Reflect.deleteProperty(globalThis, 'localStorage')
})

const source = {
  id: 'source',
  project_id: 'project',
  status: 'idle',
  provider: 'codex',
  detail_loaded: false,
  provider_cursor: { provider: 'codex', threadId: 'thread' },
  turns: [{ id: 'turn', turn_count: 1, status: 'completed', provider_turn_started: true }],
}
const turn = { turnId: 'turn', turnCount: 1, historyGeneration: 0 }

async function fixture(checked = false, loseReply = false) {
  let release!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  let notify = () => {}
  let loads = 0
  let forks = 0
  const commands: unknown[] = []
  const child = {
    ...source,
    id: 'child',
    response_fork_origin: { source_task_id: 'source', operation_id: 'operation' },
  }
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      checkedResponseForkAvailable: checked,
      responseForkReceiptsAvailable: true,
      subscribeConnectionState(listener: (state: string) => void) {
        listener('connected')
        return () => {}
      },
      async request(command: { type: string; sessionId?: string }) {
        commands.push(command)
        if (command.type === 'hydrateSession')
          return { type: 'session', session: command.sessionId === 'child' ? child : source }
        if (command.type === 'findResponseFork')
          return { type: 'responseForkFound', session: child }
        if (
          command.type === 'forkSessionFromResponse' ||
          command.type === 'forkSessionFromResponseChecked'
        ) {
          forks++
          if (loseReply) throw new Error('connection lost')
          return { type: 'sessionForked', session: child, checkpointWarning: 'partial' }
        }
        throw new Error('Unexpected request')
      },
    } as unknown as WakuClient,
    async load() {
      const sessions = forks ? [source, child] : [source]
      if (++loads === 2) await waiting
      return {
        type: 'taskState',
        projects: [{ id: 'project', path: '/remote' }],
        sessions,
      } as unknown as Extract<ResponsePayload, { type: 'taskState' }>
    },
    subscribe(change) {
      notify = change
      return () => {}
    },
    close() {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([
    { id: 'host', name: 'Remote', transport: { kind: 'ssh', destination: 'host' } },
  ])
  await remotes.connect('host')
  const target = catalogs.remoteSidebarTasks()[0]!.target
  await catalogs.selection.select(target)
  catalogs.followUps.watch('host', target.identity, 'source')
  await new Promise((resolve) => setTimeout(resolve, 0))
  notify()
  return {
    catalogs,
    release,
    target,
    fork: (recovery = { begin: () => 'receipt', clear: (_id: string) => {} }) =>
      catalogs.forks.fork('host', target.identity, 'source', turn, recovery),
    count: () => forks,
    commands,
    stop: async () => {
      catalogs.dispose()
      await remotes.stop()
    },
  }
}

test('remote fork recovery identifies a matching task without clearing the marker', async () => {
  const f = await fixture()
  const recovery = { matches: (marker: string) => marker === 'operation' }
  await f.catalogs.forks.check('host', f.target.identity, 'source', 'operation', recovery)
  const notice = f.catalogs.forks.state.notices[f.catalogs.forks.key(f.target.identity, 'source')]
  expect(notice).toContain('Found fork:')
  expect(notice).toContain('child')
  expect(f.catalogs.selection.state.sessionId).toBe('source')
  f.release()
  await f.stop()
})

test('remote fork retains recovery when the daemon reply is lost', async () => {
  const f = await fixture(true, true)
  const recovery = createForkRecovery('remote-test', 'source', false)
  await f.fork(recovery)
  const pending = recovery.read()
  expect(pending).not.toBeNull()
  expect(f.commands).toContainEqual(
    expect.objectContaining({ type: 'forkSessionFromResponseChecked', operationId: pending }),
  )
  expect(() => recovery.begin()).toThrow('previous fork')
  expect(f.catalogs.forks.state.notices[f.catalogs.forks.key(f.target.identity, 'source')])
    .toContain('Could not confirm')
  recovery.clear(pending!)
  f.release()
  await f.stop()
})

test('checked remote fork uses the reviewed remote project directory', async () => {
  const f = await fixture(true)
  const pending = f.fork()
  await Promise.resolve()
  expect(f.commands).toContainEqual(
    expect.objectContaining({ type: 'forkSessionFromResponseChecked', cwd: '/remote' }),
  )
  f.release()
  await pending
  await f.stop()
})

test('remote fork waits for a fresh catalog and opens the child with its checkpoint warning', async () => {
  const f = await fixture()
  const pending = f.fork()
  await f.fork()
  await Promise.resolve()
  expect(f.count()).toBe(1)
  f.release()
  await pending
  expect(f.catalogs.selection.state.sessionId).toBe('child')
  const { forks } = f.catalogs
  expect(forks.state.notices[forks.key(f.target.identity, 'child')]).toContain('partial')
  await f.stop()
})

test('a completed fork cannot navigate over a later selection', async () => {
  const f = await fixture()
  const pending = f.fork()
  await Promise.resolve()
  expect(f.count()).toBe(1)
  f.catalogs.selection.clear()
  f.release()
  await pending
  expect(f.catalogs.selection.state.sessionId).toBeNull()
  await f.stop()
})

test('leaving during remote fork preflight prevents dispatch', async () => {
  const f = await fixture()
  const pending = f.fork()
  f.catalogs.selection.clear()
  f.release()
  await pending
  expect(f.count()).toBe(0)
  await f.stop()
})

test('remote fork waits while the task is fenced for rewind recovery', async () => {
  const f = await fixture()
  try {
    const queue = f.catalogs.followUps.watch('host', f.target.identity, 'source')!
    expect(queue.beginExclusive('source')).toBe(true)
    await f.fork()
    expect(f.count()).toBe(0)
    expect(
      f.catalogs.forks.state.notices[f.catalogs.forks.key(f.target.identity, 'source')],
    ).toContain('Wait')
    queue.endExclusive('source')
  } finally {
    f.release()
    await f.stop()
  }
})

test('Rush forks a remote response without selecting the source in the covered pane', async () => {
  const f = await fixture(true)
  f.catalogs.selection.clear()
  const opened: string[] = []
  const recovery = createForkRecovery('rush-remote', 'source', false)
  const pending = f.catalogs.forks.fork('host', f.target.identity, 'source', turn, recovery, {
    current: () => true,
    open: async (child) => {
      opened.push(child.id)
      return true
    },
  })
  f.release()
  await pending
  expect(f.count()).toBe(1)
  expect(opened).toEqual(['child'])
  expect(recovery.read()).toBeNull()
  expect(f.catalogs.selection.state.sessionId).toBeFalsy()
  expect(
    f.catalogs.forks.state.notices[f.catalogs.forks.key(f.target.identity, 'child')],
  ).toContain('partial')
  await f.stop()
})

test('dismissing Rush during a fork leaves the confirmed child in the catalog without navigation', async () => {
  const f = await fixture(true)
  let active = true
  const opened: string[] = []
  const recovery = createForkRecovery('rush-remote', 'source', false)
  const pending = f.catalogs.forks.fork('host', f.target.identity, 'source', turn, recovery, {
    current: () => active,
    open: async (child) => {
      opened.push(child.id)
      return true
    },
  })
  await Promise.resolve()
  expect(f.count()).toBe(1)
  active = false
  f.release()
  await pending
  expect(opened).toEqual([])
  expect(recovery.read()).toBeNull()
  expect(f.catalogs.selection.state.sessionId).toBe('source')
  await f.stop()
})

test('Rush checks a lost remote fork response without starting a second fork', async () => {
  const f = await fixture(true, true)
  f.catalogs.selection.clear()
  const recovery = createForkRecovery('rush-remote', 'source', false)
  const current = () => true
  await f.catalogs.forks.fork('host', f.target.identity, 'source', turn, recovery, {
    current,
    open: async () => false,
  })
  const marker = recovery.read()!
  expect(marker).toBeTruthy()
  await f.catalogs.forks.check(
    'host',
    f.target.identity,
    'source',
    marker,
    { matches: (id) => recovery.read() === id },
    current,
  )
  expect(f.count()).toBe(1)
  expect(f.commands).toContainEqual({ type: 'findResponseFork', operationId: marker })
  expect(recovery.read()).toBe(marker)
  recovery.clear(marker)
  f.release()
  await f.stop()
})
