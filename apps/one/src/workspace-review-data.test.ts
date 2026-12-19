import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readWorkspaceReview, splitReviewPatch } from './workspace-review-data'

test('requests the selected workspace review source', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      calls.push(request)
      return {
        type: 'workspace',
        result: {
          type: 'reviewDiff',
          data: { source: 'staged', numstat: '', patch: '', completeContext: true },
        },
      }
    },
  } as unknown as WakuClient
  expect((await readWorkspaceReview(client, '/repo', 'staged')).source).toBe('staged')
  expect(calls).toEqual([
    { type: 'workspace', operation: { type: 'collectReviewDiff', cwd: '/repo', source: 'staged' } },
  ])
  await expect(readWorkspaceReview(client, '/repo', 'unstaged')).rejects.toThrow(
    'Could not load review changes.',
  )
})

test('retains complete sections including binary and rename-only files', async () => {
  const first = 'diff --git a/a.txt b/a.txt\n@@ -1 +1 @@\n-old\n+new\n'
  const second =
    'diff --git a/image.png b/image.png\nBinary files a/image.png and b/image.png differ\n'
  const third = 'diff --git a/old b/new\nsimilarity index 100%\nrename from old\nrename to new\n'
  const files = await splitReviewPatch(first + second + third, () => true)
  expect(files?.map((file) => file.patch)).toEqual([first, second, third])
  expect(files?.map((file) => file.label)).toEqual(['a.txt', 'image.png', 'new'])
  const quoted = 'diff --git "a/caf\\303\\251.txt" "b/caf\\303\\251.txt"\n'
  expect((await splitReviewPatch(quoted, () => true))?.[0]?.label).toBe('café.txt')
  expect(await splitReviewPatch('unexpected format', () => true)).toEqual([
    { label: 'Changes', patch: 'unexpected format' },
  ])
  expect(await splitReviewPatch(first, () => false)).toBeNull()
})
