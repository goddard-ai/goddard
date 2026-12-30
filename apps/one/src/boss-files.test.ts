import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { editorKey } from './git-file-editors'
import { bossFilesRoot, bossTranscriptLink, openBossFile } from './boss-files'
import { ensureBossTabs, panelFile } from './panel-tabs'
import { fileFinderPreviewTarget } from './file-finder-search'

test('Boss finder uses the files sibling on the daemon, independent of the client platform', () => {
  expect(bossFilesRoot('/home/user/Boss/workspace/')).toBe('/home/user/Boss/files')
  expect(bossFilesRoot('C:\\Boss\\workspace')).toBe('C:\\Boss\\files')
  expect(bossFilesRoot('C:/Boss/workspace')).toBe('C:/Boss/files')
  expect(bossFilesRoot('\\\\host\\share\\workspace')).toBe('\\\\host\\share\\files')
  for (const invalid of ['', 'workspace', '/', 'C:\\', '/boss/..', '/data/\0workspace'])
    expect(bossFilesRoot(invalid)).toBeUndefined()
})

test('non-repository Boss files open after pinned tabs and reuse a document at a new position', () => {
  const scope = 'boss:1'
  const root = '/boss/files'
  const owner = JSON.stringify([scope, root])
  const pinned = ensureBossTabs({ tabs: [], selected: {} }, scope, 'Tasks', 'Resources', 'Commits')
  const target = fileFinderPreviewTarget(root, null, 'report.md', undefined, undefined)!
  expect(target.root).toBe(root)
  const first = openBossFile(pinned, scope, owner, target)
  const other = openBossFile(first, scope, owner, { ...target, path: 'summary.md' })
  const jump = { ...target, position: { line: 9, column: 2, id: 'jump' } }
  const back = openBossFile(other, scope, owner, jump)
  expect(back.tabs.slice(0, 3)).toEqual(pinned.tabs)
  expect(back.tabs).toHaveLength(5)
  expect(back.selected[scope]).toBe(first.selected[scope])
  expect(panelFile(back.tabs[3], owner)).toEqual(jump)
  expect(panelFile(back.tabs[3], 'other')).toBeNull()
})

const cwd = '/boss/files'
const scope = 'boss:3'
const files = {
  cwd,
  owner: JSON.stringify([scope, cwd]),
  editor: { daemon: scope, cwd, taskId: scope, privateTask: true },
}

function daemon(repository: string | null, inspect = () => {}) {
  const calls: unknown[] = []
  const client = {
    async request(command: unknown) {
      calls.push(command)
      inspect()
      return { type: 'workspace', result: { type: 'branchMetadata', snapshot: { repository } } }
    },
  } as unknown as WakuClient
  return { client, calls }
}

test('Boss transcript links reuse the finder tab and editor inside and outside a repository', async () => {
  for (const repository of [null, cwd, '/boss']) {
    const { client, calls } = daemon(repository)
    const finder = fileFinderPreviewTarget(cwd, repository, 'My Notes.ts', undefined, undefined)!
    const initial = openBossFile({ tabs: [], selected: {} }, scope, files.owner, finder)
    const link = await bossTranscriptLink(
      client,
      files,
      'file:///boss/files/My%20Notes.ts#L8C2',
      true,
      false,
      () => true,
    )
    if (link?.kind !== 'document') throw new Error('Expected a document')
    expect(calls).toEqual([
      { type: 'workspace', operation: { type: 'inspectBranchMetadata', cwd, identity_only: true } },
    ])
    expect(editorKey(files.editor, link.target)).toBe(editorKey(files.editor, finder))
    const next = openBossFile(initial, scope, files.owner, link.target)
    expect(next.tabs).toHaveLength(1)
    expect(next.selected).toEqual(initial.selected)
    expect(next.tabs[0]?.file?.target.position).toMatchObject({ line: 8, column: 2 })
  }
})

test('Boss Markdown links carry headings and outside paths retain their original host routing', async () => {
  const { client, calls } = daemon(null)
  const open = (url: string, local = true, resolved = false) =>
    bossTranscriptLink(client, files, url, local, resolved, () => true)
  expect(await open('/boss/files/intro.md#First%20Steps')).toMatchObject({
    kind: 'document',
    target: { path: 'intro.md', position: { heading: 'First Steps' } },
  })
  expect(await open('/boss/files/../outside.txt')).toMatchObject({ kind: 'reveal' })
  expect(await open('/boss/files-other/note.md')).toMatchObject({ kind: 'file', standalone: true })
  expect(await open('/outside/code.ts', false)).toEqual({ kind: 'blocked' })
  expect(await open('/outside/code.ts', false, true)).toMatchObject({ kind: 'file', standalone: true })
  expect(calls).toHaveLength(1)
})

test('a late Boss link cannot change tabs after navigation or a newer selection', async () => {
  let active = true
  const { client, calls } = daemon(cwd, () => {
    active = false
  })
  const open = () => bossTranscriptLink(client, files, '/boss/files/src.ts:3', true, false, () => active)
  expect(await open()).toBeUndefined()
  expect(await open()).toBeUndefined()
  expect(calls).toHaveLength(1)
})
