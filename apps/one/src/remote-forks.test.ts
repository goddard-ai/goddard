import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons } from './remote-daemons'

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

async function fixture() {
  let release!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  let notify = () => {}
  let loads = 0
  let forks = 0
  const child = { ...source, id: 'child' }
  const remotes = createRemoteDaemons(async () => ({
    client: {
      async request(command: { type: string }) {
        if (command.type === 'hydrateSession') return { type: 'session', session: source }
        if (command.type === 'forkSessionFromResponse') {
          forks++
          return { type: 'sessionForked', session: child, checkpointWarning: 'partial' }
        }
        throw new Error('Unexpected request')
      },
    } as unknown as WakuClient,
    async load() {
      const sessions = forks ? [source, child] : [source]
      if (++loads === 2) await waiting
      return { type: 'taskState', projects: [{ id: 'project' }], sessions } as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >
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
  notify()
  return {
    catalogs,
    release,
    target,
    fork: () => catalogs.forks.fork('host', target.identity, 'source', turn),
    count: () => forks,
    stop: async () => {
      catalogs.dispose()
      await remotes.stop()
    },
  }
}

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
