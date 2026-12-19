import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readGitFile } from './git-file-content'

test('reads worktree and HEAD content from the selected daemon workspace', async () => {
  const requests: unknown[] = []
  const client = {
    request: async (request: { operation: { type: string } }) => {
      requests.push(request)
      if (request.operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: '/remote/repo' } },
        }
      return { type: 'workspace', result: { type: 'textFile', content: 'line\n' } }
    },
  } as unknown as WakuClient
  expect(
    await readGitFile(client, '/remote/repo/subdir', { path: 'a.txt', source: 'worktree' }),
  ).toBe('line\n')
  expect(await readGitFile(client, '/remote/repo/subdir', { path: 'a.txt', source: 'head' })).toBe(
    'line\n',
  )
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: '/remote/repo/subdir', identity_only: true },
    },
    {
      type: 'workspace',
      operation: { type: 'readTextFile', root: '/remote/repo', relative_path: 'a.txt' },
    },
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: '/remote/repo/subdir', identity_only: true },
    },
    {
      type: 'workspace',
      operation: { type: 'readFileAtRef', cwd: '/remote/repo', path: 'a.txt', git_ref: 'HEAD' },
    },
  ])
})

test('rejects invalid replies and files too large for the preview', async () => {
  const client = (result: unknown) =>
    ({
      request: async ({ operation }: { operation: { type: string } }) =>
        operation.type === 'inspectBranchMetadata'
          ? {
              type: 'workspace',
              result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
            }
          : result,
    }) as unknown as WakuClient
  const target = { path: 'a', source: 'head' } as const
  await expect(readGitFile(client({ type: 'ack' }), '/repo', target)).rejects.toThrow(
    'Could not load',
  )
  await expect(
    readGitFile(
      client({ type: 'workspace', result: { type: 'textFile', content: 'x'.repeat(1_000_001) } }),
      '/repo',
      target,
    ),
  ).rejects.toThrow('too large')
})

test('reads non-Git project files from the explicit workspace root', async () => {
  const requests: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      requests.push(request)
      return { type: 'workspace', result: { type: 'textFile', content: 'hello' } }
    },
  } as unknown as WakuClient
  expect(
    await readGitFile(client, '/project', { path: 'a.txt', source: 'worktree', root: '/project' }),
  ).toBe('hello')
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'readTextFile', root: '/project', relative_path: 'a.txt' },
    },
  ])
  await expect(
    readGitFile(client, '/project', { path: 'a.txt', source: 'worktree', root: '/other' }),
  ).rejects.toThrow('different workspace')
})

test('planned worktree files read their selected base and cannot be written', async () => {
  const requests: any[] = []
  const client = {
    request: async (request: any) => {
      requests.push(request)
      return request.operation.type === 'inspectBranchMetadata'
        ? {
            type: 'workspace',
            result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
          }
        : { type: 'workspace', result: { type: 'textFile', content: 'base content' } }
    },
  } as unknown as WakuClient
  const target = { path: 'src/a', source: 'base', ref: 'feature' } as const
  expect(await readGitFile(client, '/repo', target)).toBe('base content')
  expect(requests[1].operation).toEqual({
    type: 'readFileAtRef',
    cwd: '/repo',
    path: 'src/a',
    git_ref: 'feature',
  })
  const { writeGitFile } = await import('./git-file-content')
  await expect(
    writeGitFile(client, '/repo', target, '/repo', 'base content', 'changed', () => {}),
  ).rejects.toThrow('read-only')
})
