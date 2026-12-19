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
          result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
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
  })
  await readFileFinderWorkspace(client, '/repo', null, () => true)
  await readFileFinderWorkspace(client, '/repo', undefined, () => true)
  await readFileFinderWorkspace(client, '/repo', 'feature', () => true, ['src/draft.ts'])
  expect(listings).toEqual([
    { kind: 'baseRef', base_ref: 'feature' },
    { kind: 'baseRef', base_ref: null },
    { kind: 'workingTree' },
    { kind: 'baseRefWithUntracked', base_ref: 'feature', paths: ['src/draft.ts'] },
  ])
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
