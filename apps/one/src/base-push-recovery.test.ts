import { runGitSync, syncDetails } from './git-sync'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import { WakuRpcError, type WakuClient, type PullOutcome } from '@waku/client'
import { BasePushFailure, pushLandedBase } from './landed-push-action'
import { retryBasePush } from './base-push-recovery'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import { acknowledgePanelSync, includeStoppedTargets, reviewBaseSync, syncCheckout } from './palette-sync'
import { gitControlKey, gitShortcutProfile, gitShortcuts } from './git-shortcuts'

function fixture() {
  const calls: { type: string; cwd: string; strategy?: string }[] = []
  const state = {
    active: true,
    head: 'reviewed',
    dirty: false,
    afterInspect: () => {},
    upstream: 'origin/main',
    outcome: 'clean' as PullOutcome,
    failSync: false,
    reject: false,
    afterSync: () => {},
    disconnect: () => {},
  }
  const data = new Map<string, string>()
  const storage = {
    get length() {
      return data.size
    },
    key: (i: number) => Array.from(data.keys())[i] ?? null,
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => data.set(k, v),
    removeItem: (k: string) => data.delete(k),
  } as unknown as Storage
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      state.disconnect = () => listener('disconnected')
      return () => {}
    },
    async request({ operation }: any) {
      calls.push(operation)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      const { upstream } = state
      switch (operation.type) {
        case 'listRepoBranches':
          return reply({
            type: 'repoBranches',
            entries: [{ name: 'main', upstream, checkedOutIn: '/base' }],
          })
        case 'syncBase':
          state.afterSync()
          if (state.failSync) throw new WakuRpcError('sync stopped')
          return reply({ type: 'syncBase', checkout: '/base', outcome: state.outcome })
        case 'inspectGitPanel':
          state.afterInspect()
          return reply({
            type: 'gitPanel',
            snapshot: {
              head: state.head,
              branch: 'main',
              upstream: { name: upstream },
              origin_url: null,
              staged: [],
              unstaged: state.dirty ? [{ path: 'file' }] : [],
            },
          })
        case 'inspectBranchMetadata':
          return reply({
            type: 'branchMetadata',
            snapshot: { current: null, detached_head: 'stopped' },
          })
        case 'basePushState':
          return reply({ type: 'basePushState', state: { upstream, ahead: 1 } })
        case 'pushBase':
          return reply({
            type: 'pushBase',
            outcome: state.reject
              ? { rejected: { base: 'main', upstream, message: 'rejected by upstream' } }
              : { pushed: { base: 'main', upstream } },
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const scope = { client, cwd: '/task', daemon: 'local', current: () => state.active }
  const retry = (kind: BasePushFailure['kind'] = 'rejected', merge = false) =>
    retryBasePush(
      scope,
      new BasePushFailure(kind, client, '/task', 'main', 'origin/main', 'detail'),
      merge,
      storage,
    )
  return { state, scope, storage, retry, calls, types: () => calls.map((op) => op.type) }
}

test('rejected pushes carry the original Git detail and never sync automatically', async () => {
  const f = fixture()
  f.state.reject = true
  await expect(
    pushLandedBase(f.scope.client, '/task', 'main', 'origin/main', () => true),
  ).rejects.toMatchObject({ kind: 'rejected', message: 'rejected by upstream' })
  expect(f.types()).toEqual(['basePushState', 'pushBase'])
})

test('bare retry skips sync, rejection syncs before retry and respects merge preference', async () => {
  const f = fixture()
  await f.retry('push')
  expect(f.types()).toEqual(['basePushState', 'pushBase'])
  f.calls.length = 0
  expect(await f.retry()).toBe('Pushed main to origin/main')
  expect(f.types()).toEqual(['listRepoBranches', 'syncBase', 'basePushState', 'pushBase'])
  expect(f.calls[1]?.strategy).toBe('rebase')
  f.state.outcome = { upToDate: { upstream: 'origin/main' } }
  await f.retry('sync', true)
  expect(f.calls[5]?.strategy).toBe('merge')
  expect(f.calls.at(-1)?.cwd).toBe('/task')
})

test('stopped rebase is recoverable at the owning checkout, never pushed', async () => {
  const f = fixture()
  f.state.outcome = { conflict: { in_progress: 'rebase', files: ['file'] } }
  const conflict = await f.retry()
  expect(conflict).toMatchObject({ target: { cwd: '/base', branch: 'main' }, canMerge: true })
  expect(f.types()).toEqual(['listRepoBranches', 'syncBase', 'inspectBranchMetadata'])
  expect(f.calls.at(-1)?.cwd).toBe('/base')
  expect(includeStoppedTargets(f.scope, [], f.storage)[0]?.cwd).toBe('/base')
  await expect(f.retry()).rejects.toThrow('needs attention')
  expect(f.types().filter((op) => op === 'syncBase')).toHaveLength(1)
})

test('navigation during sync preserves recovery without opening a dialog on the new task', async () => {
  const f = fixture()
  f.state.outcome = { conflict: { in_progress: 'rebase', files: ['file'] } }
  f.state.afterSync = () => {
    f.state.active = false
  }
  await expect(f.retry()).rejects.toThrow('Sync stopped on conflicts')
  f.state.active = true
  const [target] = includeStoppedTargets(f.scope, [], f.storage)
  expect(target?.cwd).toBe('/base')
  expect(JSON.parse(target!.recovery!).stoppedHead).toBe('stopped')
  expect(f.types()).not.toContain('pushBase')
})

test('sync failure retains its phase and releases both checkout locks', async () => {
  const f = fixture()
  f.state.failSync = true
  await expect(f.retry()).rejects.toMatchObject({ kind: 'sync', message: 'sync stopped' })
  expect(pendingGitOperation(JSON.stringify(['local', '/task']))).toBeUndefined()
  expect(pendingGitOperation(JSON.stringify(['local', '/base']))).toBeUndefined()
  expect(f.types()).not.toContain('pushBase')
})

test('changed upstream, navigation and reconnect prevent stale retries', async () => {
  for (const change of ['upstream', 'selection', 'connection']) {
    const f = fixture()
    f.state.afterSync = () => {
      if (change === 'upstream') f.state.upstream = 'other/main'
      if (change === 'selection') f.state.active = false
      if (change === 'connection') f.state.disconnect()
    }
    await expect(f.retry()).rejects.toThrow(change === 'connection' ? 'Check /base' : 'changed')
    expect(f.types()).not.toContain('pushBase')
  }
})

test('push dialog bindings respect focused buttons and saved keys', () => {
  const keys = gitShortcuts(gitShortcutProfile('PushBaseDialog'))
  const key = { key: 'Enter', metaKey: false, altKey: false, shiftKey: false, ctrlKey: false }
  expect(gitControlKey(keys, key, false, false)).toBe('retryPush')
  expect(gitControlKey(keys, key, false, true)).toBeNull()
  expect(gitControlKey(keys, { ...key, key: 'Escape' }, false, true)).toBe('dismissPush')
  const profile = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'dialog.push_base.confirm', operation: 'replace', sequence: [['cmd', 'r']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const custom = gitShortcuts(gitShortcutProfile('PushBaseDialog', profile))
  expect(gitControlKey(custom, key, false, false)).toBeNull()
  expect(gitControlKey(custom, { ...key, key: 'r', metaKey: true }, false, false)).toBe('retryPush')
})

test('base recovery refreshes both checkouts after sync failure and only the origin on bare retry', async () => {
  const f = fixture()
  const paths: string[] = []
  for (const path of ['/task', '/base', '/elsewhere'])
    subscribeWorkspaceInvalidation(f.scope.client, path, () => paths.push(path), path)
  f.state.failSync = true
  await expect(f.retry()).rejects.toThrow('sync stopped')
  expect(paths.splice(0)).toEqual(['/task', '/base'])
  await f.retry('push')
  expect(paths).toEqual(['/task'])
})

test('a lost base sync reply leaves the owning checkout pending before any retry', async () => {
  const f = fixture()
  const key = 'goddard.one.pending-sync:' + JSON.stringify(['local', '/base'])
  let dispatched: string | null = null
  f.state.afterSync = () => {
    dispatched = f.storage.getItem(key)
    throw new Error('connection closed')
  }
  await expect(f.retry()).rejects.toThrow('Check /base')
  expect(JSON.parse(dispatched!)).toMatchObject({
    target: { branch: 'main', upstream: 'origin/main' },
    picker: '/task',
  })
  expect(f.storage.getItem(key)).toBe(dispatched)
  expect(syncDetails(dispatched)?.picker).toBe('/task')
  const [target] = includeStoppedTargets(f.scope, [], f.storage)
  expect(target?.review).toBe(dispatched)
  expect(target?.recovery).toBeUndefined()
  expect(includeStoppedTargets({ ...f.scope, cwd: '/other' }, [], f.storage)).toEqual([])
  await expect(syncCheckout(f.scope, target!, false, f.storage)).rejects.toThrow('Review')
  await expect(
    runGitSync(
      f.scope.client,
      '/base',
      null,
      { kind: 'abort', record: dispatched! },
      f.storage,
      key,
      () => true,
    ),
  ).rejects.toThrow('unconfirmed sync')
  expect(f.types()).not.toContain('abortSync')
  await expect(f.retry('sync')).rejects.toThrow('needs attention')
  expect(f.types().filter((type) => type === 'syncBase')).toHaveLength(1)
  expect(f.types()).not.toContain('pushBase')
})

test('sync confirmation and conflict cannot overwrite a replacement receipt', async () => {
  for (const conflict of [false, true]) {
    const f = fixture()
    const key = 'goddard.one.pending-sync:' + JSON.stringify(['local', '/base'])
    if (conflict) f.state.outcome = { conflict: { in_progress: 'merge', files: ['file'] } }
    f.state.afterSync = () => f.storage.setItem(key, 'replacement')
    await expect(f.retry()).rejects.toThrow('pending sync changed')
    expect(f.storage.getItem(key)).toBe('replacement')
    expect(f.types()).not.toContain('pushBase')
  }
})

test('unavailable journal blocks dispatch and confirmed daemon rejection allows a retry', async () => {
  const f = fixture()
  f.storage.setItem = () => {}
  await expect(f.retry()).rejects.toThrow('Could not save')
  expect(f.types()).toEqual(['listRepoBranches'])
  const retry = fixture()
  retry.state.failSync = true
  await expect(retry.retry()).rejects.toMatchObject({ kind: 'sync' })
  expect(retry.storage.length).toBe(0)
  retry.state.failSync = false
  await retry.retry('sync')
  expect(retry.storage.length).toBe(0)
  expect(retry.types().at(-1)).toBe('pushBase')
})

test('bare retry checks sibling recovery for the same daemon, task checkout and base only', async () => {
  const f = fixture()
  const pending = (daemon: string, picker: string, branch: string) => {
    const key = 'goddard.one.pending-sync:' + JSON.stringify([daemon, '/base'])
    f.storage.setItem(
      key,
      JSON.stringify({
        attempt: 'pending',
        picker,
        target: { branch, upstream: 'origin/' + branch },
      }),
    )
  }
  pending('remote', '/task', 'main')
  pending('local', '/another', 'main')
  await f.retry('push')
  pending('local', '/task', 'release')
  await f.retry('push')
  pending('local', '/task', 'main')
  await expect(f.retry('push')).rejects.toThrow('base sync needs attention')
  expect(f.types().filter((op) => op === 'pushBase')).toHaveLength(2)
})

test('reviewing a sibling sync only clears the inspected attempt on a clean unchanged checkout', async () => {
  for (const change of [
    'head',
    'dirty',
    'upstream',
    'disconnect',
    'receipt',
    'navigation',
    'terminal',
    'none',
  ]) {
    const f = fixture()
    const key = 'goddard.one.pending-sync:' + JSON.stringify(['local', '/base'])
    const raw = JSON.stringify({
      attempt: 'lost',
      picker: '/task',
      target: { branch: 'main', upstream: 'origin/main' },
    })
    f.storage.setItem(key, raw)
    const [target] = includeStoppedTargets(f.scope, [], f.storage)
    const review = await reviewBaseSync(f.scope, target!, f.storage)
    expect(review.head).toBe('reviewed')
    expect(f.storage.getItem(key)).toBe(raw)
    if (change === 'head') f.state.head = 'newer'
    if (change === 'dirty') f.state.dirty = true
    if (change === 'upstream') f.state.upstream = 'other/main'
    f.state.afterInspect = () => {
      if (change === 'disconnect') f.state.disconnect()
      if (change === 'receipt') f.storage.setItem(key, 'replacement')
      if (change === 'navigation') f.state.active = false
    }
    const scope = change === 'terminal'
      ? { ...f.scope, verifyRoot: async () => f.types().length === 1 }
      : f.scope
    const confirmation = reviewBaseSync(scope, target!, f.storage, review)
    if (change === 'none') {
      await confirmation
      expect(f.storage.getItem(key)).toBeNull()
    } else {
      await expect(confirmation).rejects.toThrow()
      expect(f.storage.getItem(key)).toBe(change === 'receipt' ? 'replacement' : raw)
    }
    expect(f.types()).toEqual(['inspectGitPanel', 'inspectGitPanel'])
  }
})

test('panel acknowledgement rechecks an unconfirmed base sync without repeating the pull', async () => {
  for (const change of ['none', 'dirty', 'head', 'disconnect', 'replacement', 'busy', 'owner']) {
    const f = fixture()
    const scope = { ...f.scope, cwd: '/base' }
    const checkout = JSON.stringify(['local', scope.cwd])
    const key = 'goddard.one.pending-sync:' + checkout
    const raw = JSON.stringify({
      attempt: 'lost',
      picker: '/task',
      target: { branch: 'main', upstream: 'origin/main' },
    })
    f.storage.setItem(key, raw)
    const review = await acknowledgePanelSync(scope, raw, f.storage)
    expect(review?.head).toBe('reviewed')
    expect(f.storage.getItem(key)).toBe(raw)
    if (change === 'dirty') f.state.dirty = true
    if (change === 'head') f.state.head = 'new'
    if (change === 'disconnect') f.state.afterInspect = () => f.state.disconnect()
    if (change === 'replacement') f.storage.setItem(key, 'newer')
    const release = change === 'busy' ? beginGitOperation(checkout) : null
    try {
      const confirm = acknowledgePanelSync(
        change === 'owner' ? { ...scope, remoteOwner: 'other' } : scope,
        raw,
        f.storage,
        review!,
      )
      if (change === 'none') {
        expect(await confirm).toBeNull()
        expect(f.storage.getItem(key)).toBeNull()
      } else {
        await expect(confirm).rejects.toThrow()
        expect(f.storage.getItem(key)).toBe(change === 'replacement' ? 'newer' : raw)
      }
      expect(f.types()).toEqual(
        ['replacement', 'busy', 'owner'].includes(change)
          ? ['inspectGitPanel']
          : ['inspectGitPanel', 'inspectGitPanel'],
      )
    } finally {
      release?.()
    }
    expect(pendingGitOperation(checkout)).toBeUndefined()
  }
})

test('manual panel dismissal only removes the exact resolved sync record', async () => {
  const f = fixture()
  const key = 'goddard.one.pending-sync:' + JSON.stringify(['local', '/task'])
  const raw = 'Conflict during merge: file'
  f.storage.setItem(key, raw)
  await expect(acknowledgePanelSync(f.scope, 'older', f.storage)).rejects.toThrow()
  expect(f.storage.getItem(key)).toBe(raw)
  expect(await acknowledgePanelSync(f.scope, raw, f.storage)).toBeNull()
  expect(f.storage.getItem(key)).toBeNull()
  expect(f.types()).toEqual([])
})
