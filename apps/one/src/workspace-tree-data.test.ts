import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { fileTreeParents, readWorkspaceTree } from './workspace-tree-data'

test('expands only the selected file parents inside the workspace', () => {
  expect(
    fileTreeParents('/repo/sub', '/repo', { path: 'sub/src/a.ts', source: 'worktree' }),
  ).toEqual(['/repo/sub/src'])
  expect(
    fileTreeParents('/project', null, { path: 'a/b/f', source: 'worktree', root: '/project' }),
  ).toEqual(['/project/a', '/project/a/b'])
  expect(
    fileTreeParents('C:\\repo\\sub', 'C:\\repo', { path: 'sub/src/a.ts', source: 'worktree' }),
  ).toEqual(['C:\\repo\\sub\\src'])
  expect(
    fileTreeParents('/repo/dir\\name', '/repo', { path: 'dir\\name/a\\b/f', source: 'worktree' }),
  ).toEqual(['/repo/dir\\name/a\\b'])
  expect(
    fileTreeParents('/repo\\sibling', '/repo', { path: 'src/a.ts', source: 'worktree' }),
  ).toEqual([])
  expect(fileTreeParents('/repo', '/repo', { path: '../outside/a', source: 'worktree' })).toEqual(
    [],
  )
})

test('requests the daemon tree and rejects unexpected responses', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      calls.push(request)
      return { type: 'workspace', result: { type: 'workingTree', entries: [] } }
    },
  } as unknown as WakuClient
  expect(await readWorkspaceTree(client, '/project', ['/project/src'])).toEqual([])
  expect(calls).toEqual([
    {
      type: 'workspace',
      operation: { type: 'listTree', root: '/project', expanded_paths: ['/project/src'] },
    },
  ])
  const invalid = {
    request: async () => ({ type: 'workspace', result: { type: 'other' } }),
  } as unknown as WakuClient
  await expect(readWorkspaceTree(invalid, '/project', [])).rejects.toThrow(
    'Could not load the file tree.',
  )
})
