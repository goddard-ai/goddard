import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readFileFinderWorkspace } from './file-finder-data'

test('finder asks the task daemon for the planned base rather than the current checkout', async () => {
  const listings: unknown[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string; listing?: unknown } }) => {
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: {
            type: 'branchMetadata',
            snapshot: {
              repository: '/repo',
              current: 'topic',
              detached_head: null,
              remote_default: 'main',
              branches: [{ name: 'main' }],
            },
          },
        }
      listings.push(operation.listing)
      return {
        type: 'workspace',
        result: { type: 'projectFiles', entries: [{ path: 'file.ts', is_dir: false }] },
      }
    },
  } as unknown as WakuClient
  expect(await readFileFinderWorkspace(client, '/repo', 'feature', () => true)).toEqual({
    entries: [{ path: 'file.ts', is_dir: false }],
    repository: '/repo',
    plannedRef: 'feature',
  })
  await readFileFinderWorkspace(client, '/repo', null, () => true)
  await readFileFinderWorkspace(client, '/repo', undefined, () => true)
  await readFileFinderWorkspace(client, '/repo', 'feature', () => true, ['src/draft.ts'])
  expect(listings).toEqual([
    { kind: 'baseRef', base_ref: 'feature' },
    { kind: 'baseRef', base_ref: 'main' },
    { kind: 'workingTree' },
    { kind: 'baseRefWithUntracked', base_ref: 'feature', paths: ['src/draft.ts'] },
  ])
})

test('default planned base follows the daemon remote and detached fallback rules', async () => {
  for (const [remote_default, branches, current, detached_head, expected] of [
    ['main', [{ name: 'main' }], 'topic', null, 'main'],
    ['main', [], 'topic', null, 'origin/main'],
    [null, [], 'topic', null, 'topic'],
    [null, [], null, 'abc', 'HEAD'],
  ] as const) {
    const client = {
      request: async ({ operation }: any) =>
        operation.type === 'inspectBranchMetadata'
          ? {
              type: 'workspace',
              result: {
                type: 'branchMetadata',
                snapshot: {
                  repository: '/repo',
                  remote_default,
                  branches,
                  current,
                  detached_head,
                },
              },
            }
          : { type: 'workspace', result: { type: 'projectFiles', entries: [] } },
    } as unknown as WakuClient
    expect((await readFileFinderWorkspace(client, '/repo', null, () => true))?.plannedRef).toBe(
      expected,
    )
  }
})

test('a superseded finder does not continue into the old workspace', async () => {
  let resolveIdentity!: (response: unknown) => void
  let requests = 0
  const client = {
    request: () => {
      requests++
      return new Promise((resolve) => {
        resolveIdentity = resolve
      })
    },
  } as unknown as WakuClient
  let active = true
  const pending = readFileFinderWorkspace(client, '/repo', 'feature', () => active)
  active = false
  resolveIdentity({
    type: 'workspace',
    result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
  })
  expect(await pending).toBeNull()
  expect(requests).toBe(1)
})
