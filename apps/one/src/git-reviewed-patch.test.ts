import { expect, test } from 'bun:test'
import type { ReviewDiffData, WakuClient } from '@waku/client'
import { loadReviewPatch, verifyReviewedPatch } from './git-reviewed-patch'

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
