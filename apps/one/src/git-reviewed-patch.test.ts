import { expect, test } from 'bun:test'
import type { ReviewDiffData, WakuClient } from '@waku/client'
import { verifyReviewedPatch } from './git-reviewed-patch'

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
