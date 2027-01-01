import { expect, test } from 'bun:test'
import type { ReviewDiffData, WakuClient } from '@waku/client'
import {
  commitReviewChecks,
  loadReviewPatch,
  rememberCommitReview,
  verifyReviewedPatch,
} from './git-reviewed-patch'

const data: ReviewDiffData = {
  source: 'staged',
  numstat: '1\t1\ta.ts',
  patch: '-old\n+one\n',
  completeContext: true,
}
function fixture(next: ReviewDiffData) {
  const calls: unknown[] = []
  const client = {
    request: async ({ operation }: { operation: unknown }) => {
      calls.push(operation)
      return { type: 'workspace', result: { type: 'reviewDiff', data: next } }
    },
  } as unknown as WakuClient
  return { calls, client }
}

test('equal line counts and byte lengths do not authorize a different staged patch', async () => {
  const { client, calls } = fixture({ ...data, patch: '-old\n+two\n' })
  await expect(verifyReviewedPatch(client, '/linked', { data }, false, true)).rejects.toThrow(
    'since review',
  )
  expect(calls).toEqual([{ type: 'collectReviewDiff', cwd: '/linked', source: 'staged' }])
})

test('commit all compares the complete uncommitted review and rejects a changed diff format', async () => {
  const reviewed = { data: { ...data, source: 'uncommitted' as const } }
  await verifyReviewedPatch(fixture(reviewed.data).client, '/repo', reviewed, true, true)
  for (const change of [
    { completeContext: false },
    { patch: 'changed' },
    { numstat: 'different' },
  ]) {
    await expect(
      verifyReviewedPatch(
        fixture({ ...reviewed.data, ...change }).client,
        '/repo',
        reviewed,
        true,
        true,
      ),
    ).rejects.toThrow('since review')
  }
})

test('single-file fallback checks only the selected path, including untracked edits', async () => {
  const original = { ...data, source: 'unstaged' as const }
  const { client, calls } = fixture({ ...original, patch: 'new' })
  await expect(
    verifyReviewedPatch(
      client,
      '/repo',
      { data: original, file: { source: 'unstaged', path: 'a.ts' } },
      true,
      true,
    ),
  ).rejects.toThrow('since review')
  expect(calls).toEqual([{ type: 'fileDiff', cwd: '/repo', path: 'a.ts', staged: false }])
})

test('staged-only commits do not read unrelated worktree or historical ranges', async () => {
  const { client, calls } = fixture(data)
  for (const source of ['unstaged', 'uncommitted', 'branch', 'committed'] as const)
    await verifyReviewedPatch(client, '/repo', { data: { ...data, source } }, false, true)
  expect(calls).toEqual([])
})

test('a mismatched daemon range cannot confirm reviewed changes', async () => {
  const { client } = fixture({ ...data, source: 'unstaged' })
  await expect(verifyReviewedPatch(client, '/repo', { data }, false, false)).rejects.toThrow(
    'review',
  )
})

test('a nested file link keeps the project review only when it contains the exact path', async () => {
  const source = 'unstaged'
  const path = 'file [1].ts'
  const project = {
    ...data,
    source,
    patch: `diff --git a/src/${path} b/src/${path}\n-old\n+inside\n`,
  } as const
  const selected = {
    ...project,
    patch: `diff --git a/${path} b/${path}\n-old\n+outside\n`,
  }
  const calls: unknown[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation)
      const data = operation.type === 'fileDiff' ? selected : project
      return { type: 'workspace', result: { type: 'reviewDiff', data } }
    },
  } as unknown as WakuClient
  const open = (path: string) =>
    loadReviewPatch(client, '/repo/src', source, { source, path }, undefined, () => true)
  expect((await open('src/' + path)).reviewed).toEqual({ data: project })
  expect(calls).toHaveLength(1)
  expect((await open(path)).reviewed).toEqual({ data: selected, file: { source, path } })
  expect(calls.at(-1)).toEqual({ type: 'fileDiff', cwd: '/repo/src', path, staged: false })
})

test('a failed workspace refresh cannot narrow the commit check to the original file link', async () => {
  const calls: string[] = []
  const target = { source: 'staged', path: 'a.ts' } as const
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      if (operation.type === 'collectReviewDiff') throw new Error('workspace unavailable')
      return { type: 'workspace', result: { type: 'reviewDiff', data } }
    },
  } as unknown as WakuClient
  const load = (previous?: Awaited<ReturnType<typeof loadReviewPatch>>['reviewed']) =>
    loadReviewPatch(client, '/repo', 'staged', target, previous, () => true)

  const first = await load()
  expect(first).toEqual({ reviewed: { data, file: target }, notice: 'workspace unavailable' })
  expect(await load(first.reviewed)).toEqual(first)
  const full = { ...data, patch: data.patch + 'diff --git a/b.ts b/b.ts\n-old\n+two\n' }
  const { reviewed } = await loadReviewPatch(
    fixture(full).client,
    '/repo',
    'staged',
    target,
    first.reviewed,
    () => true,
  )
  expect(reviewed.file).toBeUndefined()
  calls.length = 0
  await expect(load(reviewed)).rejects.toThrow('workspace unavailable')
  expect(calls).toEqual(['collectReviewDiff'])
  const changed = fixture({ ...full, patch: full.patch.replace('+two', '+new') })
  await expect(
    verifyReviewedPatch(changed.client, '/repo', reviewed, false, false),
  ).rejects.toThrow('since review')
})

test('an abandoned review or a changed source never launches the file fallback', async () => {
  const calls: string[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      throw new Error('unavailable')
    },
  } as unknown as WakuClient
  const target = { source: 'unstaged', path: 'file.ts' } as const
  await expect(
    loadReviewPatch(client, '/repo', 'unstaged', target, undefined, () => false),
  ).rejects.toThrow('unavailable')
  await expect(
    loadReviewPatch(client, '/repo', 'staged', target, undefined, () => true),
  ).rejects.toThrow('unavailable')
  expect(calls).toEqual(['collectReviewDiff', 'collectReviewDiff'])
})

test('switching to working and combined changes keeps a mixed checkout’s staged review', async () => {
  const staged = { data }
  const working = { data: { ...data, source: 'unstaged' as const } }
  const combined = { data: { ...data, source: 'uncommitted' as const } }
  let history = rememberCommitReview([], staged)
  history = rememberCommitReview(history, working)
  expect(commitReviewChecks(history, false, true)).toEqual([staged])
  history = rememberCommitReview(history, combined)
  const [patch] = commitReviewChecks(history, false, true)
  expect(patch).toBe(staged)
  const changed = { ...data, patch: '-old\n+two\n' }
  const { client, calls } = fixture(changed)
  await expect(verifyReviewedPatch(client, '/repo', patch!, false, true)).rejects.toThrow(
    'since review',
  )
  expect(calls).toEqual([{ type: 'collectReviewDiff', cwd: '/repo', source: 'staged' }])

  expect(commitReviewChecks(history, false, false)).toEqual([combined, staged])
  const refreshed = rememberCommitReview(history, { data: changed })
  expect(refreshed).toHaveLength(3)
  await verifyReviewedPatch(client, '/repo', commitReviewChecks(refreshed, false, true)[0]!, false, true)
  expect(commitReviewChecks(history, false, true)).toEqual([staged])
})

test('commit all retains the latest working review across staged and history tabs', () => {
  const working = { data: { ...data, source: 'unstaged' as const } }
  const combined = { data: { ...data, source: 'uncommitted' as const } }
  const staged = rememberCommitReview([], { data })
  expect(commitReviewChecks(staged, true, true)).toEqual([])
  const history = rememberCommitReview(rememberCommitReview([combined], working), { data })
  expect(commitReviewChecks(history, true, true)).toEqual([working])
  expect(rememberCommitReview(history, { data: { ...data, source: 'branch' } })).toBe(history)
  expect(commitReviewChecks(rememberCommitReview(history, combined), true, true)).toEqual([combined])
})

test('fallback reviews retain other paths until the complete range is reviewed again', async () => {
  const a = { data, file: { source: 'staged' as const, path: 'a.ts' } }
  const b = { data: { ...data, patch: '+b' }, file: { ...a.file, path: 'b.ts' } }
  const history = rememberCommitReview([a], b)
  const checks = commitReviewChecks(history, false, true)
  expect(checks).toEqual([b, a])
  const { client, calls } = fixture(b.data)
  const verify = async () => {
    for (const patch of checks) await verifyReviewedPatch(client, '/repo', patch, false, true)
  }
  await expect(verify()).rejects.toThrow('since review')
  expect(calls).toEqual([
    { type: 'fileDiff', cwd: '/repo', path: 'b.ts', staged: true },
    { type: 'fileDiff', cwd: '/repo', path: 'a.ts', staged: true },
  ])
  const refreshed = { ...a, data: { ...data, patch: '+updated' } }
  const updated = rememberCommitReview(history, refreshed)
  expect(updated).toEqual([refreshed, b])
  expect(rememberCommitReview(updated, { data })).toEqual([{ data }])
})

test('reopening a single file cannot narrow a previous full review', () => {
  const full = { data: { ...data, source: 'unstaged' as const } }
  const combined = { data: { ...data, source: 'uncommitted' as const } }
  const file = { ...full, file: { source: 'unstaged' as const, path: 'a.ts' } }
  const history = rememberCommitReview([full, combined], file)
  expect(commitReviewChecks(history, true, true)).toEqual([file, full])
  expect(commitReviewChecks(history, false, true)).toEqual([])
  const updated = rememberCommitReview(history, combined)
  expect(commitReviewChecks(updated, true, true)).toEqual([combined])
  expect(commitReviewChecks(rememberCommitReview(updated, file), true, true)).toEqual([file, combined])
})
