import { expect, test } from 'bun:test'
import { bossFilesRoot, openBossFile } from './boss-files'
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
