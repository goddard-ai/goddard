import { expect, test } from 'bun:test'
import { treeMenuTarget, workspaceMenuActions, workspaceOpenActions } from './workspace-menu-actions'
import { reviewMenuEntry } from './git-reveal'
import { desktopText } from './desktop-language'

function fixture(directory = false) {
  const calls: string[] = []
  let current = true
  const preferred = { id: 'editor', label: 'Editor %{app}' }
  const actions = workspaceMenuActions(
    'ja',
    directory,
    { preferred, apps: [preferred, { id: 'finder', label: 'Finder' }] },
    () => current,
    {
      open: (app) => calls.push(app.id),
      save: () => calls.push('save'),
      copy: (contents) => calls.push(contents ? 'contents' : 'path'),
      reveal: () => calls.push('reveal'),
    },
  )
  return {
    actions,
    calls,
    replace: () => {
      current = false
    },
  }
}

test('file links use localized application actions and the same save, copy, reveal order as the desktop menu', () => {
  const { actions, calls } = fixture()
  expect(actions.preferred?.label).toBe('Editor %{app} で開く')
  expect(actions.files.map((item) => item.id)).toEqual(['save', 'path', 'contents', 'reveal'])
  expect(actions.files[1]?.label).toBe('パスをコピー')
  expect(actions.files[2]?.label).toBe('ファイルの内容をコピー')
  actions.preferred?.run()
  actions.apps[1]!.run()
  actions.files.forEach((item) => item.run())
  expect(calls).toEqual(['editor', 'finder', 'save', 'path', 'contents', 'reveal'])
  expect(fixture(true).actions.files.map((item) => item.id)).toEqual(['path', 'reveal'])
})

test('a replaced conflict makes every previously opened file action inert', () => {
  const { actions, calls, replace } = fixture()
  replace()
  actions.preferred?.run()
  actions.apps.forEach((item) => item.run())
  actions.files.forEach((item) => item.run())
  expect(calls).toHaveLength(0)
})

test('conflict links stay relative to the stopped checkout and remote paths have no local menu', () => {
  expect(reviewMenuEntry('/base', 'src/日本語 file.ts')?.absolutePath).toBe('/base/src/日本語 file.ts')
  expect(reviewMenuEntry(null, 'src/file.ts')).toBeNull()
  expect(reviewMenuEntry('/base', '../topic/file.ts')).toBeNull()
  expect(desktopText('ja', 'errors.remote_host_path')).toContain('デーモンホスト')
})

test('keyboard application choices put the preferred action first without duplicating it', () => {
  const calls: string[] = []
  const preferred = { id: 'zed', label: 'Zed' }
  const actions = workspaceMenuActions(
    'en',
    false,
    {
      preferred,
      apps: [{ id: 'finder', label: 'Finder' }, preferred, { id: 'cursor', label: 'Cursor' }],
    },
    () => true,
    {
      open: (app) => calls.push(app.id),
      copy: () => {},
      save: () => {},
      reveal: () => {},
    },
  )
  expect(actions.apps.map((item) => item.app.id)).toEqual(['finder', 'zed', 'cursor'])
  expect(actions.keyboardApps().map((item) => item.app.id)).toEqual(['zed', 'finder', 'cursor'])
  actions.keyboardApps()[1]!.run()
  expect(calls).toEqual(['finder'])
})

test('a Files menu belongs to the current local entry, even if the replacement has the same path', () => {
  const entry = { relativePath: 'src/name.ts', isDir: false }
  const opening = treeMenuTarget(entry, true, false, null)
  expect(opening).toBe(entry)
  expect(treeMenuTarget({ ...entry }, true, false, null)).not.toBe(opening)
  expect(treeMenuTarget(entry, false, false, null)).toBeUndefined()
  expect(treeMenuTarget(entry, true, true, null)).toBeUndefined()
  expect(treeMenuTarget(entry, true, false, 'offline')).toBeUndefined()
  expect(treeMenuTarget(undefined, true, false, null)).toBeUndefined()
})

test('worktree app menus preserve catalog order and reject delayed choices after switching projects', () => {
  const editor = { id: 'editor', label: 'Editor' }
  const terminal = { id: 'terminal', label: 'Terminal' }
  const opened: string[] = []
  let active = true
  const actions = workspaceOpenActions(
    'ja',
    { apps: [editor, terminal], preferred: terminal },
    () => active,
    (app) => opened.push(app.id),
  )
  expect(actions.apps.map((action) => action.app.label)).toEqual(['Editor', 'Terminal'])
  const keyboard = actions.keyboardApps()
  expect(keyboard.map((action) => action.label)).toEqual(['Terminal で開く', 'Editor で開く'])
  actions.apps[0]!.run()
  keyboard[0]!.run()
  active = false
  actions.apps[1]!.run()
  keyboard[1]!.run()
  expect(opened).toEqual(['editor', 'terminal'])
  expect(
    workspaceOpenActions(
      'en',
      { apps: [] },
      () => true,
      () => {},
    ).keyboardApps(),
  ).toEqual([])
})
