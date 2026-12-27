import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { editorKey } from './git-file-editors'
import { fileFinderTarget } from './file-finder-search'
import { panelDocument } from './panel-tabs'
import { fileTreeParents, readWorkspaceTree, workspaceEditorTarget } from './workspace-tree-data'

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

function checkout(repository: string | null) {
  return {
    async request() {
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: repository && { repository } },
      }
    },
  } as unknown as WakuClient
}

test('tree picks and transcript jumps share the finder tab and task buffer, even in nested projects', async () => {
  for (const [cwd, repo, expected] of [
    ['/repo', '/repo', 'src/a.ts'],
    ['/repo/project', '/repo', 'project/src/a.ts'],
    ['C:\\repo\\project', 'C:\\repo', 'project/src/a.ts'],
  ] as const) {
    const owner = { daemon: 'local', taskId: 'task', privateTask: false, cwd }
    const position = { id: 'jump', line: 4, column: 2 }
    const target = { root: cwd, source: 'worktree' as const, path: 'src/a.ts' }
    const tree = await workspaceEditorTarget(checkout(repo), cwd, target)
    const link = await workspaceEditorTarget(checkout(repo), cwd, { ...target, position })
    const finder = fileFinderTarget(cwd, repo, target.path)
    expect(tree).toEqual({ source: 'worktree', path: expected })
    expect(link.position).toEqual(position)
    expect(editorKey(owner, link)).toBe(editorKey(owner, finder))
    expect(editorKey(owner, tree)).toBe(editorKey(owner, link))
    expect(panelDocument('session', 'owner', link).id).toBe(
      panelDocument('session', 'owner', finder).id,
    )
  }
})

test('non-Git roots, aliases and special targets never acquire an unrelated repository prefix', async () => {
  const cwd = '/repo/project'
  const target = { root: cwd, source: 'worktree' as const, path: 'notes.md' }
  for (const repository of [null, '/private/repo', '/repo/pro']) {
    expect(await workspaceEditorTarget(checkout(repository), cwd, target)).toEqual(target)
  }
  for (const file of [
    { ...target, root: '/other' },
    { ...target, path: '../outside' },
    { ...target, path: 'draft.wireframe.json', wireframeRequest: 'request' },
    { ...target, source: 'base' as const, ref: 'main' },
    { path: 'project/notes.md', source: 'worktree' as const },
  ])
    expect(await workspaceEditorTarget(checkout('/repo'), cwd, file)).toEqual(file)
})
