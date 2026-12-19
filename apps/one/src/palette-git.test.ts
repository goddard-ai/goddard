import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { ambientGitCheckout, paletteGitEntries, runPaletteGit } from './palette-git'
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

test('standalone Git follows the invoking split pane and invalidates selection on cd or exit', () => {
  const project = { id: 'p', path: '/project' }
  const panes = ['a', 'b'].map((id) => ({
    id,
    exited: false,
    cwd: '/start',
    shell: { workingDirectory: '/live/' + id },
  }))
  const selected = () => ambientGitCheckout('a', 'b', panes, project)
  const scope = selected()?.scope
  expect(selected()?.cwd).toBe('/live/b')
  expect(selected()?.pane).toBe('b')
  panes[1]!.shell.workingDirectory = '/other'
  expect(selected()?.scope).not.toBe(scope)
  panes[1]!.exited = true
  expect(selected()).toBeNull()
  expect(ambientGitCheckout('missing', null, panes, project)).toBeNull()
  expect(ambientGitCheckout(null, null, panes, project)?.cwd).toBe('/project')
  expect(ambientGitCheckout(null, null, panes)).toBeNull()
})
test('standalone palette exposes only recovery after a stopped pull and leaves task base recovery alone', async () => {
  const { run, state } = fixture()
  await run('pull-rebase')
  expect(paletteGitEntries(state.raw).map((row) => row[0])).toEqual(['merge', 'abort', 'resolved'])
  expect(paletteGitEntries('unknown').map((row) => row[0])).toEqual(['resolved'])
  const record = JSON.parse(state.raw!)
  record.target = { branch: 'topic', taskId: 'task', original: 'main', destination: 'next' }
  expect(paletteGitEntries(JSON.stringify(record))).toEqual([])
})
