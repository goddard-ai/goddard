import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { runPaletteGit } from './palette-git'
import { syncDetails } from './git-sync'

function fixture() {
  const state = { current: true, raw: null as null | string, reject: false, inspect: () => {} }
  const calls: any[] = []
  const client = {
    connected: true,
    async request({ operation }: any) {
      calls.push(operation)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'inspectGitPanel':
          state.inspect()
          return reply({
            type: 'gitPanel',
            snapshot: {
              branch: 'topic',
              upstream: { name: 'origin/topic', behind: 0 },
              can_push: true,
              origin_url: 'origin',
            },
          })
        case 'push':
          return reply({ type: 'ack' })
        case 'pullUpstream':
          if (state.reject) throw new Error('Not strictly behind')
          return reply({
            type: 'pull',
            outcome: operation.fast_forward_only
              ? 'clean'
              : { conflict: { in_progress: 'rebase', files: ['file'] } },
          })
        case 'inspectBranchMetadata':
          return reply({
            type: 'branchMetadata',
            snapshot: { current: null, detached_head: 'abc' },
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const storage = {
    getItem: () => state.raw,
    setItem: (_: string, value: string) => {
      state.raw = value
    },
    removeItem: () => {
      state.raw = null
    },
  } as Storage
  const run = (action: Parameters<typeof runPaletteGit>[3]) =>
    runPaletteGit(client, '/remote/task', 'main', action, storage, 'key', () => state.current)
  return { run, calls, state }
}
test('plain pull delegates fast-forward eligibility to the daemon without a merge fallback', async () => {
  const { run, calls, state } = fixture()
  state.reject = true
  await expect(run('pull')).rejects.toThrow('Not strictly behind')
  expect(calls).toEqual([
    { type: 'pullUpstream', cwd: '/remote/task', strategy: 'merge', fast_forward_only: true },
  ])
  expect(state.raw).toBeNull()
  state.reject = false
  expect(await run('pull')).toBe('Changes pulled')
})
test('pull with rebase can fetch when the locally cached behind count is zero and retains conflict recovery', async () => {
  const { run, calls, state } = fixture()
  expect(await run('pull-rebase')).toBeNull()
  expect(calls.find((c) => c.type === 'pullUpstream')).toEqual({
    type: 'pullUpstream',
    cwd: '/remote/task',
    strategy: 'rebase',
  })
  expect(syncDetails(state.raw)?.canMerge).toBe(true)
  await expect(run('pull')).rejects.toThrow('pending sync changed')
  expect(calls.filter((c) => c.type === 'pullUpstream')).toHaveLength(1)
})
test('push stops on navigation during review and targets the selected daemon checkout on success', async () => {
  const { run, calls, state } = fixture()
  state.inspect = () => {
    state.current = false
  }
  await expect(run('push')).rejects.toThrow('selected checkout')
  expect(calls.map((c) => c.type)).toEqual(['inspectGitPanel'])
  state.current = true
  state.inspect = () => {}
  expect(await run('push')).toBe('Push completed.')
  expect(calls.at(-1)).toEqual({ type: 'push', cwd: '/remote/task' })
})
