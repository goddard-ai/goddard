import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import {
  latestReviewTurn,
  readLatestReviewTurn,
  readCommitReview,
  readSelectedFileReview,
  reviewTarget,
  readWorkspaceReview,
  sameReviewSource,
  splitReviewPatch,
} from './workspace-review-data'

test('selected file fallback preserves staged or unstaged scope', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (request: any) => {
      calls.push(request)
      return {
        type: 'workspace',
        result: {
          type: 'reviewDiff',
          data: {
            source: request.operation.staged ? 'staged' : 'unstaged',
            patch: 'patch',
            numstat: '',
            completeContext: true,
          },
        },
      }
    },
  } as unknown as WakuClient
  await readSelectedFileReview(client, '/repo', reviewTarget('src/a.ts', true))
  await readSelectedFileReview(client, '/repo', reviewTarget('src/a.ts', false))
  expect(calls).toEqual([
    {
      type: 'workspace',
      operation: { type: 'fileDiff', cwd: '/repo', path: 'src/a.ts', staged: true },
    },
    {
      type: 'workspace',
      operation: { type: 'fileDiff', cwd: '/repo', path: 'src/a.ts', staged: false },
    },
  ])
})

test('loads a pinned commit diff from its checkout and rejects other review responses', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      calls.push(request)
      return {
        type: 'workspace',
        result: {
          type: 'reviewDiff',
          data: { source: 'commit', numstat: '', patch: 'patch', completeContext: true },
        },
      }
    },
  } as unknown as WakuClient
  expect((await readCommitReview(client, '/repo', 'abc123')).patch).toBe('patch')
  expect(calls).toEqual([
    { type: 'workspace', operation: { type: 'commitDiff', cwd: '/repo', sha: 'abc123' } },
  ])
  const wrong = {
    request: async () => ({
      type: 'workspace',
      result: { type: 'reviewDiff', data: { source: 'staged' } },
    }),
  } as unknown as WakuClient
  await expect(readCommitReview(wrong, '/repo', 'abc123')).rejects.toThrow(
    'Could not load commit diff.',
  )
})

test('last-turn review uses the latest ready checkpoint from hydrated task details', async () => {
  const task = {
    id: 'task',
    detail_loaded: true,
    turns: [
      { id: 'baseline', turn_count: 0, checkpoint: { status: 'ready' } },
      { id: 'ready', turn_count: 2, checkpoint: { status: 'ready' } },
      { id: 'pending', turn_count: 3, checkpoint: { status: 'unavailable' } },
    ],
  } as AgentSession
  const expected = { lastTurn: { session_id: 'task', turn_id: 'ready', turn_count: 2 } }
  expect(latestReviewTurn(task)).toEqual(expected)
  const client = {
    request: async () => ({ type: 'session', session: task }),
  } as unknown as WakuClient
  expect(await readLatestReviewTurn(client, 'task')).toEqual(expected)
  await expect(readLatestReviewTurn(client, 'other')).rejects.toThrow(
    'Could not load task checkpoints.',
  )
  expect(sameReviewSource(expected, { lastTurn: { ...expected.lastTurn } })).toBe(true)
  expect(sameReviewSource(expected, { lastTurn: { ...expected.lastTurn, turn_id: 'other' } })).toBe(
    false,
  )
  const reviewClient = {
    request: async () => ({
      type: 'workspace',
      result: {
        type: 'reviewDiff',
        data: {
          source: { lastTurn: { ...expected.lastTurn } },
          patch: '',
          numstat: '',
          completeContext: true,
        },
      },
    }),
  } as unknown as WakuClient
  expect((await readWorkspaceReview(reviewClient, '/repo', expected)).source).toEqual(expected)
  await expect(
    readWorkspaceReview(reviewClient, '/repo', {
      lastTurn: { ...expected.lastTurn, turn_id: 'other' },
    }),
  ).rejects.toThrow('Could not load review changes.')
})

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
