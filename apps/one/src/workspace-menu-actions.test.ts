import { expect, test } from 'bun:test'
import { workspaceMenuActions } from './workspace-menu-actions'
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
  expect(reviewMenuEntry('/base', 'src/日本語 file.ts')?.absolutePath).toBe(
    '/base/src/日本語 file.ts',
  )
  expect(reviewMenuEntry(null, 'src/file.ts')).toBeNull()
  expect(reviewMenuEntry('/base', '../topic/file.ts')).toBeNull()
  expect(desktopText('ja', 'errors.remote_host_path')).toContain('デーモンホスト')
})
