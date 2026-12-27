import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  draftSyncScript,
  draftSyncSummary,
  readDraftSync,
  watchDraftSync,
  type Divergence,
} from './draft-sync'
import { invalidateCheckout } from './workspace-invalidation'

const tick = () => new Promise((resolve) => setTimeout(resolve, 0))
function fixture() {
  const snapshot = {
    current: 'topic',
    default_branch: 'main',
    upstream: { name: 'origin/topic', ahead: 2, behind: 1 },
  }
  const state = { upstream: 'origin/release/stable', ahead: 0, behind: 3 }
  const calls: string[] = []
  const listeners = new Set<(state: 'connected' | 'disconnected') => void>()
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: 'connected' | 'disconnected') => void) {
      listeners.add(listener)
      listener('connected')
      return () => listeners.delete(listener)
    },
    async request({ operation }: { operation: { type: string; base?: string } }) {
      calls.push(operation.type + (operation.base ? ' ' + operation.base : ''))
      if (operation.type === 'fetchUpstream') {
        await tick()
        snapshot.upstream.behind = 4
        return { type: 'workspace', result: { type: 'bool', value: true } }
      }
      return {
        type: 'workspace',
        result:
          operation.type === 'inspectBranches'
            ? { type: 'branches', snapshot }
            : { type: 'basePushState', state },
      }
    },
  } as unknown as WakuClient
  return { target: { client, cwd: '/repo' }, snapshot, state, calls, listeners }
}

test('a planned base matching HEAD labels counts and pulls with the configured strategy', async () => {
  const { target, calls } = fixture()
  const info = (await readDraftSync({ ...target, planned: { baseBranch: 'topic' } }))!
  expect(calls).toEqual(['inspectBranches'])
  expect(draftSyncSummary('en', info)).toBe(
    'topic · 1 commit behind origin/topic · 2 commits ahead',
  )
  expect(draftSyncScript(info, false)).toEndWith('pull --rebase')
  expect(draftSyncScript(info, true)).toEndWith('pull --no-rebase')
  expect(draftSyncScript({ ...info, behind: 0 }, false)).toBe('git push')
})

test('a planned worktree uses the default or explicit branch and preserves nested remote refs', async () => {
  const { target, calls, state } = fixture()
  const info = (await readDraftSync({ ...target, planned: {} }))!
  expect(calls).toEqual(['inspectBranches', 'basePushState main'])
  expect(draftSyncScript(info, false)).toBe('git fetch origin release/stable:main')
  state.ahead = 1
  state.behind = 0
  const explicit = (await readDraftSync({ ...target, planned: { baseBranch: 'other/base' } }))!
  expect(draftSyncSummary('en', explicit)).toBe('other/base · 1 commit ahead')
  expect(draftSyncScript(explicit, false)).toBe('git push origin other/base:release/stable')
  expect(draftSyncScript({ ...info, ahead: 1 }, false)).toBeNull()
  for (const upstream of [
    'local',
    '-x/main',
    'origin/$HOME',
    'origin/+force',
    'origin/a;exit',
    'origin/main:other',
  ]) {
    expect(draftSyncScript({ ...info, upstream }, false)).toBeNull()
  }
  expect(draftSyncScript({ ...info, base: '$(exit)' }, false)).toBeNull()
})

test('equal counts still fetch and refresh once when a peer advances', async () => {
  const { target, calls, snapshot } = fixture()
  snapshot.upstream.ahead = snapshot.upstream.behind = 0
  expect(await readDraftSync(target)).toBeNull()
  const updates: unknown[] = []
  const watcher = watchDraftSync(target, 'draft', true, (value) => updates.push(value))
  await tick()
  await tick()
  expect(calls).toEqual([
    'inspectBranches',
    'inspectBranches',
    'fetchUpstream topic',
    'inspectBranches',
  ])
  expect(updates.at(-1)).toMatchObject({ behind: 4 })
  watcher.stop()
})

test('reject clicks after a branch switch, invalidation, disconnect or unmount', async () => {
  const { target, calls, snapshot, listeners } = fixture()
  let shown: Divergence | null = null
  const watcher = watchDraftSync(target, 'draft', false, (value) => {
    if (value !== 'refreshing') shown = value
  })
  await tick()
  expect(calls).toEqual(['inspectBranches'])
  expect(await watcher.confirm(shown!)).toBe(true)
  snapshot.current = 'another'
  expect(await watcher.confirm(shown!)).toBe(false)
  const pending = watcher.confirm(shown!)
  invalidateCheckout(target.client, target.cwd)
  expect(await pending).toBe(false)
  await tick()
  const interrupted = watcher.confirm(shown!)
  for (const listener of listeners) listener('disconnected')
  expect(await interrupted).toBe(false)
  expect(shown).toBeNull()
  for (const listener of listeners) listener('connected')
  await tick()
  const late = watcher.confirm(shown!)
  watcher.stop()
  expect(await late).toBe(false)
  expect(listeners.size).toBe(0)
})
