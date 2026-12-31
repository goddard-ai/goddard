import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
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

test('identifies real Git patches with spaces, escaped paths, binary changes and renames', async () => {
  const root = mkdtempSync(join(tmpdir(), 'one-review-paths-'))
  function git(...args: string[]) {
    const result = spawnSync('git', ['-C', root, ...args], { encoding: 'utf8' })
    if (result.status !== 0) throw new Error(result.stderr)
    return result.stdout
  }
  try {
    git('init', '-q')
    const paths = [
      'x b/y.txt',
      'café.txt',
      'tab\tfile.txt',
      'old name.txt',
      'bin b/file.bin',
      'deleted b/name.txt',
    ]
    for (const path of paths) {
      mkdirSync(dirname(join(root, path)), { recursive: true })
      writeFileSync(
        join(root, path),
        path.endsWith('.bin') ? new Uint8Array([0, 1]) : `before ${path}\n`,
      )
    }
    git('add', '.')
    git(
      '-c',
      'user.name=Fixture',
      '-c',
      'user.email=fixture@example.invalid',
      'commit',
      '-qm',
      'fixture',
    )
    for (const path of paths.slice(0, 3)) writeFileSync(join(root, path), 'after\n')
    writeFileSync(join(root, 'bin b/file.bin'), new Uint8Array([0, 2]))
    renameSync(join(root, 'old name.txt'), join(root, 'new name.txt'))
    rmSync(join(root, 'deleted b/name.txt'))
    writeFileSync(join(root, 'added.txt'), 'new file\n')
    git('add', '-A')
    const patch = git('diff', '--cached', '--find-renames', '--no-color')
    const files = await splitReviewPatch(patch, () => true)
    expect(files?.map((file) => file.label).sort()).toEqual(
      [
        'added.txt',
        'bin b/file.bin',
        'café.txt',
        'deleted b/name.txt',
        'new name.txt',
        'tab\tfile.txt',
        'x b/y.txt',
      ].sort(),
    )
    expect(files?.map((file) => file.patch).join('')).toBe(patch)
    const change = (path: string) => files?.find((file) => file.label === path)?.change
    expect(change('added.txt')).toEqual({ status: 'added', additions: 1, deletions: 0 })
    expect(change('deleted b/name.txt')).toEqual({ status: 'deleted', additions: 0, deletions: 1 })
    expect(change('x b/y.txt')).toEqual({ status: 'modified', additions: 1, deletions: 1 })
    expect(change('new name.txt')).toEqual({ status: 'modified', additions: 0, deletions: 0 })
    expect(change('bin b/file.bin')).toEqual({ status: 'binary', additions: null, deletions: null })
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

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

test('last-turn review uses a bounded window when it identifies the latest ready turn', async () => {
  const calls: unknown[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: unknown) => {
      calls.push(command)
      return {
        type: 'transcriptWindow',
        window: {
          sessionId: 'task',
          turns: [{ id: 'latest', turn_count: 3, checkpoint: { status: 'ready' } }],
        },
      }
    },
  } as unknown as WakuClient
  expect(await readLatestReviewTurn(client, 'task')).toEqual({
    lastTurn: { session_id: 'task', turn_id: 'latest', turn_count: 3 },
  })
  expect(calls).toEqual([
    {
      type: 'readTranscriptWindow',
      request: {
        sessionId: 'task',
        target: { kind: 'latest' },
        maxEntries: 1,
        maxBytes: 4096,
        deferNavigation: true,
      },
    },
  ])
})

test('last-turn review hydrates when the window cannot establish the latest ready checkpoint', async () => {
  const calls: string[] = []
  const client = {
    transcriptWindowsAvailable: true,
    request: async (command: { type: string }) => {
      calls.push(command.type)
      if (command.type === 'readTranscriptWindow')
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: 'task',
            turns: [
              { id: 'old', turn_count: 2, checkpoint: { status: 'ready' } },
              { id: 'new', turn_count: 3, checkpoint: { status: 'unavailable' } },
            ],
          },
        }
      return {
        type: 'session',
        session: {
          id: 'task',
          detail_loaded: true,
          turns: [
            { id: 'old', turn_count: 2, checkpoint: { status: 'ready' } },
            { id: 'new', turn_count: 3, checkpoint: { status: 'unavailable' } },
          ],
        },
      }
    },
  } as unknown as WakuClient
  expect(await readLatestReviewTurn(client, 'task')).toEqual({
    lastTurn: { session_id: 'task', turn_id: 'old', turn_count: 2 },
  })
  expect(calls).toEqual(['readTranscriptWindow', 'hydrateSession'])
})

test('last-turn review rejects a window belonging to another task', async () => {
  const client = {
    transcriptWindowsAvailable: true,
    request: async () => ({ type: 'transcriptWindow', window: { sessionId: 'other', turns: [] } }),
  } as unknown as WakuClient
  await expect(readLatestReviewTurn(client, 'task')).rejects.toThrow(
    'Could not load task checkpoints.',
  )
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

test('superseded checkpoint reads cannot publish a turn or start a full history load', async () => {
  const turn = { id: 'old', turn_count: 2, checkpoint: { status: 'ready' } }
  for (const mode of ['ready', 'ambiguous', 'legacy']) {
    const calls: string[] = []
    let active = true
    const client = {
      transcriptWindowsAvailable: mode !== 'legacy',
      async request({ type }: { type: string }) {
        calls.push(type)
        if (type === 'hydrateSession')
          return { type: 'session', session: { id: 'task', turns: [turn] } }
        return {
          type: 'transcriptWindow',
          window: { sessionId: 'task', turns: mode === 'ready' ? [turn] : [] },
        }
      },
    } as unknown as WakuClient
    const result = readLatestReviewTurn(client, 'task', () => active)
    active = false
    expect(await result).toBeNull()
    expect(calls).toEqual([mode === 'legacy' ? 'hydrateSession' : 'readTranscriptWindow'])
  }
})
