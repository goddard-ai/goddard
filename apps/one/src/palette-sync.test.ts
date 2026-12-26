import { expect, test } from 'bun:test'
import type { WakuClient, RepoBranch } from '@waku/client'
import {
  loadSyncTargets,
  syncTargets,
  syncProjectOrder,
  syncCheckout,
  syncProjects,
  probeProject,
} from './palette-sync'
import { pendingGitOperation } from './git-operation'
import { syncDetails } from './git-sync'

const target = { cwd: '/linked', branch: 'topic', upstream: 'origin/topic', current: true }
const branch: RepoBranch = {
  name: 'topic',
  sha: 'abc',
  checkedOutIn: '/linked',
  upstream: 'origin/topic',
}
function fixture() {
  const calls: any[] = []
  const records = new Map<string, string>()
  const storage = {
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (k: string, v: string) => records.set(k, v),
    removeItem: (k: string) => records.delete(k),
  } as unknown as Storage
  const state = {
    active: true,
    branch: 'topic',
    tracking: 'origin/topic',
    conflict: false,
    inspect: () => {},
  }
  let listener: ((state: 'connected' | 'disconnected') => void) | undefined
  const client = {
    connected: true,
    subscribeConnectionState(receive: NonNullable<typeof listener>) {
      listener = receive
      receive('connected')
      return () => { listener = undefined }
    },
    async request({ operation }: any) {
      calls.push(operation)
      const result = (result: unknown) => ({ type: 'workspace', result })
      const upstream = { name: state.tracking, ahead: 2, behind: 1 }
      switch (operation.type) {
        case 'listRepoBranches':
          return result({ type: 'repoBranches', entries: [branch] })
        case 'inspectUpstreamStatus':
          return result({ type: 'upstreamStatus', snapshot: { current: state.branch, upstream } })
        case 'inspectGitPanel':
          state.inspect()
          return result({
            type: 'gitPanel',
            snapshot: { branch: state.branch, upstream, origin_url: 'example' },
          })
        case 'pullUpstream':
          return result({
            type: 'pull',
            outcome: state.conflict
              ? { conflict: { in_progress: 'merge', files: ['file'] } }
              : 'clean',
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const scope = { client, daemon: 'test', cwd: '/linked/sub', current: () => state.active }
  return {
    scope, state, storage, calls, records,
    reconnect() {
      listener?.('disconnected')
      listener?.('connected')
    },
  }
}

test('a reconnect during checkout verification does not dispatch the palette pull', async () => {
  const { scope, state, storage, calls, records, reconnect } = fixture()
  state.inspect = reconnect
  await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow('checkout')
  expect(calls.map((call) => call.type)).not.toContain('pullUpstream')
  expect(records.size).toBe(0)
})
test('tracked worktrees only, with the enclosing checkout first and no prefix collisions', async () => {
  const list = [
    { ...branch, name: 'other', checkedOutIn: '/link' },
    branch,
    { ...branch, remote: 'origin' },
    { ...branch, upstream: null },
    { ...branch, checkedOutIn: undefined },
  ]
  expect(syncTargets(list, '/linked/sub')).toEqual([
    target,
    { ...target, cwd: '/link', branch: 'other', current: false },
  ])
  const { scope, state } = fixture()
  expect(await loadSyncTargets(scope, true)).toEqual([target])
  expect(await loadSyncTargets(scope, false)).toEqual([{ ...target, current: false }])
  state.active = false
  await expect(loadSyncTargets(scope, true)).rejects.toThrow()
})
test('project probes prioritize ahead then behind, preserving order within each group', async () => {
  const { scope } = fixture()
  const projects = [
    [0, 0],
    [0, 2],
    [1, 1],
    [2, 0],
  ].map(([ahead, behind], i) => ({
    ...scope,
    projectId: String(i),
    id: String(i),
    name: 'repo',
    status: {
      current: 'topic',
      detached_head: null,
      upstream: { name: 'origin/topic', ahead: ahead!, behind: behind! },
    },
  }))
  expect(syncProjectOrder(projects).map((p) => p.id)).toEqual(['2', '3', '1', '0'])
  const recent = projects.map((p, i) => ({ ...p, recent: i }))
  expect(syncProjectOrder(recent).map((p) => p.id)).toEqual(['3', '2', '1', '0'])
  expect(
    syncProjectOrder(recent.map((p) => ({ ...p, selected: p.id === '2' }))).map((p) => p.id),
  ).toEqual(['2', '3', '1', '0'])
  expect((await probeProject(projects[0]!))?.upstream?.ahead).toBe(2)
})
test('sync uses the chosen checkout, honors merge settings and releases operation ownership', async () => {
  for (const merge of [true, false]) {
    const { scope, storage, calls, records } = fixture()
    await syncCheckout(scope, target, merge, storage)
    expect(calls.at(-1)).toEqual({
      type: 'pullUpstream',
      cwd: '/linked',
      strategy: merge ? 'merge' : 'rebase',
    })
    expect(records.size).toBe(0)
    expect(pendingGitOperation(JSON.stringify(['test', '/linked']))).toBeUndefined()
  }
})
test('stale identities, changed upstream and unresolved commits block a pull', async () => {
  for (const reason of ['client', 'branch', 'tracking', 'commit']) {
    const { scope, state, storage, calls, records } = fixture()
    state.inspect = () => {
      if (reason === 'client') state.active = false
      if (reason === 'branch') state.branch = 'other'
      if (reason === 'tracking') state.tracking = 'origin/other'
      if (reason === 'commit')
        records.set('goddard.one.pending-commit:' + JSON.stringify(['test', '/linked']), 'pending')
    }
    await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow()
    expect(calls.some((c) => c.type === 'pullUpstream')).toBeFalse()
  }
})
test('a conflict survives palette dismissal and blocks another pull', async () => {
  const { scope, state, storage, records } = fixture()
  state.conflict = true
  expect(await syncCheckout(scope, target, true, storage)).toBeNull()
  const key = 'goddard.one.pending-sync:' + JSON.stringify(['test', '/linked'])
  expect(syncDetails(records.get(key)!)?.detail).toContain('merge')
  await expect(syncCheckout(scope, target, true, storage)).rejects.toThrow()
})
test('remote picker scopes reject replacement host identities', () => {
  const { scope } = fixture()
  let identity = 'first'
  const catalogs = {
    hosts: {
      h: { name: 'remote', catalog: { projects: [{ id: 'p', name: 'Repo', path: '/linked' }] } },
    },
    identityFor: () => identity,
    clientFor: () => scope.client,
  }
  const [remote] = syncProjects([], 'local', null, () => null, catalogs as any)
  expect(remote!.current()).toBeTrue()
  identity = 'second'
  expect(remote!.current()).toBeFalse()
})
